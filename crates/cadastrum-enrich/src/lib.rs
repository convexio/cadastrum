//! Deterministic role-aware enrichment artifact compiler and publisher.
//!
//! Compiles validated lookup artifacts from an active [`MergedSnapshot`]:
//! - **CSV** (`EnrichmentFormat::Csv`) for Vector `enrichment_tables` and Logstash translate filters.
//! - **JSON v1** (`EnrichmentFormat::JsonV1`) with role-aware keys (`<ip>`, `<cluster>|<ip>`,
//!   `host|<fqdn>`) that refuse unsafe global IP fallback for overlapping cluster-scoped or
//!   ambiguous addresses, stamped with `__cadastrum_metadata__` (schema, generation, SHA-256,
//!   expiry TTL, and source completeness).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::Write;
use std::path::Path;

use cadastrum_core::{EnrichmentBundleConfig, EnrichmentFormat, EntityState, MergedSnapshot};
use flate2::Compression;
use flate2::write::GzEncoder;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[derive(Debug, thiserror::Error)]
pub enum EnrichError {
    #[error("required source '{source_name}' is missing from active snapshot")]
    MissingRequiredSource { source_name: String },
    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("OCI push failed: {0}")]
    Oci(String),
}

/// Compiled enrichment artifact ready to serve over HTTP (`ETag`), write atomically to disk,
/// or package as a deterministic OCI layer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CompiledBundle {
    pub name: String,
    pub format: EnrichmentFormat,
    pub content_type: String,
    pub generation: i64,
    pub sha256: String,
    pub generated_at: String,
    pub expires_at: String,
    pub entry_count: usize,
    pub suppressed_ambiguous_ips: usize,
    #[serde(skip)]
    pub bytes: Vec<u8>,
}

