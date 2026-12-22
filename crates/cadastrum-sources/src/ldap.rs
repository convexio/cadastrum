//! Read-only LDAP / Active Directory / eDirectory connector using `ldap3`
//! over TLS (`rustls` + `aws-lc-rs`) with RFC 4515 filter escaping.

use std::collections::BTreeMap;

use async_trait::async_trait;
use cadastrum_core::{AliasRecord, EntityRecord, EntityState, Import, SourceConfig};
use ldap3::{LdapConnAsync, LdapConnSettings, Scope, SearchEntry, adapters::EntriesOnly, adapters::PagedResults};

use crate::http_client::{opt_str, opt_str_list, opt_u64};
use crate::{ConnectorError, FetchOutput, SourceConnector, enforce_egress_allowlist};

pub struct LdapConnector;

/// Escapes a value per RFC 4515 §3 before interpolating into an LDAP search filter.
pub fn escape_ldap_filter(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\5c"),
            '*' => out.push_str("\\2a"),
            '(' => out.push_str("\\28"),
            ')' => out.push_str("\\29"),
            '\0' => out.push_str("\\00"),
            c => out.push(c),
        }
    }
    out
}

/// Builds an Active Directory transitive nested-group filter using `LDAP_MATCHING_RULE_IN_CHAIN`
/// (`1.2.840.113556.1.4.1941`) with RFC 4515 escaping on `member_dn`.
pub fn ad_nested_groups_filter(member_dn: &str) -> String {
    format!("(&(objectClass=group)(member:1.2.840.113556.1.4.1941:={}))", escape_ldap_filter(member_dn))
}

/// Builds a standard OpenLDAP/eDirectory `groupOfNames` / `groupOfUniqueNames` reverse-membership filter.
pub fn group_of_names_filter(member_dn: &str) -> String {
    let escaped = escape_ldap_filter(member_dn);
    format!("(&(|(objectClass=groupOfNames)(objectClass=groupOfUniqueNames))(|(member={escaped})(uniqueMember={escaped})))")
}

/// Extracts OU components from an LDAP Distinguished Name (`CN=web01,OU=Payments,OU=Prod,DC=example,DC=internal`)
/// ordered from outermost to innermost (`["Prod", "Payments"]`).
pub fn extract_ou_path(dn: &str) -> Vec<String> {
    let mut ous: Vec<String> = dn
        .split(',')
        .filter_map(|part| {
            let trimmed = part.trim();
            let (k, v) = trimmed.split_once('=')?;
            if k.eq_ignore_ascii_case("ou") && !v.trim().is_empty() { Some(v.trim().to_owned()) } else { None }
        })
        .collect();
    ous.reverse();
    ous
}

