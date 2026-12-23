//! Pure configuration schema, canonical operational entity model, deterministic
//! multi-source reconciliation, and topology graph algorithms for Cadastrum.
//!
//! This crate performs zero network or database I/O so control planes (such as
//! Excubio and Strataplane) and offline CLI tooling (`check-config`, `explain`)
//! can embed it directly.

pub mod classes;
pub mod config;
pub mod graph;
pub mod merge;
pub mod model;
pub mod records;

pub use classes::{CI_CLASSES, DEFAULT_MERGE_KINDS, DEFAULT_PLACEHOLDERS, EDGE_KINDS, IDENTITY_KINDS, builtin_class, class_table};
pub use config::{
    AuthConfig, CadastrumConfig, ConfigError, DatabaseConfig, EnrichmentBundleConfig, EnrichmentFormat, ModelConfig, RetentionConfig, SecretRef, ServerConfig,
    SourceConfig, SourceKind, TargetViewConfig, TlsConfig,
};
pub use graph::{BlastRadius, ProbableCause, SubgraphNode, TopologyGraph, TopologySubgraph};
pub use merge::{
    DriftDiff, EdgeRow, EntityRecordProvenance, EntityRow, GuardError, MaintenanceRow, MergeError, MergedSnapshot, QualityIssue, QualityIssueKind, ServiceRow,
    SnapshotRows, SourceImport, SourceReport, evaluate_import_guards, evaluate_snapshot_guards, maintenance_id, merge, merge_with_prior_refs, qualified,
};
pub use model::{BlastGuards, ReconcileModel};
pub use records::{AliasRecord, EdgeRecord, EntityRecord, EntityServiceRecord, EntityState, Import, MaintenanceRecord, ServiceAliasRecord, ServiceRecord};
