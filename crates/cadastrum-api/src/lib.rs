//! HTTP/HTTPS API server for Cadastrum.

pub mod auth;
pub mod mcp;
pub mod metrics;
pub mod openapi;
pub mod retention;
pub mod scheduler;
pub mod tls;

use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;

use axum::extract::{Path as AxumPath, Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use bytes::Bytes;
use cadastrum_core::{BlastGuards, CadastrumConfig, Import, SourceKind};
use cadastrum_enrich::{compile_bundle, push_oci_bundle, write_atomic};
use cadastrum_store::{CachedArtifact, EntityFilter, ImportOutcome, MergeOutcome, Store, export_hosts_from_cached, query_targets_from_cached};
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as AutoBuilder;
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use sha2::Digest;
use tower::Service;
use tower_http::limit::RequestBodyLimitLayer;
use tower_http::trace::TraceLayer;
use utoipa::OpenApi;

use crate::auth::{AuthState, Scope};
use crate::mcp::{JsonRpcRequest, JsonRpcResponse, handle_mcp};
use crate::metrics::{Metrics, SourceOutcomeLabels};
use crate::openapi::{
    ActiveSnapshotDto, AliasDto, ApiDoc, BlastRadiusDto, ChangeDto, DriftDto, EdgeDto, EnrichmentBundleDto, EntityDetailResponse, EntityDiffEntryDto,
    EntityDto, EntityListResponse, HealthResponse, HostExportDto, ImportDto, ImportSummaryDto, IngestResponse, ProbableCauseDto, ProbableCausesRequest,
    ProblemDetails, ProvenanceRecordDto, QualityIssueDto, ServiceDto, SnapshotDiffDto, SnapshotSummaryDto, SubgraphDto, SubgraphNodeDto, TargetDto,
};
use crate::tls::ReloadableTls;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<CadastrumConfig>,
    pub store: Store,
    pub auth: AuthState,
    pub metrics: Arc<Metrics>,
}

pub fn router(state: AppState) -> Router {
    let mut r = Router::new()
        .route("/healthz", get(healthz))
        .route("/readyz", get(readyz))
        .route("/metrics", get(get_metrics))
        .route("/api/v1/openapi.json", get(get_openapi_json))
        .route("/api/v1/snapshots", get(list_snapshots))
        .route("/api/v1/snapshots/diff", get(diff_snapshots))
        .route("/api/v1/snapshots/active", get(get_active_snapshot))
        .route("/api/v1/snapshots/active/hosts", get(export_hosts))
        .route("/api/v1/snapshots/active/excubio", get(export_excubio_snapshot))
        .route("/api/v1/entities", get(list_entities))
        .route("/api/v1/entities/{*id}", get(get_entity_or_blast_radius))
        .route("/api/v1/topology/probable-causes", post(post_probable_causes))
        .route("/api/v1/services", get(list_services))
        .route("/api/v1/targets/{name}", get(get_targets))
        .route("/api/v1/enrichment/{name}", get(get_enrichment_bundle))
        .route("/api/v1/drifts", get(list_drifts))
        .route("/api/v1/quality", get(list_quality))
        .route("/api/v1/changes", get(list_changes))
        .route("/api/v1/imports", get(list_imports))
        .route("/api/v1/ingest/{source}", post(ingest_source))
        .route("/api/v1/admin/reconcile", post(admin_reconcile))
        .route("/api/v1/admin/sync", post(admin_sync))
        .route("/api/v1/admin/prune", post(admin_prune));

    if state.config.server.enable_mcp {
        r = r.route("/mcp", post(post_mcp));
    }

    let enable_ui = state.config.server.enable_ui;
    let mut app = r.layer(RequestBodyLimitLayer::new(64 * 1024 * 1024)).layer(TraceLayer::new_for_http()).with_state(state);
    if enable_ui {
        app = app.fallback_service(cadastrum_web::assets_router());
    }
    app
}

/// Serves the Cadastrum HTTP or PQC-TLS HTTPS server until shutdown.
pub async fn serve(state: AppState) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    scheduler::spawn_scheduler(state.clone());
    let addr: SocketAddr = state.config.server.listen.parse()?;
    let app = router(state.clone());

    if let Some(tls_cfg) = &state.config.server.tls {
        let reloadable = ReloadableTls::load(tls_cfg.clone())?;
        reloadable.spawn_reloader(Arc::clone(&state.metrics));
        let listener = tokio::net::TcpListener::bind(addr).await?;
        tracing::info!(%addr, "cadastrum HTTPS server listening (PQC X25519MLKEM768 preferred)");
        loop {
            let (stream, _) = listener.accept().await?;
            let acceptor = reloadable.current();
            let app = app.clone();
            tokio::spawn(async move {
                let Ok(tls_stream) = acceptor.accept(stream).await else { return };
                let io = TokioIo::new(tls_stream);
                let svc = hyper::service::service_fn(move |req| {
                    let mut app = app.clone();
                    async move { app.call(req).await }
                });
                let _ = AutoBuilder::new(TokioExecutor::new()).serve_connection(io, svc).await;
            });
        }
    } else {
        let listener = tokio::net::TcpListener::bind(addr).await?;
        tracing::info!(%addr, "cadastrum HTTP server listening");
        axum::serve(listener, app).await?;
        Ok(())
    }
}

fn problem(status: StatusCode, title: &str, detail: impl Into<String>) -> Response {
    (status, Json(ProblemDetails { title: title.to_owned(), status: status.as_u16(), detail: detail.into() })).into_response()
}

fn require_scope(state: &AppState, headers: &HeaderMap, scope: Scope) -> Result<(), Response> {
    if state.auth.authorize(headers, scope) {
        Ok(())
    } else {
        Err(problem(StatusCode::UNAUTHORIZED, "Unauthorized", "missing or invalid bearer token for requested scope"))
    }
}

/// Liveness probe.
#[utoipa::path(get, path = "/healthz", tag = "Health", security(), responses((status = 200, description = "Process is alive", body = HealthResponse), (status = 400, description = "Malformed request", body = ProblemDetails)))]
pub async fn healthz() -> Json<HealthResponse> {
    Json(HealthResponse { status: "ok".into(), version: env!("CARGO_PKG_VERSION").into() })
}

/// Readiness probe checking PostgreSQL connectivity.
#[utoipa::path(get, path = "/readyz", tag = "Health", security(), responses((status = 200, description = "Database is reachable", body = HealthResponse), (status = 400, description = "Malformed request", body = ProblemDetails), (status = 503, description = "Database unavailable", body = ProblemDetails)))]
pub async fn readyz(State(state): State<AppState>) -> Response {
    match state.store.ping().await {
        Ok(_) => Json(HealthResponse { status: "ready".into(), version: env!("CARGO_PKG_VERSION").into() }).into_response(),
        Err(e) => problem(StatusCode::SERVICE_UNAVAILABLE, "Not Ready", e.to_string()),
    }
}

/// Expose ingestion, snapshot, and catalog metrics in OpenMetrics text format.
///
/// Served without authentication at the HTTP layer; restrict access at the network layer.
#[utoipa::path(
    get,
    path = "/metrics",
    tag = "Observability",
    security(),
    responses(
        (status = 200, description = "OpenMetrics text exposition", body = String, content_type = "application/openmetrics-text; version=1.0.0; charset=utf-8"),
        (status = 400, description = "Malformed request", body = ProblemDetails)
    )
)]
async fn get_metrics(State(state): State<AppState>) -> impl IntoResponse {
    (StatusCode::OK, [(header::CONTENT_TYPE, "application/openmetrics-text; version=1.0.0; charset=utf-8")], state.metrics.render())
}

