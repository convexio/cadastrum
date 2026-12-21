//! Read-only ServiceNow Table API connector (`cmdb_ci_server`, `cmdb_rel_ci`, `cmdb_ci_service`).

use std::collections::BTreeMap;

use async_trait::async_trait;
use cadastrum_core::{AliasRecord, EdgeRecord, EntityRecord, EntityState, Import, ServiceRecord, SourceConfig};

use crate::http_client::{build_http_client, get_json, opt_str, opt_u64, resolve_base_url};
use crate::{ConnectorError, FetchOutput, SourceConnector};

pub struct ServiceNowConnector;

#[async_trait]
impl SourceConnector for ServiceNowConnector {
    async fn fetch(&self, cfg: &SourceConfig, _cursor: Option<&str>) -> Result<FetchOutput, ConnectorError> {
        let base = resolve_base_url(cfg)?;
        let client = build_http_client(cfg)?;
        let base_str = base.as_str().trim_end_matches('/');
        let ci_table = opt_str(cfg, "ci_table").unwrap_or("cmdb_ci_server");
        let rel_table = opt_str(cfg, "rel_table").unwrap_or("cmdb_rel_ci");
        let svc_table = opt_str(cfg, "service_table").unwrap_or("cmdb_ci_service");
        let page_size = opt_u64(cfg, "page_size", 500).clamp(1, 5000);

        let mut import = Import::default();

        // 1. CIs
        for row in fetch_table(&client, cfg, base_str, ci_table, page_size).await? {
            let Some(sys_id) = field_val(&row, "sys_id") else { continue };
            let name = field_val(&row, "name").or_else(|| field_val(&row, "host_name")).unwrap_or_else(|| sys_id.clone());
            let source_type = field_val(&row, "sys_class_name").unwrap_or_else(|| ci_table.to_owned());
            let state = match field_val(&row, "install_status").as_deref() {
                Some("7" | "retired" | "Retired") => EntityState::Absent,
                _ => EntityState::Present,
            };
            let mut attrs = BTreeMap::new();
            for key in ["os", "environment", "location", "cost_center", "company", "department"] {
                if let Some(v) = field_display(&row, key) {
                    attrs.insert(key.to_owned(), v);
                }
            }
            let mut org_path = Vec::new();
            for key in ["company", "department", "environment"] {
                if let Some(v) = attrs.get(key) {
                    org_path.push(v.clone());
                }
            }
            import.aliases.push(AliasRecord { entity_id: sys_id.clone(), alias: sys_id.clone(), kind: "cmdb_id".into() });
            if let Some(fqdn) = field_val(&row, "fqdn") {
                import.aliases.push(AliasRecord { entity_id: sys_id.clone(), alias: fqdn, kind: "fqdn".into() });
            }
            if let Some(host) = field_val(&row, "host_name") {
                import.aliases.push(AliasRecord { entity_id: sys_id.clone(), alias: host, kind: "host".into() });
            }
            if let Some(ip) = field_val(&row, "ip_address") {
                import.aliases.push(AliasRecord { entity_id: sys_id.clone(), alias: ip, kind: "ip".into() });
            }
            import.entities.push(EntityRecord {
                id: sys_id,
                name,
                class: None,
                r#type: Some(source_type),
                subtype: None,
                state,
                grp: field_display(&row, "support_group"),
                org_path,
                attrs,
                desired_spec: None,
                actual_result: None,
                observed_at: field_val(&row, "sys_updated_on"),
            });
        }

        // 2. Relationships (optional if endpoint exists)
        if let Ok(rows) = fetch_table(&client, cfg, base_str, rel_table, page_size).await {
            for row in rows {
                let (Some(parent), Some(child)) = (field_val(&row, "parent"), field_val(&row, "child")) else {
                    continue;
                };
                let kind = field_display(&row, "type").map(|t| t.to_lowercase().replace(' ', "_")).unwrap_or_else(|| "depends_on".into());
                import.edges.push(EdgeRecord { from_id: parent, to_id: child, kind, attrs: BTreeMap::new() });
            }
        }

        // 3. Services (optional)
        if let Ok(rows) = fetch_table(&client, cfg, base_str, svc_table, page_size).await {
            for row in rows {
                let Some(sys_id) = field_val(&row, "sys_id") else { continue };
                let name = field_val(&row, "name").unwrap_or_else(|| sys_id.clone());
                let criticality = field_val(&row, "busines_criticality")
                    .or_else(|| field_val(&row, "business_criticality"))
                    .and_then(|s| s.chars().find(char::is_ascii_digit))
                    .and_then(|c| c.to_digit(10))
                    .map(|d| (5i32 - d as i32).clamp(1, 4));
                import.services.push(ServiceRecord {
                    id: sys_id,
                    name,
                    criticality,
                    hours: field_display(&row, "operational_hours"),
                    grp: field_display(&row, "support_group"),
                    itsm_ref: field_val(&row, "number"),
                    parent_id: field_val(&row, "parent"),
                    org_path: field_display(&row, "department").map(|d| vec![d]).unwrap_or_default(),
                    attrs: BTreeMap::new(),
                });
            }
        }

        import.normalize();
        Ok(FetchOutput { import, next_cursor: None })
    }
}

async fn fetch_table(
    client: &reqwest::Client,
    cfg: &SourceConfig,
    base_str: &str,
    table: &str,
    page_size: u64,
) -> Result<Vec<serde_json::Value>, ConnectorError> {
    let mut all = Vec::new();
    let mut offset = 0u64;
    for _ in 0..100 {
        let url = format!("{base_str}/api/now/table/{table}?sysparm_limit={page_size}&sysparm_offset={offset}&sysparm_display_value=all");
        let payload = get_json(client, cfg, &url).await?;
        let batch = payload.get("result").and_then(serde_json::Value::as_array).cloned().unwrap_or_default();
        let count = batch.len() as u64;
        all.extend(batch);
        if count < page_size {
            break;
        }
        offset += page_size;
    }
    Ok(all)
}

fn field_val(row: &serde_json::Value, key: &str) -> Option<String> {
    let v = row.get(key)?;
    match v {
        serde_json::Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
        serde_json::Value::Object(m) => m.get("value").and_then(serde_json::Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(ToOwned::to_owned),
        _ => None,
    }
}

fn field_display(row: &serde_json::Value, key: &str) -> Option<String> {
    let v = row.get(key)?;
    match v {
        serde_json::Value::String(s) if !s.trim().is_empty() => Some(s.trim().to_owned()),
        serde_json::Value::Object(m) => m
            .get("display_value")
            .or_else(|| m.get("value"))
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned),
        _ => None,
    }
}
