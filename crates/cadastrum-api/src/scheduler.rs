//! Cyclic background source scheduler and on-demand sync orchestrator.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use cadastrum_core::SourceKind;
use cadastrum_sources::fetch_source;
use cadastrum_store::ImportOutcome;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

use crate::metrics::SourceOutcomeLabels;
use crate::{AppState, reconcile_and_publish};

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct SourceSyncResult {
    pub source: String,
    pub kind: String,
    pub status: String,
    pub entities: Option<u64>,
    pub error: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, ToSchema)]
pub struct SyncRunResponse {
    pub sources: Vec<SourceSyncResult>,
    pub reconciled: bool,
    pub snapshot: Option<serde_json::Value>,
}

/// Runs enabled pull connectors (all or one named source) and triggers reconciliation
/// whenever at least one source accepted a new import.
pub async fn run_sync_once(state: &AppState, only_source: Option<&str>) -> Result<SyncRunResponse, String> {
    let mut results = Vec::new();
    let mut any_changed = false;

    for src in state.config.sources.iter().filter(|s| s.enabled && s.kind != SourceKind::Push) {
        if let Some(target) = only_source
            && src.name != target
        {
            continue;
        }
        let start = Instant::now();
        let cursor = state.store.get_cursor(&src.name).await.map_err(|e| e.to_string())?;
        match fetch_source(src, cursor.as_ref().map(|c| c.cursor_value.as_str())).await {
            Ok(out) => {
                let dur = start.elapsed().as_secs_f64();
                state.metrics.source_sync_duration_seconds.get_or_create(&SourceOutcomeLabels { source: src.name.clone(), outcome: "ok".into() }).observe(dur);
                match state.store.record_import(&src.name, src.kind.as_str(), &out.import, &src.guards).await {
                    Ok(ImportOutcome::Accepted { entity_count, .. }) => {
                        state.metrics.source_sync_total.get_or_create(&SourceOutcomeLabels { source: src.name.clone(), outcome: "accepted".into() }).inc();
                        if let Some(next) = out.next_cursor {
                            let _ = state.store.set_cursor(&src.name, &next).await;
                        }
                        any_changed = true;
                        results.push(SourceSyncResult {
                            source: src.name.clone(),
                            kind: src.kind.as_str().into(),
                            status: "accepted".into(),
                            entities: Some(entity_count),
                            error: None,
                        });
                    }
                    Ok(ImportOutcome::Unchanged { .. }) => {
                        state.metrics.source_sync_total.get_or_create(&SourceOutcomeLabels { source: src.name.clone(), outcome: "unchanged".into() }).inc();
                        if let Some(next) = out.next_cursor {
                            let _ = state.store.set_cursor(&src.name, &next).await;
                        }
                        results.push(SourceSyncResult {
                            source: src.name.clone(),
                            kind: src.kind.as_str().into(),
                            status: "unchanged".into(),
                            entities: Some(out.import.entities.len() as u64),
                            error: None,
                        });
                    }
                    Ok(ImportOutcome::Rejected { reason, .. }) => {
                        state.metrics.source_sync_total.get_or_create(&SourceOutcomeLabels { source: src.name.clone(), outcome: "rejected".into() }).inc();
                        results.push(SourceSyncResult {
                            source: src.name.clone(),
                            kind: src.kind.as_str().into(),
                            status: "rejected".into(),
                            entities: None,
                            error: Some(reason),
                        });
                    }
                    Err(e) => {
                        state.metrics.source_sync_total.get_or_create(&SourceOutcomeLabels { source: src.name.clone(), outcome: "error".into() }).inc();
                        results.push(SourceSyncResult {
                            source: src.name.clone(),
                            kind: src.kind.as_str().into(),
                            status: "error".into(),
                            entities: None,
                            error: Some(e.to_string()),
                        });
                    }
                }
            }
            Err(err) => {
                let dur = start.elapsed().as_secs_f64();
                state
                    .metrics
                    .source_sync_duration_seconds
                    .get_or_create(&SourceOutcomeLabels { source: src.name.clone(), outcome: "error".into() })
                    .observe(dur);
                state.metrics.source_sync_total.get_or_create(&SourceOutcomeLabels { source: src.name.clone(), outcome: "error".into() }).inc();
                let msg = err.to_string();
                let _ = state.store.record_failed_import(&src.name, src.kind.as_str(), &msg).await;
                tracing::warn!(source = %src.name, error = %msg, "scheduled source sync failed (last-good import retained)");
                results.push(SourceSyncResult {
                    source: src.name.clone(),
                    kind: src.kind.as_str().into(),
                    status: "failed".into(),
                    entities: None,
                    error: Some(msg),
                });
            }
        }
    }

    let snapshot = if any_changed {
        let merge_out = reconcile_and_publish(state).await?;
        Some(serde_json::to_value(merge_out).map_err(|e| e.to_string())?)
    } else {
        None
    };

    Ok(SyncRunResponse { sources: results, reconciled: any_changed, snapshot })
}

/// Spawns the cyclic background sync task that polls due sources on `sync_poll_seconds`.
pub fn spawn_scheduler(state: AppState) {
    let poll_secs = state.config.server.sync_poll_seconds.max(5);
    let has_pull_sources = state.config.sources.iter().any(|s| s.enabled && s.kind != SourceKind::Push);
    if !has_pull_sources {
        return;
    }
    tokio::spawn(async move {
        let mut last_run: HashMap<String, Instant> = HashMap::new();
        let mut ticker = tokio::time::interval(Duration::from_secs(poll_secs));
        loop {
            ticker.tick().await;
            let now = Instant::now();
            let mut any_changed = false;
            for src in state.config.sources.iter().filter(|s| s.enabled && s.kind != SourceKind::Push) {
                let due = last_run.get(&src.name).is_none_or(|prev| now.duration_since(*prev) >= Duration::from_secs(src.schedule_seconds.max(10)));
                if !due {
                    continue;
                }
                last_run.insert(src.name.clone(), now);
                if let Ok(resp) = run_sync_once(&state, Some(&src.name)).await
                    && resp.reconciled
                {
                    any_changed = true;
                }
            }
            if any_changed {
                tracing::info!("background scheduler activated updated catalog snapshot");
            }
        }
    });
}