/// Return this OpenAPI document as JSON.
///
/// Served without authentication at the HTTP layer.
#[utoipa::path(
    get,
    path = "/api/v1/openapi.json",
    tag = "Meta",
    security(),
    responses(
        (status = 200, description = "OpenAPI 3.1 document describing this API", body = serde_json::Value),
        (status = 400, description = "Malformed request", body = ProblemDetails)
    )
)]
async fn get_openapi_json() -> impl IntoResponse {
    Json(ApiDoc::openapi())
}

/// Return metadata for the currently active catalog snapshot.
#[utoipa::path(get, path = "/api/v1/snapshots/active", tag = "Snapshots", responses((status = 200, description = "Active catalog snapshot metadata", body = ActiveSnapshotDto), (status = 401, description = "Unauthorized", body = ProblemDetails), (status = 404, description = "No active snapshot", body = ProblemDetails)))]
pub async fn get_active_snapshot(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = require_scope(&state, &headers, Scope::Read) {
        return r;
    }
    match state.store.active_snapshot_meta().await {
        Ok(Some(meta)) => Json(ActiveSnapshotDto {
            id: meta.id.to_string(),
            number: meta.number,
            activated_at: meta.activated_at,
            counts: meta.counts,
            changes: meta.changes,
            report: meta.report,
        })
        .into_response(),
        Ok(None) => problem(StatusCode::NOT_FOUND, "No Active Snapshot", "no catalog snapshot has been activated yet"),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "Store Error", e.to_string()),
    }
}

/// List recent catalog snapshots.
#[utoipa::path(
    get,
    path = "/api/v1/snapshots",
    tag = "Snapshots",
    params(("limit" = Option<i64>, Query, description = "Max snapshots to return")),
    responses((status = 200, description = "Recent snapshot history", body = Vec<SnapshotSummaryDto>), (status = 401, description = "Unauthorized", body = ProblemDetails), (status = 500, description = "Server error", body = ProblemDetails))
)]
pub async fn list_snapshots(State(state): State<AppState>, headers: HeaderMap, Query(q): Query<PageQuery>) -> Response {
    if let Err(r) = require_scope(&state, &headers, Scope::Read) {
        return r;
    }
    match state.store.list_snapshots(q.limit.unwrap_or(50)).await {
        Ok(rows) => Json(
            rows.into_iter()
                .map(|s| SnapshotSummaryDto {
                    id: s.id.to_string(),
                    number: s.number,
                    state: s.state,
                    activated_at: s.activated_at,
                    counts: s.counts,
                    changes: s.changes,
                })
                .collect::<Vec<_>>(),
        )
        .into_response(),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "Store Error", e.to_string()),
    }
}

#[derive(Debug, Deserialize)]
pub struct SnapshotDiffQuery {
    pub from: i64,
    pub to: i64,
}

/// Diff entities, drifts, and quality issues between two snapshots.
#[utoipa::path(
    get,
    path = "/api/v1/snapshots/diff",
    tag = "Snapshots",
    params(
        ("from" = i64, Query, description = "Base snapshot sequence number"),
        ("to" = i64, Query, description = "Target snapshot sequence number"),
    ),
    responses((status = 200, description = "Entity, drift, and quality diff between snapshots", body = SnapshotDiffDto), (status = 401, description = "Unauthorized", body = ProblemDetails), (status = 404, description = "Snapshot not found or expired", body = ProblemDetails), (status = 500, description = "Server error", body = ProblemDetails))
)]
pub async fn diff_snapshots(State(state): State<AppState>, headers: HeaderMap, Query(q): Query<SnapshotDiffQuery>) -> Response {
    if let Err(r) = require_scope(&state, &headers, Scope::Read) {
        return r;
    }
    match state.store.diff_snapshots(q.from, q.to).await {
        Ok(Some(d)) => Json(SnapshotDiffDto {
            from_number: d.from_number,
            to_number: d.to_number,
            added: d
                .added
                .into_iter()
                .map(|e| EntityDiffEntryDto { entity_id: e.entity_id, name: e.name, class: e.class, changed_fields: e.changed_fields })
                .collect(),
            removed: d
                .removed
                .into_iter()
                .map(|e| EntityDiffEntryDto { entity_id: e.entity_id, name: e.name, class: e.class, changed_fields: e.changed_fields })
                .collect(),
            updated: d
                .updated
                .into_iter()
                .map(|e| EntityDiffEntryDto { entity_id: e.entity_id, name: e.name, class: e.class, changed_fields: e.changed_fields })
                .collect(),
            drift_delta: d.drift_delta,
            quality_delta: d.quality_delta,
        })
        .into_response(),
        Ok(None) => problem(StatusCode::NOT_FOUND, "Snapshot Not Found", format!("snapshot {} or {} not found or expired", q.from, q.to)),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "Store Error", e.to_string()),
    }
}

#[derive(Debug, Deserialize)]
pub struct HostsQuery {
    pub class: Option<String>,
}

fn json_etag_response(headers: &HeaderMap, payload: &impl serde::Serialize) -> Response {
    let bytes = match serde_json::to_vec(payload) {
        Ok(b) => b,
        Err(e) => return problem(StatusCode::INTERNAL_SERVER_ERROR, "Serialization Error", e.to_string()),
    };
    let digest = hex::encode(sha2::Sha256::digest(&bytes));
    let etag = format!("\"{digest}\"");
    let artifact = CachedArtifact { etag, content_type: "application/json; charset=utf-8".into(), sha256: None, bytes: Bytes::from(bytes) };
    artifact_etag_response(headers, &artifact)
}

fn artifact_etag_response(headers: &HeaderMap, artifact: &CachedArtifact) -> Response {
    if headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()) == Some(artifact.etag.as_str()) {
        return StatusCode::NOT_MODIFIED.into_response();
    }
    let mut resp = (StatusCode::OK, artifact.bytes.clone()).into_response();
    if let Ok(ct) = HeaderValue::from_str(&artifact.content_type) {
        resp.headers_mut().insert(header::CONTENT_TYPE, ct);
    }
    if let Ok(et) = HeaderValue::from_str(&artifact.etag) {
        resp.headers_mut().insert(header::ETAG, et);
    }
    if let Some(sha) = &artifact.sha256
        && let Ok(hv) = HeaderValue::from_str(sha)
    {
        resp.headers_mut().insert(header::HeaderName::from_static("x-cadastrum-sha256"), hv);
    }
    resp
}

/// Export active hosts for Strataplane inventory sync.
#[utoipa::path(
    get,
    path = "/api/v1/snapshots/active/hosts",
    tag = "Snapshots",
    params(("class" = Option<String>, Query, description = "Comma-separated entity classes")),
    responses((status = 200, description = "Host inventory export", body = Vec<HostExportDto>), (status = 304, description = "Not Modified"), (status = 401, description = "Unauthorized", body = ProblemDetails))
)]
pub async fn export_hosts(State(state): State<AppState>, headers: HeaderMap, Query(q): Query<HostsQuery>) -> Response {
    if let Err(r) = require_scope(&state, &headers, Scope::Read) {
        return r;
    }
    let mut classes: Vec<String> =
        q.class.as_deref().map(|s| s.split(',').map(|c| c.trim().to_owned()).filter(|c| !c.is_empty()).collect()).unwrap_or_default();
    classes.sort();
    classes.dedup();
    let cache_key = classes.join(",");
    match state.store.active_snapshot_cached().await {
        Ok(Some(cached)) => match cached.get_or_try_artifact("hosts", &cache_key, || {
            let rows = export_hosts_from_cached(&cached, &classes);
            let out: Vec<HostExportDto> = rows
                .into_iter()
                .map(|r| HostExportDto {
                    key: r.key,
                    entity_id: r.entity_id,
                    name: r.name,
                    fqdn: r.fqdn,
                    ip: r.ip,
                    class: r.class,
                    owner_group: r.owner_group,
                    org_path: r.org_path,
                    labels: r.labels,
                })
                .collect();
            let bytes = serde_json::to_vec(&out)?;
            let digest = hex::encode(sha2::Sha256::digest(&bytes));
            Ok::<_, serde_json::Error>(CachedArtifact {
                etag: format!("\"{digest}\""),
                content_type: "application/json; charset=utf-8".into(),
                sha256: None,
                bytes: Bytes::from(bytes),
            })
        }) {
            Ok(artifact) => artifact_etag_response(&headers, &artifact),
            Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "Serialization Error", e.to_string()),
        },
        Ok(None) => json_etag_response(&headers, &Vec::<HostExportDto>::new()),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "Store Error", e.to_string()),
    }
}

