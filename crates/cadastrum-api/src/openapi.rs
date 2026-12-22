//! OpenAPI 3.1 contract generated with `utoipa`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use utoipa::openapi::security::{HttpAuthScheme, HttpBuilder, SecurityScheme};
use utoipa::{Modify, OpenApi, ToSchema};

pub struct SecurityAddon;

impl Modify for SecurityAddon {
    fn modify(&self, openapi: &mut utoipa::openapi::OpenApi) {
        if let Some(components) = openapi.components.as_mut() {
            components.add_security_scheme(
                "bearerAuth",
                SecurityScheme::Http(
                    HttpBuilder::new()
                        .scheme(HttpAuthScheme::Bearer)
                        .bearer_format("opaque")
                        .description(Some("Scoped bearer token (`reader`, `ingester`, or `admin`)"))
                        .build(),
                ),
            );
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ProblemDetails {
    pub title: String,
    pub status: u16,
    pub detail: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct HealthResponse {
    pub status: String,
    pub version: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ActiveSnapshotDto {
    pub id: String,
    pub number: i64,
    pub activated_at: String,
    pub counts: serde_json::Value,
    pub changes: serde_json::Value,
    pub report: Option<serde_json::Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct SnapshotSummaryDto {
    pub id: String,
    pub number: i64,
    pub state: String,
    pub activated_at: Option<String>,
    pub counts: serde_json::Value,
    pub changes: serde_json::Value,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct EntityDiffEntryDto {
    pub entity_id: String,
    pub name: String,
    pub class: String,
    pub changed_fields: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct SnapshotDiffDto {
    pub from_number: i64,
    pub to_number: i64,
    pub added: Vec<EntityDiffEntryDto>,
    pub removed: Vec<EntityDiffEntryDto>,
    pub updated: Vec<EntityDiffEntryDto>,
    pub drift_delta: i64,
    pub quality_delta: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct EntityDto {
    pub id: String,
    pub name: String,
    pub class: String,
    pub source_type: Option<String>,
    pub subtype: Option<String>,
    pub state: String,
    pub owner_group: Option<String>,
    pub owner_group_source: Option<String>,
    pub org_path: Vec<String>,
    pub attrs: BTreeMap<String, String>,
    pub provenance: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct EntityListResponse {
    pub total: i64,
    pub items: Vec<EntityDto>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct AliasDto {
    pub alias: String,
    pub kind: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct EdgeDto {
    pub from_id: String,
    pub to_id: String,
    pub kind: String,
    pub source: String,
    pub attrs: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ProvenanceRecordDto {
    pub source: String,
    pub source_ref: String,
    pub entity_id: String,
    pub desired_spec: Option<serde_json::Value>,
    pub actual_result: Option<serde_json::Value>,
    pub observed_at: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct DriftDto {
    pub entity_id: String,
    pub source: String,
    pub source_ref: String,
    pub field_path: String,
    pub desired: serde_json::Value,
    pub actual: serde_json::Value,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct EntityDetailResponse {
    pub entity: EntityDto,
    pub aliases: Vec<AliasDto>,
    pub records: Vec<ProvenanceRecordDto>,
    pub outbound_edges: Vec<EdgeDto>,
    pub inbound_edges: Vec<EdgeDto>,
    pub services: Vec<String>,
    pub drifts: Vec<DriftDto>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ServiceDto {
    pub id: String,
    pub name: String,
    pub criticality: Option<i32>,
    pub hours: Option<String>,
    pub owner_group: Option<String>,
    pub owner_group_source: Option<String>,
    pub itsm_ref: Option<String>,
    pub parent_id: Option<String>,
    pub org_path: Vec<String>,
    pub attrs: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct QualityIssueDto {
    pub source: String,
    pub kind: String,
    pub entity_id: Option<String>,
    pub detail: serde_json::Value,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ChangeDto {
    pub id: i64,
    pub snapshot_number: i64,
    pub entity_id: String,
    pub change_kind: String,
    pub old_state: Option<String>,
    pub new_state: Option<String>,
    pub diff: serde_json::Value,
    pub changed_at: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ImportSummaryDto {
    pub id: String,
    pub source: String,
    pub source_kind: String,
    pub state: String,
    pub counts: serde_json::Value,
    pub report: Option<serde_json::Value>,
    pub started_at: String,
    pub finished_at: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct BlastRadiusDto {
    pub root_entity_id: String,
    pub affected_entities: Vec<String>,
    pub affected_services: Vec<String>,
    pub affected_org_paths: Vec<Vec<String>>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct SubgraphNodeDto {
    pub id: String,
    pub name: String,
    pub class: String,
    pub state: String,
    pub owner_group: Option<String>,
    pub org_path: Vec<String>,
    pub hop: i32,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct SubgraphDto {
    pub root_entity_id: String,
    pub depth: usize,
    pub nodes: Vec<SubgraphNodeDto>,
    pub edges: Vec<EdgeDto>,
    pub truncated: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ProbableCausesRequest {
    pub entity_ids: Vec<String>,
    pub max_depth: Option<usize>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ProbableCauseDto {
    pub entity_id: String,
    pub covered_entities: usize,
    pub max_distance: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct HostExportDto {
    pub key: String,
    pub entity_id: String,
    pub name: String,
    pub fqdn: Option<String>,
    pub ip: Option<String>,
    pub class: String,
    pub owner_group: Option<String>,
    pub org_path: Vec<String>,
    pub labels: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct TargetDto {
    pub key: String,
    pub address: String,
    pub name: String,
    pub entity_id: String,
    pub attrs: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct IngestResponse {
    pub import: serde_json::Value,
    pub merge: serde_json::Value,
}

#[derive(OpenApi)]
#[openapi(
    info(title = "Cadastrum API", version = "0.1.0", description = "Read-only operational entity and enrichment catalog API.", license(name = "Apache-2.0")),
    servers((url = "https://cadastrum.example.internal", description = "Cadastrum API server")),
    modifiers(&SecurityAddon),
    security(("bearerAuth" = [])),
    paths(
        crate::healthz,
        crate::readyz,
        crate::get_active_snapshot,
        crate::list_snapshots,
        crate::diff_snapshots,
        crate::export_hosts,
        crate::export_excubio_snapshot,
        crate::list_entities,
        crate::get_entity,
        crate::get_entity_blast_radius,
        crate::get_entity_subgraph,
        crate::post_probable_causes,
        crate::list_services,
        crate::get_targets,
        crate::get_enrichment_bundle,
        crate::list_drifts,
        crate::list_quality,
        crate::list_changes,
        crate::list_imports,
        crate::ingest_source,
        crate::admin_reconcile,
        crate::admin_sync,
        crate::admin_prune,
    ),
    components(schemas(
        ProblemDetails,
        HealthResponse,
        ActiveSnapshotDto,
        SnapshotSummaryDto,
        EntityDiffEntryDto,
        SnapshotDiffDto,
        EntityDto,
        EntityListResponse,
        AliasDto,
        EdgeDto,
        ProvenanceRecordDto,
        DriftDto,
        EntityDetailResponse,
        ServiceDto,
        QualityIssueDto,
        ChangeDto,
        ImportSummaryDto,
        BlastRadiusDto,
        SubgraphNodeDto,
        SubgraphDto,
        ProbableCausesRequest,
        ProbableCauseDto,
        HostExportDto,
        TargetDto,
        IngestResponse,
        crate::scheduler::SourceSyncResult,
        crate::scheduler::SyncRunResponse,
    ))
)]
pub struct ApiDoc;

pub fn openapi_yaml() -> String {
    yaml_serde::to_string(&ApiDoc::openapi()).expect("serialize OpenAPI YAML")
}
