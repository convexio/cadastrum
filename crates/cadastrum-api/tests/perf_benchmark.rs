//! Synthetic end-to-end performance benchmark (merge, PostgreSQL snapshot activation,
//! and API/MCP read endpoints). Run with:
//! `cargo test --release -p cadastrum-api --test perf_benchmark -- --ignored --nocapture`

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Instant;

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use cadastrum_api::auth::AuthState;
use cadastrum_api::metrics::Metrics;
use cadastrum_api::{AppState, router};
use cadastrum_core::{
    AliasRecord, AuthConfig, BlastGuards, CadastrumConfig, DatabaseConfig, EdgeRecord, EnrichmentBundleConfig, EnrichmentFormat, EntityRecord,
    EntityServiceRecord, Import, ReconcileModel, SecretRef, ServiceRecord, SourceImport, TargetViewConfig, merge,
};
use cadastrum_store::Store;
use tower::ServiceExt;

fn build_synthetic_imports(entity_count: usize) -> (Import, Import) {
    let mut cmdb = Import::default();
    let mut discovery = Import::default();

    let svc_count = (entity_count / 100).max(5);
    for s in 0..svc_count {
        cmdb.services.push(ServiceRecord {
            id: format!("svc-{s:04}"),
            name: format!("Service {s:04}"),
            criticality: Some(((s % 4) + 1) as i32),
            hours: Some("24x7".into()),
            grp: Some(format!("team-{:02}", s % 20)),
            itsm_ref: Some(format!("SVC{s:06}")),
            parent_id: if s > 0 && s % 5 != 0 { Some(format!("svc-{:04}", s - (s % 5))) } else { None },
            org_path: vec!["prod".into(), format!("dept-{:02}", s % 10)],
            attrs: BTreeMap::from([("tier".into(), "gold".into())]),
        });
    }

    for i in 0..entity_count {
        let id_a = format!("ci-{i:06}");
        let id_b = format!("disc-{i:06}");
        let fqdn = format!("srv-{i:06}.example.internal");
        let host = format!("srv-{i:06}");
        let ip = format!("10.{}.{}.{}", (i / 65536) % 256, (i / 256) % 256, i % 256);
        let serial = format!("SN-{i:08}");
        let team = format!("team-{:02}", i % 20);
        let dept = format!("dept-{:02}", i % 10);

        let mut e_a = EntityRecord::new(&id_a, &fqdn);
        e_a.class = Some(if i % 10 == 0 { "cmdb_ci_esx_server" } else { "cmdb_ci_linux_server" }.into());
        e_a.grp = Some(team);
        e_a.org_path = vec!["prod".into(), dept.clone()];
        e_a.attrs.insert("env".into(), "prod".into());
        e_a.attrs.insert("region".into(), "eu-central".into());
        e_a.attrs.insert("os".into(), "linux".into());
        cmdb.entities.push(e_a);

        cmdb.aliases.push(AliasRecord { entity_id: id_a.clone(), alias: fqdn.clone(), kind: "fqdn".into() });
        cmdb.aliases.push(AliasRecord { entity_id: id_a.clone(), alias: host.clone(), kind: "host".into() });
        cmdb.aliases.push(AliasRecord { entity_id: id_a.clone(), alias: ip.clone(), kind: "ip".into() });
        cmdb.aliases.push(AliasRecord { entity_id: id_a.clone(), alias: serial.clone(), kind: "serial".into() });
        cmdb.entity_services.push(EntityServiceRecord { entity_id: id_a.clone(), service_id: format!("svc-{:04}", i % svc_count) });

        if i % 10 != 0 {
            let hv = format!("ci-{:06}", (i / 10) * 10);
            cmdb.edges.push(EdgeRecord { from_id: id_a, to_id: hv, kind: "runs_on".into(), attrs: BTreeMap::new() });
        }

        let mut e_b = EntityRecord::new(&id_b, &host);
        e_b.class = Some("host".into());
        e_b.attrs.insert("kernel".into(), "6.12".into());
        e_b.attrs.insert("region".into(), "eu-central".into());
        if i % 50 == 0 {
            e_b.desired_spec = Some(serde_json::json!({ "cpu": 8, "mem_gb": 32 }));
            e_b.actual_result = Some(serde_json::json!({ "cpu": 4, "mem_gb": 32 }));
        }
        discovery.entities.push(e_b);
        discovery.aliases.push(AliasRecord { entity_id: id_b.clone(), alias: fqdn, kind: "fqdn".into() });
        discovery.aliases.push(AliasRecord { entity_id: id_b, alias: ip, kind: "ip".into() });
    }

    (cmdb, discovery)
}