#[derive(Debug, Deserialize)]
pub struct ExcubioExportQuery {
    pub format: Option<String>,
}

/// Export active snapshot graph and metadata for Excubio.
#[utoipa::path(
    get,
    path = "/api/v1/snapshots/active/excubio",
    tag = "Snapshots",
    params(("format" = Option<String>, Query, description = "Optional format: json (default) or ndjson.zst")),
    responses((status = 200, description = "Full active snapshot export for Excubio", body = serde_json::Value), (status = 304, description = "Not Modified"), (status = 401, description = "Unauthorized", body = ProblemDetails), (status = 404, description = "No active snapshot", body = ProblemDetails))
)]
pub async fn export_excubio_snapshot(State(state): State<AppState>, headers: HeaderMap, Query(q): Query<ExcubioExportQuery>) -> Response {
    if let Err(r) = require_scope(&state, &headers, Scope::Read) {
        return r;
    }
    let want_zstd = q.format.as_deref() == Some("ndjson.zst")
        || headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()).is_some_and(|a| a.contains("application/x-ndjson+zstd"));
    let fmt_key = if want_zstd { "zst" } else { "json" };

    // Fast-path ETag check using only the active snapshot sequence number (no blob read or decode).
    match state.store.active_snapshot_number().await {
        Ok(Some(num)) => {
            let etag = format!("\"snap-{num}-{fmt_key}\"");
            if headers.get(header::IF_NONE_MATCH).and_then(|v| v.to_str().ok()) == Some(etag.as_str()) {
                return StatusCode::NOT_MODIFIED.into_response();
            }
        }
        Ok(None) => return problem(StatusCode::NOT_FOUND, "No Active Snapshot", "no catalog snapshot has been activated yet"),
        Err(e) => return problem(StatusCode::INTERNAL_SERVER_ERROR, "Store Error", e.to_string()),
    }

    match state.store.active_snapshot_cached().await {
        Ok(Some(cached)) => {
            let etag = format!("\"snap-{}-{fmt_key}\"", cached.meta.number);
            let built = cached.get_or_try_artifact("excubio", fmt_key, || -> Result<CachedArtifact, String> {
                let snap = &cached.snapshot;
                if want_zstd {
                    #[derive(Serialize)]
                    struct ExcubioEntityLine<'a> {
                        k: &'static str,
                        id: &'a str,
                        v: &'a cadastrum_core::EntityRow,
                    }
                    #[derive(Serialize)]
                    struct ExcubioAliasLine<'a> {
                        k: &'static str,
                        entity_id: &'a str,
                        alias: &'a str,
                        kind: &'a str,
                    }
                    #[derive(Serialize)]
                    struct ExcubioEdgeLine<'a> {
                        k: &'static str,
                        v: &'a cadastrum_core::EdgeRow,
                    }
                    #[derive(Serialize)]
                    struct ExcubioServiceLine<'a> {
                        k: &'static str,
                        id: &'a str,
                        v: &'a cadastrum_core::ServiceRow,
                    }

                    let mut buf = Vec::with_capacity(snap.rows.entities.len() * 256 + snap.rows.aliases.len() * 80);
                    for (id, e) in &snap.rows.entities {
                        if serde_json::to_writer(&mut buf, &ExcubioEntityLine { k: "entity", id, v: e }).is_ok() {
                            buf.push(b'\n');
                        }
                    }
                    for ((alias, eid), kind) in &snap.rows.aliases {
                        if serde_json::to_writer(&mut buf, &ExcubioAliasLine { k: "alias", entity_id: eid, alias, kind }).is_ok() {
                            buf.push(b'\n');
                        }
                    }
                    for edge in &snap.rows.edges {
                        if serde_json::to_writer(&mut buf, &ExcubioEdgeLine { k: "edge", v: edge }).is_ok() {
                            buf.push(b'\n');
                        }
                    }
                    for (id, svc) in &snap.rows.services {
                        if serde_json::to_writer(&mut buf, &ExcubioServiceLine { k: "service", id, v: svc }).is_ok() {
                            buf.push(b'\n');
                        }
                    }
                    if buf.ends_with(b"\n") {
                        buf.pop();
                    }
                    let compressed = zstd::bulk::compress(&buf, 1).map_err(|e| e.to_string())?;
                    Ok(CachedArtifact { etag: etag.clone(), content_type: "application/x-ndjson+zstd".into(), sha256: None, bytes: Bytes::from(compressed) })
                } else {
                    #[derive(Serialize)]
                    struct ExcubioSnapshotExport<'a> {
                        records: &'a [cadastrum_core::EntityRecordProvenance],
                        report: &'a std::collections::BTreeMap<String, cadastrum_core::SourceReport>,
                        rows: &'a cadastrum_core::SnapshotRows,
                        snapshot: &'a cadastrum_store::ActiveSnapshotMeta,
                    }
                    let payload = ExcubioSnapshotExport { records: &snap.records, report: &snap.report, rows: &snap.rows, snapshot: &cached.meta };
                    let bytes = serde_json::to_vec(&payload).map_err(|e| e.to_string())?;
                    Ok(CachedArtifact { etag: etag.clone(), content_type: "application/json; charset=utf-8".into(), sha256: None, bytes: Bytes::from(bytes) })
                }
            });
            match built {
                Ok(artifact) => artifact_etag_response(&headers, &artifact),
                Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "Export Error", e),
            }
        }
        Ok(None) => problem(StatusCode::NOT_FOUND, "No Active Snapshot", "no catalog snapshot has been activated yet"),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "Store Error", e.to_string()),
    }
}