/// Compiles a deterministic enrichment bundle from `snapshot`.
pub fn compile_bundle(
    cfg: &EnrichmentBundleConfig,
    generation: i64,
    snapshot: &MergedSnapshot,
    now_rfc3339: &str,
    expires_rfc3339: &str,
) -> Result<CompiledBundle, EnrichError> {
    let present_sources: BTreeSet<&str> = snapshot.records.iter().map(|r| r.source.as_str()).collect();
    for req in &cfg.required_sources {
        if !present_sources.contains(req.as_str()) {
            return Err(EnrichError::MissingRequiredSource { source_name: req.clone() });
        }
    }

    // Build lookup indexes from snapshot.
    let mut entity_services: HashMap<&str, Vec<&str>> = HashMap::with_capacity(snapshot.rows.entity_services.len());
    for (eid, sid) in &snapshot.rows.entity_services {
        if let Some(svc) = snapshot.rows.services.get(sid) {
            entity_services.entry(eid.as_str()).or_default().push(svc.name.as_str());
        }
    }
    let mut ip_to_entities: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    let mut entity_fqdns: HashMap<&str, Vec<&str>> = HashMap::with_capacity(snapshot.rows.entities.len());
    let mut entity_ips: HashMap<&str, Vec<&str>> = HashMap::with_capacity(snapshot.rows.entities.len());
    for ((alias, eid), kind) in &snapshot.rows.aliases {
        let Some(ent) = snapshot.rows.entities.get(eid) else { continue };
        if ent.state != EntityState::Present {
            continue;
        }
        if !cfg.classes.is_empty() && !cfg.classes.iter().any(|c| c == &ent.class) {
            continue;
        }
        match kind.as_str() {
            "ip" => {
                ip_to_entities.entry(alias.as_str()).or_default().insert(eid.as_str());
                entity_ips.entry(eid.as_str()).or_default().push(alias.as_str());
            }
            "fqdn" => {
                entity_fqdns.entry(eid.as_str()).or_default().push(alias.as_str());
            }
            _ => {}
        }
    }

    match cfg.format {
        EnrichmentFormat::Csv => {
            let cols: Vec<String> = if cfg.columns.is_empty() {
                vec!["entity_id".into(), "name".into(), "fqdn".into(), "ip".into(), "class".into(), "owner_group".into(), "org_path".into(), "services".into()]
            } else {
                cfg.columns.clone()
            };
            let mut out = String::new();
            out.push_str(&cols.iter().map(|c| csv_escape(c)).collect::<Vec<_>>().join(","));
            out.push('\n');

            let mut entry_count = 0usize;
            for (eid, ent) in &snapshot.rows.entities {
                if ent.state != EntityState::Present {
                    continue;
                }
                if !cfg.classes.is_empty() && !cfg.classes.iter().any(|c| c == &ent.class) {
                    continue;
                }
                let fqdn = entity_fqdns.get(eid.as_str()).and_then(|v| v.first()).copied().unwrap_or("");
                let ip = entity_ips.get(eid.as_str()).and_then(|v| v.first()).copied().unwrap_or("");
                let svcs = entity_services.get(eid.as_str()).map(|v| v.join(";")).unwrap_or_default();
                let org = ent.org_path.join("/");
                let row: Vec<String> = cols
                    .iter()
                    .map(|col| match col.as_str() {
                        "entity_id" => csv_escape(eid),
                        "name" => csv_escape(&ent.name),
                        "fqdn" => csv_escape(fqdn),
                        "ip" => csv_escape(ip),
                        "class" => csv_escape(&ent.class),
                        "owner_group" => csv_escape(ent.owner_group.as_deref().unwrap_or("")),
                        "org_path" => csv_escape(&org),
                        "services" => csv_escape(&svcs),
                        other => csv_escape(ent.attrs.get(other).map(String::as_str).unwrap_or("")),
                    })
                    .collect();
                out.push_str(&row.join(","));
                out.push('\n');
                entry_count += 1;
            }
            let bytes = out.into_bytes();
            let sha256 = hex::encode(Sha256::digest(&bytes));
            Ok(CompiledBundle {
                name: cfg.name.clone(),
                format: EnrichmentFormat::Csv,
                content_type: "text/csv; charset=utf-8".into(),
                generation,
                sha256,
                generated_at: now_rfc3339.to_owned(),
                expires_at: expires_rfc3339.to_owned(),
                entry_count,
                suppressed_ambiguous_ips: 0,
                bytes,
            })
        }
        EnrichmentFormat::JsonV1 => {
            let mut entries: BTreeMap<String, serde_json::Value> = BTreeMap::new();
            let mut entity_json_cache: HashMap<&str, serde_json::Value> = HashMap::with_capacity(snapshot.rows.entities.len());
            let mut suppressed_ambiguous_ips = 0usize;

            for (ip, owners) in &ip_to_entities {
                if owners.len() > 1 {
                    // Cluster-scoped entities emit `<cluster>|<ip>` instead of colliding globally.
                    let mut emitted_scoped = false;
                    for &eid in owners {
                        let ent = &snapshot.rows.entities[eid];
                        if let Some(cluster) = ent.attrs.get("cluster") {
                            let scoped_key = format!("{cluster}|{ip}");
                            let val = entity_json_cache.entry(eid).or_insert_with(|| entity_enrichment_json(eid, ent, &entity_services)).clone();
                            entries.insert(scoped_key, val);
                            emitted_scoped = true;
                        }
                    }
                    if !emitted_scoped {
                        suppressed_ambiguous_ips += 1;
                    }
                    continue;
                }
                let eid = *owners.iter().next().expect("non-empty");
                let ent = &snapshot.rows.entities[eid];
                let val = entity_json_cache.entry(eid).or_insert_with(|| entity_enrichment_json(eid, ent, &entity_services)).clone();
                if matches!(ent.class.as_str(), "container" | "workload" | "namespace")
                    && let Some(cluster) = ent.attrs.get("cluster")
                {
                    entries.insert(format!("{cluster}|{ip}"), val);
                } else {
                    entries.insert((*ip).to_owned(), val);
                }
            }

            for (&eid, fqdns) in &entity_fqdns {
                let ent = &snapshot.rows.entities[eid];
                let val = entity_json_cache.entry(eid).or_insert_with(|| entity_enrichment_json(eid, ent, &entity_services));
                for fqdn in fqdns {
                    entries.insert(format!("host|{fqdn}"), val.clone());
                }
            }

            // Emit destination tuples (`destination|<proto>|<ip>|<port>`) for entities declaring
            // listeners/service_ports (e.g. `tcp:443,tcp:8443` or `443`) on unambiguous IPs.
            for (&eid, ips) in &entity_ips {
                let ent = &snapshot.rows.entities[eid];
                let Some(raw_ports) = ent.attrs.get("service_ports").or_else(|| ent.attrs.get("listeners")) else {
                    continue;
                };
                let parsed_ports: Vec<(String, String)> = raw_ports
                    .split([',', ';', ' '])
                    .filter_map(|tok| {
                        let t = tok.trim();
                        if t.is_empty() {
                            return None;
                        }
                        if let Some((proto, port)) = t.split_once(':') {
                            Some((proto.trim().to_lowercase(), port.trim().to_owned()))
                        } else {
                            Some(("tcp".to_owned(), t.to_owned()))
                        }
                    })
                    .filter(|(_, port)| port.chars().all(|c| c.is_ascii_digit()) && !port.is_empty())
                    .collect();
                if parsed_ports.is_empty() {
                    continue;
                }
                let val = entity_json_cache.entry(eid).or_insert_with(|| entity_enrichment_json(eid, ent, &entity_services));
                for ip in ips {
                    if ip_to_entities.get(ip).is_some_and(|owners| owners.len() == 1) {
                        for (proto, port) in &parsed_ports {
                            entries.insert(format!("destination|{proto}|{ip}|{port}"), val.clone());
                        }
                    }
                }
            }

            let entry_count = entries.len();
            let payload = serde_json::json!({
                "__cadastrum_metadata__": {
                    "schema": "cadastrum-enrichment-v1",
                    "bundle": cfg.name,
                    "generation": generation,
                    "generated_at": now_rfc3339,
                    "expires_at": expires_rfc3339,
                    "entry_count": entry_count,
                    "suppressed_ambiguous_ips": suppressed_ambiguous_ips,
                    "sources": present_sources,
                },
                "entries": entries,
            });
            let bytes = serde_json::to_vec_pretty(&payload)?;
            let sha256 = hex::encode(Sha256::digest(&bytes));
            Ok(CompiledBundle {
                name: cfg.name.clone(),
                format: EnrichmentFormat::JsonV1,
                content_type: "application/json; charset=utf-8".into(),
                generation,
                sha256,
                generated_at: now_rfc3339.to_owned(),
                expires_at: expires_rfc3339.to_owned(),
                entry_count,
                suppressed_ambiguous_ips,
                bytes,
            })
        }
    }
}

