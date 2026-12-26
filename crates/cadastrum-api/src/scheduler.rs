//! Cyclic background source scheduler and on-demand sync orchestrator.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use cadastrum_core::{SourceConfig, SourceKind};
use cadastrum_sources::fetch_source;
use cadastrum_store::{ImportOutcome, LeaderElection};
use serde::{Deserialize, Serialize};
use tokio::task::JoinSet;
use utoipa::ToSchema;

use crate::metrics::{Metrics, SourceOutcomeLabels};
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

/// Longest wait for one election round trip, whatever the tick interval.
const ELECTION_TIMEOUT_MAX: Duration = Duration::from_secs(10);

/// Time allowed for one election round trip: half a tick, at most [`ELECTION_TIMEOUT_MAX`].
///
/// A healthy round trip takes milliseconds, so only a stalled lock session hits this bound.
fn election_timeout(period: Duration) -> Duration {
    (period / 2).min(ELECTION_TIMEOUT_MAX)
}

/// Checks or claims leadership within `timeout` and reports a change of role.
///
/// A lock session that does not answer in time may be half-open, so it is
/// dropped rather than awaited: the replica stands by, closing the socket
/// releases the advisory lock, and the next tick starts over with a fresh
/// session. `cadastrum_scheduler_leader` and one log line per transition
/// report which role the replica has.
async fn elect(election: &mut LeaderElection, timeout: Duration, metrics: &Metrics) -> bool {
    let lock_key = election.key();
    let was_leader = election.is_leader();
    let is_leader = match tokio::time::timeout(timeout, election.tick()).await {
        Ok(is_leader) => is_leader,
        Err(_) => {
            election.abandon();
            let timeout_ms = u64::try_from(timeout.as_millis()).unwrap_or(u64::MAX);
            tracing::warn!(lock_key, timeout_ms, "scheduler leader election timed out; dropped the lock session and standing by until the next tick");
            false
        }
    };
    if is_leader != was_leader {
        metrics.scheduler_leader.set(i64::from(is_leader));
        if is_leader {
            tracing::info!(lock_key, leader = true, "scheduler leadership acquired; this replica runs scheduled imports");
        } else {
            tracing::warn!(lock_key, leader = false, "scheduler leadership lost; this replica stands by");
        }
    }
    is_leader
}

/// Runs `cycle` on every tick for as long as this replica holds scheduler leadership.
///
/// Standbys only probe the advisory lock, so leadership gates this task alone
/// and never the HTTP service path. Each election round trip is bounded by
/// `election_timeout`, see [`elect`].
pub(crate) async fn run_leader_gated<F, Fut>(mut election: LeaderElection, period: Duration, election_timeout: Duration, metrics: Arc<Metrics>, mut cycle: F)
where
    F: FnMut() -> Fut,
    Fut: Future<Output = ()>,
{
    let mut ticker = tokio::time::interval(period);
    loop {
        ticker.tick().await;
        if elect(&mut election, election_timeout, &metrics).await {
            cycle().await;
        }
    }
}