#[derive(Debug, Deserialize)]
pub struct EntitiesQuery {
    pub q: Option<String>,
    pub class: Option<String>,
    pub owner_group: Option<String>,
    pub org_prefix: Option<String>,
    pub state: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

/// Search and paginate entities in the active snapshot.
#[utoipa::path(
    get,
    path = "/api/v1/entities",
    tag = "Catalog",
    params(
        ("q" = Option<String>, Query, description = "Search query"),
        ("class" = Option<String>, Query, description = "Filter by canonical class"),
        ("owner_group" = Option<String>, Query, description = "Filter by owner group"),
        ("org_prefix" = Option<String>, Query, description = "Filter by org path prefix"),
        ("state" = Option<String>, Query, description = "Filter by entity state"),
        ("limit" = Option<i64>, Query, description = "Page limit"),
        ("offset" = Option<i64>, Query, description = "Page offset"),
    ),
    responses((status = 200, description = "Paginated catalog entities", body = EntityListResponse), (status = 401, description = "Unauthorized", body = ProblemDetails), (status = 500, description = "Server error", body = ProblemDetails))
)]
pub async fn list_entities(State(state): State<AppState>, headers: HeaderMap, Query(q): Query<EntitiesQuery>) -> Response {
    if let Err(r) = require_scope(&state, &headers, Scope::Read) {
        return r;
    }
    let filter = EntityFilter {
        q: q.q,
        class: q.class,
        owner_group: q.owner_group,
        org_prefix: q.org_prefix,
        state: q.state,
        limit: q.limit.unwrap_or(50),
        offset: q.offset.unwrap_or(0),
    };
    match state.store.list_entities(&filter).await {
        Ok((items, total)) => Json(EntityListResponse {
            total,
            items: items
                .into_iter()
                .map(|e| EntityDto {
                    id: e.id,
                    name: e.name,
                    class: e.class,
                    source_type: e.source_type,
                    subtype: e.subtype,
                    state: e.state,
                    owner_group: e.owner_group,
                    owner_group_source: e.owner_group_source,
                    org_path: e.org_path,
                    attrs: e.attrs,
                    provenance: e.provenance,
                })
                .collect(),
        })
        .into_response(),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "Store Error", e.to_string()),
    }
}

#[derive(Debug, Deserialize)]
pub struct DepthQuery {
    pub max_depth: Option<usize>,
    pub depth: Option<usize>,
}

/// Entity IDs are source-qualified (`source/ref`), so we dispatch `/api/v1/entities/{*id}`
/// and peel off the `/blast-radius` or `/subgraph` suffix when present.
async fn get_entity_or_blast_radius(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(raw_id): AxumPath<String>,
    Query(q): Query<DepthQuery>,
) -> Response {
    if let Some(eid) = raw_id.strip_suffix("/blast-radius") {
        return get_entity_blast_radius(State(state), headers, AxumPath(eid.to_owned()), Query(q)).await;
    }
    if let Some(eid) = raw_id.strip_suffix("/subgraph") {
        return get_entity_subgraph(State(state), headers, AxumPath(eid.to_owned()), Query(q)).await;
    }
    get_entity(State(state), headers, AxumPath(raw_id)).await
}

/// Fetch full entity detail including provenance, edges, services, and drifts.
#[utoipa::path(get, path = "/api/v1/entities/{id}", tag = "Catalog", params(("id" = String, Path, description = "Canonical entity ID")), responses((status = 200, description = "Entity detail with provenance, edges, and drifts", body = EntityDetailResponse), (status = 401, description = "Unauthorized", body = ProblemDetails), (status = 404, description = "Entity not found", body = ProblemDetails)))]
pub async fn get_entity(State(state): State<AppState>, headers: HeaderMap, AxumPath(id): AxumPath<String>) -> Response {
    if let Err(r) = require_scope(&state, &headers, Scope::Read) {
        return r;
    }
    match state.store.get_entity_detail(&id).await {
        Ok(Some(d)) => Json(EntityDetailResponse {
            entity: EntityDto {
                id: d.entity.id,
                name: d.entity.name,
                class: d.entity.class,
                source_type: d.entity.source_type,
                subtype: d.entity.subtype,
                state: d.entity.state,
                owner_group: d.entity.owner_group,
                owner_group_source: d.entity.owner_group_source,
                org_path: d.entity.org_path,
                attrs: d.entity.attrs,
                provenance: d.entity.provenance,
            },
            aliases: d.aliases.into_iter().map(|(alias, kind)| AliasDto { alias, kind }).collect(),
            records: d
                .records
                .into_iter()
                .map(|r| ProvenanceRecordDto {
                    source: r.source,
                    source_ref: r.source_ref,
                    entity_id: r.entity_id,
                    desired_spec: r.desired_spec,
                    actual_result: r.actual_result,
                    observed_at: r.observed_at,
                })
                .collect(),
            outbound_edges: d
                .outbound_edges
                .into_iter()
                .map(|e| EdgeDto { from_id: e.from_id, to_id: e.to_id, kind: e.kind, source: e.source, attrs: e.attrs })
                .collect(),
            inbound_edges: d
                .inbound_edges
                .into_iter()
                .map(|e| EdgeDto { from_id: e.from_id, to_id: e.to_id, kind: e.kind, source: e.source, attrs: e.attrs })
                .collect(),
            services: d.services,
            drifts: d
                .drifts
                .into_iter()
                .map(|x| DriftDto {
                    entity_id: x.entity_id,
                    source: x.source,
                    source_ref: x.source_ref,
                    field_path: x.field_path,
                    desired: x.desired,
                    actual: x.actual,
                })
                .collect(),
        })
        .into_response(),
        Ok(None) => problem(StatusCode::NOT_FOUND, "Not Found", format!("entity '{id}' not found")),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "Store Error", e.to_string()),
    }
}

/// Compute downstream blast radius for an entity.
#[utoipa::path(get, path = "/api/v1/entities/{id}/blast-radius", tag = "Topology", params(("id" = String, Path, description = "Canonical entity ID"), ("max_depth" = Option<usize>, Query, description = "Traversal depth (1 to 10, default 4)")), responses((status = 200, description = "Computed downstream blast radius", body = BlastRadiusDto), (status = 401, description = "Unauthorized", body = ProblemDetails), (status = 404, description = "No active snapshot", body = ProblemDetails)))]
pub async fn get_entity_blast_radius(
    State(state): State<AppState>,
    headers: HeaderMap,
    AxumPath(id): AxumPath<String>,
    Query(q): Query<DepthQuery>,
) -> Response {
    if let Err(r) = require_scope(&state, &headers, Scope::Read) {
        return r;
    }
    let depth = q.max_depth.unwrap_or(4).clamp(1, 10);
    match state.store.active_snapshot_cached().await {
        Ok(Some(cached)) => {
            let br = cached.graph().blast_radius(&id, depth);
            Json(BlastRadiusDto {
                root_entity_id: br.root_entity_id,
                affected_entities: br.affected_entities,
                affected_services: br.affected_services,
                affected_org_paths: br.affected_org_paths,
            })
            .into_response()
        }
        Ok(None) => problem(StatusCode::NOT_FOUND, "No Active Snapshot", "no catalog snapshot has been activated yet"),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "Store Error", e.to_string()),
    }
}

