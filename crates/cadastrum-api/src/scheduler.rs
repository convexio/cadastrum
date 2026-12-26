//! Cyclic background source scheduler and on-demand sync orchestrator.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use cadastrum_core::{SourceConfig, SourceKind};
use cadastrum_sources::fetch_source;
use cadastrum_store::ImportOutcome;
use serde::{Deserialize, Serialize};
use tokio::task::JoinSet;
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

async fn sync_single_source(state: AppState, src: SourceConfig) -> (SourceSyncResult, bool) {
    let start = Instant::now();
    let cursor = match state.store.get_cursor(&src.name).await {
        Ok(c) => c,
        Err(e) => {
            return (
                SourceSyncResult { source: src.name, kind: src.kind.as_str().into(), status: "error".into(), entities: None, error: Some(e.to_string()) },
                false,
            );
        }
    };
    match fetch_source(&src, cursor.as_ref().map(|c| c.cursor_value.as_str())).await {
        Ok(out) => {
            let dur = start.elapsed().as_secs_f64();
            state.metrics.source_sync_duration_seconds.get_or_create(&SourceOutcomeLabels { source: src.name.clone(), outcome: "ok".into() }).observe(dur);
            match state.store.record_import(&src.name, src.kind.as_str(), &out.import, &src.guards).await {
                Ok(ImportOutcome::Accepted { entity_count, .. }) => {
                    state.metrics.source_sync_total.get_or_create(&SourceOutcomeLabels { source: src.name.clone(), outcome: "accepted".into() }).inc();
                    if let Some(next) = out.next_cursor {
                        let _ = state.store.set_cursor(&src.name, &next).await;
                    }
                    (
                        SourceSyncResult {
                            source: src.name,
                            kind: src.kind.as_str().into(),
                            status: "accepted".into(),
                            entities: Some(entity_count),
                            error: None,
                        },
                        true,
                    )
                }
                Ok(ImportOutcome::Unchanged { .. }) => {
                    state.metrics.source_sync_total.get_or_create(&SourceOutcomeLabels { source: src.name.clone(), outcome: "unchanged".into() }).inc();
                    if let Some(next) = out.next_cursor {
                        let _ = state.store.set_cursor(&src.name, &next).await;
                    }
                    (
                        SourceSyncResult {
                            source: src.name,
                            kind: src.kind.as_str().into(),
                            status: "unchanged".into(),
                            entities: Some(out.import.entities.len() as u64),
                            error: None,
                        },
                        false,
                    )
                }
                Ok(ImportOutcome::Rejected { reason, .. }) => {
                    state.metrics.source_sync_total.get_or_create(&SourceOutcomeLabels { source: src.name.clone(), outcome: "rejected".into() }).inc();
                    (
                        SourceSyncResult { source: src.name, kind: src.kind.as_str().into(), status: "rejected".into(), entities: None, error: Some(reason) },
                        false,
                    )
                }
                Err(e) => {
                    state.metrics.source_sync_total.get_or_create(&SourceOutcomeLabels { source: src.name.clone(), outcome: "error".into() }).inc();
                    (
                        SourceSyncResult {
                            source: src.name,
                            kind: src.kind.as_str().into(),
                            status: "error".into(),
                            entities: None,
                            error: Some(e.to_string()),
                        },
                        false,
                    )
                }
            }
        }
        Err(err) => {
            let dur = start.elapsed().as_secs_f64();
            state.metrics.source_sync_duration_seconds.get_or_create(&SourceOutcomeLabels { source: src.name.clone(), outcome: "error".into() }).observe(dur);
            state.metrics.source_sync_total.get_or_create(&SourceOutcomeLabels { source: src.name.clone(), outcome: "error".into() }).inc();
            let msg = err.to_string();
            let _ = state.store.record_failed_import(&src.name, src.kind.as_str(), &msg).await;
            tracing::warn!(source = %src.name, error = %msg, "scheduled source sync failed (last-good import retained)");
            (SourceSyncResult { source: src.name, kind: src.kind.as_str().into(), status: "failed".into(), entities: None, error: Some(msg) }, false)
        }
    }
}

async fn run_sync_batch(state: &AppState, targets: Vec<SourceConfig>) -> Result<SyncRunResponse, String> {
    let mut results = Vec::with_capacity(targets.len());
    let mut any_changed = false;

    if targets.len() <= 1 {
        for src in targets {
            let (res, changed) = sync_single_source(state.clone(), src).await;
            any_changed |= changed;
            results.push(res);
        }
    } else {
        let mut set = JoinSet::new();
        for (idx, src) in targets.into_iter().enumerate() {
            let st = state.clone();
            set.spawn(async move { (idx, sync_single_source(st, src).await) });
        }
        let mut indexed = Vec::new();
        while let Some(joined) = set.join_next().await {
            if let Ok((idx, (res, changed))) = joined {
                any_changed |= changed;
                indexed.push((idx, res));
            }
        }
        indexed.sort_by_key(|(idx, _)| *idx);
        results.extend(indexed.into_iter().map(|(_, res)| res));
    }

    let snapshot = if any_changed {
        let merge_out = reconcile_and_publish(state).await?;
        Some(serde_json::to_value(merge_out).map_err(|e| e.to_string())?)
    } else {
        None
    };

    Ok(SyncRunResponse { sources: results, reconciled: any_changed, snapshot })
}

/// Runs enabled pull connectors concurrently (all or one named source) and triggers
/// a single reconciliation whenever at least one source accepted a new import.
pub async fn run_sync_once(state: &AppState, only_source: Option<&str>) -> Result<SyncRunResponse, String> {
    let targets: Vec<SourceConfig> =
        state.config.sources.iter().filter(|s| s.enabled && s.kind != SourceKind::Push && only_source.is_none_or(|t| s.name == t)).cloned().collect();
    run_sync_batch(state, targets).await
}

/// Spawns the cyclic background sync task that polls all due sources concurrently on
/// `sync_poll_seconds` and reconciles once per tick when any source changed.
pub fn spawn_scheduler(state: AppState) {
    let poll_secs = state.config.server.sync_poll_seconds.max(5);
    crate::retention::spawn_pruner(state.clone());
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
            let due_sources: Vec<SourceConfig> = state
                .config
                .sources
                .iter()
                .filter(|s| {
                    s.enabled
                        && s.kind != SourceKind::Push
                        && last_run.get(&s.name).is_none_or(|prev| now.duration_since(*prev) >= Duration::from_secs(s.schedule_seconds.max(10)))
                })
                .cloned()
                .collect();
            if due_sources.is_empty() {
                continue;
            }
            for src in &due_sources {
                last_run.insert(src.name.clone(), now);
            }
            if let Ok(resp) = run_sync_batch(&state, due_sources).await
                && resp.reconciled
            {
                tracing::info!("background scheduler activated updated catalog snapshot");
            }
        }
    });
}
