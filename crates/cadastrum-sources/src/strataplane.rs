//! Read-only Strataplane fleet discovery connector (`/api/v1/hosts`).
//!
//! Feeds live Strataplane-managed agent host observations (hostname, IPs,
//! platform, labels, agent version) back into Cadastrum as an observational
//! source for reconciliation and drift visibility.

use std::collections::BTreeMap;

use async_trait::async_trait;
use cadastrum_core::{AliasRecord, EntityRecord, EntityState, Import, SourceConfig};

use crate::http_client::{build_http_client, get_json, opt_str, resolve_base_url};
use crate::{ConnectorError, FetchOutput, SourceConnector};

pub struct StrataplaneConnector;

#[async_trait]
impl SourceConnector for StrataplaneConnector {
    async fn fetch(&self, cfg: &SourceConfig, _cursor: Option<&str>) -> Result<FetchOutput, ConnectorError> {
        let base = resolve_base_url(cfg)?;
        let client = build_http_client(cfg)?;
        let base_str = base.as_str().trim_end_matches('/');
        let path = opt_str(cfg, "path").unwrap_or("/api/v1/hosts");
        let url = format!("{base_str}{path}");

        let payload = get_json(&client, cfg, &url).await?;
        let rows = payload
            .as_array()
            .cloned()
            .or_else(|| payload.get("hosts").and_then(serde_json::Value::as_array).cloned())
            .or_else(|| payload.get("items").and_then(serde_json::Value::as_array).cloned())
            .unwrap_or_default();

        let mut import = Import::default();
        for host in &rows {
            let Some(id) = host
                .get("id")
                .or_else(|| host.get("host_id"))
                .or_else(|| host.get("hostname"))
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let name =
                host.get("hostname").or_else(|| host.get("fqdn")).or_else(|| host.get("name")).and_then(serde_json::Value::as_str).unwrap_or(id).to_owned();
            let mut attrs = BTreeMap::new();
            if let Some(labels) = host.get("labels").and_then(serde_json::Value::as_object) {
                for (k, v) in labels {
                    if let Some(s) = v.as_str() {
                        attrs.insert(k.clone(), s.to_owned());
                    }
                }
            }
            for key in ["os", "arch", "agent_version", "status"] {
                if let Some(v) = host.get(key).and_then(serde_json::Value::as_str).filter(|s| !s.is_empty()) {
                    attrs.insert(key.to_owned(), v.to_owned());
                }
            }
            let state = match host.get("status").and_then(serde_json::Value::as_str) {
                Some("decommissioned" | "retired") => EntityState::Absent,
                _ => EntityState::Present,
            };

            import.aliases.push(AliasRecord { entity_id: id.to_owned(), alias: name.clone(), kind: "fqdn".into() });
            if let Some(ips) = host.get("ips").and_then(serde_json::Value::as_array) {
                for ip in ips.iter().filter_map(serde_json::Value::as_str) {
                    import.aliases.push(AliasRecord { entity_id: id.to_owned(), alias: ip.to_owned(), kind: "ip".into() });
                }
            }
            if let Some(ip) = host.get("ip").and_then(serde_json::Value::as_str).filter(|s| !s.is_empty()) {
                import.aliases.push(AliasRecord { entity_id: id.to_owned(), alias: ip.to_owned(), kind: "ip".into() });
            }

            import.entities.push(EntityRecord {
                id: id.to_owned(),
                name,
                class: Some("host".into()),
                r#type: Some("strataplane_host".into()),
                subtype: attrs.get("os").cloned(),
                state,
                grp: attrs.get("owner_group").or_else(|| attrs.get("team")).cloned(),
                org_path: attrs.get("env").map(|e| vec![e.clone()]).unwrap_or_default(),
                attrs,
                desired_spec: None,
                actual_result: None,
                observed_at: host.get("last_seen_at").and_then(serde_json::Value::as_str).map(ToOwned::to_owned),
            });
        }

        import.normalize();
        Ok(FetchOutput { import, next_cursor: None })
    }
}