/// Return a bounded multi-hop neighborhood subgraph centered on an entity.
#[utoipa::path(
    get,
    path = "/api/v1/entities/{id}/subgraph",
    tag = "Topology",
    params(
        ("id" = String, Path, description = "Canonical entity ID"),
        ("depth" = Option<usize>, Query, description = "Hop depth (1 to 4, default 2)"),
        ("max_depth" = Option<usize>, Query, description = "Alias for `depth`; ignored when `depth` is set"),
    ),
    responses(
        (status = 200, description = "Multi-hop neighborhood subgraph", body = SubgraphDto),
        (status = 401, description = "Unauthorized", body = ProblemDetails),
        (status = 404, description = "Entity or active snapshot not found", body = ProblemDetails)
    )
)]
pub async fn get_entity_subgraph(State(state): State<AppState>, headers: HeaderMap, AxumPath(id): AxumPath<String>, Query(q): Query<DepthQuery>) -> Response {
    if let Err(r) = require_scope(&state, &headers, Scope::Read) {
        return r;
    }
    let depth = q.depth.or(q.max_depth).unwrap_or(2).clamp(1, 4);
    match state.store.active_snapshot_cached().await {
        Ok(Some(cached)) => {
            let snap = &cached.snapshot;
            if !snap.rows.entities.contains_key(&id) {
                return problem(StatusCode::NOT_FOUND, "Not Found", format!("entity '{id}' not found"));
            }
            let sg = cached.graph().subgraph(&id, depth, 120);
            let node_ids: std::collections::BTreeSet<&str> = sg.nodes.iter().map(|n| n.entity_id.as_str()).collect();
            let nodes: Vec<SubgraphNodeDto> = sg
                .nodes
                .iter()
                .map(|n| {
                    if let Some(ent) = snap.rows.entities.get(&n.entity_id) {
                        SubgraphNodeDto {
                            id: n.entity_id.clone(),
                            name: ent.name.clone(),
                            class: ent.class.clone(),
                            state: ent.state.as_str().to_owned(),
                            owner_group: ent.owner_group.clone(),
                            org_path: ent.org_path.clone(),
                            hop: n.hop,
                        }
                    } else {
                        SubgraphNodeDto {
                            id: n.entity_id.clone(),
                            name: n.entity_id.clone(),
                            class: "unknown".into(),
                            state: "present".into(),
                            owner_group: None,
                            org_path: vec![],
                            hop: n.hop,
                        }
                    }
                })
                .collect();
            let edges_by_from = cached.edges_by_from();
            let mut edges = Vec::new();
            for from_id in &node_ids {
                if let Some(out_edges) = edges_by_from.get(*from_id) {
                    for e in out_edges {
                        if node_ids.contains(e.to_id.as_str()) {
                            edges.push(EdgeDto {
                                from_id: e.from_id.clone(),
                                to_id: e.to_id.clone(),
                                kind: e.kind.clone(),
                                source: e.source.clone(),
                                attrs: e.attrs.clone(),
                            });
                        }
                    }
                }
            }
            Json(SubgraphDto { root_entity_id: sg.root_entity_id, depth: sg.depth, nodes, edges, truncated: sg.truncated }).into_response()
        }
        Ok(None) => problem(StatusCode::NOT_FOUND, "No Active Snapshot", "no catalog snapshot has been activated yet"),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "Store Error", e.to_string()),
    }
}

/// Rank probable upstream root causes for a set of impacted entities.
#[utoipa::path(post, path = "/api/v1/topology/probable-causes", tag = "Topology", request_body = ProbableCausesRequest, responses((status = 200, description = "Ranked probable upstream root causes", body = Vec<ProbableCauseDto>), (status = 401, description = "Unauthorized", body = ProblemDetails), (status = 404, description = "No active snapshot", body = ProblemDetails)))]
pub async fn post_probable_causes(State(state): State<AppState>, headers: HeaderMap, Json(req): Json<ProbableCausesRequest>) -> Response {
    if let Err(r) = require_scope(&state, &headers, Scope::Read) {
        return r;
    }
    let depth = req.max_depth.unwrap_or(4).clamp(1, 10);
    match state.store.active_snapshot_cached().await {
        Ok(Some(cached)) => {
            let out: Vec<ProbableCauseDto> = cached
                .graph()
                .probable_root_causes(&req.entity_ids, depth)
                .into_iter()
                .map(|c| ProbableCauseDto { entity_id: c.entity_id, covered_entities: c.covered_entities, max_distance: c.max_distance })
                .collect();
            Json(out).into_response()
        }
        Ok(None) => problem(StatusCode::NOT_FOUND, "No Active Snapshot", "no catalog snapshot has been activated yet"),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "Store Error", e.to_string()),
    }
}

#[derive(Debug, Deserialize)]
pub struct PageQuery {
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

/// List business services in the active snapshot.
#[utoipa::path(
    get,
    path = "/api/v1/services",
    tag = "Catalog",
    params(("limit" = Option<i64>, Query, description = "Page limit"), ("offset" = Option<i64>, Query, description = "Page offset")),
    responses((status = 200, description = "Catalog business services", body = Vec<ServiceDto>), (status = 401, description = "Unauthorized", body = ProblemDetails), (status = 500, description = "Server error", body = ProblemDetails))
)]
pub async fn list_services(State(state): State<AppState>, headers: HeaderMap, Query(q): Query<PageQuery>) -> Response {
    if let Err(r) = require_scope(&state, &headers, Scope::Read) {
        return r;
    }
    match state.store.list_services(q.limit.unwrap_or(100), q.offset.unwrap_or(0)).await {
        Ok(rows) => Json(
            rows.into_iter()
                .map(|(id, s)| ServiceDto {
                    id,
                    name: s.name,
                    criticality: s.criticality,
                    hours: s.hours,
                    owner_group: s.owner_group,
                    owner_group_source: s.owner_group_source,
                    itsm_ref: s.itsm_ref,
                    parent_id: s.parent_id,
                    org_path: s.org_path,
                    attrs: s.attrs,
                })
                .collect::<Vec<_>>(),
        )
        .into_response(),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "Store Error", e.to_string()),
    }
}

/// Resolve a configured monitoring target view.
#[utoipa::path(get, path = "/api/v1/targets/{name}", tag = "Enrichment", params(("name" = String, Path, description = "Target view name")), responses((status = 200, description = "Resolved target view rows", body = Vec<TargetDto>), (status = 304, description = "Not Modified"), (status = 401, description = "Unauthorized", body = ProblemDetails), (status = 404, description = "Unknown target view", body = ProblemDetails)))]
pub async fn get_targets(State(state): State<AppState>, headers: HeaderMap, AxumPath(name): AxumPath<String>) -> Response {
    if let Err(r) = require_scope(&state, &headers, Scope::Read) {
        return r;
    }
    let Some(view) = state.config.target_views.iter().find(|v| v.name == name) else {
        return problem(StatusCode::NOT_FOUND, "Target View Not Found", format!("unknown target view '{name}'"));
    };
    match state.store.active_snapshot_cached().await {
        Ok(Some(cached)) => match cached.get_or_try_artifact("targets", &view.name, || {
            let rows = query_targets_from_cached(&cached, view);
            let out: Vec<TargetDto> =
                rows.into_iter().map(|t| TargetDto { key: t.key, address: t.address, name: t.name, entity_id: t.entity_id, attrs: t.attrs }).collect();
            let bytes = serde_json::to_vec(&out)?;
            let digest = hex::encode(sha2::Sha256::digest(&bytes));
            Ok::<_, serde_json::Error>(CachedArtifact {
                etag: format!("\"{digest}\""),
                content_type: "application/json; charset=utf-8".into(),
                sha256: None,
                bytes: Bytes::from(bytes),
            })
        }) {
            Ok(artifact) => artifact_etag_response(&headers, &artifact),
            Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "Serialization Error", e.to_string()),
        },
        Ok(None) => json_etag_response(&headers, &Vec::<TargetDto>::new()),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "Store Error", e.to_string()),
    }
}