#[tokio::test]
#[ignore = "manual performance benchmark"]
async fn benchmark_reconcile_activate_and_reads() {
    let entity_count = std::env::var("CADASTRUM_BENCH_ENTITIES").ok().and_then(|s| s.parse::<usize>().ok()).unwrap_or(5_000);
    let (cmdb, discovery) = build_synthetic_imports(entity_count);
    let model = ReconcileModel { precedence: vec!["cmdb".into(), "discovery".into()], ..Default::default() };

    // 1. Pure in-memory merge benchmark (3 iterations)
    let src_imports = [SourceImport { name: "cmdb", kind: "servicenow", import: &cmdb }, SourceImport { name: "discovery", kind: "aap", import: &discovery }];
    let t_merge = Instant::now();
    let merged = merge(&src_imports, &model, &model.precedence, &HashMap::new()).unwrap();
    let merge_ms = t_merge.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(merged.rows.entities.len(), entity_count);

    // Build prior map to benchmark steady-state merge with prior IDs
    let prior: HashMap<(String, String), String> = merged.records.iter().map(|r| ((r.source.clone(), r.source_ref.clone()), r.entity_id.clone())).collect();
    let t_merge_prior = Instant::now();
    let merged2 = merge(&src_imports, &model, &model.precedence, &prior).unwrap();
    let merge_prior_ms = t_merge_prior.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(merged2.rows.entities.len(), entity_count);

    // 2. Store record_import + merge_and_activate benchmark against Postgres 18
    let db = cadastrum_store::TestDb::create().await;
    let store = Store::connect(db.url(), 8).await.unwrap();
    store.migrate().await.unwrap();

    let t_imp = Instant::now();
    store.record_import("cmdb", "servicenow", &cmdb, &BlastGuards::default()).await.unwrap();
    store.record_import("discovery", "aap", &discovery, &BlastGuards::default()).await.unwrap();
    let import_ms = t_imp.elapsed().as_secs_f64() * 1000.0;

    let t_act = Instant::now();
    let outcome = store.merge_and_activate(&model, &BlastGuards::default()).await.unwrap();
    let activate_ms = t_act.elapsed().as_secs_f64() * 1000.0;
    assert!(matches!(outcome, cadastrum_store::MergeOutcome::Activated { number: 1, .. }));

    // Steady-state snapshot #2: mutate 1% of entities in discovery and re-activate (delta path).
    let mut discovery2 = discovery.clone();
    for (idx, ent) in discovery2.entities.iter_mut().enumerate() {
        if idx % 100 == 0 {
            ent.attrs.insert("kernel".into(), "6.13".into());
        }
    }
    store.record_import("discovery", "aap", &discovery2, &BlastGuards::default()).await.unwrap();
    let t_act2 = Instant::now();
    let outcome2 = store.merge_and_activate(&model, &BlastGuards::default()).await.unwrap();
    let activate_delta_ms = t_act2.elapsed().as_secs_f64() * 1000.0;
    assert!(matches!(outcome2, cadastrum_store::MergeOutcome::Activated { number: 2, .. }));

    // 3. API & MCP read benchmarks
    let cfg = CadastrumConfig {
        server: Default::default(),
        database: DatabaseConfig { url: SecretRef(db.url().to_owned()), max_connections: 8 },
        auth: AuthConfig { allow_anonymous_read: true, ..Default::default() },
        model: Default::default(),
        retention: Default::default(),
        sources: vec![],
        enrichment: vec![
            EnrichmentBundleConfig {
                name: "hosts-csv".into(),
                format: EnrichmentFormat::Csv,
                classes: vec![],
                columns: vec![],
                ttl_seconds: 1800,
                required_sources: vec![],
                output_path: None,
                oci_target: None,
            },
            EnrichmentBundleConfig {
                name: "hosts-json".into(),
                format: EnrichmentFormat::JsonV1,
                classes: vec![],
                columns: vec![],
                ttl_seconds: 1800,
                required_sources: vec![],
                output_path: None,
                oci_target: None,
            },
        ],
        target_views: vec![TargetViewConfig {
            name: "eu-hosts".into(),
            classes: vec!["host".into()],
            where_attrs: BTreeMap::from([("region".into(), "eu-central".into())]),
            org_prefix: vec!["prod".into()],
            address_kind: "ip".into(),
        }],
    };
    let state = AppState { auth: AuthState::from_config(&cfg.auth).unwrap(), config: Arc::new(cfg), store, metrics: Arc::new(Metrics::new()) };
    let app = router(state);

    // Warm lazy snapshot indexes once before measuring steady-state endpoint latencies.
    for path in [
        "/api/v1/entities/cmdb/ci-000000/blast-radius",
        "/api/v1/entities/cmdb/ci-000001/subgraph?depth=2",
        "/api/v1/entities?limit=50",
        "/api/v1/entities/cmdb/ci-000001",
    ] {
        let r = app.clone().oneshot(Request::get(path).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
    }

    let iters = 20;

    // Enrichment cold compile (JSON v1) + warm ETag 304
    let t_enr_cold = Instant::now();
    let r0 = app.clone().oneshot(Request::get("/api/v1/enrichment/hosts-json").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(r0.status(), StatusCode::OK);
    let enrich_json_cold_ms = t_enr_cold.elapsed().as_secs_f64() * 1000.0;
    let enrich_etag = r0.headers().get(header::ETAG).unwrap().to_str().unwrap().to_owned();

    let t_enr_csv = Instant::now();
    let r_csv = app.clone().oneshot(Request::get("/api/v1/enrichment/hosts-csv").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(r_csv.status(), StatusCode::OK);
    let enrich_csv_cold_ms = t_enr_csv.elapsed().as_secs_f64() * 1000.0;

    let t_enr = Instant::now();
    for _ in 0..iters {
        let r = app
            .clone()
            .oneshot(Request::get("/api/v1/enrichment/hosts-json").header(header::IF_NONE_MATCH, &enrich_etag).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NOT_MODIFIED);
    }
    let enrich_304_ms = t_enr.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    // Excubio cold JSON + warm ETag 304
    let t_ex_cold = Instant::now();
    let r_ex0 = app.clone().oneshot(Request::get("/api/v1/snapshots/active/excubio").body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(r_ex0.status(), StatusCode::OK);
    let excubio_cold_ms = t_ex_cold.elapsed().as_secs_f64() * 1000.0;
    let excubio_etag = r_ex0.headers().get(header::ETAG).unwrap().to_str().unwrap().to_owned();
    let t_ex = Instant::now();
    for _ in 0..iters {
        let r = app
            .clone()
            .oneshot(Request::get("/api/v1/snapshots/active/excubio").header(header::IF_NONE_MATCH, &excubio_etag).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::NOT_MODIFIED);
    }
    let excubio_304_ms = t_ex.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    let t_br = Instant::now();
    for _ in 0..iters {
        let r = app.clone().oneshot(Request::get("/api/v1/entities/cmdb/ci-000000/blast-radius").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
    }
    let blast_radius_ms = t_br.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    let t_sg = Instant::now();
    for _ in 0..iters {
        let r = app.clone().oneshot(Request::get("/api/v1/entities/cmdb/ci-000001/subgraph?depth=2").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
    }
    let subgraph_ms = t_sg.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    // Entity list plain + substring search
    let t_list = Instant::now();
    for _ in 0..iters {
        let r = app.clone().oneshot(Request::get("/api/v1/entities?limit=50").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
    }
    let list_plain_ms = t_list.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    let search_target = format!("/api/v1/entities?q=srv-{:06}&limit=50", entity_count / 2);
    let t_search = Instant::now();
    for _ in 0..iters {
        let r = app.clone().oneshot(Request::get(&search_target).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
    }
    let list_search_ms = t_search.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    // MCP resolve_ip (warm ip_index)
    let mcp_body = serde_json::to_vec(&serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": { "name": "resolve_ip", "arguments": { "ip": "10.0.0.42" } }
    }))
    .unwrap();
    let _ = app.clone().oneshot(Request::post("/mcp").header("content-type", "application/json").body(Body::from(mcp_body.clone())).unwrap()).await.unwrap();
    let t_ip = Instant::now();
    for _ in 0..iters {
        let r =
            app.clone().oneshot(Request::post("/mcp").header("content-type", "application/json").body(Body::from(mcp_body.clone())).unwrap()).await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
    }
    let mcp_resolve_ip_ms = t_ip.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    // Entity detail
    let t_det = Instant::now();
    for _ in 0..iters {
        let r = app.clone().oneshot(Request::get("/api/v1/entities/cmdb/ci-000001").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);
    }
    let detail_ms = t_det.elapsed().as_secs_f64() * 1000.0 / iters as f64;

    eprintln!("\n=== Cadastrum Benchmark ({entity_count} entities, 2 sources) ===");
    eprintln!("merge (cold)          : {merge_ms:8.2} ms");
    eprintln!("merge (with prior)    : {merge_prior_ms:8.2} ms");
    eprintln!("record_import (x2)    : {import_ms:8.2} ms");
    eprintln!("merge_and_activate #1 : {activate_ms:8.2} ms");
    eprintln!("merge_and_activate #2 : {activate_delta_ms:8.2} ms (1% delta)");
    eprintln!("enrich JSON v1 (cold) : {enrich_json_cold_ms:8.2} ms");
    eprintln!("enrich CSV (cold)     : {enrich_csv_cold_ms:8.2} ms");
    eprintln!("excubio JSON (cold)   : {excubio_cold_ms:8.2} ms");
    eprintln!("GET /entities plain   : {list_plain_ms:8.3} ms");
    eprintln!("GET /entities?q=...   : {list_search_ms:8.3} ms");
    eprintln!("GET entity detail avg : {detail_ms:8.3} ms");
    eprintln!("GET blast-radius avg  : {blast_radius_ms:8.3} ms");
    eprintln!("GET subgraph avg      : {subgraph_ms:8.3} ms");
    eprintln!("GET enrich 304 avg    : {enrich_304_ms:8.3} ms");
    eprintln!("GET excubio 304 avg   : {excubio_304_ms:8.3} ms");
    eprintln!("MCP resolve_ip avg    : {mcp_resolve_ip_ms:8.3} ms");
}
