//! Read-only Infoblox WAPI connector (`record:host` + `ipv4address`) with
//! paging, network-view filtering, extensible attributes, and glob exclusions.

use std::collections::BTreeMap;
use std::net::IpAddr;

use async_trait::async_trait;
use cadastrum_core::{AliasRecord, EntityRecord, EntityState, Import, SourceConfig};
use ipnet::IpNet;

use crate::http_client::{build_http_client, get_json, glob_match, opt_str, opt_str_list, opt_u64, resolve_base_url};
use crate::{ConnectorError, FetchOutput, SourceConnector};

pub struct InfobloxConnector;

#[async_trait]
impl SourceConnector for InfobloxConnector {
    async fn fetch(&self, cfg: &SourceConfig, _cursor: Option<&str>) -> Result<FetchOutput, ConnectorError> {
        let base = resolve_base_url(cfg)?;
        let client = build_http_client(cfg)?;

        let wapi_version = opt_str(cfg, "wapi_version").unwrap_or("v2.12");
        let page_size = opt_u64(cfg, "page_size", 1000).clamp(1, 10_000);
        let mut views = opt_str_list(cfg, "network_views");
        if views.is_empty() {
            views.push("default".into());
        }
        let mut object_types = opt_str_list(cfg, "object_types");
        if object_types.is_empty() {
            object_types = vec!["record:host".into(), "ipv4address".into()];
        }
        let exclude_globs = opt_str_list(cfg, "exclude_globs");
        let cidr_allowlist: Vec<IpNet> = opt_str_list(cfg, "cidr_allowlist")
            .into_iter()
            .map(|c| {
                c.parse::<IpNet>()
                    .map_err(|e| ConnectorError::Config { source_name: cfg.name.clone(), message: format!("invalid cidr_allowlist entry '{c}': {e}") })
            })
            .collect::<Result<_, _>>()?;
        let base_str = base.as_str().trim_end_matches('/');

        let mut import = Import::default();

        for view in &views {
            for obj_type in &object_types {
                let mut page_id: Option<String> = None;
                loop {
                    let url = match &page_id {
                        None => {
                            let return_fields = if obj_type == "record:host" {
                                "name,ipv4addrs,view,extattrs,comment"
                            } else {
                                "ip_address,names,mac_address,network,network_view,status,extattrs,comment"
                            };
                            format!(
                                "{base_str}/wapi/{wapi_version}/{obj_type}?_paging=1&_return_as_object=1&_max_results={page_size}&_return_fields={return_fields}&network_view={view}"
                            )
                        }
                        Some(pid) => format!("{base_str}/wapi/{wapi_version}/{obj_type}?_page_id={pid}"),
                    };

                    let payload = get_json(&client, cfg, &url).await?;
                    let items = payload.get("result").and_then(serde_json::Value::as_array).cloned().unwrap_or_default();

                    for item in &items {
                        if obj_type == "record:host" {
                            parse_host_record(item, view, &exclude_globs, &cidr_allowlist, &mut import);
                        } else {
                            parse_ipv4_record(item, view, &exclude_globs, &cidr_allowlist, &mut import);
                        }
                    }

                    match payload.get("next_page_id").and_then(serde_json::Value::as_str).filter(|s| !s.is_empty()) {
                        Some(next) => page_id = Some(next.to_owned()),
                        None => break,
                    }
                }
            }
        }

        import.normalize();
        Ok(FetchOutput { import, next_cursor: None })
    }
}

fn parse_extattrs(item: &serde_json::Value) -> BTreeMap<String, String> {
    let mut attrs = BTreeMap::new();
    if let Some(map) = item.get("extattrs").and_then(serde_json::Value::as_object) {
        for (k, v) in map {
            let val = v.get("value").unwrap_or(v);
            let s = match val {
                serde_json::Value::String(s) => s.trim().to_owned(),
                serde_json::Value::Number(n) => n.to_string(),
                serde_json::Value::Bool(b) => b.to_string(),
                _ => continue,
            };
            if !s.is_empty() {
                attrs.insert(k.to_lowercase(), s);
            }
        }
    }
    attrs
}

pub fn ip_allowed(ip: &str, cidr_allowlist: &[IpNet]) -> bool {
    if cidr_allowlist.is_empty() {
        return true;
    }
    let Ok(addr) = ip.parse::<IpAddr>() else { return false };
    cidr_allowlist.iter().any(|net| net.contains(&addr))
}

