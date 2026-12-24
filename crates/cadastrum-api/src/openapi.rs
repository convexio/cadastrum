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

/// Lifecycle state reported by a source for an entity.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImportEntityStateDto {
    #[default]
    Present,
    Absent,
}

/// One entity observation from a source.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ImportEntityDto {
    /// Source-local unique identifier.
    pub id: String,
    /// Display name.
    pub name: String,
    /// Source-specific or canonical class name.
    #[serde(default)]
    pub class: Option<String>,
    /// Raw source type.
    #[serde(default)]
    pub r#type: Option<String>,
    #[serde(default)]
    pub subtype: Option<String>,
    /// Defaults to `present`; use `absent` for deprovisioned resources.
    #[serde(default)]
    pub state: ImportEntityStateDto,
    /// Owning operational or support group in the source system.
    #[serde(default)]
    pub grp: Option<String>,
    /// Hierarchical organizational coordinates, outermost first.
    #[serde(default)]
    pub org_path: Vec<String>,
    #[serde(default)]
    pub attrs: BTreeMap<String, String>,
    /// Desired specification used for drift detection.
    #[serde(default)]
    pub desired_spec: Option<serde_json::Value>,
    /// Observed state used for drift detection.
    #[serde(default)]
    pub actual_result: Option<serde_json::Value>,
    /// RFC 3339 observation timestamp from the source.
    #[serde(default)]
    pub observed_at: Option<String>,
}

/// Alias attached to an imported entity.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ImportAliasDto {
    pub entity_id: String,
    pub alias: String,
    pub kind: String,
}

/// Directed relationship between two source-local entity IDs.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ImportEdgeDto {
    pub from_id: String,
    pub to_id: String,
    pub kind: String,
    #[serde(default)]
    pub attrs: BTreeMap<String, String>,
}

/// Business or IT service reported by a source.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ImportServiceDto {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub criticality: Option<i32>,
    #[serde(default)]
    pub hours: Option<String>,
    #[serde(default)]
    pub grp: Option<String>,
    #[serde(default)]
    pub itsm_ref: Option<String>,
    #[serde(default)]
    pub parent_id: Option<String>,
    #[serde(default)]
    pub org_path: Vec<String>,
    #[serde(default)]
    pub attrs: BTreeMap<String, String>,
}

/// Alternate name for an imported service.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ImportServiceAliasDto {
    pub service_id: String,
    pub alias: String,
}

/// Association between an imported entity and a service.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ImportEntityServiceDto {
    pub entity_id: String,
    pub service_id: String,
}

/// Maintenance window attached to an entity or service.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ImportMaintenanceDto {
    #[serde(default)]
    pub entity_id: Option<String>,
    #[serde(default)]
    pub service_id: Option<String>,
    /// Microseconds since the UNIX epoch (UTC).
    pub starts_at_micros: i64,
    /// Microseconds since the UNIX epoch (UTC).
    pub ends_at_micros: i64,
    #[serde(default)]
    pub reason: Option<String>,
}

/// Complete normalized import for one push source. Omitted collections default to empty.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct ImportDto {
    #[serde(default)]
    pub entities: Vec<ImportEntityDto>,
    #[serde(default)]
    pub aliases: Vec<ImportAliasDto>,
    #[serde(default)]
    pub edges: Vec<ImportEdgeDto>,
    #[serde(default)]
    pub services: Vec<ImportServiceDto>,
    #[serde(default)]
    pub service_aliases: Vec<ImportServiceAliasDto>,
    #[serde(default)]
    pub entity_services: Vec<ImportEntityServiceDto>,
    #[serde(default)]
    pub maintenance: Vec<ImportMaintenanceDto>,
}

/// Metadata header of a JSON enrichment bundle.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct EnrichmentBundleMetadataDto {
    pub bundle: String,
    pub entry_count: usize,
    pub expires_at: String,
    pub generated_at: String,
    /// Number of the snapshot the bundle was compiled from.
    pub generation: i64,
    pub schema: String,
    /// Sources present in the snapshot the bundle was compiled from.
    pub sources: Vec<String>,
    /// Addresses omitted because more than one entity claims them.
    pub suppressed_ambiguous_ips: usize,
}

