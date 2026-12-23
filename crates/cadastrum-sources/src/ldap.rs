//! Read-only LDAP / Active Directory / eDirectory connector using `ldap3`
//! over TLS (`rustls` + `aws-lc-rs`) with RFC 4515 filter escaping.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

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

        // Optional nested group resolution: load all group entries once in a single paged search
        // and resolve direct or transitive group memberships in memory instead of N+1 LDAP queries.
        let resolve_nested = cfg.options.get("resolve_nested_groups").and_then(serde_json::Value::as_bool).unwrap_or(false);
        let group_base_dn = opt_str(cfg, "group_base_dn");
        if resolve_nested || group_base_dn.is_some() {
            let g_base = group_base_dn.unwrap_or(base_dn);
            let group_filter = "(|(objectClass=group)(objectClass=groupOfNames)(objectClass=groupOfUniqueNames))";
            let g_adapters: Vec<Box<dyn ldap3::adapters::Adapter<_, _>>> = vec![Box::new(EntriesOnly::new()), Box::new(PagedResults::new(page_size))];
            if let Ok(mut g_search) = ldap.streaming_search_with(g_adapters, g_base, Scope::Subtree, group_filter, vec!["cn", "member", "uniqueMember"]).await {
                let mut group_entries = Vec::new();
                while let Ok(Some(raw)) = g_search.next().await {
                    group_entries.push(SearchEntry::construct(raw));
                }
                let _ = g_search.finish().await;
                apply_group_memberships(&mut import.entities, &group_entries, resolve_nested, owner_group_prefix);
            }
        }

        let _ = ldap.unbind().await;
        import.normalize();
        Ok(FetchOutput { import, next_cursor: None })
    }
}

/// Resolves direct or transitive nested LDAP group memberships in memory from a single
/// bulk fetch of group entries, eliminating N+1 per-entity LDAP queries.
pub fn apply_group_memberships(entities: &mut [EntityRecord], group_entries: &[SearchEntry], transitive: bool, owner_group_prefix: Option<&str>) {
    let mut group_cn_by_dn: HashMap<String, String> = HashMap::with_capacity(group_entries.len());
    let mut member_to_groups: HashMap<String, Vec<String>> = HashMap::new();

    for ge in group_entries {
        let gdn = ge.dn.trim().to_lowercase();
        if gdn.is_empty() {
            continue;
        }
        let cn = ge
            .attrs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("cn"))
            .and_then(|(_, vals)| vals.first())
            .map(|s| s.trim().to_owned())
            .filter(|s| !s.is_empty());
        if let Some(cn) = cn {
            group_cn_by_dn.insert(gdn.clone(), cn);
        }
        for (k, vals) in &ge.attrs {
            if k.eq_ignore_ascii_case("member") || k.eq_ignore_ascii_case("uniqueMember") {
                for m in vals {
                    let mdn = m.trim().to_lowercase();
                    if !mdn.is_empty() {
                        member_to_groups.entry(mdn).or_default().push(gdn.clone());
                    }
                }
            }
        }
    }

    let owner_pfx_lower = owner_group_prefix.map(str::to_lowercase);
    for ent in entities {
        let Some(dn_lower) = ent.attrs.get("ldap_dn").map(|d| d.trim().to_lowercase()) else {
            continue;
        };
        let Some(direct) = member_to_groups.get(&dn_lower) else {
            continue;
        };

        let mut extra_groups: BTreeSet<String> =
            ent.attrs.get("ldap_groups").map(|s| s.split(',').map(str::trim).filter(|g| !g.is_empty()).map(str::to_owned).collect()).unwrap_or_default();

        if transitive {
            let mut visited: HashSet<&str> = HashSet::new();
            let mut queue: VecDeque<&str> = VecDeque::new();
            for g in direct {
                if visited.insert(g.as_str()) {
                    queue.push_back(g.as_str());
                }
            }
            while let Some(gdn) = queue.pop_front() {
                if let Some(cn) = group_cn_by_dn.get(gdn) {
                    extra_groups.insert(cn.clone());
                }
                if let Some(parents) = member_to_groups.get(gdn) {
                    for parent in parents {
                        if visited.insert(parent.as_str()) {
                            queue.push_back(parent.as_str());
                        }
                    }
                }
            }
        } else {
            for gdn in direct {
                if let Some(cn) = group_cn_by_dn.get(gdn) {
                    extra_groups.insert(cn.clone());
                }
            }
        }

        if !extra_groups.is_empty() {
            if ent.grp.is_none()
                && let Some(ref pfx) = owner_pfx_lower
            {
                ent.grp = extra_groups.iter().find(|g| g.to_lowercase().starts_with(pfx)).cloned();
            }
            let joined: Vec<&str> = extra_groups.iter().map(String::as_str).collect();
            ent.attrs.insert("ldap_groups".into(), joined.join(","));
        }
    }
}