/// Maps a single LDAP [`SearchEntry`] into a canonical [`EntityRecord`] + [`AliasRecord`]s.
pub fn entry_to_entity(entry: &SearchEntry, default_class: &str, owner_group_prefix: Option<&str>) -> Option<(EntityRecord, Vec<AliasRecord>)> {
    let dn = entry.dn.trim();
    if dn.is_empty() {
        return None;
    }
    let get_one = |key: &str| -> Option<String> {
        entry.attrs.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).and_then(|(_, vals)| vals.first()).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty())
    };
    let get_all = |key: &str| -> Vec<String> {
        entry
            .attrs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, vals)| vals.iter().map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect())
            .unwrap_or_default()
    };

    let cn = get_one("cn");
    let dns = get_one("dNSHostName").or_else(|| get_one("dnsHostName"));
    let name = dns.clone().or_else(|| cn.clone()).unwrap_or_else(|| dn.to_owned());
    let id = dn.to_lowercase();

    let uac_disabled = get_one("userAccountControl").and_then(|v| v.parse::<u64>().ok()).is_some_and(|bits| (bits & 0x2) != 0);
    let state = if uac_disabled { EntityState::Absent } else { EntityState::Present };

    let mut groups = get_all("memberOf");
    groups.extend(get_all("groupMembership"));
    let group_cns: Vec<String> = groups
        .iter()
        .map(|g| g.split(',').next().and_then(|first| first.split_once('=')).map(|(_, v)| v.trim().to_owned()).unwrap_or_else(|| g.clone()))
        .collect();

    let owner_group = owner_group_prefix
        .and_then(|pfx| group_cns.iter().find(|g| g.to_lowercase().starts_with(&pfx.to_lowercase())).cloned())
        .or_else(|| get_one("managedBy"));

    let mut attrs = BTreeMap::new();
    attrs.insert("ldap_dn".into(), dn.to_owned());
    if let Some(os) = get_one("operatingSystem") {
        attrs.insert("os".into(), os);
    }
    if let Some(ver) = get_one("operatingSystemVersion") {
        attrs.insert("os_version".into(), ver);
    }
    if let Some(desc) = get_one("description") {
        attrs.insert("description".into(), desc);
    }
    if let Some(loc) = get_one("location").or_else(|| get_one("l")) {
        attrs.insert("location".into(), loc);
    }
    if !group_cns.is_empty() {
        attrs.insert("ldap_groups".into(), group_cns.join(","));
    }

    let mut aliases = Vec::new();
    if let Some(fqdn) = dns {
        aliases.push(AliasRecord { entity_id: id.clone(), alias: fqdn, kind: "fqdn".into() });
    }
    if let Some(host) = cn {
        aliases.push(AliasRecord { entity_id: id.clone(), alias: host, kind: "host".into() });
    }
    for ip in get_all("ipHostNumber") {
        aliases.push(AliasRecord { entity_id: id.clone(), alias: ip, kind: "ip".into() });
    }

    let entity = EntityRecord {
        id,
        name,
        class: Some(default_class.to_owned()),
        r#type: Some("ldap_computer".into()),
        subtype: None,
        state,
        grp: owner_group,
        org_path: extract_ou_path(dn),
        attrs,
        desired_spec: None,
        actual_result: None,
        observed_at: get_one("whenChanged").or_else(|| get_one("modifyTimestamp")),
    };
    Some((entity, aliases))
}