/// Download a compiled enrichment bundle in its configured format (CSV or JSON v1).
#[utoipa::path(
    get,
    path = "/api/v1/enrichment/{name}",
    tag = "Enrichment",
    params(("name" = String, Path, description = "Enrichment bundle name")),
    responses(
        (status = 200, description = "Compiled enrichment bundle in the format configured for the bundle", content(
            (String = "text/csv; charset=utf-8"),
            (EnrichmentBundleDto = "application/json; charset=utf-8")
        )),
        (status = 304, description = "Not Modified"),
        (status = 401, description = "Unauthorized", body = ProblemDetails),
        (status = 404, description = "Unknown enrichment bundle or no active snapshot", body = ProblemDetails),
        (status = 412, description = "Bundle could not be compiled from the active snapshot, for example because a required source is missing", body = ProblemDetails)
    )
)]
pub async fn get_enrichment_bundle(State(state): State<AppState>, headers: HeaderMap, AxumPath(name): AxumPath<String>) -> Response {
    if let Err(r) = require_scope(&state, &headers, Scope::Read) {
        return r;
    }
    let Some(cfg) = state.config.enrichment.iter().find(|b| b.name == name) else {
        return problem(StatusCode::NOT_FOUND, "Bundle Not Found", format!("unknown enrichment bundle '{name}'"));
    };
    let Ok(Some(cached)) = state.store.active_snapshot_cached().await else {
        return problem(StatusCode::NOT_FOUND, "No Active Snapshot", "no catalog snapshot has been activated yet");
    };
    let artifact = match cached.get_or_try_artifact("enrichment", &cfg.name, || {
        let generated_at = cached.meta.activated_at.parse::<Timestamp>().unwrap_or_else(|_| Timestamp::now());
        let expires = generated_at + jiff::SignedDuration::from_secs(cfg.ttl_seconds as i64);
        let bundle = compile_bundle(cfg, cached.meta.number, &cached.snapshot, &generated_at.to_string(), &expires.to_string())?;
        Ok::<_, cadastrum_enrich::EnrichError>(CachedArtifact {
            etag: format!("\"{}\"", bundle.sha256),
            content_type: bundle.content_type,
            sha256: Some(bundle.sha256),
            bytes: Bytes::from(bundle.bytes),
        })
    }) {
        Ok(a) => a,
        Err(e) => return problem(StatusCode::PRECONDITION_FAILED, "Enrichment Gate Failed", e.to_string()),
    };
    artifact_etag_response(&headers, &artifact)
}

/// List desired-vs-actual configuration drifts in the active snapshot.
#[utoipa::path(
    get,
    path = "/api/v1/drifts",
    tag = "Governance",
    params(("limit" = Option<i64>, Query, description = "Max rows")),
    responses((status = 200, description = "Desired vs actual configuration drifts", body = Vec<DriftDto>), (status = 401, description = "Unauthorized", body = ProblemDetails), (status = 500, description = "Server error", body = ProblemDetails))
)]
pub async fn list_drifts(State(state): State<AppState>, headers: HeaderMap, Query(q): Query<PageQuery>) -> Response {
    if let Err(r) = require_scope(&state, &headers, Scope::Read) {
        return r;
    }
    match state.store.list_drifts(q.limit.unwrap_or(200)).await {
        Ok(rows) => Json(
            rows.into_iter()
                .map(|x| DriftDto {
                    entity_id: x.entity_id,
                    source: x.source,
                    source_ref: x.source_ref,
                    field_path: x.field_path,
                    desired: x.desired,
                    actual: x.actual,
                })
                .collect::<Vec<_>>(),
        )
        .into_response(),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "Store Error", e.to_string()),
    }
}

/// List catalog data quality issues in the active snapshot.
#[utoipa::path(
    get,
    path = "/api/v1/quality",
    tag = "Governance",
    params(("limit" = Option<i64>, Query, description = "Max rows")),
    responses((status = 200, description = "Catalog data quality issues", body = Vec<QualityIssueDto>), (status = 401, description = "Unauthorized", body = ProblemDetails), (status = 500, description = "Server error", body = ProblemDetails))
)]
pub async fn list_quality(State(state): State<AppState>, headers: HeaderMap, Query(q): Query<PageQuery>) -> Response {
    if let Err(r) = require_scope(&state, &headers, Scope::Read) {
        return r;
    }
    match state.store.list_quality_issues(q.limit.unwrap_or(200)).await {
        Ok(rows) => Json(
            rows.into_iter()
                .map(|x| QualityIssueDto { source: x.source, kind: x.kind.as_str().to_owned(), entity_id: x.entity_id, detail: x.detail })
                .collect::<Vec<_>>(),
        )
        .into_response(),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "Store Error", e.to_string()),
    }
}

/// List recent entity change-log records.
#[utoipa::path(
    get,
    path = "/api/v1/changes",
    tag = "Governance",
    params(("limit" = Option<i64>, Query, description = "Max rows")),
    responses((status = 200, description = "Recent entity change log", body = Vec<ChangeDto>), (status = 401, description = "Unauthorized", body = ProblemDetails), (status = 500, description = "Server error", body = ProblemDetails))
)]
pub async fn list_changes(State(state): State<AppState>, headers: HeaderMap, Query(q): Query<PageQuery>) -> Response {
    if let Err(r) = require_scope(&state, &headers, Scope::Read) {
        return r;
    }
    match state.store.list_changes(q.limit.unwrap_or(100)).await {
        Ok(rows) => Json(
            rows.into_iter()
                .map(|c| ChangeDto {
                    id: c.id,
                    snapshot_number: c.snapshot_number,
                    entity_id: c.entity_id,
                    change_kind: c.change_kind,
                    old_state: c.old_state,
                    new_state: c.new_state,
                    diff: c.diff,
                    changed_at: c.changed_at,
                })
                .collect::<Vec<_>>(),
        )
        .into_response(),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "Store Error", e.to_string()),
    }
}

/// List recent source import runs.
#[utoipa::path(
    get,
    path = "/api/v1/imports",
    tag = "Governance",
    params(("limit" = Option<i64>, Query, description = "Max rows")),
    responses((status = 200, description = "Recent source import runs", body = Vec<ImportSummaryDto>), (status = 401, description = "Unauthorized", body = ProblemDetails), (status = 500, description = "Server error", body = ProblemDetails))
)]
pub async fn list_imports(State(state): State<AppState>, headers: HeaderMap, Query(q): Query<PageQuery>) -> Response {
    if let Err(r) = require_scope(&state, &headers, Scope::Read) {
        return r;
    }
    match state.store.list_imports(q.limit.unwrap_or(100)).await {
        Ok(rows) => Json(
            rows.into_iter()
                .map(|i| ImportSummaryDto {
                    id: i.id.to_string(),
                    source: i.source,
                    source_kind: i.source_kind,
                    state: i.state,
                    counts: i.counts,
                    report: i.report,
                    started_at: i.started_at,
                    finished_at: i.finished_at,
                })
                .collect::<Vec<_>>(),
        )
        .into_response(),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "Store Error", e.to_string()),
    }
}

/// Push a source import payload and trigger reconciliation.
#[utoipa::path(post, path = "/api/v1/ingest/{source}", tag = "Ingest", params(("source" = String, Path, description = "Configured push source name")), request_body = ImportDto, responses((status = 200, description = "Import accepted and reconciled", body = IngestResponse), (status = 401, description = "Unauthorized", body = ProblemDetails), (status = 422, description = "Import rejected by blast-radius guard", body = ProblemDetails)))]
pub async fn ingest_source(State(state): State<AppState>, headers: HeaderMap, AxumPath(source): AxumPath<String>, Json(import): Json<Import>) -> Response {
    if let Err(r) = require_scope(&state, &headers, Scope::Ingest) {
        return r;
    }
    let (kind, guards) = match state.config.sources.iter().find(|s| s.name == source) {
        Some(cfg) => (cfg.kind.as_str(), cfg.guards.clone()),
        None => (SourceKind::Push.as_str(), BlastGuards::default()),
    };

    let imp_res = match state.store.record_import(&source, kind, &import, &guards).await {
        Ok(r) => r,
        Err(e) => return problem(StatusCode::INTERNAL_SERVER_ERROR, "Ingest Error", e.to_string()),
    };
    let outcome_label = match &imp_res {
        ImportOutcome::Accepted { .. } => "accepted",
        ImportOutcome::Unchanged { .. } => "unchanged",
        ImportOutcome::Rejected { .. } => "rejected",
    };
    state.metrics.imports_total.get_or_create(&SourceOutcomeLabels { source: source.clone(), outcome: outcome_label.into() }).inc();

    if let ImportOutcome::Rejected { reason, .. } = &imp_res {
        return problem(StatusCode::UNPROCESSABLE_ENTITY, "Import Rejected", reason.clone());
    }

    let merge_res = match reconcile_and_publish(&state).await {
        Ok(m) => m,
        Err(e) => return problem(StatusCode::INTERNAL_SERVER_ERROR, "Reconcile Error", e),
    };

    Json(IngestResponse { import: serde_json::to_value(&imp_res).unwrap_or_default(), merge: serde_json::to_value(&merge_res).unwrap_or_default() })
        .into_response()
}

