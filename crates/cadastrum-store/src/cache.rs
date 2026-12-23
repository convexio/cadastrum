//! Lock-free in-memory cache for the active reconciled catalog snapshot, its
//! lazily built topology/lookup indexes, and per-snapshot serialized artifacts.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock, RwLock};

use arc_swap::ArcSwapOption;
use bytes::Bytes;
use cadastrum_core::{EdgeRow, MergedSnapshot, TopologyGraph};
use tokio::sync::Mutex;

use crate::store::ActiveSnapshotMeta;

/// Cached pre-serialized response payload + ETag bound to a specific snapshot.
#[derive(Clone, Debug)]
pub struct CachedArtifact {
    pub etag: String,
    pub content_type: String,
    pub sha256: Option<String>,
    pub bytes: Bytes,
}

/// Immutable active snapshot + lazily constructed read indexes and memoized exports.
///
/// Dropping this struct when a newer snapshot activates automatically releases
/// all derived graphs, indexes, and compiled HTTP/enrichment payloads.
pub struct CachedActiveSnapshot {
    pub meta: ActiveSnapshotMeta,
    pub snapshot: Arc<MergedSnapshot>,
    graph: OnceLock<Arc<TopologyGraph>>,
    ip_index: OnceLock<HashMap<String, Vec<String>>>,
    edges_by_from: OnceLock<HashMap<String, Vec<EdgeRow>>>,
    primary_aliases: OnceLock<(HashMap<String, String>, HashMap<String, String>)>,
    artifacts: RwLock<HashMap<(String, String), Arc<CachedArtifact>>>,
}

impl CachedActiveSnapshot {
    pub fn new(meta: ActiveSnapshotMeta, snapshot: Arc<MergedSnapshot>) -> Self {
        Self {
            meta,
            snapshot,
            graph: OnceLock::new(),
            ip_index: OnceLock::new(),
            edges_by_from: OnceLock::new(),
            primary_aliases: OnceLock::new(),
            artifacts: RwLock::new(HashMap::new()),
        }
    }

    /// Returns the lazily built [`TopologyGraph`] for this snapshot.
    pub fn graph(&self) -> &Arc<TopologyGraph> {
        self.graph.get_or_init(|| Arc::new(TopologyGraph::from_snapshot(&self.snapshot.rows)))
    }

    /// Returns a lazily built `lowercased_ip -> Vec<entity_id>` index.
    pub fn ip_index(&self) -> &HashMap<String, Vec<String>> {
        self.ip_index.get_or_init(|| {
            let mut idx: HashMap<String, Vec<String>> = HashMap::new();
            for ((alias, eid), kind) in &self.snapshot.rows.aliases {
                if kind == "ip" {
                    idx.entry(alias.to_ascii_lowercase()).or_default().push(eid.clone());
                }
            }
            idx
        })
    }

    /// Returns a lazily built `from_id -> Vec<EdgeRow>` adjacency map (preserving sorted edge order).
    pub fn edges_by_from(&self) -> &HashMap<String, Vec<EdgeRow>> {
        self.edges_by_from.get_or_init(|| {
            let mut map: HashMap<String, Vec<EdgeRow>> = HashMap::with_capacity(self.snapshot.rows.edges.len());
            for edge in &self.snapshot.rows.edges {
                map.entry(edge.from_id.clone()).or_default().push(edge.clone());
            }
            map
        })
    }

    /// Returns lazily built `(entity_id -> first_fqdn, entity_id -> first_ip)` maps.
    pub fn primary_aliases(&self) -> &(HashMap<String, String>, HashMap<String, String>) {
        self.primary_aliases.get_or_init(|| {
            let mut fqdns: HashMap<String, String> = HashMap::new();
            let mut ips: HashMap<String, String> = HashMap::new();
            for ((alias, eid), kind) in &self.snapshot.rows.aliases {
                if kind == "fqdn" {
                    fqdns.entry(eid.clone()).or_insert_with(|| alias.clone());
                } else if kind == "ip" {
                    ips.entry(eid.clone()).or_insert_with(|| alias.clone());
                }
            }
            (fqdns, ips)
        })
    }

    /// Looks up a previously memoized artifact for `(namespace, key)`.
    pub fn get_artifact(&self, namespace: &str, key: &str) -> Option<Arc<CachedArtifact>> {
        let guard = self.artifacts.read().ok()?;
        guard.get(&(namespace.to_owned(), key.to_owned())).cloned()
    }

    /// Memoizes an artifact under `(namespace, key)` for the lifetime of this snapshot.
    pub fn insert_artifact(&self, namespace: &str, key: &str, artifact: Arc<CachedArtifact>) {
        if let Ok(mut guard) = self.artifacts.write() {
            guard.insert((namespace.to_owned(), key.to_owned()), artifact);
        }
    }

    /// Returns an existing memoized artifact or computes and stores it once.
    pub fn get_or_try_artifact<E, F>(&self, namespace: &str, key: &str, build: F) -> Result<Arc<CachedArtifact>, E>
    where
        F: FnOnce() -> Result<CachedArtifact, E>,
    {
        if let Some(existing) = self.get_artifact(namespace, key) {
            return Ok(existing);
        }
        let built = Arc::new(build()?);
        self.insert_artifact(namespace, key, Arc::clone(&built));
        Ok(built)
    }
}

/// Shared lock-free active snapshot cache owned by [`crate::Store`].
#[derive(Default)]
pub(crate) struct ActiveSnapshotCache {
    current: ArcSwapOption<CachedActiveSnapshot>,
    refresh_lock: Mutex<()>,
}

impl ActiveSnapshotCache {
    pub fn load(&self) -> Option<Arc<CachedActiveSnapshot>> {
        self.current.load_full()
    }

    pub fn store(&self, entry: Option<Arc<CachedActiveSnapshot>>) {
        self.current.store(entry);
    }

    pub async fn lock_refresh(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.refresh_lock.lock().await
    }
}
