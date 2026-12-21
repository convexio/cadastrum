//! Read-only Ansible Automation Platform (AAP) / AWX connector.
//!
//! Fetches inventory hosts and recent automation job outputs incrementally via
//! a `finished` cursor, mapping `extra_vars` to `desired_spec` and job
//! `artifacts` / host facts to `actual_result` so `cadastrum-core` automatically
//! flags configuration drift.

use std::collections::BTreeMap;

use async_trait::async_trait;
use cadastrum_core::{AliasRecord, EntityRecord, EntityState, Import, SourceConfig};

use crate::http_client::{build_http_client, get_json, opt_u64, resolve_base_url};
use crate::{ConnectorError, FetchOutput, SourceConnector};

pub struct AapConnector;

#[async_trait]
impl SourceConnector for AapConnector {
    async fn fetch(&self, cfg: &SourceConfig, cursor: Option<&str>) -> Result<FetchOutput, ConnectorError> {
        let base = resolve_base_url(cfg)?;
        let client = build_http_client(cfg)?;
        let base_str = base.as_str().trim_end_matches('/');
        let page_size = opt_u64(cfg, "page_size", 100).clamp(1, 500);

        let mut import = Import::default();
        let mut latest_finished: Option<String> = cursor.map(ToOwned::to_owned);

        // 1. Pull completed automation jobs since cursor to harvest desired_spec vs actual_result.
        let mut jobs_url = match cursor {
            Some(c) if !c.is_empty() => format!("{base_str}/api/v2/jobs/?status=successful&order_by=finished&page_size={page_size}&finished__gt={c}"),
            _ => format!("{base_str}/api/v2/jobs/?status=successful&order_by=finished&page_size={page_size}"),
        };
        let mut job_by_host: BTreeMap<String, (Option<serde_json::Value>, Option<serde_json::Value>, Option<String>)> = BTreeMap::new();

        for _ in 0..50 {
            let payload = get_json(&client, cfg, &jobs_url).await?;
            let results = payload.get("results").and_then(serde_json::Value::as_array).cloned().unwrap_or_default();
            for job in &results {
                let finished = job.get("finished").and_then(serde_json::Value::as_str).map(ToOwned::to_owned);
                if let Some(ref f) = finished
                    && latest_finished.as_deref().is_none_or(|cur| f.as_str() > cur)
                {
                    latest_finished = Some(f.clone());
                }
                let desired = parse_extra_vars(job.get("extra_vars"));
                let actual = job.get("artifacts").filter(|v| v.is_object() && !v.as_object().is_none_or(serde_json::Map::is_empty)).cloned();
                let limit_hosts: Vec<String> = job
                    .get("limit")
                    .and_then(serde_json::Value::as_str)
                    .map(|s| s.split([',', ':']).map(|h| h.trim().to_lowercase()).filter(|h| !h.is_empty()).collect())
                    .unwrap_or_default();

                if !limit_hosts.is_empty() {
                    for h in limit_hosts {
                        job_by_host.insert(h, (desired.clone(), actual.clone(), finished.clone()));
                    }
                } else if let Some(target) = desired.as_ref().and_then(|d| d.get("target_host").and_then(serde_json::Value::as_str)) {
                    job_by_host.insert(target.to_lowercase(), (desired, actual, finished));
                }
            }
            match payload.get("next").and_then(serde_json::Value::as_str).filter(|s| !s.is_empty()) {
                Some(next) if next.starts_with("http") => jobs_url = next.to_owned(),
                Some(next) => jobs_url = format!("{base_str}{next}"),
                None => break,
            }
        }

        // 2. Pull inventory hosts and merge matching job desired/actual payloads.
        let mut hosts_url = format!("{base_str}/api/v2/hosts/?page_size={page_size}");
        for _ in 0..50 {
            let payload = get_json(&client, cfg, &hosts_url).await?;
            let results = payload.get("results").and_then(serde_json::Value::as_array).cloned().unwrap_or_default();
            for host in &results {
                let Some(name) = host.get("name").and_then(serde_json::Value::as_str).map(str::trim).filter(|s| !s.is_empty()) else {
                    continue;
                };
                let host_id = host.get("id").and_then(serde_json::Value::as_i64).map(|i| format!("aap-host-{i}")).unwrap_or_else(|| name.to_lowercase());
                let enabled = host.get("enabled").and_then(serde_json::Value::as_bool).unwrap_or(true);
                let vars = parse_extra_vars(host.get("variables"));
                let mut attrs = BTreeMap::new();
                if let Some(inv) = host.pointer("/summary_fields/inventory/name").and_then(serde_json::Value::as_str) {
                    attrs.insert("aap_inventory".into(), inv.to_owned());
                }
                if let Some(ip) = vars.as_ref().and_then(|v| v.get("ansible_host").and_then(serde_json::Value::as_str)) {
                    import.aliases.push(AliasRecord { entity_id: host_id.clone(), alias: ip.to_owned(), kind: "ip".into() });
                }
                import.aliases.push(AliasRecord { entity_id: host_id.clone(), alias: name.to_owned(), kind: "fqdn".into() });
                import.aliases.push(AliasRecord { entity_id: host_id.clone(), alias: host_id.clone(), kind: "aap_id".into() });

                let (desired_spec, actual_result, observed_at) = job_by_host.remove(&name.to_lowercase()).unwrap_or((vars, None, None));

                import.entities.push(EntityRecord {
                    id: host_id,
                    name: name.to_owned(),
                    class: Some("host".into()),
                    r#type: Some("aap_host".into()),
                    subtype: None,
                    state: if enabled { EntityState::Present } else { EntityState::Absent },
                    grp: attrs.get("aap_inventory").cloned(),
                    org_path: Vec::new(),
                    attrs,
                    desired_spec,
                    actual_result,
                    observed_at,
                });
            }
            match payload.get("next").and_then(serde_json::Value::as_str).filter(|s| !s.is_empty()) {
                Some(next) if next.starts_with("http") => hosts_url = next.to_owned(),
                Some(next) => hosts_url = format!("{base_str}{next}"),
                None => break,
            }
        }

        // Emit any job targets not present in /api/v2/hosts/ so drift is never dropped.
        for (host_name, (desired_spec, actual_result, observed_at)) in job_by_host {
            let id = format!("aap-job-target:{host_name}");
            import.aliases.push(AliasRecord { entity_id: id.clone(), alias: host_name.clone(), kind: "fqdn".into() });
            import.entities.push(EntityRecord {
                id,
                name: host_name,
                class: Some("host".into()),
                r#type: Some("aap_job_target".into()),
                subtype: None,
                state: EntityState::Present,
                grp: None,
                org_path: Vec::new(),
                attrs: BTreeMap::new(),
                desired_spec,
                actual_result,
                observed_at,
            });
        }

        import.normalize();
        Ok(FetchOutput { import, next_cursor: latest_finished })
    }
}

fn parse_extra_vars(val: Option<&serde_json::Value>) -> Option<serde_json::Value> {
    match val? {
        serde_json::Value::Object(m) if !m.is_empty() => Some(serde_json::Value::Object(m.clone())),
        serde_json::Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.is_empty() || trimmed == "{}" {
                return None;
            }
            serde_json::from_str::<serde_json::Value>(trimmed).ok()
        }
        _ => None,
    }
}
