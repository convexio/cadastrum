//! Scheduled retention pruning and its Prometheus bookkeeping.

use std::time::{SystemTime, UNIX_EPOCH};

use cadastrum_store::{PruneReport, RetentionPolicy, StoreError};
use tokio::time::MissedTickBehavior;

use crate::AppState;
use crate::metrics::{RetentionKindLabels, RetentionStatusLabels};

/// Prunes history per `[retention]` and records the outcome in `cadastrum_retention_*`.
pub async fn prune_and_record(state: &AppState) -> Result<PruneReport, StoreError> {
    let result = state.store.prune_history(&RetentionPolicy::from(&state.config.retention), false).await;
    let metrics = &state.metrics;
    if let Ok(report) = &result {
        for (kind, rows) in [("entity_change", report.entity_changes), ("snapshot", report.snapshots), ("snapshot_archive", report.snapshot_archives)] {
            metrics.retention_pruned_total.get_or_create(&RetentionKindLabels { kind: kind.into() }).inc_by(rows);
        }
    }
    let status = if result.is_ok() { "success" } else { "failure" };
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since_epoch| since_epoch.as_secs());
    metrics.retention_last_run_timestamp_seconds.get_or_create(&RetentionStatusLabels { status: status.into() }).set(now.cast_signed());
    result
}

/// Spawns the pruning loop when `[retention].enabled` is set. The first run starts at once,
/// later runs follow every `prune_interval`.
pub(crate) fn spawn_pruner(state: AppState) {
    let retention = &state.config.retention;
    if !retention.enabled {
        return;
    }
    let mut ticker = tokio::time::interval(retention.prune_interval);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    tokio::spawn(async move {
        loop {
            ticker.tick().await;
            match prune_and_record(&state).await {
                Ok(report) => tracing::info!(
                    entity_changes = report.entity_changes,
                    snapshots = report.snapshots,
                    snapshot_archives = report.snapshot_archives,
                    "scheduled retention pruning finished"
                ),
                Err(error) => tracing::warn!(%error, "scheduled retention pruning failed; retrying on the next interval"),
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use cadastrum_core::{CadastrumConfig, DatabaseConfig, RetentionConfig, SecretRef};
    use cadastrum_store::{Store, TestDb};

    use super::*;
    use crate::auth::AuthState;
    use crate::metrics::Metrics;

    async fn state_with_retention(db: &TestDb, enabled: bool) -> AppState {
        let store = Store::connect(db.url(), 4).await.unwrap();
        store.migrate().await.unwrap();
        let cfg = CadastrumConfig {
            server: Default::default(),
            database: DatabaseConfig { url: SecretRef(db.url().to_owned()), max_connections: 4 },
            auth: Default::default(),
            model: Default::default(),
            retention: RetentionConfig { enabled, ..Default::default() },
            sources: vec![],
            enrichment: vec![],
            target_views: vec![],
        };
        AppState { auth: AuthState::from_config(&cfg.auth).unwrap(), config: Arc::new(cfg), store, metrics: Arc::new(Metrics::new()) }
    }

    fn last_run(state: &AppState, status: &str) -> i64 {
        state.metrics.retention_last_run_timestamp_seconds.get_or_create(&RetentionStatusLabels { status: status.into() }).get()
    }

    #[tokio::test]
    async fn scheduled_pruning_is_opt_in_and_reports_runs_in_metrics() {
        let db = TestDb::create().await;
        let disabled = state_with_retention(&db, false).await;
        db.execute(
            "INSERT INTO cadastrum.entity_change (snapshot_number, entity_id, change_kind, changed_at) \
             SELECT 1, 'cmdb/srv-' || n, 'updated', now() - interval '91 days' FROM generate_series(1, 3) AS n",
        )
        .await;

        // Disabled (the default): the scheduler prunes nothing.
        crate::scheduler::spawn_scheduler(disabled.clone());
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(disabled.store.list_changes(10).await.unwrap().len(), 3);
        assert_eq!(last_run(&disabled, "success"), 0);

        // Enabled: the scheduler prunes at startup, even with no pull source configured.
        let enabled = state_with_retention(&db, true).await;
        crate::scheduler::spawn_scheduler(enabled.clone());
        for _ in 0..400 {
            if last_run(&enabled, "success") > 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(last_run(&enabled, "success") > 1_700_000_000, "the scheduler did not record a successful pruning run");
        assert!(enabled.store.list_changes(10).await.unwrap().is_empty());
        let pruned_changes = r#"cadastrum_retention_pruned_total{kind="entity_change"} 3"#;
        assert!(enabled.metrics.render().contains(pruned_changes), "{}", enabled.metrics.render());

        // A failed run stamps the failure series and leaves the counters alone.
        enabled.store.pool().close().await;
        assert!(prune_and_record(&enabled).await.is_err());
        assert!(last_run(&enabled, "failure") > 1_700_000_000);
        assert!(enabled.metrics.render().contains(pruned_changes));
    }
}