/// Entity attributes returned for a matching lookup key.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct EnrichmentEntryDto {
    pub attrs: BTreeMap<String, String>,
    pub class: String,
    pub entity_id: String,
    pub name: String,
    pub org_path: Vec<String>,
    pub owner_group: Option<String>,
    pub services: Vec<String>,
}

/// JSON enrichment bundle.
#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct EnrichmentBundleDto {
    #[serde(rename = "__cadastrum_metadata__")]
    pub metadata: EnrichmentBundleMetadataDto,
    /// Lookup entries keyed by `<ip>`, `<cluster>|<ip>`, `host|<fqdn>`, or `destination|<proto>|<ip>|<port>`.
    pub entries: BTreeMap<String, EnrichmentEntryDto>,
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
        crate::get_metrics,
        crate::get_openapi_json,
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
        crate::post_mcp,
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
        ImportDto,
        ImportEntityDto,
        ImportEntityStateDto,
        ImportAliasDto,
        ImportEdgeDto,
        ImportServiceDto,
        ImportServiceAliasDto,
        ImportEntityServiceDto,
        ImportMaintenanceDto,
        EnrichmentBundleDto,
        EnrichmentBundleMetadataDto,
        EnrichmentEntryDto,
        crate::mcp::JsonRpcRequest,
        crate::mcp::JsonRpcResponse,
        crate::scheduler::SourceSyncResult,
        crate::scheduler::SyncRunResponse,
    ))
)]
pub struct ApiDoc;

pub fn openapi_yaml() -> String {
    yaml_serde::to_string(&ApiDoc::openapi()).expect("serialize OpenAPI YAML")
}

#[cfg(test)]
mod tests {
    use super::*;
    use cadastrum_core::{
        AliasRecord, EdgeRecord, EntityRecord, EntityServiceRecord, EntityState, Import, MaintenanceRecord, ServiceAliasRecord, ServiceRecord,
    };

    /// The documented `ImportDto` must carry every field of the `Import` body the ingest handler deserializes.
    #[test]
    fn import_dto_round_trips_every_import_field() {
        let attrs = BTreeMap::from([("env".to_owned(), "prod".to_owned())]);
        let import = Import {
            entities: vec![EntityRecord {
                class: Some("host".into()),
                r#type: Some("server".into()),
                subtype: Some("virtual".into()),
                state: EntityState::Absent,
                grp: Some("platform".into()),
                org_path: vec!["prod".into(), "billing".into()],
                attrs: attrs.clone(),
                desired_spec: Some(serde_json::json!({ "cpu": 4 })),
                actual_result: Some(serde_json::json!({ "cpu": 2 })),
                observed_at: Some("2026-01-01T00:00:00Z".into()),
                ..EntityRecord::new("h1", "db01.example.internal")
            }],
            aliases: vec![AliasRecord { entity_id: "h1".into(), alias: "db01.example.internal".into(), kind: "fqdn".into() }],
            edges: vec![EdgeRecord { from_id: "h1".into(), to_id: "h2".into(), kind: "runs_on".into(), attrs: attrs.clone() }],
            services: vec![ServiceRecord {
                id: "s1".into(),
                name: "billing".into(),
                criticality: Some(1),
                hours: Some("24x7".into()),
                grp: Some("platform".into()),
                itsm_ref: Some("SVC-1".into()),
                parent_id: Some("s0".into()),
                org_path: vec!["prod".into()],
                attrs,
            }],
            service_aliases: vec![ServiceAliasRecord { service_id: "s1".into(), alias: "billing-api".into() }],
            entity_services: vec![EntityServiceRecord { entity_id: "h1".into(), service_id: "s1".into() }],
            maintenance: vec![MaintenanceRecord {
                entity_id: Some("h1".into()),
                service_id: Some("s1".into()),
                starts_at_micros: 1,
                ends_at_micros: 2,
                reason: Some("patching".into()),
            }],
        };
        let wire = serde_json::to_value(&import).unwrap();
        let documented: ImportDto = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(&documented).unwrap(), wire);
        assert_eq!(serde_json::from_value::<Import>(serde_json::json!({})).unwrap(), Import::default());
        assert!(serde_json::from_value::<ImportDto>(serde_json::json!({})).unwrap().entities.is_empty());
    }
}