/// Spawns the cyclic background sync task. On every `sync_poll_seconds` tick the
/// replica holding the PostgreSQL advisory leader lock polls all due sources
/// concurrently and reconciles once when any source changed. Other replicas stand by.
pub fn spawn_scheduler(state: AppState) {
    let poll_secs = state.config.server.sync_poll_seconds.max(5);
    crate::retention::spawn_pruner(state.clone());
    let has_pull_sources = state.config.sources.iter().any(|s| s.enabled && s.kind != SourceKind::Push);
    if !has_pull_sources {
        return;
    }
    let election = LeaderElection::for_scheduler(state.store.pool().clone());
    let metrics = Arc::clone(&state.metrics);
    let mut last_run: HashMap<String, Instant> = HashMap::new();
    let period = Duration::from_secs(poll_secs);
    tokio::spawn(run_leader_gated(election, period, election_timeout(period), metrics, move || {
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
        for src in &due_sources {
            last_run.insert(src.name.clone(), now);
        }
        let state = state.clone();
        async move {
            if due_sources.is_empty() {
                return;
            }
            if let Ok(resp) = run_sync_batch(&state, due_sources).await
                && resp.reconciled
            {
                tracing::info!("background scheduler activated updated catalog snapshot");
            }
        }
    }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use cadastrum_core::{AuthConfig, CadastrumConfig, DatabaseConfig, SecretRef};
    use cadastrum_store::{Store, TestDb};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::tcp::{OwnedReadHalf, OwnedWriteHalf};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::task::JoinHandle;
    use tower::ServiceExt;

    use crate::auth::AuthState;

    const TICK: Duration = Duration::from_millis(40);
    const DEADLINE: Duration = Duration::from_secs(20);

    /// Counts cycles running at the same moment across all replicas.
    #[derive(Default)]
    struct CycleProbe {
        running: AtomicUsize,
        overlaps: AtomicUsize,
    }

    struct Running<'a>(&'a CycleProbe);

    impl Drop for Running<'_> {
        fn drop(&mut self) {
            self.0.running.fetch_sub(1, Ordering::SeqCst);
        }
    }

    struct Replica {
        cycles: Arc<AtomicUsize>,
        metrics: Arc<Metrics>,
        task: JoinHandle<()>,
    }

    impl Replica {
        fn cycles(&self) -> usize {
            self.cycles.load(Ordering::SeqCst)
        }
    }

    /// One replica's scheduler loop. Each cycle outlasts a tick so overlapping replicas would be caught.
    async fn spawn_replica(db: &TestDb, probe: &Arc<CycleProbe>) -> Replica {
        let store = Store::connect(db.url(), 2).await.unwrap();
        let cycles = Arc::new(AtomicUsize::new(0));
        let metrics = Arc::new(Metrics::new());
        let (counter, probe) = (Arc::clone(&cycles), Arc::clone(probe));
        let task = tokio::spawn(run_leader_gated(LeaderElection::for_scheduler(store.pool().clone()), TICK, DEADLINE, Arc::clone(&metrics), move || {
            let (counter, probe) = (Arc::clone(&counter), Arc::clone(&probe));
            async move {
                if probe.running.fetch_add(1, Ordering::SeqCst) > 0 {
                    probe.overlaps.fetch_add(1, Ordering::SeqCst);
                }
                let _running = Running(&probe);
                tokio::time::sleep(TICK * 2).await;
                counter.fetch_add(1, Ordering::SeqCst);
            }
        }));
        Replica { cycles, metrics, task }
    }

    async fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
        let start = Instant::now();
        while !done() {
            assert!(start.elapsed() < DEADLINE, "timed out waiting until {what}");
            tokio::time::sleep(TICK / 4).await;
        }
    }

    #[tokio::test]
    async fn scheduled_cycles_run_on_one_replica_and_fail_over_when_the_leader_dies() {
        let db = TestDb::create().await;
        let probe = Arc::new(CycleProbe::default());
        let a = spawn_replica(&db, &probe).await;
        let b = spawn_replica(&db, &probe).await;

        wait_until("six scheduled cycles ran", || a.cycles() + b.cycles() >= 6).await;
        assert_eq!(probe.overlaps.load(Ordering::SeqCst), 0, "two replicas ran a scheduled cycle at the same time");
        let (leader, standby) = if a.cycles() > 0 { (a, b) } else { (b, a) };
        assert_eq!(standby.cycles(), 0, "the standby must not run scheduled cycles");
        assert_eq!(leader.metrics.scheduler_leader.get(), 1);
        assert_eq!(standby.metrics.scheduler_leader.get(), 0);

        // The leader replica dies: its task and its lock connection go away.
        leader.task.abort();
        let ran_before_death = leader.cycles.load(Ordering::SeqCst);
        let _ = leader.task.await;

        wait_until("the standby runs scheduled cycles", || standby.cycles() >= 2).await;
        assert_eq!(standby.metrics.scheduler_leader.get(), 1);
        assert_eq!(leader.cycles.load(Ordering::SeqCst), ran_before_death, "a dead leader runs no further cycles");
        assert_eq!(probe.overlaps.load(Ordering::SeqCst), 0);
        standby.task.abort();
    }

    /// Copies bytes one way. While `stalled` is set it holds them back and keeps both sockets open.
    async fn relay(mut from: OwnedReadHalf, mut to: OwnedWriteHalf, stalled: Arc<AtomicBool>) {
        let mut buf = [0u8; 8192];
        while let Ok(n) = from.read(&mut buf).await {
            if n == 0 {
                break;
            }
            while stalled.load(Ordering::SeqCst) {
                tokio::time::sleep(TICK / 4).await;
            }
            if to.write_all(&buf[..n]).await.is_err() {
                break;
            }
        }
    }

    /// Starts a TCP relay in front of the test database and returns the database URL through it.
    ///
    /// Setting `stalled` makes every relayed connection behave like a half-open one:
    /// nothing gets through and neither side sees the other close.
    async fn stallable_relay_url(db_url: &str, stalled: &Arc<AtomicBool>) -> String {
        let (credentials, rest) = db_url.rsplit_once('@').expect("test database URL with credentials");
        let (upstream, database) = rest.split_once('/').expect("test database URL with a database name");
        let upstream = if upstream.contains(':') { upstream.to_owned() } else { format!("{upstream}:5432") };
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let relay_addr = listener.local_addr().unwrap();
        let stalled = Arc::clone(stalled);
        tokio::spawn(async move {
            while let Ok((client, _)) = listener.accept().await {
                let (client_read, client_write) = client.into_split();
                let (server_read, server_write) = TcpStream::connect(&upstream).await.unwrap().into_split();
                tokio::spawn(relay(client_read, server_write, Arc::clone(&stalled)));
                tokio::spawn(relay(server_read, client_write, Arc::clone(&stalled)));
            }
        });
        format!("{credentials}@{relay_addr}/{database}")
    }

    #[tokio::test]
    async fn stalled_lock_session_is_dropped_and_the_leader_stands_by() {
        let db = TestDb::create().await;
        let stalled = Arc::new(AtomicBool::new(false));
        let relay_url = stallable_relay_url(db.url(), &stalled).await;
        let metrics = Metrics::new();
        let mut leader = LeaderElection::for_scheduler(Store::connect(&relay_url, 2).await.unwrap().pool().clone());
        let mut standby = LeaderElection::for_scheduler(Store::connect(db.url(), 2).await.unwrap().pool().clone());
        assert!(elect(&mut leader, DEADLINE, &metrics).await);
        assert_eq!(metrics.scheduler_leader.get(), 1);

        // The leader's lock connection goes half-open: its election check gets no answer.
        stalled.store(true, Ordering::SeqCst);
        let started = Instant::now();
        assert!(!elect(&mut leader, TICK * 5, &metrics).await, "an unanswered election check must not confirm leadership");
        assert!(started.elapsed() < DEADLINE, "the election check must give up at its timeout");
        assert!(!leader.is_leader());
        assert_eq!(metrics.scheduler_leader.get(), 0, "a leader that cannot confirm its lock must not report leadership");
        assert!(!elect(&mut leader, TICK * 5, &metrics).await, "the next tick retries and stands by while PostgreSQL stays unreachable");

        // PostgreSQL has not seen the close yet, so the lock is still held.
        assert!(!standby.tick().await);

        // Once the close reaches PostgreSQL the session ends and another replica takes over.
        stalled.store(false, Ordering::SeqCst);
        let started = Instant::now();
        while !standby.tick().await {
            assert!(started.elapsed() < DEADLINE, "the dropped lock session still holds the lock");
            tokio::time::sleep(TICK / 4).await;
        }
        assert!(!elect(&mut leader, DEADLINE, &metrics).await, "the former leader reconnects as a standby");
        assert_eq!(metrics.scheduler_leader.get(), 0);
    }

    #[test]
    fn election_timeout_stays_well_below_the_tick_interval() {
        assert_eq!(election_timeout(Duration::from_secs(5)), Duration::from_millis(2500));
        assert_eq!(election_timeout(Duration::from_secs(30)), ELECTION_TIMEOUT_MAX);
        assert_eq!(election_timeout(Duration::from_secs(3600)), ELECTION_TIMEOUT_MAX);
    }

    #[tokio::test]
    async fn standby_replica_keeps_serving_read_endpoints() {
        let db = TestDb::create().await;
        let store = Store::connect(db.url(), 4).await.unwrap();
        store.migrate().await.unwrap();

        // Another replica already leads.
        let mut leader = LeaderElection::for_scheduler(Store::connect(db.url(), 2).await.unwrap().pool().clone());
        assert!(leader.tick().await);

        let cfg = CadastrumConfig {
            server: Default::default(),
            database: DatabaseConfig { url: SecretRef(db.url().to_owned()), max_connections: 4 },
            auth: AuthConfig { allow_anonymous_read: true, ..Default::default() },
            model: Default::default(),
            retention: Default::default(),
            sources: vec![],
            enrichment: vec![],
            target_views: vec![],
        };
        let state = AppState { auth: AuthState::from_config(&cfg.auth).unwrap(), config: Arc::new(cfg), store, metrics: Arc::new(Metrics::new()) };

        let cycles = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&cycles);
        let election = LeaderElection::for_scheduler(state.store.pool().clone());
        let scheduler = tokio::spawn(run_leader_gated(election, TICK, DEADLINE, Arc::clone(&state.metrics), move || {
            counter.fetch_add(1, Ordering::SeqCst);
            std::future::ready(())
        }));
        tokio::time::sleep(TICK * 8).await;

        let app = crate::router(state.clone());
        for path in ["/healthz", "/readyz", "/metrics", "/api/v1/snapshots", "/api/v1/entities", "/api/v1/openapi.json", "/"] {
            let r = app.clone().oneshot(Request::get(path).body(Body::empty()).unwrap()).await.unwrap();
            assert_eq!(r.status(), StatusCode::OK, "standby must serve GET {path}");
        }
        let mcp =
            Request::post("/mcp").header("content-type", "application/json").body(Body::from(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#)).unwrap();
        assert_eq!(app.clone().oneshot(mcp).await.unwrap().status(), StatusCode::OK);

        assert_eq!(cycles.load(Ordering::SeqCst), 0, "a standby must not run scheduled cycles");
        assert!(state.metrics.render().contains("cadastrum_scheduler_leader 0"));
        scheduler.abort();
    }
}
