//! PostgreSQL 18 storage layer for Cadastrum.

pub mod cache;
pub mod store;
pub mod testdb;

pub use cache::{CachedActiveSnapshot, CachedArtifact};
pub use store::{
    ActiveSnapshotMeta, ChangeRow, EntityDetail, EntityFilter, HostExportRow, ImportOutcome, ImportSummary, MergeOutcome, SourceCursor, Store, StoreError,
    TargetRow, export_hosts_from_cached, query_targets_from_cached,
};
pub use testdb::TestDb;

mod retention;
pub use retention::{MIN_KEEP_SNAPSHOTS, PruneReport, RetentionPolicy};