/// Trigger an immediate reconciliation and enrichment bundle publication.
#[utoipa::path(post, path = "/api/v1/admin/reconcile", tag = "Admin", responses((status = 200, description = "Reconciliation outcome", body = serde_json::Value), (status = 401, description = "Unauthorized", body = ProblemDetails)))]
pub async fn admin_reconcile(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = require_scope(&state, &headers, Scope::Admin) {
        return r;
    }
    match reconcile_and_publish(&state).await {
        Ok(m) => Json(serde_json::to_value(&m).unwrap_or_default()).into_response(),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "Reconcile Error", e),
    }
}

#[derive(Deserialize)]
pub struct AdminSyncQuery {
    pub source: Option<String>,
}

/// Trigger an immediate pull connector sync run.
#[utoipa::path(
    post,
    path = "/api/v1/admin/sync",
    tag = "Admin",
    params(("source" = Option<String>, Query, description = "Optional single source name to sync")),
    responses((status = 200, description = "Pull connector sync run results", body = crate::scheduler::SyncRunResponse), (status = 401, description = "Unauthorized", body = ProblemDetails))
)]
pub async fn admin_sync(State(state): State<AppState>, headers: HeaderMap, Query(q): Query<AdminSyncQuery>) -> Response {
    if let Err(r) = require_scope(&state, &headers, Scope::Admin) {
        return r;
    }
    match scheduler::run_sync_once(&state, q.source.as_deref()).await {
        Ok(res) => Json(res).into_response(),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "Sync Error", e),
    }
}

/// Prune expired snapshots and change-log rows per retention policy.
#[utoipa::path(post, path = "/api/v1/admin/prune", tag = "Admin", responses((status = 200, description = "Counts of deleted change-log rows, deleted snapshots and released snapshot archives", body = serde_json::Value), (status = 401, description = "Unauthorized", body = ProblemDetails)))]
pub async fn admin_prune(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(r) = require_scope(&state, &headers, Scope::Admin) {
        return r;
    }
    match retention::prune_and_record(&state).await {
        Ok(report) => Json(serde_json::json!({
            "deleted_changes": report.entity_changes,
            "deleted_snapshots": report.snapshots,
            "released_snapshot_archives": report.snapshot_archives,
        }))
        .into_response(),
        Err(e) => problem(StatusCode::INTERNAL_SERVER_ERROR, "Prune Error", e.to_string()),
    }
}

/// Call the read-only Model Context Protocol endpoint.
///
/// Accepts one JSON-RPC 2.0 request per call (`initialize`, `tools/list`, or `tools/call`).
/// The endpoint is strictly read-only: every tool reads catalog data, and no method or tool modifies it.
/// JSON-RPC failures are returned in the `error` member of a `200` response.
///
/// The route is registered only when `server.enable_mcp` is enabled.
/// Requires a `reader` or `admin` bearer token unless `auth.allow_anonymous_read` is enabled.
#[utoipa::path(
    post,
    path = "/mcp",
    tag = "MCP",
    request_body = JsonRpcRequest,
    responses(
        (status = 200, description = "JSON-RPC 2.0 response carrying either `result` or `error`", body = JsonRpcResponse),
        (status = 401, description = "Unauthorized", body = ProblemDetails)
    )
)]
async fn post_mcp(State(state): State<AppState>, headers: HeaderMap, Json(req): Json<JsonRpcRequest>) -> Response {
    if let Err(r) = require_scope(&state, &headers, Scope::Read) {
        return r;
    }
    Json(handle_mcp(&state.store, req).await).into_response()
}

