//! Lock-free in-memory cache for the active reconciled catalog snapshot, its
//! lazily built topology/lookup/search indexes, parsed source imports, and
//! per-snapshot serialized artifacts.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

use arc_swap::ArcSwapOption;
use bytes::Bytes;
use cadastrum_core::{DriftDiff, EdgeRow, EntityRecordProvenance, Import, MergedSnapshot, TopologyGraph};
use tokio::sync::Mutex;
use uuid::Uuid;

use crate::store::{ActiveSnapshotMeta, EntityDetail, EntityFilter, EntitySummary};

/// Cached pre-serialized response payload + ETag bound to a specific snapshot.
#[derive(Clone, Debug)]
pub struct CachedArtifact {
    pub etag: String,
    pub content_type: String,
    pub sha256: Option<String>,
    pub bytes: Bytes,
}

/// Pre-indexed row for fast in-memory entity listing and substring search.
pub struct EntitySearchEntry {
    pub id: String,
    pub id_lower: String,
    pub name_lower: String,
    pub class: String,
    pub state: &'static str,
    pub owner_group: Option<String>,
    pub org_path_joined: String,
    pub aliases: Vec<String>,
}

/// Pre-grouped per-entity detail relations matching the SQL sort orders of `get_entity_detail`.
#[derive(Default)]
pub struct EntityDetailData {
    pub aliases: Vec<(String, String)>,
    pub records: Vec<EntityRecordProvenance>,
    pub outbound_edges: Vec<EdgeRow>,
    pub inbound_edges: Vec<EdgeRow>,
    pub services: Vec<String>,
    pub drifts: Vec<DriftDiff>,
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
    edges_by_to: OnceLock<HashMap<String, Vec<EdgeRow>>>,
    primary_aliases: OnceLock<(HashMap<String, String>, HashMap<String, String>)>,
    search_index: OnceLock<Vec<EntitySearchEntry>>,
    detail_index: OnceLock<HashMap<String, EntityDetailData>>,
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
            edges_by_to: OnceLock::new(),
            primary_aliases: OnceLock::new(),
            search_index: OnceLock::new(),
            detail_index: OnceLock::new(),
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

