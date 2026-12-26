//! Prometheus OpenMetrics self-observability for Cadastrum.

use prometheus_client::encoding::text::encode;
use prometheus_client::metrics::counter::Counter;
use prometheus_client::metrics::family::Family;
use prometheus_client::metrics::gauge::Gauge;
use prometheus_client::metrics::histogram::{Histogram, exponential_buckets};
use prometheus_client::registry::Registry;

#[derive(Clone, Debug, Hash, PartialEq, Eq, prometheus_client::encoding::EncodeLabelSet)]
pub struct SourceOutcomeLabels {
    pub source: String,
    pub outcome: String,
}

/// What a pruning run removed: `entity_change`, `snapshot` or `snapshot_archive`.
#[derive(Clone, Debug, Hash, PartialEq, Eq, prometheus_client::encoding::EncodeLabelSet)]
pub struct RetentionKindLabels {
    pub kind: String,
}

/// Outcome of a pruning run: `success` or `failure`.
#[derive(Clone, Debug, Hash, PartialEq, Eq, prometheus_client::encoding::EncodeLabelSet)]
pub struct RetentionStatusLabels {
    pub status: String,
}

pub struct Metrics {
    registry: Registry,
    pub imports_total: Family<SourceOutcomeLabels, Counter>,
    pub source_sync_total: Family<SourceOutcomeLabels, Counter>,
    pub source_sync_duration_seconds: Family<SourceOutcomeLabels, Histogram>,
    pub snapshots_activated_total: Counter,
    pub snapshots_rejected_total: Counter,
    pub active_snapshot_number: Gauge,
    pub active_entities: Gauge,
    pub active_drifts: Gauge,
    pub active_quality_issues: Gauge,
    pub retention_pruned_total: Family<RetentionKindLabels, Counter>,
    pub retention_last_run_timestamp_seconds: Family<RetentionStatusLabels, Gauge>,
    pub tls_reloads_total: Counter,
    /// `1` while this replica holds the scheduled-import leader lock, `0` while it stands by.
    pub scheduler_leader: Gauge,
}

impl Default for Metrics {
    fn default() -> Self {
        Self::new()
    }
}

impl Metrics {
    pub fn new() -> Self {
        let mut registry = Registry::default();
        let imports_total = Family::<SourceOutcomeLabels, Counter>::default();
        let source_sync_total = Family::<SourceOutcomeLabels, Counter>::default();
        let source_sync_duration_seconds =
            Family::<SourceOutcomeLabels, Histogram>::new_with_constructor(|| Histogram::new(exponential_buckets(0.05, 2.0, 12)));
        let snapshots_activated_total = Counter::default();
        let snapshots_rejected_total = Counter::default();
        let active_snapshot_number = Gauge::default();
        let active_entities = Gauge::default();
        let active_drifts = Gauge::default();
        let active_quality_issues = Gauge::default();
        let retention_pruned_total = Family::<RetentionKindLabels, Counter>::default();
        let retention_last_run_timestamp_seconds = Family::<RetentionStatusLabels, Gauge>::default();
        let tls_reloads_total = Counter::default();
        let scheduler_leader = Gauge::default();

        registry.register("cadastrum_imports", "Total source imports by outcome", imports_total.clone());
        registry.register("cadastrum_source_sync", "Total scheduled or on-demand pull source syncs by outcome", source_sync_total.clone());
        registry.register(
            "cadastrum_source_sync_duration_seconds",
            "Duration of pull source connector executions in seconds",
            source_sync_duration_seconds.clone(),
        );
        registry.register("cadastrum_snapshots_activated", "Total activated catalog snapshots", snapshots_activated_total.clone());
        registry.register("cadastrum_snapshots_rejected", "Total rejected catalog snapshots", snapshots_rejected_total.clone());
        registry.register("cadastrum_active_snapshot_number", "Active snapshot sequence number", active_snapshot_number.clone());
        registry.register("cadastrum_active_entities", "Total active reconciled entities", active_entities.clone());
        registry.register("cadastrum_active_drifts", "Total desired-vs-actual drift findings", active_drifts.clone());
        registry.register("cadastrum_active_quality_issues", "Total reconciliation data-quality issues", active_quality_issues.clone());
        registry.register("cadastrum_retention_pruned", "Total rows removed by retention pruning by kind", retention_pruned_total.clone());
        registry.register(
            "cadastrum_retention_last_run_timestamp_seconds",
            "Unix time of the most recent retention pruning run by status",
            retention_last_run_timestamp_seconds.clone(),
        );
        registry.register("cadastrum_tls_reloads", "Total live TLS certificate reloads", tls_reloads_total.clone());
        registry.register(
            "cadastrum_scheduler_leader",
            "Whether this replica holds the scheduled-import leader lock (1 leader, 0 standby)",
            scheduler_leader.clone(),
        );

        Self {
            registry,
            imports_total,
            source_sync_total,
            source_sync_duration_seconds,
            snapshots_activated_total,
            snapshots_rejected_total,
            active_snapshot_number,
            active_entities,
            active_drifts,
            active_quality_issues,
            retention_pruned_total,
            retention_last_run_timestamp_seconds,
            tls_reloads_total,
            scheduler_leader,
        }
    }

    pub fn render(&self) -> String {
        let mut buf = String::new();
        let _ = encode(&mut buf, &self.registry);
        buf
    }
}