/// Runs reconciliation, updates Prometheus gauges, and writes configured local enrichment bundles.
pub async fn reconcile_and_publish(state: &AppState) -> Result<MergeOutcome, String> {
    let outcome = state.store.merge_and_activate(&state.config.model.reconcile, &state.config.model.guards).await.map_err(|e| e.to_string())?;

    match &outcome {
        MergeOutcome::Activated { number, entity_count, .. } => {
            state.metrics.snapshots_activated_total.inc();
            state.metrics.active_snapshot_number.set(*number);
            state.metrics.active_entities.set(*entity_count as i64);
            if let Ok(Some(cached)) = state.store.active_snapshot_cached().await {
                let snap = &cached.snapshot;
                state.metrics.active_drifts.set(snap.rows.drifts.len() as i64);
                state.metrics.active_quality_issues.set(snap.rows.quality_issues.len() as i64);
                let generated_at = cached.meta.activated_at.parse::<Timestamp>().unwrap_or_else(|_| Timestamp::now());
                for bundle_cfg in &state.config.enrichment {
                    if bundle_cfg.output_path.is_some() || bundle_cfg.oci_target.is_some() {
                        let exp = generated_at + jiff::SignedDuration::from_secs(bundle_cfg.ttl_seconds as i64);
                        match compile_bundle(bundle_cfg, *number, snap, &generated_at.to_string(), &exp.to_string()) {
                            Ok(compiled) => {
                                if let Some(path) = &bundle_cfg.output_path
                                    && let Err(err) = write_atomic(&compiled, Path::new(path))
                                {
                                    tracing::warn!(bundle = %bundle_cfg.name, error = %err, "failed to write local enrichment bundle");
                                }
                                if let Some(oci_target) = &bundle_cfg.oci_target {
                                    let tok = std::env::var("CADASTRUM_OCI_TOKEN").ok();
                                    if let Err(err) = push_oci_bundle(oci_target, &compiled, tok.as_deref()).await {
                                        tracing::warn!(bundle = %bundle_cfg.name, target = %oci_target, error = %err, "failed to push OCI enrichment bundle");
                                    }
                                }
                                cached.insert_artifact(
                                    "enrichment",
                                    &bundle_cfg.name,
                                    Arc::new(CachedArtifact {
                                        etag: format!("\"{}\"", compiled.sha256),
                                        content_type: compiled.content_type,
                                        sha256: Some(compiled.sha256),
                                        bytes: Bytes::from(compiled.bytes),
                                    }),
                                );
                            }
                            Err(err) => {
                                tracing::warn!(bundle = %bundle_cfg.name, error = %err, "skipped enrichment bundle publication");
                            }
                        }
                    }
                }
            }
        }
        MergeOutcome::Rejected { .. } => {
            state.metrics.snapshots_rejected_total.inc();
        }
        MergeOutcome::Unchanged { active_number } => {
            state.metrics.active_snapshot_number.set(*active_number);
        }
    }
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use cadastrum_core::{AliasRecord, AuthConfig, DatabaseConfig, EnrichmentBundleConfig, EnrichmentFormat, EntityRecord, SecretRef, TargetViewConfig};
    use tower::ServiceExt;

    #[tokio::test]
    async fn end_to_end_ingest_query_enrichment_mcp_and_auth() {
        let db = cadastrum_store::TestDb::create().await;
        let store = Store::connect(db.url(), 4).await.unwrap();
        store.migrate().await.unwrap();

        let cfg = CadastrumConfig {
            server: Default::default(),
            database: DatabaseConfig { url: SecretRef(db.url().to_owned()), max_connections: 4 },
            auth: AuthConfig {
                reader_tokens: vec![SecretRef("read-key".into())],
                ingester_tokens: vec![SecretRef("push-key".into())],
                admin_tokens: vec![SecretRef("admin-key".into())],
                allow_anonymous_read: false,
            },
            model: Default::default(),
            retention: Default::default(),
            sources: vec![],
            enrichment: vec![EnrichmentBundleConfig {
                name: "hosts".into(),
                format: EnrichmentFormat::Csv,
                classes: vec![],
                columns: vec!["entity_id".into(), "name".into(), "ip".into()],
                ttl_seconds: 1800,
                required_sources: vec![],
                output_path: None,
                oci_target: None,
            }],
            target_views: vec![TargetViewConfig {
                name: "all-hosts".into(),
                classes: vec!["host".into()],
                where_attrs: Default::default(),
                org_prefix: vec![],
                address_kind: "ip".into(),
            }],
        };
        let state = AppState { auth: AuthState::from_config(&cfg.auth).unwrap(), config: Arc::new(cfg), store, metrics: Arc::new(Metrics::new()) };
        let app = router(state);

        // Unauthorized read is rejected.
        let r = app.clone().oneshot(Request::get("/api/v1/entities").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED);

        // Push an import via ingester token.
        let mut imp = Import::default();
        let mut e = EntityRecord::new("h1", "db01.example.internal");
        e.class = Some("host".into());
        imp.entities.push(e);
        imp.aliases.push(AliasRecord { entity_id: "h1".into(), alias: "10.0.1.5".into(), kind: "ip".into() });

        let req = Request::post("/api/v1/ingest/cmdb")
            .header("authorization", "Bearer push-key")
            .header("content-type", "application/json")
            .body(Body::from(serde_json::to_vec(&imp).unwrap()))
            .unwrap();
        let r = app.clone().oneshot(req).await.unwrap();
        assert_eq!(r.status(), StatusCode::OK);

        // Query enrichment bundle + verify X-Cadastrum-Sha256 and ETag 304.
        let r = app
            .clone()
            .oneshot(Request::get("/api/v1/enrichment/hosts").header("authorization", "Bearer read-key").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(r.status(), StatusCode::OK);
        let etag = r.headers().get(header::ETAG).unwrap().to_str().unwrap().to_owned();
        let sha_hdr = r.headers().get("x-cadastrum-sha256").unwrap().to_str().unwrap().to_owned();
        assert_eq!(etag, format!("\"{sha_hdr}\""));
        let r304 = app
            .clone()
            .oneshot(
                Request::get("/api/v1/enrichment/hosts")
                    .header("authorization", "Bearer read-key")
                    .header(header::IF_NONE_MATCH, etag)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r304.status(), StatusCode::NOT_MODIFIED);

        // Verify ETag 304 on /hosts, /targets, and /excubio (including zstd NDJSON).
        for path in ["/api/v1/snapshots/active/hosts", "/api/v1/targets/all-hosts", "/api/v1/snapshots/active/excubio"] {
            let r1 = app.clone().oneshot(Request::get(path).header("authorization", "Bearer read-key").body(Body::empty()).unwrap()).await.unwrap();
            assert_eq!(r1.status(), StatusCode::OK, "{path}");
            let et = r1.headers().get(header::ETAG).unwrap().to_str().unwrap().to_owned();
            let r2 = app
                .clone()
                .oneshot(Request::get(path).header("authorization", "Bearer read-key").header(header::IF_NONE_MATCH, et).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(r2.status(), StatusCode::NOT_MODIFIED, "{path}");
        }
        let rz = app
            .clone()
            .oneshot(Request::get("/api/v1/snapshots/active/excubio?format=ndjson.zst").header("authorization", "Bearer read-key").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(rz.status(), StatusCode::OK);
        assert_eq!(rz.headers().get(header::CONTENT_TYPE).unwrap(), "application/x-ndjson+zstd");

        // Push a second snapshot and verify /api/v1/snapshots & /api/v1/snapshots/diff.
        let mut imp2 = imp.clone();
        let mut e2 = EntityRecord::new("h2", "app02.example.internal");
        e2.class = Some("host".into());
        imp2.entities.push(e2);
        let r_push2 = app
            .clone()
            .oneshot(
                Request::post("/api/v1/ingest/cmdb")
                    .header("authorization", "Bearer push-key")
                    .header("content-type", "application/json")
                    .body(Body::from(serde_json::to_vec(&imp2).unwrap()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r_push2.status(), StatusCode::OK);
        let r_diff = app
            .clone()
            .oneshot(Request::get("/api/v1/snapshots/diff?from=1&to=2").header("authorization", "Bearer read-key").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(r_diff.status(), StatusCode::OK);
        let diff_bytes = axum::body::to_bytes(r_diff.into_body(), 1 << 20).await.unwrap();
        let diff_json: serde_json::Value = serde_json::from_slice(&diff_bytes).unwrap();
        assert_eq!(diff_json["added"].as_array().unwrap().len(), 1);

        // Verify multi-hop subgraph endpoint.
        let r_sg = app
            .clone()
            .oneshot(Request::get("/api/v1/entities/cmdb/h1/subgraph?depth=2").header("authorization", "Bearer read-key").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(r_sg.status(), StatusCode::OK);
        let sg_bytes = axum::body::to_bytes(r_sg.into_body(), 1 << 20).await.unwrap();
        let sg_json: serde_json::Value = serde_json::from_slice(&sg_bytes).unwrap();
        assert_eq!(sg_json["root_entity_id"], "cmdb/h1");
        assert_eq!(sg_json["nodes"].as_array().unwrap().len(), 1);

        // Verify read-only MCP tool calls (lookup_entity + resolve_ip).
        for (tool, args) in [
            ("lookup_entity", serde_json::json!({ "query": "db01" })),
            ("resolve_ip", serde_json::json!({ "ip": "10.0.1.5" })),
            ("find_owner", serde_json::json!({ "query": "db01" })),
            ("inspect_drift", serde_json::json!({})),
        ] {
            let mcp_req = Request::post("/mcp")
                .header("authorization", "Bearer read-key")
                .header("content-type", "application/json")
                .body(Body::from(
                    serde_json::to_vec(&serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "method": "tools/call",
                        "params": { "name": tool, "arguments": args }
                    }))
                    .unwrap(),
                ))
                .unwrap();
            let r = app.clone().oneshot(mcp_req).await.unwrap();
            assert_eq!(r.status(), StatusCode::OK, "mcp tool {tool}");
        }
    }

    #[test]
    fn openapi_yaml_matches_committed_spec() {
        let generated = crate::openapi::openapi_yaml();
        let spec_path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/openapi.yaml");
        if std::env::var_os("CADASTRUM_UPDATE_OPENAPI").is_some() {
            std::fs::write(&spec_path, &generated).unwrap();
            return;
        }
        let committed =
            std::fs::read_to_string(&spec_path).unwrap_or_else(|e| panic!("missing {}: {e} (run with CADASTRUM_UPDATE_OPENAPI=1)", spec_path.display()));
        assert_eq!(committed, generated, "docs/openapi.yaml drifted from utoipa ApiDoc (regenerate with CADASTRUM_UPDATE_OPENAPI=1)");
    }
}