    /// Returns a lazily built `to_id -> Vec<EdgeRow>` reverse-adjacency map (preserving sorted edge order).
    pub fn edges_by_to(&self) -> &HashMap<String, Vec<EdgeRow>> {
        self.edges_by_to.get_or_init(|| {
            let mut map: HashMap<String, Vec<EdgeRow>> = HashMap::with_capacity(self.snapshot.rows.edges.len());
            for edge in &self.snapshot.rows.edges {
                map.entry(edge.to_id.clone()).or_default().push(edge.clone());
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

    /// Returns a lazily built contiguous search index ordered by `(name, id)`.
    pub fn search_index(&self) -> &[EntitySearchEntry] {
        self.search_index.get_or_init(|| {
            let entities = &self.snapshot.rows.entities;
            let mut aliases_by_eid: HashMap<&str, Vec<String>> = HashMap::with_capacity(entities.len());
            for (alias, eid) in self.snapshot.rows.aliases.keys() {
                aliases_by_eid.entry(eid.as_str()).or_default().push(alias.clone());
            }

            let mut order: Vec<(&str, &str)> = entities.iter().map(|(id, ent)| (ent.name.as_str(), id.as_str())).collect();
            order.sort_unstable();

            let mut entries = Vec::with_capacity(order.len());
            for (_, id) in order {
                let ent = &entities[id];
                let aliases = aliases_by_eid.remove(id).unwrap_or_default();
                entries.push(EntitySearchEntry {
                    id: id.to_owned(),
                    id_lower: id.to_lowercase(),
                    name_lower: ent.name.to_lowercase(),
                    class: ent.class.clone(),
                    state: ent.state.as_str(),
                    owner_group: ent.owner_group.clone(),
                    org_path_joined: ent.org_path.join("/"),
                    aliases,
                });
            }
            entries
        })
    }

    /// Returns a lazily built per-entity detail index for zero-DB-query `get_entity_detail`.
    pub fn detail_index(&self) -> &HashMap<String, EntityDetailData> {
        self.detail_index.get_or_init(|| {
            let mut map: HashMap<String, EntityDetailData> = HashMap::with_capacity(self.snapshot.rows.entities.len());
            for ((alias, eid), kind) in &self.snapshot.rows.aliases {
                map.entry(eid.clone()).or_default().aliases.push((alias.clone(), kind.clone()));
            }
            for rec in &self.snapshot.records {
                map.entry(rec.entity_id.clone()).or_default().records.push(rec.clone());
            }
            for edge in &self.snapshot.rows.edges {
                map.entry(edge.from_id.clone()).or_default().outbound_edges.push(edge.clone());
                map.entry(edge.to_id.clone()).or_default().inbound_edges.push(edge.clone());
            }
            for (eid, sid) in &self.snapshot.rows.entity_services {
                map.entry(eid.clone()).or_default().services.push(sid.clone());
            }
            for drift in &self.snapshot.rows.drifts {
                map.entry(drift.entity_id.clone()).or_default().drifts.push(drift.clone());
            }
            for data in map.values_mut() {
                data.aliases.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
                data.records.sort_by(|a, b| a.source.cmp(&b.source).then_with(|| a.source_ref.cmp(&b.source_ref)));
                data.outbound_edges.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.to_id.cmp(&b.to_id)));
                data.inbound_edges.sort_by(|a, b| a.kind.cmp(&b.kind).then_with(|| a.from_id.cmp(&b.from_id)));
                data.services.sort();
                data.drifts.sort_by(|a, b| a.source.cmp(&b.source).then_with(|| a.field_path.cmp(&b.field_path)));
            }
            map
        })
    }

    /// Filters and paginates entities directly from the in-memory search index.
    pub fn list_entities(&self, filter: &EntityFilter) -> (Vec<EntitySummary>, i64) {
        let limit = filter.limit.clamp(1, 250) as usize;
        let offset = filter.offset.max(0) as usize;
        let entries = self.search_index();
        let entities = &self.snapshot.rows.entities;

        let q_needle = filter.q.as_deref().map(|s| s.trim().to_lowercase());
        let has_filters = filter.class.is_some() || filter.owner_group.is_some() || filter.state.is_some() || filter.org_prefix.is_some() || q_needle.is_some();

        let to_summary = |id: &str| -> EntitySummary {
            let e = &entities[id];
            EntitySummary {
                id: id.to_owned(),
                name: e.name.clone(),
                class: e.class.clone(),
                source_type: e.source_type.clone(),
                subtype: e.subtype.clone(),
                state: e.state.as_str().to_owned(),
                owner_group: e.owner_group.clone(),
                owner_group_source: e.owner_group_source.clone(),
                org_path: e.org_path.clone(),
                attrs: e.attrs.clone(),
                provenance: e.provenance.clone(),
            }
        };

        if !has_filters {
            let total = entries.len() as i64;
            let start = offset.min(entries.len());
            let end = start.saturating_add(limit).min(entries.len());
            let items = entries[start..end].iter().map(|e| to_summary(&e.id)).collect();
            return (items, total);
        }

        let class_f = filter.class.as_deref();
        let owner_f = filter.owner_group.as_deref();
        let state_f = filter.state.as_deref();
        let org_f = filter.org_prefix.as_deref();
        let needle_f = q_needle.as_deref();

        let mut total = 0usize;
        let mut items = Vec::with_capacity(limit.min(64));
        for entry in entries {
            if let Some(c) = class_f
                && entry.class != c
            {
                continue;
            }
            if let Some(og) = owner_f
                && entry.owner_group.as_deref() != Some(og)
            {
                continue;
            }
            if let Some(st) = state_f
                && entry.state != st
            {
                continue;
            }
            if let Some(pfx) = org_f
                && !entry.org_path_joined.starts_with(pfx)
            {
                continue;
            }
            if let Some(needle) = needle_f
                && !needle.is_empty()
                && !entry.id_lower.contains(needle)
                && !entry.name_lower.contains(needle)
                && !entry.aliases.iter().any(|a| a.contains(needle))
            {
                continue;
            }
            if total >= offset && items.len() < limit {
                items.push(to_summary(&entry.id));
            }
            total += 1;
        }
        (items, total as i64)
    }

    /// Returns complete entity detail directly from the cached snapshot and detail index.
    pub fn get_entity_detail(&self, id: &str) -> Option<EntityDetail> {
        let e = self.snapshot.rows.entities.get(id)?;
        let entity = EntitySummary {
            id: id.to_owned(),
            name: e.name.clone(),
            class: e.class.clone(),
            source_type: e.source_type.clone(),
            subtype: e.subtype.clone(),
            state: e.state.as_str().to_owned(),
            owner_group: e.owner_group.clone(),
            owner_group_source: e.owner_group_source.clone(),
            org_path: e.org_path.clone(),
            attrs: e.attrs.clone(),
            provenance: e.provenance.clone(),
        };
        if let Some(data) = self.detail_index().get(id) {
            Some(EntityDetail {
                entity,
                aliases: data.aliases.clone(),
                records: data.records.clone(),
                outbound_edges: data.outbound_edges.clone(),
                inbound_edges: data.inbound_edges.clone(),
                services: data.services.clone(),
                drifts: data.drifts.clone(),
            })
        } else {
            Some(EntityDetail {
                entity,
                aliases: Vec::new(),
                records: Vec::new(),
                outbound_edges: Vec::new(),
                inbound_edges: Vec::new(),
                services: Vec::new(),
                drifts: Vec::new(),
            })
        }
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

/// Shared lock-free active snapshot cache + parsed import cache owned by [`crate::Store`].
///
/// Tracks `known_active_number` (`0` = unknown, `-1` = no active snapshot, `> 0` = active
/// snapshot sequence number) alongside `listener_ready` (updated by a background PostgreSQL
/// `LISTEN cadastrum_snapshot_changed` task) so steady-state reads require zero DB round-trips.
#[derive(Default)]
pub(crate) struct ActiveSnapshotCache {
    current: ArcSwapOption<CachedActiveSnapshot>,
    refresh_lock: Mutex<()>,
    listener_ready: AtomicBool,
    known_active_number: AtomicI64,
    imports: RwLock<HashMap<Uuid, Arc<Import>>>,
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

    pub fn is_listener_ready(&self) -> bool {
        self.listener_ready.load(Ordering::Acquire)
    }

    pub fn set_listener_ready(&self, ready: bool) {
        self.listener_ready.store(ready, Ordering::Release);
    }

    pub fn known_active_number(&self) -> i64 {
        self.known_active_number.load(Ordering::Acquire)
    }

    pub fn set_known_active_number(&self, num: i64) {
        self.known_active_number.store(num, Ordering::Release);
    }

    pub fn get_import(&self, id: &Uuid) -> Option<Arc<Import>> {
        self.imports.read().ok()?.get(id).cloned()
    }

    pub fn insert_import(&self, id: Uuid, import: Arc<Import>) {
        if let Ok(mut guard) = self.imports.write() {
            guard.insert(id, import);
        }
    }

    pub fn retain_imports(&self, active_ids: &[Uuid]) {
        if let Ok(mut guard) = self.imports.write() {
            guard.retain(|id, _| active_ids.contains(id));
        }
    }
}