#[async_trait]
impl SourceConnector for LdapConnector {
    async fn fetch(&self, cfg: &SourceConfig, _cursor: Option<&str>) -> Result<FetchOutput, ConnectorError> {
        let url = cfg
            .url
            .as_ref()
            .ok_or_else(|| ConnectorError::Config { source_name: cfg.name.clone(), message: "ldap source requires `url`".into() })?
            .resolve(&format!("sources.{}.url", cfg.name))?;
        enforce_egress_allowlist(cfg, &url)?;

        let base_dn = opt_str(cfg, "base_dn")
            .ok_or_else(|| ConnectorError::Config { source_name: cfg.name.clone(), message: "ldap source requires `options.base_dn`".into() })?;
        let filter = opt_str(cfg, "filter").unwrap_or("(objectClass=computer)");
        let default_class = opt_str(cfg, "class").unwrap_or("host");
        let owner_group_prefix = opt_str(cfg, "owner_group_prefix");
        let page_size = opt_u64(cfg, "page_size", 500).clamp(1, 5000) as i32;
        let starttls = cfg.options.get("starttls").and_then(serde_json::Value::as_bool).unwrap_or(false);

        let mut settings = LdapConnSettings::new().set_starttls(starttls);
        if cfg.options.get("no_tls_verify").and_then(serde_json::Value::as_bool).unwrap_or(false) {
            settings = settings.set_no_tls_verify(true);
        }

        let (conn, mut ldap) =
            LdapConnAsync::with_settings(settings, &url).await.map_err(|e| ConnectorError::Transport(format!("ldap connect failed: {e}")))?;
        ldap3::drive!(conn);

        if let Some(bind_dn) = &cfg.username {
            let bind_pw = match &cfg.credential {
                Some(c) => c.resolve(&format!("sources.{}.credential", cfg.name))?,
                None => String::new(),
            };
            ldap.simple_bind(bind_dn, &bind_pw)
                .await
                .map_err(|e| ConnectorError::Transport(format!("ldap bind failed: {e}")))?
                .success()
                .map_err(|e| ConnectorError::Transport(format!("ldap bind rejected: {e}")))?;
        }

        let mut attrs = opt_str_list(cfg, "attributes");
        if attrs.is_empty() {
            attrs = vec![
                "cn".into(),
                "dNSHostName".into(),
                "operatingSystem".into(),
                "operatingSystemVersion".into(),
                "description".into(),
                "location".into(),
                "l".into(),
                "memberOf".into(),
                "groupMembership".into(),
                "managedBy".into(),
                "userAccountControl".into(),
                "ipHostNumber".into(),
                "whenChanged".into(),
                "modifyTimestamp".into(),
            ];
        }
        let attr_refs: Vec<&str> = attrs.iter().map(String::as_str).collect();

        let adapters: Vec<Box<dyn ldap3::adapters::Adapter<_, _>>> = vec![Box::new(EntriesOnly::new()), Box::new(PagedResults::new(page_size))];
        let mut search = ldap
            .streaming_search_with(adapters, base_dn, Scope::Subtree, filter, attr_refs)
            .await
            .map_err(|e| ConnectorError::Transport(format!("ldap search failed: {e}")))?;

        let mut import = Import::default();
        while let Some(res_entry) = search.next().await.map_err(|e| ConnectorError::Transport(format!("ldap entry read failed: {e}")))? {
            let entry = SearchEntry::construct(res_entry);
            if let Some((entity, aliases)) = entry_to_entity(&entry, default_class, owner_group_prefix) {
                import.entities.push(entity);
                import.aliases.extend(aliases);
            }
        }
        let _ = search.finish().await;

        // Optional nested group resolution (AD LDAP_MATCHING_RULE_IN_CHAIN or OpenLDAP groupOfNames).
        let resolve_nested = cfg.options.get("resolve_nested_groups").and_then(serde_json::Value::as_bool).unwrap_or(false);
        let group_base_dn = opt_str(cfg, "group_base_dn");
        if resolve_nested || group_base_dn.is_some() {
            let g_base = group_base_dn.unwrap_or(base_dn);
            for ent in &mut import.entities {
                let Some(dn) = ent.attrs.get("ldap_dn").cloned() else { continue };
                let g_filter = if resolve_nested { ad_nested_groups_filter(&dn) } else { group_of_names_filter(&dn) };
                if let Ok(sr) = ldap.search(g_base, Scope::Subtree, &g_filter, vec!["cn"]).await
                    && let Ok((entries, _)) = sr.success()
                {
                    let mut extra_groups: Vec<String> = ent.attrs.get("ldap_groups").map(|s| s.split(',').map(str::to_owned).collect()).unwrap_or_default();
                    for raw in entries {
                        let se = SearchEntry::construct(raw);
                        if let Some(gcn) = se.attrs.get("cn").and_then(|v| v.first())
                            && !extra_groups.contains(gcn)
                        {
                            extra_groups.push(gcn.clone());
                        }
                    }
                    if !extra_groups.is_empty() {
                        extra_groups.sort();
                        if ent.grp.is_none()
                            && let Some(pfx) = owner_group_prefix
                        {
                            ent.grp = extra_groups.iter().find(|g| g.to_lowercase().starts_with(&pfx.to_lowercase())).cloned();
                        }
                        ent.attrs.insert("ldap_groups".into(), extra_groups.join(","));
                    }
                }
            }
        }

        let _ = ldap.unbind().await;
        import.normalize();
        Ok(FetchOutput { import, next_cursor: None })
    }
}