fn parse_host_record(item: &serde_json::Value, view: &str, exclude_globs: &[String], cidr_allowlist: &[IpNet], import: &mut Import) {
    let Some(name) = item.get("name").and_then(serde_json::Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
        return;
    };
    if exclude_globs.iter().any(|g| glob_match(g, name)) {
        return;
    }
    let ips: Vec<&str> = item
        .get("ipv4addrs")
        .and_then(serde_json::Value::as_array)
        .map(|arr| arr.iter().filter_map(|a| a.get("ipv4addr").and_then(serde_json::Value::as_str)).collect())
        .unwrap_or_default();
    if !cidr_allowlist.is_empty() && !ips.iter().any(|ip| ip_allowed(ip, cidr_allowlist)) {
        return;
    }
    let id = item.get("_ref").and_then(serde_json::Value::as_str).map(ToOwned::to_owned).unwrap_or_else(|| format!("host:{view}:{name}"));

    let mut attrs = parse_extattrs(item);
    attrs.insert("network_view".into(), view.to_owned());
    if let Some(comment) = item.get("comment").and_then(serde_json::Value::as_str).filter(|s| !s.is_empty()) {
        attrs.insert("comment".into(), comment.to_owned());
    }
    let owner_group = attrs.get("owner_group").or_else(|| attrs.get("team")).cloned();

    import.aliases.push(AliasRecord { entity_id: id.clone(), alias: name.to_owned(), kind: "fqdn".into() });
    if let Some(addrs) = item.get("ipv4addrs").and_then(serde_json::Value::as_array) {
        for addr in addrs {
            if let Some(ip) = addr.get("ipv4addr").and_then(serde_json::Value::as_str).filter(|s| !s.is_empty()) {
                import.aliases.push(AliasRecord { entity_id: id.clone(), alias: ip.to_owned(), kind: "ip".into() });
            }
            if let Some(mac) = addr.get("mac").and_then(serde_json::Value::as_str).filter(|s| !s.is_empty()) {
                import.aliases.push(AliasRecord { entity_id: id.clone(), alias: mac.to_owned(), kind: "mac".into() });
            }
        }
    }

    import.entities.push(EntityRecord {
        id,
        name: name.to_owned(),
        class: Some("host".into()),
        r#type: Some("infoblox_host".into()),
        subtype: None,
        state: EntityState::Present,
        grp: owner_group,
        org_path: attrs.get("site").map(|s| vec![s.clone()]).unwrap_or_default(),
        attrs,
        desired_spec: None,
        actual_result: None,
        observed_at: None,
    });
}

fn parse_ipv4_record(item: &serde_json::Value, view: &str, exclude_globs: &[String], cidr_allowlist: &[IpNet], import: &mut Import) {
    let status = item.get("status").and_then(serde_json::Value::as_str).unwrap_or("USED");
    if status.eq_ignore_ascii_case("UNUSED") {
        return;
    }
    let Some(ip) = item.get("ip_address").and_then(serde_json::Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
        return;
    };
    if !ip_allowed(ip, cidr_allowlist) {
        return;
    }
    let names: Vec<String> = item
        .get("names")
        .and_then(serde_json::Value::as_array)
        .map(|arr| arr.iter().filter_map(serde_json::Value::as_str).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect())
        .unwrap_or_default();
    let display = names.first().cloned().unwrap_or_else(|| ip.to_owned());
    if exclude_globs.iter().any(|g| glob_match(g, &display)) {
        return;
    }
    let id = format!("ip:{view}:{ip}");
    let mut attrs = parse_extattrs(item);
    attrs.insert("network_view".into(), view.to_owned());
    if let Some(net) = item.get("network").and_then(serde_json::Value::as_str).filter(|s| !s.is_empty()) {
        attrs.insert("network".into(), net.to_owned());
    }

    import.aliases.push(AliasRecord { entity_id: id.clone(), alias: ip.to_owned(), kind: "ip".into() });
    for n in &names {
        import.aliases.push(AliasRecord { entity_id: id.clone(), alias: n.clone(), kind: "fqdn".into() });
    }
    if let Some(mac) = item.get("mac_address").and_then(serde_json::Value::as_str).filter(|s| !s.is_empty()) {
        import.aliases.push(AliasRecord { entity_id: id.clone(), alias: mac.to_owned(), kind: "mac".into() });
    }

    import.entities.push(EntityRecord {
        id,
        name: display,
        class: Some("host".into()),
        r#type: Some("infoblox_ip".into()),
        subtype: None,
        state: EntityState::Present,
        grp: attrs.get("owner_group").cloned(),
        org_path: Vec::new(),
        attrs,
        desired_spec: None,
        actual_result: None,
        observed_at: None,
    });
}
