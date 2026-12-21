//! Read-only OpenText / Micro Focus UCMDB REST topology connector.

use std::collections::BTreeMap;

use async_trait::async_trait;
use cadastrum_core::{AliasRecord, EdgeRecord, EntityRecord, EntityState, Import, SourceConfig};

use crate::http_client::{build_http_client, get_json, opt_str, resolve_base_url};
use crate::{ConnectorError, FetchOutput, SourceConnector};

pub struct UcmdbConnector;

#[async_trait]
impl SourceConnector for UcmdbConnector {
    async fn fetch(&self, cfg: &SourceConfig, _cursor: Option<&str>) -> Result<FetchOutput, ConnectorError> {
        let base = resolve_base_url(cfg)?;
        let client = build_http_client(cfg)?;
        let base_str = base.as_str().trim_end_matches('/');
        let query_name = opt_str(cfg, "topology_query").unwrap_or("default");
        let url = format!("{base_str}/rest-api/topology?query={query_name}");

        let payload = get_json(&client, cfg, &url).await?;
        let mut import = Import::default();

        if let Some(cis) = payload.get("cis").and_then(serde_json::Value::as_array) {
            for ci in cis {
                let Some(id) = ci.get("ucmdbId").or_else(|| ci.get("globalId")).and_then(serde_json::Value::as_str) else {
                    continue;
                };
                let ci_type = ci.get("type").and_then(serde_json::Value::as_str).unwrap_or("node");
                let props = ci.get("properties").and_then(serde_json::Value::as_object);
                let prop = |k: &str| -> Option<String> {
                    props.and_then(|p| p.get(k)).and_then(serde_json::Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(ToOwned::to_owned)
                };
                let name = prop("name").or_else(|| prop("display_label")).unwrap_or_else(|| id.to_owned());
                let mut attrs = BTreeMap::new();
                if let Some(p) = props {
                    for (k, v) in p {
                        if let Some(s) = v.as_str().filter(|s| !s.is_empty()) {
                            attrs.insert(k.clone(), s.to_owned());
                        }
                    }
                }
                import.aliases.push(AliasRecord { entity_id: id.to_owned(), alias: id.to_owned(), kind: "cmdb_id".into() });
                if let Some(fqdn) = prop("primary_dns_name").or_else(|| prop("fqdn")) {
                    import.aliases.push(AliasRecord { entity_id: id.to_owned(), alias: fqdn, kind: "fqdn".into() });
                }
                if let Some(ip) = prop("ip_address") {
                    import.aliases.push(AliasRecord { entity_id: id.to_owned(), alias: ip, kind: "ip".into() });
                }
                import.entities.push(EntityRecord {
                    id: id.to_owned(),
                    name,
                    class: None,
                    r#type: Some(ci_type.to_owned()),
                    subtype: prop("os_family"),
                    state: EntityState::Present,
                    grp: prop("owner_group").or_else(|| prop("support_group")),
                    org_path: prop("tenant").map(|t| vec![t]).unwrap_or_default(),
                    attrs,
                    desired_spec: None,
                    actual_result: None,
                    observed_at: None,
                });
            }
        }

        if let Some(rels) = payload.get("relations").and_then(serde_json::Value::as_array) {
            for rel in rels {
                let (Some(from_id), Some(to_id)) =
                    (rel.get("end1Id").and_then(serde_json::Value::as_str), rel.get("end2Id").and_then(serde_json::Value::as_str))
                else {
                    continue;
                };
                let kind = rel.get("type").and_then(serde_json::Value::as_str).unwrap_or("depends_on").to_lowercase();
                import.edges.push(EdgeRecord { from_id: from_id.to_owned(), to_id: to_id.to_owned(), kind, attrs: BTreeMap::new() });
            }
        }

        import.normalize();
        Ok(FetchOutput { import, next_cursor: None })
    }
}
