//! Read-only NetBox DCIM/Virtualization connector (`/api/dcim/devices/` + `/api/virtualization/virtual-machines/`).

use std::collections::BTreeMap;

use async_trait::async_trait;
use cadastrum_core::{AliasRecord, EdgeRecord, EntityRecord, EntityState, Import, SourceConfig};

use crate::http_client::{build_http_client, get_json, opt_u64, resolve_base_url};
use crate::{ConnectorError, FetchOutput, SourceConnector};

pub struct NetboxConnector;

#[async_trait]
impl SourceConnector for NetboxConnector {
    async fn fetch(&self, cfg: &SourceConfig, _cursor: Option<&str>) -> Result<FetchOutput, ConnectorError> {
        let base = resolve_base_url(cfg)?;
        let client = build_http_client(cfg)?;
        let base_str = base.as_str().trim_end_matches('/');
        let limit = opt_u64(cfg, "page_size", 250).clamp(1, 1000);

        let mut import = Import::default();

        for (endpoint, source_type, prefix) in [("/api/dcim/devices/", "netbox_device", "device"), ("/api/virtualization/virtual-machines/", "netbox_vm", "vm")]
        {
            let mut next_url = format!("{base_str}{endpoint}?limit={limit}");
            for _ in 0..100 {
                let Ok(payload) = get_json(&client, cfg, &next_url).await else { break };
                let results = payload.get("results").and_then(serde_json::Value::as_array).cloned().unwrap_or_default();
                for item in &results {
                    let Some(num_id) = item.get("id").and_then(serde_json::Value::as_i64) else { continue };
                    let id = format!("netbox:{prefix}:{num_id}");
                    let name = item.get("name").and_then(serde_json::Value::as_str).unwrap_or(&id).to_owned();
                    let status = item.pointer("/status/value").and_then(serde_json::Value::as_str).unwrap_or("active");
                    let state = match status {
                        "decommissioning" | "offline" => EntityState::Absent,
                        _ => EntityState::Present,
                    };
                    let mut attrs = BTreeMap::new();
                    let mut org_path = Vec::new();
                    if let Some(tenant) = item.pointer("/tenant/name").and_then(serde_json::Value::as_str) {
                        attrs.insert("tenant".into(), tenant.to_owned());
                        org_path.push(tenant.to_owned());
                    }
                    if let Some(site) = item.pointer("/site/name").and_then(serde_json::Value::as_str) {
                        attrs.insert("site".into(), site.to_owned());
                        org_path.push(site.to_owned());
                    }
                    if let Some(role) = item.pointer("/role/name").or_else(|| item.pointer("/device_role/name")).and_then(serde_json::Value::as_str) {
                        attrs.insert("role".into(), role.to_owned());
                    }
                    if let Some(cf) = item.get("custom_fields").and_then(serde_json::Value::as_object) {
                        for (k, v) in cf {
                            if let Some(s) = v.as_str().filter(|s| !s.is_empty()) {
                                attrs.insert(k.clone(), s.to_owned());
                            }
                        }
                    }
                    import.aliases.push(AliasRecord { entity_id: id.clone(), alias: name.clone(), kind: "fqdn".into() });
                    for ip_ptr in ["/primary_ip4/address", "/primary_ip6/address", "/primary_ip/address"] {
                        if let Some(cidr) = item.pointer(ip_ptr).and_then(serde_json::Value::as_str) {
                            let ip = cidr.split('/').next().unwrap_or(cidr).trim();
                            if !ip.is_empty() {
                                import.aliases.push(AliasRecord { entity_id: id.clone(), alias: ip.to_owned(), kind: "ip".into() });
                            }
                        }
                    }
                    if let Some(serial) = item.get("serial").and_then(serde_json::Value::as_str).filter(|s| !s.is_empty()) {
                        import.aliases.push(AliasRecord { entity_id: id.clone(), alias: serial.to_owned(), kind: "serial".into() });
                    }
                    if let Some(cluster_id) = item.pointer("/cluster/id").and_then(serde_json::Value::as_i64) {
                        import.edges.push(EdgeRecord {
                            from_id: id.clone(),
                            to_id: format!("netbox:cluster:{cluster_id}"),
                            kind: "runs_on".into(),
                            attrs: BTreeMap::new(),
                        });
                    }
                    let class = if prefix == "device"
                        && attrs.get("role").is_some_and(|r| r.to_lowercase().contains("switch") || r.to_lowercase().contains("router"))
                    {
                        "network"
                    } else {
                        "host"
                    };
                    import.entities.push(EntityRecord {
                        id,
                        name,
                        class: Some(class.into()),
                        r#type: Some(source_type.into()),
                        subtype: attrs.get("role").cloned(),
                        state,
                        grp: attrs.get("owner_group").cloned(),
                        org_path,
                        attrs,
                        desired_spec: None,
                        actual_result: None,
                        observed_at: item.get("last_updated").and_then(serde_json::Value::as_str).map(ToOwned::to_owned),
                    });
                }
                match payload.get("next").and_then(serde_json::Value::as_str).filter(|s| !s.is_empty()) {
                    Some(n) => next_url = n.to_owned(),
                    None => break,
                }
            }
        }

        import.normalize();
        Ok(FetchOutput { import, next_cursor: None })
    }
}
