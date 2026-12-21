//! Read-only Foreman / Red Hat Satellite connector (`/api/v2/hosts`).

use std::collections::BTreeMap;

use async_trait::async_trait;
use cadastrum_core::{AliasRecord, EntityRecord, EntityState, Import, SourceConfig};

use crate::http_client::{build_http_client, get_json, opt_u64, resolve_base_url};
use crate::{ConnectorError, FetchOutput, SourceConnector};

pub struct ForemanConnector;

#[async_trait]
impl SourceConnector for ForemanConnector {
    async fn fetch(&self, cfg: &SourceConfig, _cursor: Option<&str>) -> Result<FetchOutput, ConnectorError> {
        let base = resolve_base_url(cfg)?;
        let client = build_http_client(cfg)?;
        let base_str = base.as_str().trim_end_matches('/');
        let per_page = opt_u64(cfg, "page_size", 100).clamp(1, 500);

        let mut import = Import::default();
        for page in 1..=100u64 {
            let url = format!("{base_str}/api/v2/hosts?per_page={per_page}&page={page}");
            let payload = get_json(&client, cfg, &url).await?;
            let results = payload.get("results").and_then(serde_json::Value::as_array).cloned().unwrap_or_default();
            let count = results.len() as u64;
            for host in &results {
                let Some(name) = host.get("name").and_then(serde_json::Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                    continue;
                };
                let id = host.get("id").and_then(serde_json::Value::as_i64).map(|i| format!("foreman:{i}")).unwrap_or_else(|| format!("foreman:{name}"));
                let enabled = host.get("enabled").and_then(serde_json::Value::as_bool).unwrap_or(true);
                let mut attrs = BTreeMap::new();
                for (src_key, dst_key) in [
                    ("operatingsystem_name", "os"),
                    ("environment_name", "puppet_environment"),
                    ("location_name", "location"),
                    ("organization_name", "organization"),
                    ("hostgroup_title", "hostgroup"),
                ] {
                    if let Some(v) = host.get(src_key).and_then(serde_json::Value::as_str).filter(|s| !s.is_empty()) {
                        attrs.insert(dst_key.into(), v.to_owned());
                    }
                }
                let org_path: Vec<String> =
                    attrs.get("hostgroup").map(|hg| hg.split('/').map(|p| p.trim().to_owned()).filter(|p| !p.is_empty()).collect()).unwrap_or_default();

                import.aliases.push(AliasRecord { entity_id: id.clone(), alias: name.to_owned(), kind: "fqdn".into() });
                for ip_key in ["ip", "ip6"] {
                    if let Some(ip) = host.get(ip_key).and_then(serde_json::Value::as_str).filter(|s| !s.is_empty()) {
                        import.aliases.push(AliasRecord { entity_id: id.clone(), alias: ip.to_owned(), kind: "ip".into() });
                    }
                }
                if let Some(mac) = host.get("mac").and_then(serde_json::Value::as_str).filter(|s| !s.is_empty()) {
                    import.aliases.push(AliasRecord { entity_id: id.clone(), alias: mac.to_owned(), kind: "mac".into() });
                }

                import.entities.push(EntityRecord {
                    id,
                    name: name.to_owned(),
                    class: Some("host".into()),
                    r#type: Some("foreman_host".into()),
                    subtype: None,
                    state: if enabled { EntityState::Present } else { EntityState::Absent },
                    grp: host.get("owner_name").and_then(serde_json::Value::as_str).map(ToOwned::to_owned),
                    org_path,
                    attrs,
                    desired_spec: None,
                    actual_result: None,
                    observed_at: host.get("updated_at").and_then(serde_json::Value::as_str).map(ToOwned::to_owned),
                });
            }
            if count < per_page {
                break;
            }
        }

        import.normalize();
        Ok(FetchOutput { import, next_cursor: None })
    }
}