fn entity_enrichment_json(eid: &str, ent: &cadastrum_core::EntityRow, entity_services: &HashMap<&str, Vec<&str>>) -> serde_json::Value {
    serde_json::json!({
        "entity_id": eid,
        "name": ent.name,
        "class": ent.class,
        "owner_group": ent.owner_group,
        "org_path": ent.org_path,
        "services": entity_services.get(eid).cloned().unwrap_or_default(),
        "attrs": ent.attrs,
    })
}

fn csv_escape(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_owned() }
}

/// Writes the compiled bundle and its `.meta.json` sidecar atomically on the same filesystem.
/// Skips rewriting when the existing target bytes already match `bundle.sha256`.
pub fn write_atomic(bundle: &CompiledBundle, target: &Path) -> Result<bool, EnrichError> {
    if let Ok(existing) = std::fs::read(target)
        && hex::encode(Sha256::digest(&existing)) == bundle.sha256
    {
        return Ok(false);
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = target.with_extension(format!("tmp.{}", &bundle.sha256[..12]));
    std::fs::write(&tmp, &bundle.bytes)?;
    std::fs::rename(&tmp, target)?;

    let meta_path = Path::new(&format!("{}.meta.json", target.display())).to_path_buf();
    let meta_tmp = meta_path.with_extension("meta.tmp");
    let meta_bytes = serde_json::to_vec_pretty(bundle)?;
    std::fs::write(&meta_tmp, meta_bytes)?;
    std::fs::rename(&meta_tmp, meta_path)?;
    Ok(true)
}

/// Builds a deterministic gzip-compressed OCI tarball layer containing `<name>.<ext>` and `<name>.meta.json`.
pub fn build_deterministic_oci_layer(bundle: &CompiledBundle) -> Result<Vec<u8>, EnrichError> {
    let ext = match bundle.format {
        EnrichmentFormat::Csv => "csv",
        EnrichmentFormat::JsonV1 => "json",
    };
    let meta_bytes = serde_json::to_vec_pretty(bundle)?;
    let encoder = GzEncoder::new(Vec::new(), Compression::default());
    let mut tar = tar::Builder::new(encoder);

    append_deterministic_file(&mut tar, &format!("enrichment/{}.{ext}", bundle.name), &bundle.bytes)?;
    append_deterministic_file(&mut tar, &format!("enrichment/{}.meta.json", bundle.name), &meta_bytes)?;

    let encoder = tar.into_inner()?;
    let gz = encoder.finish()?;
    Ok(gz)
}

/// Pushes a compiled enrichment bundle as a deterministic OCI artifact (OCI Distribution v2)
/// to `target` (e.g. `https://registry.internal/org/repo:tag` or `oci://registry.internal/org/repo:tag`).
/// Returns the pushed manifest digest (`sha256:...`).
pub async fn push_oci_bundle(target: &str, bundle: &CompiledBundle, bearer_token: Option<&str>) -> Result<String, EnrichError> {
    let trimmed = target.trim().strip_prefix("oci://").unwrap_or(target.trim());
    let (scheme, rest) = if let Some(s) = trimmed.strip_prefix("http://") {
        ("http", s)
    } else if let Some(s) = trimmed.strip_prefix("https://") {
        ("https", s)
    } else {
        ("https", trimmed)
    };
    let (host, path_and_tag) = rest.split_once('/').ok_or_else(|| EnrichError::Oci(format!("invalid OCI target '{target}': expected <host>/<repo>:<tag>")))?;
    let (repo, tag) = path_and_tag.rsplit_once(':').unwrap_or((path_and_tag, "latest"));
    let base = format!("{scheme}://{host}/v2/{repo}");

    let layer_bytes = build_deterministic_oci_layer(bundle)?;
    let layer_digest = format!("sha256:{}", hex::encode(Sha256::digest(&layer_bytes)));
    let config_bytes = serde_json::to_vec(&serde_json::json!({
        "bundle": bundle.name,
        "generation": bundle.generation,
        "sha256": bundle.sha256,
        "expires_at": bundle.expires_at,
    }))?;
    let config_digest = format!("sha256:{}", hex::encode(Sha256::digest(&config_bytes)));

    let client =
        reqwest::Client::builder().user_agent(concat!("cadastrum/", env!("CARGO_PKG_VERSION"))).build().map_err(|e| EnrichError::Oci(e.to_string()))?;

    upload_oci_blob(&client, &base, &config_digest, &config_bytes, bearer_token).await?;
    upload_oci_blob(&client, &base, &layer_digest, &layer_bytes, bearer_token).await?;

    let manifest = serde_json::json!({
        "schemaVersion": 2,
        "mediaType": "application/vnd.oci.image.manifest.v1+json",
        "artifactType": "application/vnd.convexio.cadastrum.enrichment.v1",
        "config": {
            "mediaType": "application/vnd.convexio.cadastrum.enrichment.config.v1+json",
            "digest": config_digest,
            "size": config_bytes.len(),
        },
        "layers": [{
            "mediaType": "application/vnd.oci.image.layer.v1.tar+gzip",
            "digest": layer_digest,
            "size": layer_bytes.len(),
        }],
        "annotations": {
            "org.opencontainers.image.title": bundle.name,
            "io.convexio.cadastrum.generation": bundle.generation.to_string(),
            "io.convexio.cadastrum.sha256": bundle.sha256,
        }
    });
    let manifest_bytes = serde_json::to_vec(&manifest)?;
    let manifest_digest = format!("sha256:{}", hex::encode(Sha256::digest(&manifest_bytes)));

    let mut req = client.put(format!("{base}/manifests/{tag}")).header("content-type", "application/vnd.oci.image.manifest.v1+json").body(manifest_bytes);
    if let Some(tok) = bearer_token {
        req = req.bearer_auth(tok);
    }
    let resp = req.send().await.map_err(|e| EnrichError::Oci(e.to_string()))?;
    if !resp.status().is_success() {
        let code = resp.status().as_u16();
        let txt = resp.text().await.unwrap_or_default();
        return Err(EnrichError::Oci(format!("manifest PUT failed ({code}): {txt}")));
    }
    Ok(manifest_digest)
}

async fn upload_oci_blob(client: &reqwest::Client, base: &str, digest: &str, data: &[u8], bearer_token: Option<&str>) -> Result<(), EnrichError> {
    let mut init = client.post(format!("{base}/blobs/uploads/"));
    if let Some(tok) = bearer_token {
        init = init.bearer_auth(tok);
    }
    let init_resp = init.send().await.map_err(|e| EnrichError::Oci(e.to_string()))?;
    if !init_resp.status().is_success() {
        return Err(EnrichError::Oci(format!("blob upload init failed ({})", init_resp.status().as_u16())));
    }
    let location = init_resp
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .ok_or_else(|| EnrichError::Oci("OCI registry missing Location header on upload init".into()))?;
    let upload_url = if location.starts_with("http://") || location.starts_with("https://") {
        location.to_owned()
    } else {
        let origin = base.split("/v2/").next().unwrap_or(base);
        format!("{origin}{location}")
    };
    let sep = if upload_url.contains('?') { '&' } else { '?' };
    let mut put = client.put(format!("{upload_url}{sep}digest={digest}")).header("content-type", "application/octet-stream").body(data.to_vec());
    if let Some(tok) = bearer_token {
        put = put.bearer_auth(tok);
    }
    let put_resp = put.send().await.map_err(|e| EnrichError::Oci(e.to_string()))?;
    if !put_resp.status().is_success() {
        return Err(EnrichError::Oci(format!("blob PUT failed ({})", put_resp.status().as_u16())));
    }
    Ok(())
}

fn append_deterministic_file<W: Write>(tar: &mut tar::Builder<W>, path: &str, data: &[u8]) -> Result<(), EnrichError> {
    let mut header = tar::Header::new_gnu();
    header.set_size(data.len() as u64);
    header.set_mode(0o644);
    header.set_mtime(0);
    header.set_uid(0);
    header.set_gid(0);
    header.set_cksum();
    tar.append_data(&mut header, path, data)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cadastrum_core::{AliasRecord, EntityRecord, Import, ReconcileModel, SourceImport, merge};
    use std::collections::HashMap;

    #[test]
    fn compiles_json_v1_suppresses_ambiguous_global_ip_and_writes_atomically() {
        let mut imp = Import::default();
        let mut e1 = EntityRecord::new("h1", "app1.example.internal");
        e1.class = Some("host".into());
        e1.owner_group_or_set("team-a");
        e1.attrs.insert("service_ports".into(), "tcp:443,udp:514".into());
        let mut e2 = EntityRecord::new("h2", "app2.example.internal");
        e2.class = Some("host".into());
        imp.entities.push(e1);
        imp.entities.push(e2);
        imp.aliases.push(AliasRecord { entity_id: "h1".into(), alias: "10.0.0.1".into(), kind: "ip".into() });
        imp.aliases.push(AliasRecord { entity_id: "h1".into(), alias: "10.0.0.50".into(), kind: "ip".into() });
        imp.aliases.push(AliasRecord { entity_id: "h2".into(), alias: "10.0.0.1".into(), kind: "ip".into() });
        imp.aliases.push(AliasRecord { entity_id: "h1".into(), alias: "app1.example.internal".into(), kind: "fqdn".into() });

        let snap = merge(&[SourceImport { name: "cmdb", kind: "sql", import: &imp }], &ReconcileModel::default(), &["cmdb".into()], &HashMap::new()).unwrap();

        let cfg = EnrichmentBundleConfig {
            name: "hosts".into(),
            format: EnrichmentFormat::JsonV1,
            classes: vec![],
            columns: vec![],
            ttl_seconds: 1800,
            required_sources: vec!["cmdb".into()],
            output_path: None,
            oci_target: None,
        };
        let bundle = compile_bundle(&cfg, 7, &snap, "2026-12-21T00:00:00Z", "2026-12-21T00:30:00Z").unwrap();
        assert_eq!(bundle.suppressed_ambiguous_ips, 1);
        // 10.0.0.50 (unambiguous) + host|app1.example.internal + destination|tcp|10.0.0.50|443 + destination|udp|10.0.0.50|514
        assert_eq!(bundle.entry_count, 4);
        let parsed: serde_json::Value = serde_json::from_slice(&bundle.bytes).unwrap();
        assert!(parsed["entries"]["destination|tcp|10.0.0.50|443"].is_object());
        assert!(parsed["entries"]["destination|udp|10.0.0.50|514"].is_object());
        assert!(parsed["entries"]["destination|tcp|10.0.0.1|443"].is_null()); // ambiguous IP never emits destination tuple!

        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("hosts.json");
        assert!(write_atomic(&bundle, &out).unwrap());
        assert!(!write_atomic(&bundle, &out).unwrap()); // idempotent skip

        let layer1 = build_deterministic_oci_layer(&bundle).unwrap();
        let layer2 = build_deterministic_oci_layer(&bundle).unwrap();
        assert_eq!(layer1, layer2);
    }

    #[tokio::test]
    async fn pushes_deterministic_oci_artifact_to_distribution_v2_registry() {
        use axum::http::{StatusCode, header};
        use axum::routing::{post, put};
        use std::sync::Arc;
        use tokio::sync::Mutex;

        let manifests = Arc::new(Mutex::new(Vec::<String>::new()));
        let manifests_clone = Arc::clone(&manifests);

        let app = axum::Router::new()
            .route(
                "/v2/convexio/enrichment/blobs/uploads/",
                post(|| async { (StatusCode::ACCEPTED, [(header::LOCATION, "/v2/convexio/enrichment/blobs/uploads/u1")]) }),
            )
            .route("/v2/convexio/enrichment/blobs/uploads/u1", put(|| async { StatusCode::CREATED }))
            .route(
                "/v2/convexio/enrichment/manifests/v1",
                put(move |body: String| {
                    let manifests = Arc::clone(&manifests_clone);
                    async move {
                        manifests.lock().await.push(body);
                        StatusCode::CREATED
                    }
                }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let bundle = CompiledBundle {
            name: "network-assets".into(),
            format: EnrichmentFormat::JsonV1,
            content_type: "application/json".into(),
            generation: 1,
            sha256: "abc123".into(),
            generated_at: "2026-12-22T00:00:00Z".into(),
            expires_at: "2026-12-22T01:00:00Z".into(),
            entry_count: 1,
            suppressed_ambiguous_ips: 0,
            bytes: br#"{"entries":{}}"#.to_vec(),
        };
        let digest = push_oci_bundle(&format!("http://{addr}/convexio/enrichment:v1"), &bundle, Some("tok")).await.unwrap();
        assert!(digest.starts_with("sha256:"));
        assert_eq!(manifests.lock().await.len(), 1);
    }

    trait Helper {
        fn owner_group_or_set(&mut self, grp: &str);
    }
    impl Helper for EntityRecord {
        fn owner_group_or_set(&mut self, grp: &str) {
            self.grp = Some(grp.into());
        }
    }
}
