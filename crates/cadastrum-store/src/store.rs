//! PostgreSQL 18 store implementation: migrations, zstd import & snapshot
//! persistence, atomic delta activation, change-log auditing, and consumer queries.

use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Duration;

use cadastrum_core::{
    BlastGuards, DriftDiff, EdgeRow, EntityRecordProvenance, EntityRow, EntityState, GuardError, Import, MaintenanceRow, MergeError, MergedSnapshot,
    QualityIssue, QualityIssueKind, ReconcileModel, ServiceRow, SnapshotRows, SourceImport, TargetViewConfig, evaluate_import_guards, evaluate_snapshot_guards,
    merge_with_prior_refs,
};
use serde::{Deserialize, Serialize};
use sqlx::postgres::PgListener;
use sqlx::types::Json as SqlxJson;
use sqlx::{PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

use crate::cache::{ActiveSnapshotCache, CachedActiveSnapshot};

const BULK_CHUNK_SIZE: usize = 20_000;
const SNAPSHOT_NOTIFY_CHANNEL: &str = "cadastrum_snapshot_changed";

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Sqlx(#[from] sqlx::Error),
    #[error("migration error: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),
    #[error("compression error: {0}")]
    Io(#[from] std::io::Error),
    #[error("reconciliation error: {0}")]
    Merge(#[from] MergeError),
    #[error("guard rejected update: {0}")]
    Guard(#[from] GuardError),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImportOutcome {
    Accepted { import_id: Uuid, entity_count: u64 },
    Unchanged { import_id: Uuid },
    Rejected { import_id: Uuid, reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportSummary {
    pub id: Uuid,
    pub source: String,
    pub source_kind: String,
    pub state: String,
    pub counts: serde_json::Value,
    pub report: Option<serde_json::Value>,
    pub started_at: String,
    pub finished_at: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeOutcome {
    Activated { snapshot_id: Uuid, number: i64, entity_count: usize },
    Unchanged { active_number: i64 },
    Rejected { snapshot_id: Uuid, reason: String },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ActiveSnapshotMeta {
    pub id: Uuid,
    pub number: i64,
    pub activated_at: String,
    pub counts: serde_json::Value,
    pub changes: serde_json::Value,
    pub report: Option<serde_json::Value>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotSummary {
    pub id: Uuid,
    pub number: i64,
    pub state: String,
    pub activated_at: Option<String>,
    pub counts: serde_json::Value,
    pub changes: serde_json::Value,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityDiffEntry {
    pub entity_id: String,
    pub name: String,
    pub class: String,
    pub changed_fields: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SnapshotDiff {
    pub from_number: i64,
    pub to_number: i64,
    pub added: Vec<EntityDiffEntry>,
    pub removed: Vec<EntityDiffEntry>,
    pub updated: Vec<EntityDiffEntry>,
    pub drift_delta: i64,
    pub quality_delta: i64,
}

#[derive(Clone, Debug, Default)]
pub struct EntityFilter {
    pub q: Option<String>,
    pub class: Option<String>,
    pub owner_group: Option<String>,
    pub org_prefix: Option<String>,
    pub state: Option<String>,
    pub limit: i64,
    pub offset: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntitySummary {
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EntityDetail {
    pub entity: EntitySummary,
    pub aliases: Vec<(String, String)>,
    pub records: Vec<EntityRecordProvenance>,
    pub outbound_edges: Vec<EdgeRow>,
    pub inbound_edges: Vec<EdgeRow>,
    pub services: Vec<String>,
    pub drifts: Vec<DriftDiff>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeRow {
    pub id: i64,
    pub snapshot_number: i64,
    pub entity_id: String,
    pub change_kind: String,
    pub old_state: Option<String>,
    pub new_state: Option<String>,
    pub diff: serde_json::Value,
    pub changed_at: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostExportRow {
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

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetRow {
    pub key: String,
    pub address: String,
    pub name: String,
    pub entity_id: String,
    pub attrs: BTreeMap<String, String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceCursor {
    pub source: String,
    pub cursor_value: String,
    pub updated_at: String,
}

#[derive(Clone)]
pub struct Store {
    pool: PgPool,
    cache: Arc<ActiveSnapshotCache>,
}

impl Store {
    pub fn new(pool: PgPool) -> Self {
        let cache = Arc::new(ActiveSnapshotCache::default());
        spawn_snapshot_listener(pool.clone(), Arc::downgrade(&cache));
        Self { pool, cache }
    }

    pub async fn connect(database_url: &str, max_connections: u32) -> Result<Self, StoreError> {
        let pool = sqlx::postgres::PgPoolOptions::new().max_connections(max_connections).connect(database_url).await?;
        Ok(Self::new(pool))
    }

    pub fn pool(&self) -> &PgPool {
        &self.pool
    }

    pub async fn ping(&self) -> Result<(), StoreError> {
        sqlx::query_scalar::<_, i32>("SELECT 1").fetch_one(&self.pool).await?;
        Ok(())
    }

    pub async fn migrate(&self) -> Result<(), StoreError> {
        sqlx::migrate!("./migrations").run(&self.pool).await?;
        Ok(())
    }

    /// Acquires a PostgreSQL transaction-scoped advisory lock for coordinated source sync/merge.
    async fn lock_reconcile(tx: &mut Transaction<'_, Postgres>) -> Result<(), StoreError> {
        sqlx::query("SELECT pg_advisory_xact_lock(7281901)").execute(&mut **tx).await?;
        Ok(())
    }

    /// Stores a normalized source import after verifying fail-closed guards.
    pub async fn record_import(&self, source: &str, source_kind: &str, import: &Import, guards: &BlastGuards) -> Result<ImportOutcome, StoreError> {
        let (ndjson, hash, normalized) = import.to_canonical_ndjson_and_normalized()?;
        let counts = normalized.counts_json();
        let entity_count = normalized.entities.len() as u64;

        let mut tx = self.pool.begin().await?;
        Self::lock_reconcile(&mut tx).await?;

        // Check previous accepted import for this source.
        let prev: Option<(Uuid, Option<Vec<u8>>, serde_json::Value)> =
            sqlx::query_as("SELECT id, content_hash, counts FROM cadastrum.source_import WHERE source = $1 AND state = 'accepted'")
                .bind(source)
                .fetch_optional(&mut *tx)
                .await?;

        let prev_count = prev.as_ref().and_then(|(_, _, c)| c.get("entities").and_then(serde_json::Value::as_u64));

        let import_id = Uuid::now_v7();

        if let Some((_, Some(prev_hash), _)) = &prev
            && prev_hash.as_slice() == hash.as_slice()
        {
            sqlx::query(
                "INSERT INTO cadastrum.source_import (id, source, source_kind, state, counts, content_hash, finished_at) \
                 VALUES ($1, $2, $3, 'unchanged', $4, $5, now())",
            )
            .bind(import_id)
            .bind(source)
            .bind(source_kind)
            .bind(&counts)
            .bind(hash.as_slice())
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            return Ok(ImportOutcome::Unchanged { import_id });
        }

        if let Err(err) = evaluate_import_guards(source, entity_count, prev_count, guards) {
            let reason = err.to_string();
            sqlx::query(
                "INSERT INTO cadastrum.source_import (id, source, source_kind, state, counts, report, content_hash, finished_at) \
                 VALUES ($1, $2, $3, 'rejected', $4, $5, $6, now())",
            )
            .bind(import_id)
            .bind(source)
            .bind(source_kind)
            .bind(&counts)
            .bind(serde_json::json!({ "error": reason }))
            .bind(hash.as_slice())
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            return Ok(ImportOutcome::Rejected { import_id, reason });
        }

        let compressed = zstd::bulk::compress(&ndjson, 1)?;

        // Supersede previous accepted import.
        if let Some((prev_id, _, _)) = prev {
            sqlx::query("UPDATE cadastrum.source_import SET state = 'superseded', content = NULL WHERE id = $1").bind(prev_id).execute(&mut *tx).await?;
        }

        sqlx::query(
            "INSERT INTO cadastrum.source_import (id, source, source_kind, state, counts, content_hash, content, finished_at) \
             VALUES ($1, $2, $3, 'accepted', $4, $5, $6, now())",
        )
        .bind(import_id)
        .bind(source)
        .bind(source_kind)
        .bind(&counts)
        .bind(hash.as_slice())
        .bind(&compressed)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        self.cache.insert_import(import_id, Arc::new(normalized));
        Ok(ImportOutcome::Accepted { import_id, entity_count })
    }

    /// Records a failed connector attempt without modifying the last good import.
    pub async fn record_failed_import(&self, source: &str, source_kind: &str, error: &str) -> Result<Uuid, StoreError> {
        let import_id = Uuid::now_v7();
        sqlx::query(
            "INSERT INTO cadastrum.source_import (id, source, source_kind, state, report, finished_at) \
             VALUES ($1, $2, $3, 'rejected', $4, now())",
        )
        .bind(import_id)
        .bind(source)
        .bind(source_kind)
        .bind(serde_json::json!({ "error": error }))
        .execute(&self.pool)
        .await?;
        Ok(import_id)
    }

    /// Merges all currently accepted source imports and activates a new numbered snapshot if changed and valid.
    pub async fn merge_and_activate(&self, model: &ReconcileModel, guards: &BlastGuards) -> Result<MergeOutcome, StoreError> {
        let mut tx = self.pool.begin().await?;
        Self::lock_reconcile(&mut tx).await?;

        // Fetch only metadata first; blobs are only fetched for import IDs missing from the in-memory cache.
        let accepted_meta: Vec<(Uuid, String, String)> =
            sqlx::query_as("SELECT id, source, source_kind FROM cadastrum.source_import WHERE state = 'accepted' ORDER BY source").fetch_all(&mut *tx).await?;

        let import_ids: Vec<Uuid> = accepted_meta.iter().map(|(id, _, _)| *id).collect();

        // Check active snapshot metadata first; only read content blob if in-process cache is cold.
        let active_meta: Option<(Uuid, i64, Vec<Uuid>, serde_json::Value)> =
            sqlx::query_as("SELECT id, number, imports, counts FROM cadastrum.catalog_snapshot WHERE state = 'active'").fetch_optional(&mut *tx).await?;

        if let Some((_, active_number, ref active_imports, _)) = active_meta
            && *active_imports == import_ids
        {
            tx.commit().await?;
            return Ok(MergeOutcome::Unchanged { active_number });
        }

        let missing_ids: Vec<Uuid> = accepted_meta.iter().filter_map(|(id, _, _)| self.cache.get_import(id).is_none().then_some(*id)).collect();
        let mut fetched_blobs: HashMap<Uuid, Vec<u8>> = HashMap::with_capacity(missing_ids.len());
        if !missing_ids.is_empty() {
            let rows: Vec<(Uuid, Vec<u8>)> =
                sqlx::query_as("SELECT id, content FROM cadastrum.source_import WHERE id = ANY($1::uuid[])").bind(&missing_ids).fetch_all(&mut *tx).await?;
            for (id, blob) in rows {
                fetched_blobs.insert(id, blob);
            }
        }

        let mut decoded: Vec<(String, String, Arc<Import>)> = Vec::with_capacity(accepted_meta.len());
        for (id, source, kind) in accepted_meta {
            let imp = if let Some(cached) = self.cache.get_import(&id) {
                cached
            } else {
                let blob = fetched_blobs.remove(&id).unwrap_or_default();
                let raw = zstd::stream::decode_all(blob.as_slice())?;
                let parsed = Arc::new(Import::from_ndjson(&raw)?);
                self.cache.insert_import(id, Arc::clone(&parsed));
                parsed
            };
            decoded.push((source, kind, imp));
        }
        self.cache.retain_imports(&import_ids);

        // Reuse the in-process cached active snapshot (or decode its stored blob) so steady-state
        // merges compute exact table deltas and avoid re-scanning active tables.
        let prev_snapshot: Option<Arc<MergedSnapshot>> = match &active_meta {
            Some((active_id, active_number, _, _)) => {
                if let Some(cached) = self.cache.load()
                    && cached.meta.number == *active_number
                {
                    Some(Arc::clone(&cached.snapshot))
                } else {
                    let content: Option<Vec<u8>> =
                        sqlx::query_scalar("SELECT content FROM cadastrum.catalog_snapshot WHERE id = $1").bind(active_id).fetch_one(&mut *tx).await?;
                    if let Some(blob) = content {
                        let raw = zstd::stream::decode_all(blob.as_slice())?;
                        Some(Arc::new(serde_json::from_slice(&raw)?))
                    } else {
                        None
                    }
                }
            }
            None => None,
        };

        // Load prior (source, source_ref) -> entity_id for stable IDs without cloning Strings when cached.
        let prior_owned: Vec<(String, String, String)> = if prev_snapshot.is_some() {
            Vec::new()
        } else {
            sqlx::query_as::<_, (String, String, String)>("SELECT source, source_ref, entity_id FROM cadastrum.entity_record").fetch_all(&mut *tx).await?
        };
        let prior_ref: HashMap<(&str, &str), &str> = if let Some(prev) = &prev_snapshot {
            let mut map = HashMap::with_capacity(prev.records.len());
            for r in &prev.records {
                map.insert((r.source.as_str(), r.source_ref.as_str()), r.entity_id.as_str());
            }
            map
        } else {
            let mut map = HashMap::with_capacity(prior_owned.len());
            for (s, r, e) in &prior_owned {
                map.insert((s.as_str(), r.as_str()), e.as_str());
            }
            map
        };

        let source_imports: Vec<SourceImport<'_>> =
            decoded.iter().map(|(name, kind, imp)| SourceImport { name: name.as_str(), kind: kind.as_str(), import: imp.as_ref() }).collect();

        let snapshot_id = Uuid::now_v7();
        let merged = match merge_with_prior_refs(&source_imports, model, &model.precedence, &prior_ref) {
            Ok(m) => m,
            Err(err) => {
                let reason = err.to_string();
                sqlx::query(
                    "INSERT INTO cadastrum.catalog_snapshot (id, state, imports, report, finished_at) \
                     VALUES ($1, 'rejected', $2, $3, now())",
                )
                .bind(snapshot_id)
                .bind(&import_ids)
                .bind(serde_json::json!({ "error": reason }))
                .execute(&mut *tx)
                .await?;
                tx.commit().await?;
                return Ok(MergeOutcome::Rejected { snapshot_id, reason });
            }
        };

        let prev_entity_count = active_meta.as_ref().and_then(|(_, _, _, c)| c.get("entities").and_then(serde_json::Value::as_u64));
        let new_entity_count = merged.rows.entities.len() as u64;
        if let Err(err) = evaluate_snapshot_guards(new_entity_count, prev_entity_count, guards) {
            let reason = err.to_string();
            sqlx::query(
                "INSERT INTO cadastrum.catalog_snapshot (id, state, imports, report, finished_at) \
                 VALUES ($1, 'rejected', $2, $3, now())",
            )
            .bind(snapshot_id)
            .bind(&import_ids)
            .bind(serde_json::json!({ "error": reason, "sources": merged.report }))
            .execute(&mut *tx)
            .await?;
            tx.commit().await?;
            return Ok(MergeOutcome::Rejected { snapshot_id, reason });
        }

        // Compute transition changes (and entity deltas when prior snapshot is available) in a single linear pass.
        let mut created = 0usize;
        let mut updated = 0usize;
        let mut removed = 0usize;
        let mut change_entries: Vec<(String, &'static str, Option<String>, Option<String>, serde_json::Value)> = Vec::new();
        let mut delta_upsert_entities: Vec<(&String, &EntityRow)> = Vec::new();
        let mut delta_del_entities: Vec<&str> = Vec::new();

        if let Some(prev) = &prev_snapshot {
            diff_btree_maps(&prev.rows.entities, &merged.rows.entities, |ev| match ev {
                MapDiff::Removed(old_id, old) => {
                    removed += 1;
                    delta_del_entities.push(old_id.as_str());
                    change_entries.push((old_id.clone(), "removed", Some(old.state.as_str().to_owned()), None, serde_json::json!({})));
                }
                MapDiff::Added(id, row) => {
                    created += 1;
                    delta_upsert_entities.push((id, row));
                    change_entries.push((id.clone(), "created", None, Some(row.state.as_str().to_owned()), serde_json::json!({ "class": row.class })));
                }
                MapDiff::Both(id, old, row) => {
                    if old != row {
                        delta_upsert_entities.push((id, row));
                        if old.state != row.state || old.attrs != row.attrs {
                            updated += 1;
                            change_entries.push((
                                id.clone(),
                                "updated",
                                Some(old.state.as_str().to_owned()),
                                Some(row.state.as_str().to_owned()),
                                serde_json::json!({ "old_attrs": &old.attrs, "new_attrs": &row.attrs }),
                            ));
                        }
                    }
                }
            });
        } else {
            let prev_entities: HashMap<String, (String, BTreeMap<String, String>)> =
                sqlx::query_as::<_, (String, String, SqlxJson<BTreeMap<String, String>>)>("SELECT id, state, attrs FROM cadastrum.entity")
                    .fetch_all(&mut *tx)
                    .await?
                    .into_iter()
                    .map(|(id, st, attrs)| (id, (st, attrs.0)))
                    .collect();
            for (id, row) in &merged.rows.entities {
                let new_state = row.state.as_str();
                match prev_entities.get(id) {
                    None => {
                        created += 1;
                        change_entries.push((id.clone(), "created", None, Some(new_state.to_owned()), serde_json::json!({ "class": row.class })));
                    }
                    Some((old_state, old_attrs)) if old_state.as_str() != new_state || *old_attrs != row.attrs => {
                        updated += 1;
                        change_entries.push((
                            id.clone(),
                            "updated",
                            Some(old_state.clone()),
                            Some(new_state.to_owned()),
                            serde_json::json!({ "old_attrs": old_attrs, "new_attrs": &row.attrs }),
                        ));
                    }
                    _ => {}
                }
            }
            for (old_id, (old_state, _)) in &prev_entities {
                if !merged.rows.entities.contains_key(old_id) {
                    removed += 1;
                    change_entries.push((old_id.clone(), "removed", Some(old_state.clone()), None, serde_json::json!({})));
                }
            }
        }

        let number: i64 = sqlx::query_scalar("SELECT nextval('cadastrum.catalog_snapshot_number')").fetch_one(&mut *tx).await?;

        if let Some((old_snap_id, _, _, _)) = active_meta {
            sqlx::query("UPDATE cadastrum.catalog_snapshot SET state = 'superseded' WHERE id = $1").bind(old_snap_id).execute(&mut *tx).await?;
        }

        // Apply active reconciled tables atomically: delta diff when prior snapshot is known,
        // otherwise full replace using bulk UNNEST statements.
        if let Some(prev) = &prev_snapshot {
            apply_snapshot_delta(&mut tx, prev, &merged, number, &delta_upsert_entities, &delta_del_entities).await?;
        } else {
            sqlx::query("DELETE FROM cadastrum.entity_drift").execute(&mut *tx).await?;
            sqlx::query("DELETE FROM cadastrum.maintenance_window").execute(&mut *tx).await?;
            sqlx::query("DELETE FROM cadastrum.entity_service").execute(&mut *tx).await?;
            sqlx::query("DELETE FROM cadastrum.service_alias").execute(&mut *tx).await?;
            sqlx::query("DELETE FROM cadastrum.service").execute(&mut *tx).await?;
            sqlx::query("DELETE FROM cadastrum.entity_edge").execute(&mut *tx).await?;
            sqlx::query("DELETE FROM cadastrum.entity_alias").execute(&mut *tx).await?;
            sqlx::query("DELETE FROM cadastrum.entity_record").execute(&mut *tx).await?;
            sqlx::query("DELETE FROM cadastrum.entity").execute(&mut *tx).await?;
            sqlx::query("DELETE FROM cadastrum.quality_issue").execute(&mut *tx).await?;

            let entities: Vec<(&String, &EntityRow)> = merged.rows.entities.iter().collect();
            let records: Vec<&EntityRecordProvenance> = merged.records.iter().collect();
            let aliases: Vec<((&str, &str), &str)> = merged.rows.aliases.iter().map(|((a, e), k)| ((a.as_str(), e.as_str()), k.as_str())).collect();
            let edges: Vec<&EdgeRow> = merged.rows.edges.iter().collect();
            let services: Vec<(&String, &ServiceRow)> = merged.rows.services.iter().collect();
            let service_aliases: Vec<(&str, &str)> = merged.rows.service_aliases.iter().map(|(a, s)| (a.as_str(), s.as_str())).collect();
            let entity_services: Vec<(&str, &str)> = merged.rows.entity_services.iter().map(|(e, s)| (e.as_str(), s.as_str())).collect();
            let maintenance: Vec<(Uuid, &MaintenanceRow)> = merged.rows.maintenance.iter().map(|(id, m)| (*id, m)).collect();
            let drifts: Vec<&DriftDiff> = merged.rows.drifts.iter().collect();

            bulk_write_entities(&mut tx, &entities, false).await?;
            bulk_write_records(&mut tx, &records, false).await?;
            bulk_write_aliases(&mut tx, &aliases, false).await?;
            bulk_write_edges(&mut tx, &edges, false).await?;
            bulk_write_services(&mut tx, &services, false).await?;
            bulk_insert_service_aliases(&mut tx, &service_aliases, false).await?;
            bulk_insert_entity_services(&mut tx, &entity_services, false).await?;
            bulk_write_maintenance(&mut tx, &maintenance, false).await?;
            bulk_write_drifts(&mut tx, &drifts, false).await?;
            bulk_insert_quality_issues(&mut tx, number, &merged.rows.quality_issues).await?;
        }

        bulk_insert_changes(&mut tx, number, &change_entries).await?;

        let counts = serde_json::json!({
            "entities": merged.rows.entities.len(),
            "aliases": merged.rows.aliases.len(),
            "edges": merged.rows.edges.len(),
            "services": merged.rows.services.len(),
            "entity_services": merged.rows.entity_services.len(),
            "drifts": merged.rows.drifts.len(),
            "quality_issues": merged.rows.quality_issues.len(),
        });
        let changes = serde_json::json!({
            "created": created,
            "updated": updated,
            "removed": removed,
        });
        let report_json = serde_json::to_value(&merged.report)?;
        let snapshot_bytes = serde_json::to_vec(&merged)?;
        let snapshot_blob = zstd::bulk::compress(&snapshot_bytes, 1)?;
        let entity_count = merged.rows.entities.len();

        let activated_at: String = sqlx::query_scalar(
            "INSERT INTO cadastrum.catalog_snapshot \
             (id, number, state, imports, counts, changes, report, content, finished_at, activated_at) \
             VALUES ($1, $2, 'active', $3, $4, $5, $6, $7, now(), now()) \
             RETURNING to_char(activated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"')",
        )
        .bind(snapshot_id)
        .bind(number)
        .bind(&import_ids)
        .bind(&counts)
        .bind(&changes)
        .bind(&report_json)
        .bind(&snapshot_blob)
        .fetch_one(&mut *tx)
        .await?;

        // Transactional NOTIFY wakes peer replicas immediately on COMMIT so they invalidate their caches.
        sqlx::query("SELECT pg_notify($1, $2)").bind(SNAPSHOT_NOTIFY_CHANNEL).bind(number.to_string()).execute(&mut *tx).await?;

        tx.commit().await?;

        let meta = ActiveSnapshotMeta { id: snapshot_id, number, activated_at, counts, changes, report: Some(report_json) };
        self.cache.store(Some(Arc::new(CachedActiveSnapshot::new(meta, Arc::new(merged)))));
        self.cache.set_known_active_number(number);

        Ok(MergeOutcome::Activated { snapshot_id, number, entity_count })
    }

    /// Prunes `entity_change` rows older than `ttl_days` and expires old snapshot blobs.
    pub async fn prune_history(&self, change_ttl_days: u32, keep_snapshots: u32) -> Result<u64, StoreError> {
        let deleted = sqlx::query("DELETE FROM cadastrum.entity_change WHERE changed_at < now() - make_interval(days => $1)")
            .bind(change_ttl_days as i32)
            .execute(&self.pool)
            .await?
            .rows_affected();

        sqlx::query(
            "UPDATE cadastrum.catalog_snapshot SET state = 'expired', content = NULL \
             WHERE state = 'superseded' AND id NOT IN ( \
               SELECT id FROM cadastrum.catalog_snapshot WHERE state IN ('active', 'superseded') \
               ORDER BY number DESC NULLS LAST LIMIT $1 \
             )",
        )
        .bind(keep_snapshots as i64)
        .execute(&self.pool)
        .await?;

        Ok(deleted)
    }

    /// Lists recent numbered catalog snapshots (active and superseded) newest-first.
    pub async fn list_snapshots(&self, limit: i64) -> Result<Vec<SnapshotSummary>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, number, state::text AS state, \
             to_char(activated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS activated_at, \
             counts, changes \
             FROM cadastrum.catalog_snapshot \
             WHERE number IS NOT NULL \
             ORDER BY number DESC LIMIT $1",
        )
        .bind(limit.clamp(1, 200))
        .fetch_all(&self.pool)
        .await?;

        Ok(rows
            .into_iter()
            .map(|r| SnapshotSummary {
                id: r.get("id"),
                number: r.get("number"),
                state: r.get("state"),
                activated_at: r.get("activated_at"),
                counts: r.get("counts"),
                changes: r.get("changes"),
            })
            .collect())
    }

    /// Loads any stored (non-expired) snapshot by its monotonic sequence number.
    pub async fn load_snapshot_by_number(&self, number: i64) -> Result<Option<MergedSnapshot>, StoreError> {
        if let Some(cached) = self.cache.load()
            && cached.meta.number == number
        {
            return Ok(Some((*cached.snapshot).clone()));
        }
        let row = sqlx::query("SELECT state::text AS state, content FROM cadastrum.catalog_snapshot WHERE number = $1")
            .bind(number)
            .fetch_optional(&self.pool)
            .await?;
        let Some(r) = row else { return Ok(None) };
        let blob: Option<Vec<u8>> = r.get("content");
        if let Some(b) = blob {
            let raw = zstd::stream::decode_all(b.as_slice())?;
            return Ok(Some(serde_json::from_slice(&raw)?));
        }
        let state: String = r.get("state");
        if state == "active" {
            return Ok(Some(self.reconstruct_active_snapshot().await?));
        }
        Ok(None)
    }

    /// Computes a structural entity and quality/drift diff between two stored snapshots.
    pub async fn diff_snapshots(&self, from_number: i64, to_number: i64) -> Result<Option<SnapshotDiff>, StoreError> {
        let (from_opt, to_opt) = tokio::try_join!(self.load_snapshot_by_number(from_number), self.load_snapshot_by_number(to_number))?;
        let Some(from_snap) = from_opt else { return Ok(None) };
        let Some(to_snap) = to_opt else { return Ok(None) };

        let mut added = Vec::new();
        let mut removed = Vec::new();
        let mut updated = Vec::new();

        for (id, to_e) in &to_snap.rows.entities {
            match from_snap.rows.entities.get(id) {
                None => added.push(EntityDiffEntry { entity_id: id.clone(), name: to_e.name.clone(), class: to_e.class.clone(), changed_fields: vec![] }),
                Some(from_e) => {
                    let mut fields = Vec::new();
                    if from_e.name != to_e.name {
                        fields.push("name".into());
                    }
                    if from_e.class != to_e.class {
                        fields.push("class".into());
                    }
                    if from_e.state != to_e.state {
                        fields.push("state".into());
                    }
                    if from_e.owner_group != to_e.owner_group {
                        fields.push("owner_group".into());
                    }
                    if from_e.org_path != to_e.org_path {
                        fields.push("org_path".into());
                    }
                    if from_e.attrs != to_e.attrs {
                        for k in from_e.attrs.keys().chain(to_e.attrs.keys()) {
                            if from_e.attrs.get(k) != to_e.attrs.get(k) {
                                let label = format!("attr.{k}");
                                if !fields.contains(&label) {
                                    fields.push(label);
                                }
                            }
                        }
                    }
                    if !fields.is_empty() {
                        fields.sort();
                        updated.push(EntityDiffEntry { entity_id: id.clone(), name: to_e.name.clone(), class: to_e.class.clone(), changed_fields: fields });
                    }
                }
            }
        }
        for (id, from_e) in &from_snap.rows.entities {
            if !to_snap.rows.entities.contains_key(id) {
                removed.push(EntityDiffEntry { entity_id: id.clone(), name: from_e.name.clone(), class: from_e.class.clone(), changed_fields: vec![] });
            }
        }

        Ok(Some(SnapshotDiff {
            from_number,
            to_number,
            added,
            removed,
            updated,
            drift_delta: to_snap.rows.drifts.len() as i64 - from_snap.rows.drifts.len() as i64,
            quality_delta: to_snap.rows.quality_issues.len() as i64 - from_snap.rows.quality_issues.len() as i64,
        }))
    }

    async fn fetch_active_snapshot_number_db(&self) -> Result<Option<i64>, StoreError> {
        let num: Option<i64> = sqlx::query_scalar("SELECT number FROM cadastrum.catalog_snapshot WHERE state = 'active'").fetch_optional(&self.pool).await?;
        Ok(num)
    }

    /// Returns the monotonic sequence number of the currently active snapshot.
    ///
    /// When the PostgreSQL `LISTEN cadastrum_snapshot_changed` background task is live,
    /// steady-state calls return directly from an atomic counter with zero DB round-trips.
    pub async fn active_snapshot_number(&self) -> Result<Option<i64>, StoreError> {
        if self.cache.is_listener_ready() {
            let known = self.cache.known_active_number();
            if known > 0 {
                return Ok(Some(known));
            }
            if known == -1 {
                return Ok(None);
            }
        }
        let num = self.fetch_active_snapshot_number_db().await?;
        self.cache.set_known_active_number(num.unwrap_or(-1));
        Ok(num)
    }

    pub async fn active_snapshot_meta(&self) -> Result<Option<ActiveSnapshotMeta>, StoreError> {
        if let Some(active) = self.active_snapshot_cached().await? {
            return Ok(Some(active.meta.clone()));
        }
        Ok(None)
    }

    /// Returns a shared, lazily indexed handle to the active catalog snapshot.
    ///
    /// In steady state (with `LISTEN cadastrum_snapshot_changed` active), this performs
    /// a single lock-free `ArcSwapOption` load with zero PostgreSQL round-trips while
    /// maintaining immediate multi-replica invalidation on snapshot activation.
    pub async fn active_snapshot_cached(&self) -> Result<Option<Arc<CachedActiveSnapshot>>, StoreError> {
        if self.cache.is_listener_ready() {
            let known = self.cache.known_active_number();
            if known > 0 {
                if let Some(cached) = self.cache.load()
                    && cached.meta.number == known
                {
                    return Ok(Some(cached));
                }
            } else if known == -1 {
                return Ok(None);
            }
        }
        let Some(active_num) = self.active_snapshot_number().await? else {
            self.cache.store(None);
            return Ok(None);
        };
        if let Some(cached) = self.cache.load()
            && cached.meta.number == active_num
        {
            return Ok(Some(cached));
        }
        let _guard = self.cache.lock_refresh().await;
        let Some(active_num) = self.fetch_active_snapshot_number_db().await? else {
            self.cache.store(None);
            self.cache.set_known_active_number(-1);
            return Ok(None);
        };
        self.cache.set_known_active_number(active_num);
        if let Some(cached) = self.cache.load()
            && cached.meta.number == active_num
        {
            return Ok(Some(cached));
        }
        let Some((meta, merged)) = self.load_active_snapshot_uncached().await? else {
            self.cache.store(None);
            self.cache.set_known_active_number(-1);
            return Ok(None);
        };
        let loaded_num = meta.number;
        let entry = Arc::new(CachedActiveSnapshot::new(meta, Arc::new(merged)));
        self.cache.store(Some(Arc::clone(&entry)));
        self.cache.set_known_active_number(loaded_num);
        Ok(Some(entry))
    }

    /// Loads the full active [`MergedSnapshot`] (backed by the in-process active snapshot cache).
    pub async fn load_active_snapshot(&self) -> Result<Option<(ActiveSnapshotMeta, MergedSnapshot)>, StoreError> {
        Ok(self.active_snapshot_cached().await?.map(|c| (c.meta.clone(), (*c.snapshot).clone())))
    }

    async fn load_active_snapshot_uncached(&self) -> Result<Option<(ActiveSnapshotMeta, MergedSnapshot)>, StoreError> {
        let row = sqlx::query(
            "SELECT id, number, to_char(activated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS activated_at, \
             counts, changes, report, content FROM cadastrum.catalog_snapshot WHERE state = 'active'",
        )
        .fetch_optional(&self.pool)
        .await?;

        let Some(r) = row else { return Ok(None) };
        let meta = ActiveSnapshotMeta {
            id: r.get("id"),
            number: r.get("number"),
            activated_at: r.get("activated_at"),
            counts: r.get("counts"),
            changes: r.get("changes"),
            report: r.get("report"),
        };
        let blob: Option<Vec<u8>> = r.get("content");
        let merged = if let Some(b) = blob {
            let raw = zstd::stream::decode_all(b.as_slice())?;
            serde_json::from_slice(&raw)?
        } else {
            self.reconstruct_active_snapshot().await?
        };
        Ok(Some((meta, merged)))
    }

    async fn reconstruct_active_snapshot(&self) -> Result<MergedSnapshot, StoreError> {
        let (ent_rows, alias_rows, edge_rows, svc_rows, sa_rows, es_rows, maint_rows, rec_rows, drift_rows) = tokio::try_join!(
            sqlx::query(
                "SELECT id, name, class, source_type, subtype, state, owner_group, owner_group_source, org_path, attrs, provenance \
                 FROM cadastrum.entity ORDER BY id",
            )
            .fetch_all(&self.pool),
            sqlx::query_as::<_, (String, String, String)>("SELECT alias, entity_id, kind FROM cadastrum.entity_alias").fetch_all(&self.pool),
            sqlx::query("SELECT from_id, to_id, kind, source, attrs FROM cadastrum.entity_edge").fetch_all(&self.pool),
            sqlx::query("SELECT id, name, criticality, hours, owner_group, owner_group_source, itsm_ref, parent_id, org_path, attrs FROM cadastrum.service")
                .fetch_all(&self.pool),
            sqlx::query_as::<_, (String, String)>("SELECT alias, service_id FROM cadastrum.service_alias").fetch_all(&self.pool),
            sqlx::query_as::<_, (String, String)>("SELECT entity_id, service_id FROM cadastrum.entity_service").fetch_all(&self.pool),
            sqlx::query_as::<_, (Uuid, Option<String>, Option<String>, i64, i64, Option<String>)>(
                "SELECT id, entity_id, service_id, (EXTRACT(EPOCH FROM starts_at) * 1000000)::bigint, \
                 (EXTRACT(EPOCH FROM ends_at) * 1000000)::bigint, reason FROM cadastrum.maintenance_window",
            )
            .fetch_all(&self.pool),
            sqlx::query("SELECT source, source_ref, entity_id, desired_spec, actual_result, observed_at FROM cadastrum.entity_record").fetch_all(&self.pool),
            sqlx::query("SELECT entity_id, source, source_ref, field_path, desired, actual FROM cadastrum.entity_drift ORDER BY entity_id, source, source_ref, field_path")
                .fetch_all(&self.pool),
        )?;

        let mut rows = SnapshotRows::default();
        for r in ent_rows {
            let id: String = r.get("id");
            let state_str: String = r.get("state");
            rows.entities.insert(
                id,
                EntityRow {
                    name: r.get("name"),
                    class: r.get("class"),
                    source_type: r.get("source_type"),
                    subtype: r.get("subtype"),
                    state: if state_str == "absent" { EntityState::Absent } else { EntityState::Present },
                    owner_group: r.get("owner_group"),
                    owner_group_source: r.get("owner_group_source"),
                    org_path: r.get("org_path"),
                    attrs: serde_json::from_value(r.get("attrs"))?,
                    provenance: serde_json::from_value(r.get("provenance"))?,
                },
            );
        }
        for (a, e, k) in alias_rows {
            rows.aliases.insert((a, e), k);
        }
        for r in edge_rows {
            rows.edges.insert(EdgeRow {
                from_id: r.get("from_id"),
                to_id: r.get("to_id"),
                kind: r.get("kind"),
                source: r.get("source"),
                attrs: serde_json::from_value(r.get("attrs"))?,
            });
        }
        for r in svc_rows {
            rows.services.insert(
                r.get("id"),
                ServiceRow {
                    name: r.get("name"),
                    criticality: r.get("criticality"),
                    hours: r.get("hours"),
                    owner_group: r.get("owner_group"),
                    owner_group_source: r.get("owner_group_source"),
                    itsm_ref: r.get("itsm_ref"),
                    parent_id: r.get("parent_id"),
                    org_path: r.get("org_path"),
                    attrs: serde_json::from_value(r.get("attrs"))?,
                },
            );
        }
        rows.service_aliases.extend(sa_rows);
        rows.entity_services.extend(es_rows);
        for (id, entity_id, service_id, starts_at_micros, ends_at_micros, reason) in maint_rows {
            rows.maintenance.insert(id, MaintenanceRow { entity_id, service_id, starts_at_micros, ends_at_micros, reason });
        }
        rows.drifts = drift_rows
            .into_iter()
            .map(|r| DriftDiff {
                entity_id: r.get("entity_id"),
                source: r.get("source"),
                source_ref: r.get("source_ref"),
                field_path: r.get("field_path"),
                desired: r.get("desired"),
                actual: r.get("actual"),
            })
            .collect();
        let records = rec_rows
            .into_iter()
            .map(|r| EntityRecordProvenance {
                source: r.get("source"),
                source_ref: r.get("source_ref"),
                entity_id: r.get("entity_id"),
                desired_spec: r.get("desired_spec"),
                actual_result: r.get("actual_result"),
                observed_at: r.get("observed_at"),
            })
            .collect();

        Ok(MergedSnapshot { rows, records, report: BTreeMap::new() })
    }

    pub async fn list_entities(&self, filter: &EntityFilter) -> Result<(Vec<EntitySummary>, i64), StoreError> {
        let Some(cached) = self.active_snapshot_cached().await? else {
            return Ok((Vec::new(), 0));
        };
        Ok(cached.list_entities(filter))
    }

    pub async fn get_entity_detail(&self, id: &str) -> Result<Option<EntityDetail>, StoreError> {
        let Some(cached) = self.active_snapshot_cached().await? else {
            return Ok(None);
        };
        Ok(cached.get_entity_detail(id))
    }

    pub async fn list_services(&self, limit: i64, offset: i64) -> Result<Vec<(String, ServiceRow)>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, name, criticality, hours, owner_group, owner_group_source, itsm_ref, parent_id, org_path, attrs \
             FROM cadastrum.service ORDER BY name, id LIMIT $1 OFFSET $2",
        )
        .bind(limit.clamp(1, 250))
        .bind(offset.max(0))
        .fetch_all(&self.pool)
        .await?;
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            out.push((
                r.get("id"),
                ServiceRow {
                    name: r.get("name"),
                    criticality: r.get("criticality"),
                    hours: r.get("hours"),
                    owner_group: r.get("owner_group"),
                    owner_group_source: r.get("owner_group_source"),
                    itsm_ref: r.get("itsm_ref"),
                    parent_id: r.get("parent_id"),
                    org_path: r.get("org_path"),
                    attrs: serde_json::from_value(r.get("attrs"))?,
                },
            ));
        }
        Ok(out)
    }

    pub async fn list_drifts(&self, limit: i64) -> Result<Vec<DriftDiff>, StoreError> {
        let rows = sqlx::query(
            "SELECT entity_id, source, source_ref, field_path, desired, actual \
             FROM cadastrum.entity_drift ORDER BY entity_id, field_path LIMIT $1",
        )
        .bind(limit.clamp(1, 500))
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| DriftDiff {
                entity_id: r.get("entity_id"),
                source: r.get("source"),
                source_ref: r.get("source_ref"),
                field_path: r.get("field_path"),
                desired: r.get("desired"),
                actual: r.get("actual"),
            })
            .collect())
    }

    pub async fn list_quality_issues(&self, limit: i64) -> Result<Vec<QualityIssue>, StoreError> {
        let rows = sqlx::query("SELECT source, issue_kind, entity_id, detail FROM cadastrum.quality_issue ORDER BY id LIMIT $1")
            .bind(limit.clamp(1, 500))
            .fetch_all(&self.pool)
            .await?;
        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let kind_str: String = r.get("issue_kind");
            let kind = match kind_str.as_str() {
                "ambiguous_key" => QualityIssueKind::AmbiguousKey,
                "duplicate_ip" => QualityIssueKind::DuplicateIp,
                "placeholder_ignored" => QualityIssueKind::PlaceholderIgnored,
                "unmapped_class" => QualityIssueKind::UnmappedClass,
                "orphan_edge" => QualityIssueKind::OrphanEdge,
                _ => QualityIssueKind::SpecResultDrift,
            };
            out.push(QualityIssue { source: r.get("source"), kind, entity_id: r.get("entity_id"), detail: r.get("detail") });
        }
        Ok(out)
    }

    pub async fn list_changes(&self, limit: i64) -> Result<Vec<ChangeRow>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, snapshot_number, entity_id, change_kind, old_state, new_state, diff, \
             to_char(changed_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS changed_at \
             FROM cadastrum.entity_change ORDER BY changed_at DESC, id DESC LIMIT $1",
        )
        .bind(limit.clamp(1, 250))
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| ChangeRow {
                id: r.get("id"),
                snapshot_number: r.get("snapshot_number"),
                entity_id: r.get("entity_id"),
                change_kind: r.get("change_kind"),
                old_state: r.get("old_state"),
                new_state: r.get("new_state"),
                diff: r.get("diff"),
                changed_at: r.get("changed_at"),
            })
            .collect())
    }

    pub async fn list_imports(&self, limit: i64) -> Result<Vec<ImportSummary>, StoreError> {
        let rows = sqlx::query(
            "SELECT id, source, source_kind, state::text AS state, counts, report, \
             to_char(started_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS started_at, \
             to_char(finished_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS finished_at \
             FROM cadastrum.source_import ORDER BY started_at DESC, id DESC LIMIT $1",
        )
        .bind(limit.clamp(1, 200))
        .fetch_all(&self.pool)
        .await?;
        Ok(rows
            .into_iter()
            .map(|r| ImportSummary {
                id: r.get("id"),
                source: r.get("source"),
                source_kind: r.get("source_kind"),
                state: r.get("state"),
                counts: r.get("counts"),
                report: r.get("report"),
                started_at: r.get("started_at"),
                finished_at: r.get("finished_at"),
            })
            .collect())
    }

    /// Exports present host/VM entities for Strataplane's `catalog` connection.
    pub async fn export_hosts(&self, classes: &[String]) -> Result<Vec<HostExportRow>, StoreError> {
        let Some(cached) = self.active_snapshot_cached().await? else {
            return Ok(Vec::new());
        };
        Ok(export_hosts_from_cached(&cached, classes))
    }

    /// Evaluates a named [`TargetViewConfig`] against the active snapshot (for Strataplane `Targets`).
    pub async fn query_targets(&self, view: &TargetViewConfig) -> Result<Vec<TargetRow>, StoreError> {
        let Some(cached) = self.active_snapshot_cached().await? else {
            return Ok(Vec::new());
        };
        Ok(query_targets_from_cached(&cached, view))
    }

    pub async fn get_cursor(&self, source: &str) -> Result<Option<SourceCursor>, StoreError> {
        let row = sqlx::query(
            "SELECT source, cursor_value, to_char(updated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS updated_at \
             FROM cadastrum.source_cursor WHERE source = $1",
        )
        .bind(source)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|r| SourceCursor { source: r.get("source"), cursor_value: r.get("cursor_value"), updated_at: r.get("updated_at") }))
    }

    pub async fn set_cursor(&self, source: &str, cursor_value: &str) -> Result<(), StoreError> {
        sqlx::query(
            "INSERT INTO cadastrum.source_cursor (source, cursor_value, updated_at) VALUES ($1, $2, now()) \
             ON CONFLICT (source) DO UPDATE SET cursor_value = EXCLUDED.cursor_value, updated_at = now()",
        )
        .bind(source)
        .bind(cursor_value)
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}

/// Projects present host/VM entities directly from a cached active snapshot.
pub fn export_hosts_from_cached(cached: &CachedActiveSnapshot, classes: &[String]) -> Vec<HostExportRow> {
    let (by_entity_fqdn, by_entity_ip) = cached.primary_aliases();
    let mut out = Vec::new();
    for (eid, ent) in &cached.snapshot.rows.entities {
        if ent.state != EntityState::Present {
            continue;
        }
        if !classes.is_empty() && !classes.iter().any(|c| c == &ent.class) {
            continue;
        }
        let fqdn = by_entity_fqdn.get(eid).cloned();
        let ip = by_entity_ip.get(eid).cloned();
        let mut labels = ent.attrs.clone();
        labels.insert("cadastrum.class".into(), ent.class.clone());
        if let Some(grp) = &ent.owner_group {
            labels.insert("cadastrum.owner_group".into(), grp.clone());
        }
        if !ent.org_path.is_empty() {
            labels.insert("cadastrum.org_path".into(), ent.org_path.join("/"));
        }
        let key = fqdn.clone().unwrap_or_else(|| ent.name.to_lowercase());
        out.push(HostExportRow {
            key,
            entity_id: eid.clone(),
            name: ent.name.clone(),
            fqdn,
            ip,
            class: ent.class.clone(),
            owner_group: ent.owner_group.clone(),
            org_path: ent.org_path.clone(),
            labels,
        });
    }
    out.sort_by(|a, b| a.key.cmp(&b.key).then_with(|| a.entity_id.cmp(&b.entity_id)));
    out
}

/// Evaluates a named [`TargetViewConfig`] directly against a cached active snapshot.
pub fn query_targets_from_cached(cached: &CachedActiveSnapshot, view: &TargetViewConfig) -> Vec<TargetRow> {
    let (fqdns, ips) = cached.primary_aliases();
    let mut out = Vec::new();
    for (eid, ent) in &cached.snapshot.rows.entities {
        if ent.state != EntityState::Present {
            continue;
        }
        if !view.classes.is_empty() && !view.classes.iter().any(|c| c == &ent.class) {
            continue;
        }
        if !view.org_prefix.is_empty() && !ent.org_path.starts_with(&view.org_prefix) {
            continue;
        }
        if !view.where_attrs.iter().all(|(k, v)| ent.attrs.get(k) == Some(v)) {
            continue;
        }
        let address = match view.address_kind.as_str() {
            "ip" => ips.get(eid).map(String::as_str),
            "fqdn" => fqdns.get(eid).or_else(|| ips.get(eid)).map(String::as_str),
            _ => Some(ent.name.as_str()),
        };
        let Some(address) = address else { continue };
        let lower = address.to_lowercase();
        out.push(TargetRow { key: lower.clone(), address: lower, name: ent.name.clone(), entity_id: eid.clone(), attrs: ent.attrs.clone() });
    }
    out.sort_by(|a, b| a.key.cmp(&b.key));
    out.dedup_by(|a, b| a.key == b.key);
    out
}

/// Spawns a lightweight background PostgreSQL `LISTEN` task that tracks active snapshot
/// transitions for zero-RTT multi-replica cache invalidation. Automatically exits once
/// all [`Store`] handles sharing `cache` have been dropped.
fn spawn_snapshot_listener(pool: PgPool, cache: std::sync::Weak<ActiveSnapshotCache>) {
    let Ok(handle) = tokio::runtime::Handle::try_current() else {
        return;
    };
    handle.spawn(async move {
        loop {
            let Some(strong) = cache.upgrade() else {
                return;
            };
            strong.set_listener_ready(false);
            let mut listener = match PgListener::connect_with(&pool).await {
                Ok(l) => l,
                Err(_) => {
                    drop(strong);
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    continue;
                }
            };
            if listener.listen(SNAPSHOT_NOTIFY_CHANNEL).await.is_err() {
                drop(strong);
                tokio::time::sleep(Duration::from_millis(500)).await;
                continue;
            }
            // Force a single revalidation after (re-)subscribing so updates missed while disconnected are seen.
            strong.set_known_active_number(0);
            strong.set_listener_ready(true);
            drop(strong);

            loop {
                let recv = tokio::time::timeout(Duration::from_secs(2), listener.recv()).await;
                let Some(strong) = cache.upgrade() else {
                    return;
                };
                match recv {
                    Ok(Ok(notification)) => {
                        let parsed = notification.payload().trim().parse::<i64>().ok().filter(|&n| n > 0).unwrap_or(0);
                        strong.set_known_active_number(parsed);
                    }
                    Ok(Err(_)) => {
                        strong.set_listener_ready(false);
                        strong.set_known_active_number(0);
                        break;
                    }
                    Err(_) => {
                        // Idle timeout — loop around to re-check Weak liveness.
                    }
                }
            }
        }
    });
}

enum MapDiff<'a, K, V> {
    Removed(&'a K, &'a V),
    Added(&'a K, &'a V),
    Both(&'a K, &'a V, &'a V),
}

/// Linear O(N + M) two-pointer diff over two sorted `BTreeMap`s (zero tree lookups).
fn diff_btree_maps<'a, K: Ord, V>(prev: &'a BTreeMap<K, V>, next: &'a BTreeMap<K, V>, mut on_event: impl FnMut(MapDiff<'a, K, V>)) {
    let mut pi = prev.iter().peekable();
    let mut ni = next.iter().peekable();
    loop {
        match (pi.peek(), ni.peek()) {
            (Some(&(pk, pv)), Some(&(nk, nv))) => match pk.cmp(nk) {
                Ordering::Less => {
                    on_event(MapDiff::Removed(pk, pv));
                    pi.next();
                }
                Ordering::Greater => {
                    on_event(MapDiff::Added(nk, nv));
                    ni.next();
                }
                Ordering::Equal => {
                    on_event(MapDiff::Both(nk, pv, nv));
                    pi.next();
                    ni.next();
                }
            },
            (Some(&(pk, pv)), None) => {
                on_event(MapDiff::Removed(pk, pv));
                pi.next();
            }
            (None, Some(&(nk, nv))) => {
                on_event(MapDiff::Added(nk, nv));
                ni.next();
            }
            (None, None) => break,
        }
    }
}

/// Encodes a slice of strings as a PostgreSQL `text[]` array literal for direct `::text[]` casting
/// in `UNNEST`, avoiding JSONB serialization and per-row correlated `jsonb_array_elements_text` subqueries.
fn format_pg_text_array(items: &[String]) -> String {
    if items.is_empty() {
        return "{}".to_owned();
    }
    let cap: usize = 2 + items.iter().map(|s| s.len() + 3).sum::<usize>();
    let mut out = String::with_capacity(cap);
    out.push('{');
    for (i, item) in items.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push('"');
        for ch in item.chars() {
            if ch == '\\' || ch == '"' {
                out.push('\\');
            }
            out.push(ch);
        }
        out.push('"');
    }
    out.push('}');
    out
}

/// Applies only row-level deltas between `prev` and `next` inside the active transaction,
/// using O(N + M) sorted two-pointer diffs and avoiding full-table deletes, GIN rebuilds,
/// and FK checks on unchanged rows.
async fn apply_snapshot_delta(
    tx: &mut Transaction<'_, Postgres>,
    prev: &MergedSnapshot,
    next: &MergedSnapshot,
    number: i64,
    upsert_entities: &[(&String, &EntityRow)],
    del_entities: &[&str],
) -> Result<(), StoreError> {
    // 1. Upsert new/changed parent entities & services first so child FK references are valid.
    let mut upsert_services: Vec<(&String, &ServiceRow)> = Vec::new();
    let mut del_services: Vec<&str> = Vec::new();
    diff_btree_maps(&prev.rows.services, &next.rows.services, |ev| match ev {
        MapDiff::Removed(id, _) => del_services.push(id.as_str()),
        MapDiff::Added(id, svc) => upsert_services.push((id, svc)),
        MapDiff::Both(id, old, new) if old != new => upsert_services.push((id, new)),
        MapDiff::Both(..) => {}
    });
    bulk_write_entities(tx, upsert_entities, true).await?;
    bulk_write_services(tx, &upsert_services, true).await?;

    // 2. Compute child deltas using linear sorted merges (no HashMaps / BTreeMap probes).
    let (del_drifts, upsert_drifts) = diff_drifts(&prev.rows.drifts, &next.rows.drifts);
    bulk_delete_drifts(tx, &del_drifts).await?;

    let mut del_maint: Vec<Uuid> = Vec::new();
    let mut upsert_maint: Vec<(Uuid, &MaintenanceRow)> = Vec::new();
    diff_btree_maps(&prev.rows.maintenance, &next.rows.maintenance, |ev| match ev {
        MapDiff::Removed(id, _) => del_maint.push(*id),
        MapDiff::Added(id, m) => upsert_maint.push((*id, m)),
        MapDiff::Both(id, old, new) if old != new => upsert_maint.push((*id, new)),
        MapDiff::Both(..) => {}
    });
    bulk_delete_maintenance(tx, &del_maint).await?;

    let del_entity_services: Vec<(&str, &str)> =
        prev.rows.entity_services.difference(&next.rows.entity_services).map(|(e, s)| (e.as_str(), s.as_str())).collect();
    bulk_delete_entity_services(tx, &del_entity_services).await?;

    let del_service_aliases: Vec<(&str, &str)> =
        prev.rows.service_aliases.difference(&next.rows.service_aliases).map(|(a, s)| (a.as_str(), s.as_str())).collect();
    bulk_delete_service_aliases(tx, &del_service_aliases).await?;

    let (del_edges, upsert_edges) = diff_edges(&prev.rows.edges, &next.rows.edges);
    bulk_delete_edges(tx, &del_edges).await?;

    let mut del_aliases: Vec<(&str, &str)> = Vec::new();
    let mut upsert_aliases: Vec<((&str, &str), &str)> = Vec::new();
    diff_btree_maps(&prev.rows.aliases, &next.rows.aliases, |ev| match ev {
        MapDiff::Removed((a, e), _) => del_aliases.push((a.as_str(), e.as_str())),
        MapDiff::Added((a, e), k) => upsert_aliases.push(((a.as_str(), e.as_str()), k.as_str())),
        MapDiff::Both((a, e), old_k, new_k) if old_k != new_k => upsert_aliases.push(((a.as_str(), e.as_str()), new_k.as_str())),
        MapDiff::Both(..) => {}
    });
    bulk_delete_aliases(tx, &del_aliases).await?;

    let (del_records, upsert_records) = diff_records(&prev.records, &next.records);
    bulk_delete_records(tx, &del_records).await?;

    bulk_delete_by_text_id(tx, "DELETE FROM cadastrum.service WHERE id = ANY($1::text[])", &del_services).await?;
    bulk_delete_by_text_id(tx, "DELETE FROM cadastrum.entity WHERE id = ANY($1::text[])", del_entities).await?;

    // 3. Upsert added/changed child rows.
    bulk_write_records(tx, &upsert_records, true).await?;
    bulk_write_aliases(tx, &upsert_aliases, true).await?;
    bulk_write_edges(tx, &upsert_edges, true).await?;

    let add_service_aliases: Vec<(&str, &str)> =
        next.rows.service_aliases.difference(&prev.rows.service_aliases).map(|(a, s)| (a.as_str(), s.as_str())).collect();
    bulk_insert_service_aliases(tx, &add_service_aliases, true).await?;

    let add_entity_services: Vec<(&str, &str)> =
        next.rows.entity_services.difference(&prev.rows.entity_services).map(|(e, s)| (e.as_str(), s.as_str())).collect();
    bulk_insert_entity_services(tx, &add_entity_services, true).await?;

    bulk_write_maintenance(tx, &upsert_maint, true).await?;
    bulk_write_drifts(tx, &upsert_drifts, true).await?;

    // 4. Refresh active snapshot quality issues (stamp existing rows in-place when unchanged).
    if prev.rows.quality_issues == next.rows.quality_issues {
        if !next.rows.quality_issues.is_empty() {
            sqlx::query("UPDATE cadastrum.quality_issue SET snapshot_number = $1").bind(number).execute(&mut **tx).await?;
        }
    } else {
        sqlx::query("DELETE FROM cadastrum.quality_issue").execute(&mut **tx).await?;
        bulk_insert_quality_issues(tx, number, &next.rows.quality_issues).await?;
    }
    Ok(())
}

fn diff_edges<'a>(
    prev: &'a std::collections::BTreeSet<EdgeRow>,
    next: &'a std::collections::BTreeSet<EdgeRow>,
) -> (Vec<(&'a str, &'a str, &'a str, &'a str)>, Vec<&'a EdgeRow>) {
    let mut del = Vec::new();
    let mut ups = Vec::new();
    let mut pi = prev.iter().peekable();
    let mut ni = next.iter().peekable();
    let key = |e: &'a EdgeRow| (e.from_id.as_str(), e.to_id.as_str(), e.kind.as_str(), e.source.as_str());
    loop {
        match (pi.peek(), ni.peek()) {
            (Some(&pe), Some(&ne)) => match key(pe).cmp(&key(ne)) {
                Ordering::Less => {
                    del.push(key(pe));
                    pi.next();
                }
                Ordering::Greater => {
                    ups.push(ne);
                    ni.next();
                }
                Ordering::Equal => {
                    if pe.attrs != ne.attrs {
                        ups.push(ne);
                    }
                    pi.next();
                    ni.next();
                }
            },
            (Some(&pe), None) => {
                del.push(key(pe));
                pi.next();
            }
            (None, Some(&ne)) => {
                ups.push(ne);
                ni.next();
            }
            (None, None) => break,
        }
    }
    (del, ups)
}

fn diff_records<'a>(prev: &'a [EntityRecordProvenance], next: &'a [EntityRecordProvenance]) -> (Vec<(&'a str, &'a str)>, Vec<&'a EntityRecordProvenance>) {
    let mut p_sorted: Vec<&EntityRecordProvenance> = prev.iter().collect();
    let mut n_sorted: Vec<&EntityRecordProvenance> = next.iter().collect();
    p_sorted.sort_unstable_by(|a, b| a.source.cmp(&b.source).then_with(|| a.source_ref.cmp(&b.source_ref)));
    n_sorted.sort_unstable_by(|a, b| a.source.cmp(&b.source).then_with(|| a.source_ref.cmp(&b.source_ref)));

    let mut del = Vec::new();
    let mut ups = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < p_sorted.len() && j < n_sorted.len() {
        let pk = (p_sorted[i].source.as_str(), p_sorted[i].source_ref.as_str());
        let nk = (n_sorted[j].source.as_str(), n_sorted[j].source_ref.as_str());
        match pk.cmp(&nk) {
            Ordering::Less => {
                del.push(pk);
                i += 1;
            }
            Ordering::Greater => {
                ups.push(n_sorted[j]);
                j += 1;
            }
            Ordering::Equal => {
                if p_sorted[i] != n_sorted[j] {
                    ups.push(n_sorted[j]);
                }
                i += 1;
                j += 1;
            }
        }
    }
    while i < p_sorted.len() {
        del.push((p_sorted[i].source.as_str(), p_sorted[i].source_ref.as_str()));
        i += 1;
    }
    while j < n_sorted.len() {
        ups.push(n_sorted[j]);
        j += 1;
    }
    (del, ups)
}

fn diff_drifts<'a>(prev: &'a [DriftDiff], next: &'a [DriftDiff]) -> (Vec<(&'a str, &'a str, &'a str, &'a str)>, Vec<&'a DriftDiff>) {
    let mut p_sorted: Vec<&DriftDiff> = prev.iter().collect();
    let mut n_sorted: Vec<&DriftDiff> = next.iter().collect();
    let cmp_drift = |a: &&DriftDiff, b: &&DriftDiff| {
        a.entity_id
            .cmp(&b.entity_id)
            .then_with(|| a.source.cmp(&b.source))
            .then_with(|| a.source_ref.cmp(&b.source_ref))
            .then_with(|| a.field_path.cmp(&b.field_path))
    };
    p_sorted.sort_unstable_by(cmp_drift);
    n_sorted.sort_unstable_by(cmp_drift);
    let key = |d: &'a DriftDiff| (d.entity_id.as_str(), d.source.as_str(), d.source_ref.as_str(), d.field_path.as_str());

    let mut del = Vec::new();
    let mut ups = Vec::new();
    let (mut i, mut j) = (0usize, 0usize);
    while i < p_sorted.len() && j < n_sorted.len() {
        let pk = key(p_sorted[i]);
        let nk = key(n_sorted[j]);
        match pk.cmp(&nk) {
            Ordering::Less => {
                del.push(pk);
                i += 1;
            }
            Ordering::Greater => {
                ups.push(n_sorted[j]);
                j += 1;
            }
            Ordering::Equal => {
                if p_sorted[i] != n_sorted[j] {
                    ups.push(n_sorted[j]);
                }
                i += 1;
                j += 1;
            }
        }
    }
    while i < p_sorted.len() {
        del.push(key(p_sorted[i]));
        i += 1;
    }
    while j < n_sorted.len() {
        ups.push(n_sorted[j]);
        j += 1;
    }
    (del, ups)
}

async fn bulk_delete_by_text_id(tx: &mut Transaction<'_, Postgres>, sql: &'static str, ids: &[&str]) -> Result<(), StoreError> {
    for chunk in ids.chunks(BULK_CHUNK_SIZE) {
        sqlx::query(sql).bind(chunk).execute(&mut **tx).await?;
    }
    Ok(())
}

async fn bulk_delete_maintenance(tx: &mut Transaction<'_, Postgres>, ids: &[Uuid]) -> Result<(), StoreError> {
    for chunk in ids.chunks(BULK_CHUNK_SIZE) {
        sqlx::query("DELETE FROM cadastrum.maintenance_window WHERE id = ANY($1::uuid[])").bind(chunk).execute(&mut **tx).await?;
    }
    Ok(())
}

async fn bulk_delete_records(tx: &mut Transaction<'_, Postgres>, keys: &[(&str, &str)]) -> Result<(), StoreError> {
    for chunk in keys.chunks(BULK_CHUNK_SIZE) {
        let sources: Vec<&str> = chunk.iter().map(|(s, _)| *s).collect();
        let refs: Vec<&str> = chunk.iter().map(|(_, r)| *r).collect();
        sqlx::query("DELETE FROM cadastrum.entity_record WHERE (source, source_ref) IN (SELECT * FROM UNNEST($1::text[], $2::text[]))")
            .bind(&sources)
            .bind(&refs)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

async fn bulk_delete_aliases(tx: &mut Transaction<'_, Postgres>, keys: &[(&str, &str)]) -> Result<(), StoreError> {
    for chunk in keys.chunks(BULK_CHUNK_SIZE) {
        let aliases: Vec<&str> = chunk.iter().map(|(a, _)| *a).collect();
        let entities: Vec<&str> = chunk.iter().map(|(_, e)| *e).collect();
        sqlx::query("DELETE FROM cadastrum.entity_alias WHERE (alias, entity_id) IN (SELECT * FROM UNNEST($1::text[], $2::text[]))")
            .bind(&aliases)
            .bind(&entities)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

async fn bulk_delete_edges(tx: &mut Transaction<'_, Postgres>, keys: &[(&str, &str, &str, &str)]) -> Result<(), StoreError> {
    for chunk in keys.chunks(BULK_CHUNK_SIZE) {
        let froms: Vec<&str> = chunk.iter().map(|(f, _, _, _)| *f).collect();
        let tos: Vec<&str> = chunk.iter().map(|(_, t, _, _)| *t).collect();
        let kinds: Vec<&str> = chunk.iter().map(|(_, _, k, _)| *k).collect();
        let sources: Vec<&str> = chunk.iter().map(|(_, _, _, s)| *s).collect();
        sqlx::query(
            "DELETE FROM cadastrum.entity_edge WHERE (from_id, to_id, kind, source) IN (SELECT * FROM UNNEST($1::text[], $2::text[], $3::text[], $4::text[]))",
        )
        .bind(&froms)
        .bind(&tos)
        .bind(&kinds)
        .bind(&sources)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

async fn bulk_delete_service_aliases(tx: &mut Transaction<'_, Postgres>, keys: &[(&str, &str)]) -> Result<(), StoreError> {
    for chunk in keys.chunks(BULK_CHUNK_SIZE) {
        let aliases: Vec<&str> = chunk.iter().map(|(a, _)| *a).collect();
        let services: Vec<&str> = chunk.iter().map(|(_, s)| *s).collect();
        sqlx::query("DELETE FROM cadastrum.service_alias WHERE (alias, service_id) IN (SELECT * FROM UNNEST($1::text[], $2::text[]))")
            .bind(&aliases)
            .bind(&services)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

async fn bulk_delete_entity_services(tx: &mut Transaction<'_, Postgres>, keys: &[(&str, &str)]) -> Result<(), StoreError> {
    for chunk in keys.chunks(BULK_CHUNK_SIZE) {
        let entities: Vec<&str> = chunk.iter().map(|(e, _)| *e).collect();
        let services: Vec<&str> = chunk.iter().map(|(_, s)| *s).collect();
        sqlx::query("DELETE FROM cadastrum.entity_service WHERE (entity_id, service_id) IN (SELECT * FROM UNNEST($1::text[], $2::text[]))")
            .bind(&entities)
            .bind(&services)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

async fn bulk_delete_drifts(tx: &mut Transaction<'_, Postgres>, keys: &[(&str, &str, &str, &str)]) -> Result<(), StoreError> {
    for chunk in keys.chunks(BULK_CHUNK_SIZE) {
        let entities: Vec<&str> = chunk.iter().map(|(e, _, _, _)| *e).collect();
        let sources: Vec<&str> = chunk.iter().map(|(_, s, _, _)| *s).collect();
        let refs: Vec<&str> = chunk.iter().map(|(_, _, r, _)| *r).collect();
        let fields: Vec<&str> = chunk.iter().map(|(_, _, _, f)| *f).collect();
        sqlx::query(
            "DELETE FROM cadastrum.entity_drift WHERE (entity_id, source, source_ref, field_path) IN (SELECT * FROM UNNEST($1::text[], $2::text[], $3::text[], $4::text[]))",
        )
        .bind(&entities)
        .bind(&sources)
        .bind(&refs)
        .bind(&fields)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

async fn bulk_write_entities(tx: &mut Transaction<'_, Postgres>, items: &[(&String, &EntityRow)], upsert: bool) -> Result<(), StoreError> {
    let sql = if upsert {
        "INSERT INTO cadastrum.entity \
         (id, name, class, source_type, subtype, state, owner_group, owner_group_source, org_path, attrs, provenance, updated_at) \
         SELECT u.id, u.name, u.class, u.source_type, u.subtype, u.state, u.owner_group, u.owner_group_source, \
                u.org_path::text[], u.attrs, u.provenance, now() \
         FROM UNNEST($1::text[], $2::text[], $3::text[], $4::text[], $5::text[], $6::text[], $7::text[], $8::text[], $9::text[], $10::jsonb[], $11::jsonb[]) \
              AS u(id, name, class, source_type, subtype, state, owner_group, owner_group_source, org_path, attrs, provenance) \
         ON CONFLICT (id) DO UPDATE SET \
            name = EXCLUDED.name, class = EXCLUDED.class, source_type = EXCLUDED.source_type, subtype = EXCLUDED.subtype, \
            state = EXCLUDED.state, owner_group = EXCLUDED.owner_group, owner_group_source = EXCLUDED.owner_group_source, \
            org_path = EXCLUDED.org_path, attrs = EXCLUDED.attrs, provenance = EXCLUDED.provenance, updated_at = now()"
    } else {
        "INSERT INTO cadastrum.entity \
         (id, name, class, source_type, subtype, state, owner_group, owner_group_source, org_path, attrs, provenance, updated_at) \
         SELECT u.id, u.name, u.class, u.source_type, u.subtype, u.state, u.owner_group, u.owner_group_source, \
                u.org_path::text[], u.attrs, u.provenance, now() \
         FROM UNNEST($1::text[], $2::text[], $3::text[], $4::text[], $5::text[], $6::text[], $7::text[], $8::text[], $9::text[], $10::jsonb[], $11::jsonb[]) \
              AS u(id, name, class, source_type, subtype, state, owner_group, owner_group_source, org_path, attrs, provenance)"
    };
    for chunk in items.chunks(BULK_CHUNK_SIZE) {
        let len = chunk.len();
        let mut ids = Vec::with_capacity(len);
        let mut names = Vec::with_capacity(len);
        let mut classes = Vec::with_capacity(len);
        let mut source_types = Vec::with_capacity(len);
        let mut subtypes = Vec::with_capacity(len);
        let mut states = Vec::with_capacity(len);
        let mut owner_groups = Vec::with_capacity(len);
        let mut owner_group_sources = Vec::with_capacity(len);
        let mut org_paths = Vec::with_capacity(len);
        let mut attrs = Vec::with_capacity(len);
        let mut provenances = Vec::with_capacity(len);
        for &(id, ent) in chunk {
            ids.push(id.as_str());
            names.push(ent.name.as_str());
            classes.push(ent.class.as_str());
            source_types.push(ent.source_type.as_deref());
            subtypes.push(ent.subtype.as_deref());
            states.push(ent.state.as_str());
            owner_groups.push(ent.owner_group.as_deref());
            owner_group_sources.push(ent.owner_group_source.as_deref());
            org_paths.push(format_pg_text_array(&ent.org_path));
            attrs.push(SqlxJson(&ent.attrs));
            provenances.push(SqlxJson(&ent.provenance));
        }
        sqlx::query(sql)
            .bind(&ids)
            .bind(&names)
            .bind(&classes)
            .bind(&source_types)
            .bind(&subtypes)
            .bind(&states)
            .bind(&owner_groups)
            .bind(&owner_group_sources)
            .bind(&org_paths)
            .bind(&attrs)
            .bind(&provenances)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

async fn bulk_write_records(tx: &mut Transaction<'_, Postgres>, records: &[&EntityRecordProvenance], upsert: bool) -> Result<(), StoreError> {
    let sql = if upsert {
        "INSERT INTO cadastrum.entity_record (source, source_ref, entity_id, desired_spec, actual_result, observed_at) \
         SELECT * FROM UNNEST($1::text[], $2::text[], $3::text[], $4::jsonb[], $5::jsonb[], $6::text[]) \
         ON CONFLICT (source, source_ref) DO UPDATE SET \
            entity_id = EXCLUDED.entity_id, desired_spec = EXCLUDED.desired_spec, \
            actual_result = EXCLUDED.actual_result, observed_at = EXCLUDED.observed_at"
    } else {
        "INSERT INTO cadastrum.entity_record (source, source_ref, entity_id, desired_spec, actual_result, observed_at) \
         SELECT * FROM UNNEST($1::text[], $2::text[], $3::text[], $4::jsonb[], $5::jsonb[], $6::text[])"
    };
    for chunk in records.chunks(BULK_CHUNK_SIZE) {
        let len = chunk.len();
        let mut sources = Vec::with_capacity(len);
        let mut source_refs = Vec::with_capacity(len);
        let mut entity_ids = Vec::with_capacity(len);
        let mut desired_specs = Vec::with_capacity(len);
        let mut actual_results = Vec::with_capacity(len);
        let mut observed_ats = Vec::with_capacity(len);
        for rec in chunk {
            sources.push(rec.source.as_str());
            source_refs.push(rec.source_ref.as_str());
            entity_ids.push(rec.entity_id.as_str());
            desired_specs.push(rec.desired_spec.as_ref().map(SqlxJson));
            actual_results.push(rec.actual_result.as_ref().map(SqlxJson));
            observed_ats.push(rec.observed_at.as_deref());
        }
        sqlx::query(sql)
            .bind(&sources)
            .bind(&source_refs)
            .bind(&entity_ids)
            .bind(&desired_specs)
            .bind(&actual_results)
            .bind(&observed_ats)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

async fn bulk_write_aliases(tx: &mut Transaction<'_, Postgres>, items: &[((&str, &str), &str)], upsert: bool) -> Result<(), StoreError> {
    let sql = if upsert {
        "INSERT INTO cadastrum.entity_alias (alias, entity_id, kind) \
         SELECT * FROM UNNEST($1::text[], $2::text[], $3::text[]) \
         ON CONFLICT (alias, entity_id) DO UPDATE SET kind = EXCLUDED.kind"
    } else {
        "INSERT INTO cadastrum.entity_alias (alias, entity_id, kind) \
         SELECT * FROM UNNEST($1::text[], $2::text[], $3::text[])"
    };
    for chunk in items.chunks(BULK_CHUNK_SIZE) {
        let len = chunk.len();
        let mut col_alias = Vec::with_capacity(len);
        let mut col_entity = Vec::with_capacity(len);
        let mut col_kind = Vec::with_capacity(len);
        for &((alias, entity_id), kind) in chunk {
            col_alias.push(alias);
            col_entity.push(entity_id);
            col_kind.push(kind);
        }
        sqlx::query(sql).bind(&col_alias).bind(&col_entity).bind(&col_kind).execute(&mut **tx).await?;
    }
    Ok(())
}

async fn bulk_write_edges(tx: &mut Transaction<'_, Postgres>, items: &[&EdgeRow], upsert: bool) -> Result<(), StoreError> {
    let sql = if upsert {
        "INSERT INTO cadastrum.entity_edge (from_id, to_id, kind, source, attrs) \
         SELECT * FROM UNNEST($1::text[], $2::text[], $3::text[], $4::text[], $5::jsonb[]) \
         ON CONFLICT (from_id, to_id, kind, source) DO UPDATE SET attrs = EXCLUDED.attrs"
    } else {
        "INSERT INTO cadastrum.entity_edge (from_id, to_id, kind, source, attrs) \
         SELECT * FROM UNNEST($1::text[], $2::text[], $3::text[], $4::text[], $5::jsonb[])"
    };
    for chunk in items.chunks(BULK_CHUNK_SIZE) {
        let len = chunk.len();
        let mut from_ids = Vec::with_capacity(len);
        let mut to_ids = Vec::with_capacity(len);
        let mut kinds = Vec::with_capacity(len);
        let mut sources = Vec::with_capacity(len);
        let mut attrs = Vec::with_capacity(len);
        for edge in chunk {
            from_ids.push(edge.from_id.as_str());
            to_ids.push(edge.to_id.as_str());
            kinds.push(edge.kind.as_str());
            sources.push(edge.source.as_str());
            attrs.push(SqlxJson(&edge.attrs));
        }
        sqlx::query(sql).bind(&from_ids).bind(&to_ids).bind(&kinds).bind(&sources).bind(&attrs).execute(&mut **tx).await?;
    }
    Ok(())
}

async fn bulk_write_services(tx: &mut Transaction<'_, Postgres>, items: &[(&String, &ServiceRow)], upsert: bool) -> Result<(), StoreError> {
    let sql = if upsert {
        "INSERT INTO cadastrum.service \
         (id, name, criticality, hours, owner_group, owner_group_source, itsm_ref, parent_id, org_path, attrs) \
         SELECT u.id, u.name, u.criticality, u.hours, u.owner_group, u.owner_group_source, u.itsm_ref, u.parent_id, \
                u.org_path::text[], u.attrs \
         FROM UNNEST($1::text[], $2::text[], $3::int4[], $4::text[], $5::text[], $6::text[], $7::text[], $8::text[], $9::text[], $10::jsonb[]) \
              AS u(id, name, criticality, hours, owner_group, owner_group_source, itsm_ref, parent_id, org_path, attrs) \
         ON CONFLICT (id) DO UPDATE SET \
            name = EXCLUDED.name, criticality = EXCLUDED.criticality, hours = EXCLUDED.hours, \
            owner_group = EXCLUDED.owner_group, owner_group_source = EXCLUDED.owner_group_source, \
            itsm_ref = EXCLUDED.itsm_ref, parent_id = EXCLUDED.parent_id, org_path = EXCLUDED.org_path, attrs = EXCLUDED.attrs"
    } else {
        "INSERT INTO cadastrum.service \
         (id, name, criticality, hours, owner_group, owner_group_source, itsm_ref, parent_id, org_path, attrs) \
         SELECT u.id, u.name, u.criticality, u.hours, u.owner_group, u.owner_group_source, u.itsm_ref, u.parent_id, \
                u.org_path::text[], u.attrs \
         FROM UNNEST($1::text[], $2::text[], $3::int4[], $4::text[], $5::text[], $6::text[], $7::text[], $8::text[], $9::text[], $10::jsonb[]) \
              AS u(id, name, criticality, hours, owner_group, owner_group_source, itsm_ref, parent_id, org_path, attrs)"
    };
    for chunk in items.chunks(BULK_CHUNK_SIZE) {
        let len = chunk.len();
        let mut ids = Vec::with_capacity(len);
        let mut names = Vec::with_capacity(len);
        let mut criticalities = Vec::with_capacity(len);
        let mut hours = Vec::with_capacity(len);
        let mut owner_groups = Vec::with_capacity(len);
        let mut owner_group_sources = Vec::with_capacity(len);
        let mut itsm_refs = Vec::with_capacity(len);
        let mut parent_ids = Vec::with_capacity(len);
        let mut org_paths = Vec::with_capacity(len);
        let mut attrs = Vec::with_capacity(len);
        for &(id, svc) in chunk {
            ids.push(id.as_str());
            names.push(svc.name.as_str());
            criticalities.push(svc.criticality);
            hours.push(svc.hours.as_deref());
            owner_groups.push(svc.owner_group.as_deref());
            owner_group_sources.push(svc.owner_group_source.as_deref());
            itsm_refs.push(svc.itsm_ref.as_deref());
            parent_ids.push(svc.parent_id.as_deref());
            org_paths.push(format_pg_text_array(&svc.org_path));
            attrs.push(SqlxJson(&svc.attrs));
        }
        sqlx::query(sql)
            .bind(&ids)
            .bind(&names)
            .bind(&criticalities)
            .bind(&hours)
            .bind(&owner_groups)
            .bind(&owner_group_sources)
            .bind(&itsm_refs)
            .bind(&parent_ids)
            .bind(&org_paths)
            .bind(&attrs)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

async fn bulk_insert_service_aliases(tx: &mut Transaction<'_, Postgres>, items: &[(&str, &str)], on_conflict_do_nothing: bool) -> Result<(), StoreError> {
    let sql = if on_conflict_do_nothing {
        "INSERT INTO cadastrum.service_alias (alias, service_id) SELECT * FROM UNNEST($1::text[], $2::text[]) ON CONFLICT DO NOTHING"
    } else {
        "INSERT INTO cadastrum.service_alias (alias, service_id) SELECT * FROM UNNEST($1::text[], $2::text[])"
    };
    for chunk in items.chunks(BULK_CHUNK_SIZE) {
        let len = chunk.len();
        let mut aliases = Vec::with_capacity(len);
        let mut service_ids = Vec::with_capacity(len);
        for &(alias, service_id) in chunk {
            aliases.push(alias);
            service_ids.push(service_id);
        }
        sqlx::query(sql).bind(&aliases).bind(&service_ids).execute(&mut **tx).await?;
    }
    Ok(())
}

async fn bulk_insert_entity_services(tx: &mut Transaction<'_, Postgres>, items: &[(&str, &str)], on_conflict_do_nothing: bool) -> Result<(), StoreError> {
    let sql = if on_conflict_do_nothing {
        "INSERT INTO cadastrum.entity_service (entity_id, service_id) SELECT * FROM UNNEST($1::text[], $2::text[]) ON CONFLICT DO NOTHING"
    } else {
        "INSERT INTO cadastrum.entity_service (entity_id, service_id) SELECT * FROM UNNEST($1::text[], $2::text[])"
    };
    for chunk in items.chunks(BULK_CHUNK_SIZE) {
        let len = chunk.len();
        let mut entity_ids = Vec::with_capacity(len);
        let mut service_ids = Vec::with_capacity(len);
        for &(entity_id, service_id) in chunk {
            entity_ids.push(entity_id);
            service_ids.push(service_id);
        }
        sqlx::query(sql).bind(&entity_ids).bind(&service_ids).execute(&mut **tx).await?;
    }
    Ok(())
}

async fn bulk_write_maintenance(tx: &mut Transaction<'_, Postgres>, items: &[(Uuid, &MaintenanceRow)], upsert: bool) -> Result<(), StoreError> {
    let sql = if upsert {
        "INSERT INTO cadastrum.maintenance_window (id, entity_id, service_id, starts_at, ends_at, reason) \
         SELECT u.id, u.entity_id, u.service_id, \
                to_timestamp(u.starts_at_micros::double precision / 1000000.0), \
                to_timestamp(u.ends_at_micros::double precision / 1000000.0), \
                u.reason \
         FROM UNNEST($1::uuid[], $2::text[], $3::text[], $4::int8[], $5::int8[], $6::text[]) \
              AS u(id, entity_id, service_id, starts_at_micros, ends_at_micros, reason) \
         ON CONFLICT (id) DO UPDATE SET \
            entity_id = EXCLUDED.entity_id, service_id = EXCLUDED.service_id, \
            starts_at = EXCLUDED.starts_at, ends_at = EXCLUDED.ends_at, reason = EXCLUDED.reason"
    } else {
        "INSERT INTO cadastrum.maintenance_window (id, entity_id, service_id, starts_at, ends_at, reason) \
         SELECT u.id, u.entity_id, u.service_id, \
                to_timestamp(u.starts_at_micros::double precision / 1000000.0), \
                to_timestamp(u.ends_at_micros::double precision / 1000000.0), \
                u.reason \
         FROM UNNEST($1::uuid[], $2::text[], $3::text[], $4::int8[], $5::int8[], $6::text[]) \
              AS u(id, entity_id, service_id, starts_at_micros, ends_at_micros, reason)"
    };
    for chunk in items.chunks(BULK_CHUNK_SIZE) {
        let len = chunk.len();
        let mut ids = Vec::with_capacity(len);
        let mut entity_ids = Vec::with_capacity(len);
        let mut service_ids = Vec::with_capacity(len);
        let mut starts = Vec::with_capacity(len);
        let mut ends = Vec::with_capacity(len);
        let mut reasons = Vec::with_capacity(len);
        for &(id, m) in chunk {
            ids.push(id);
            entity_ids.push(m.entity_id.as_deref());
            service_ids.push(m.service_id.as_deref());
            starts.push(m.starts_at_micros);
            ends.push(m.ends_at_micros);
            reasons.push(m.reason.as_deref());
        }
        sqlx::query(sql).bind(&ids).bind(&entity_ids).bind(&service_ids).bind(&starts).bind(&ends).bind(&reasons).execute(&mut **tx).await?;
    }
    Ok(())
}

async fn bulk_write_drifts(tx: &mut Transaction<'_, Postgres>, drifts: &[&DriftDiff], upsert: bool) -> Result<(), StoreError> {
    let sql = if upsert {
        "INSERT INTO cadastrum.entity_drift (entity_id, source, source_ref, field_path, desired, actual) \
         SELECT * FROM UNNEST($1::text[], $2::text[], $3::text[], $4::text[], $5::jsonb[], $6::jsonb[]) \
         ON CONFLICT (entity_id, source, source_ref, field_path) DO UPDATE SET desired = EXCLUDED.desired, actual = EXCLUDED.actual"
    } else {
        "INSERT INTO cadastrum.entity_drift (entity_id, source, source_ref, field_path, desired, actual) \
         SELECT * FROM UNNEST($1::text[], $2::text[], $3::text[], $4::text[], $5::jsonb[], $6::jsonb[])"
    };
    for chunk in drifts.chunks(BULK_CHUNK_SIZE) {
        let len = chunk.len();
        let mut entity_ids = Vec::with_capacity(len);
        let mut sources = Vec::with_capacity(len);
        let mut source_refs = Vec::with_capacity(len);
        let mut field_paths = Vec::with_capacity(len);
        let mut desireds = Vec::with_capacity(len);
        let mut actuals = Vec::with_capacity(len);
        for drift in chunk {
            entity_ids.push(drift.entity_id.as_str());
            sources.push(drift.source.as_str());
            source_refs.push(drift.source_ref.as_str());
            field_paths.push(drift.field_path.as_str());
            desireds.push(SqlxJson(&drift.desired));
            actuals.push(SqlxJson(&drift.actual));
        }
        sqlx::query(sql).bind(&entity_ids).bind(&sources).bind(&source_refs).bind(&field_paths).bind(&desireds).bind(&actuals).execute(&mut **tx).await?;
    }
    Ok(())
}

async fn bulk_insert_quality_issues(tx: &mut Transaction<'_, Postgres>, number: i64, issues: &[QualityIssue]) -> Result<(), StoreError> {
    for chunk in issues.chunks(BULK_CHUNK_SIZE) {
        let len = chunk.len();
        let mut sources = Vec::with_capacity(len);
        let mut kinds = Vec::with_capacity(len);
        let mut entity_ids = Vec::with_capacity(len);
        let mut details = Vec::with_capacity(len);
        for issue in chunk {
            sources.push(issue.source.as_str());
            kinds.push(issue.kind.as_str());
            entity_ids.push(issue.entity_id.as_deref());
            details.push(SqlxJson(&issue.detail));
        }
        sqlx::query(
            "INSERT INTO cadastrum.quality_issue (snapshot_number, source, issue_kind, entity_id, detail) \
             SELECT $1, u.source, u.issue_kind, u.entity_id, u.detail \
             FROM UNNEST($2::text[], $3::text[], $4::text[], $5::jsonb[]) AS u(source, issue_kind, entity_id, detail)",
        )
        .bind(number)
        .bind(&sources)
        .bind(&kinds)
        .bind(&entity_ids)
        .bind(&details)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

async fn bulk_insert_changes(
    tx: &mut Transaction<'_, Postgres>,
    number: i64,
    entries: &[(String, &'static str, Option<String>, Option<String>, serde_json::Value)],
) -> Result<(), StoreError> {
    for chunk in entries.chunks(BULK_CHUNK_SIZE) {
        let len = chunk.len();
        let mut entity_ids = Vec::with_capacity(len);
        let mut kinds = Vec::with_capacity(len);
        let mut old_states = Vec::with_capacity(len);
        let mut new_states = Vec::with_capacity(len);
        let mut diffs = Vec::with_capacity(len);
        for (entity_id, change_kind, old_state, new_state, diff) in chunk {
            entity_ids.push(entity_id.as_str());
            kinds.push(*change_kind);
            old_states.push(old_state.as_deref());
            new_states.push(new_state.as_deref());
            diffs.push(SqlxJson(diff));
        }
        sqlx::query(
            "INSERT INTO cadastrum.entity_change (snapshot_number, entity_id, change_kind, old_state, new_state, diff) \
             SELECT $1, u.entity_id, u.change_kind, u.old_state, u.new_state, u.diff \
             FROM UNNEST($2::text[], $3::text[], $4::text[], $5::text[], $6::jsonb[]) \
                  AS u(entity_id, change_kind, old_state, new_state, diff)",
        )
        .bind(number)
        .bind(&entity_ids)
        .bind(&kinds)
        .bind(&old_states)
        .bind(&new_states)
        .bind(&diffs)
        .execute(&mut **tx)
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cadastrum_core::{AliasRecord, EdgeRecord, EntityRecord, ServiceRecord};
    use sqlx::Executor;

    #[tokio::test]
    async fn full_snapshot_lifecycle_and_reader_role_isolation() {
        let db = crate::TestDb::create().await;
        let store = Store::connect(db.url(), 4).await.unwrap();
        store.migrate().await.unwrap();

        let mut imp = Import::default();
        let mut e = EntityRecord::new("srv-1", "api01.example.internal");
        e.class = Some("host".into());
        e.grp = Some("team-core".into());
        e.org_path = vec!["prod".into(), "payments".into()];
        e.attrs.insert("region".into(), "eu-central".into());
        e.desired_spec = Some(serde_json::json!({ "cpu": 4 }));
        e.actual_result = Some(serde_json::json!({ "cpu": 2 }));
        imp.entities.push(e);
        imp.aliases.push(AliasRecord { entity_id: "srv-1".into(), alias: "api01.example.internal".into(), kind: "fqdn".into() });
        imp.aliases.push(AliasRecord { entity_id: "srv-1".into(), alias: "10.20.0.10".into(), kind: "ip".into() });
        imp.services.push(ServiceRecord {
            id: "svc-pay".into(),
            name: "Payments API".into(),
            criticality: Some(4),
            hours: Some("24x7".into()),
            grp: Some("team-core".into()),
            itsm_ref: Some("SVC001".into()),
            parent_id: None,
            org_path: vec!["prod".into(), "payments".into()],
            attrs: BTreeMap::new(),
        });
        imp.edges.push(EdgeRecord { from_id: "srv-1".into(), to_id: "missing-hv".into(), kind: "runs_on".into(), attrs: BTreeMap::new() });

        let out = store.record_import("cmdb", "sql", &imp, &BlastGuards::default()).await.unwrap();
        assert!(matches!(out, ImportOutcome::Accepted { entity_count: 1, .. }));

        // Identical second import is unchanged.
        let out2 = store.record_import("cmdb", "sql", &imp, &BlastGuards::default()).await.unwrap();
        assert!(matches!(out2, ImportOutcome::Unchanged { .. }));

        let m = store.merge_and_activate(&ReconcileModel::default(), &BlastGuards::default()).await.unwrap();
        assert!(matches!(m, MergeOutcome::Activated { number: 1, entity_count: 1, .. }));

        // Verify catalog_v1 views work as read-only cadastrum_reader and internal cadastrum.* is blocked.
        let reader_url = db.create_login("reader", &["cadastrum_reader"]).await;
        let reader_pool = PgPool::connect(&reader_url).await.unwrap();
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM catalog_v1.entities").fetch_one(&reader_pool).await.unwrap();
        assert_eq!(count, 1);
        let drift_count: i64 = sqlx::query_scalar("SELECT count(*) FROM catalog_v1.entity_drift").fetch_one(&reader_pool).await.unwrap();
        assert_eq!(drift_count, 1);
        // Direct access to internal cadastrum schema must fail.
        assert!(reader_pool.execute("SELECT 1 FROM cadastrum.entity").await.is_err());

        // Host export & target view query.
        let hosts = store.export_hosts(&["host".into()]).await.unwrap();
        assert_eq!(hosts.len(), 1);
        assert_eq!(hosts[0].fqdn.as_deref(), Some("api01.example.internal"));

        let targets = store
            .query_targets(&TargetViewConfig {
                name: "eu-hosts".into(),
                classes: vec!["host".into()],
                where_attrs: BTreeMap::from([("region".into(), "eu-central".into())]),
                org_prefix: vec!["prod".into()],
                address_kind: "ip".into(),
            })
            .await
            .unwrap();
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0].address, "10.20.0.10");
    }

    #[tokio::test]
    async fn delta_activation_matches_reconstructed_sql_tables_exactly() {
        let db = crate::TestDb::create().await;
        let store = Store::connect(db.url(), 4).await.unwrap();
        store.migrate().await.unwrap();

        let mut imp1 = Import::default();
        for (id, name, ip, region) in [
            ("srv-1", "app01.example.internal", "10.20.0.1", "eu-central"),
            ("srv-2", "app02.example.internal", "10.20.0.2", "eu-central"),
            ("srv-3", "app03.example.internal", "10.20.0.3", "eu-west"),
        ] {
            let mut e = EntityRecord::new(id, name);
            e.class = Some("host".into());
            e.grp = Some("team-a".into());
            e.org_path = vec!["prod".into(), "core".into()];
            e.attrs.insert("region".into(), region.into());
            if id == "srv-1" {
                e.desired_spec = Some(serde_json::json!({ "cpu": 4 }));
                e.actual_result = Some(serde_json::json!({ "cpu": 2 }));
            }
            imp1.entities.push(e);
            imp1.aliases.push(AliasRecord { entity_id: id.into(), alias: name.into(), kind: "fqdn".into() });
            imp1.aliases.push(AliasRecord { entity_id: id.into(), alias: ip.into(), kind: "ip".into() });
        }
        imp1.edges.push(EdgeRecord { from_id: "srv-1".into(), to_id: "srv-2".into(), kind: "depends_on".into(), attrs: BTreeMap::new() });
        imp1.edges.push(EdgeRecord { from_id: "srv-2".into(), to_id: "srv-3".into(), kind: "runs_on".into(), attrs: BTreeMap::new() });
        imp1.services.push(ServiceRecord {
            id: "svc-1".into(),
            name: "Core".into(),
            criticality: Some(4),
            hours: Some("24x7".into()),
            grp: Some("team-a".into()),
            itsm_ref: Some("SVC1".into()),
            parent_id: None,
            org_path: vec!["prod".into()],
            attrs: BTreeMap::new(),
        });
        imp1.entity_services.push(cadastrum_core::EntityServiceRecord { entity_id: "srv-1".into(), service_id: "svc-1".into() });
        imp1.entity_services.push(cadastrum_core::EntityServiceRecord { entity_id: "srv-3".into(), service_id: "svc-1".into() });
        imp1.maintenance.push(cadastrum_core::MaintenanceRecord {
            entity_id: Some("srv-1".into()),
            service_id: None,
            starts_at_micros: 1_700_000_000_000_000,
            ends_at_micros: 1_700_003_600_000_000,
            reason: Some("patch".into()),
        });

        store.record_import("cmdb", "sql", &imp1, &BlastGuards::default()).await.unwrap();
        let m1 = store.merge_and_activate(&ReconcileModel::default(), &BlastGuards::default()).await.unwrap();
        assert!(matches!(m1, MergeOutcome::Activated { number: 1, entity_count: 3, .. }));

        // Snapshot #2: update srv-1 (attrs + clear drift), keep srv-2 unchanged, remove srv-3, add srv-4.
        let mut imp2 = Import::default();
        let mut e1 = EntityRecord::new("srv-1", "app01.example.internal");
        e1.class = Some("host".into());
        e1.grp = Some("team-b".into());
        e1.org_path = vec!["prod".into(), "payments".into()];
        e1.attrs.insert("region".into(), "eu-north".into());
        e1.desired_spec = Some(serde_json::json!({ "cpu": 4 }));
        e1.actual_result = Some(serde_json::json!({ "cpu": 4 }));
        imp2.entities.push(e1);
        imp2.aliases.push(AliasRecord { entity_id: "srv-1".into(), alias: "app01.example.internal".into(), kind: "fqdn".into() });
        imp2.aliases.push(AliasRecord { entity_id: "srv-1".into(), alias: "10.20.0.11".into(), kind: "ip".into() });

        let mut e2 = EntityRecord::new("srv-2", "app02.example.internal");
        e2.class = Some("host".into());
        e2.grp = Some("team-a".into());
        e2.org_path = vec!["prod".into(), "core".into()];
        e2.attrs.insert("region".into(), "eu-central".into());
        imp2.entities.push(e2);
        imp2.aliases.push(AliasRecord { entity_id: "srv-2".into(), alias: "app02.example.internal".into(), kind: "fqdn".into() });
        imp2.aliases.push(AliasRecord { entity_id: "srv-2".into(), alias: "10.20.0.2".into(), kind: "ip".into() });

        let mut e4 = EntityRecord::new("srv-4", "app04.example.internal");
        e4.class = Some("vm".into());
        e4.attrs.insert("region".into(), "eu-central".into());
        e4.desired_spec = Some(serde_json::json!({ "mem": 16 }));
        e4.actual_result = Some(serde_json::json!({ "mem": 8 }));
        imp2.entities.push(e4);
        imp2.aliases.push(AliasRecord { entity_id: "srv-4".into(), alias: "app04.example.internal".into(), kind: "fqdn".into() });
        imp2.aliases.push(AliasRecord { entity_id: "srv-4".into(), alias: "10.20.0.4".into(), kind: "ip".into() });

        imp2.edges.push(EdgeRecord {
            from_id: "srv-1".into(),
            to_id: "srv-2".into(),
            kind: "depends_on".into(),
            attrs: BTreeMap::from([("port".into(), "443".into())]),
        });
        imp2.edges.push(EdgeRecord { from_id: "srv-4".into(), to_id: "srv-2".into(), kind: "runs_on".into(), attrs: BTreeMap::new() });
        imp2.services.push(ServiceRecord {
            id: "svc-1".into(),
            name: "Core".into(),
            criticality: Some(3),
            hours: Some("24x7".into()),
            grp: Some("team-b".into()),
            itsm_ref: Some("SVC1".into()),
            parent_id: None,
            org_path: vec!["prod".into()],
            attrs: BTreeMap::new(),
        });
        imp2.entity_services.push(cadastrum_core::EntityServiceRecord { entity_id: "srv-1".into(), service_id: "svc-1".into() });
        imp2.entity_services.push(cadastrum_core::EntityServiceRecord { entity_id: "srv-4".into(), service_id: "svc-1".into() });

        store.record_import("cmdb", "sql", &imp2, &BlastGuards::default()).await.unwrap();
        let m2 = store.merge_and_activate(&ReconcileModel::default(), &BlastGuards::default()).await.unwrap();
        assert!(matches!(m2, MergeOutcome::Activated { number: 2, entity_count: 3, .. }));

        let cached = store.active_snapshot_cached().await.unwrap().unwrap();
        let reconstructed = store.reconstruct_active_snapshot().await.unwrap();

        assert_eq!(reconstructed.rows.entities, cached.snapshot.rows.entities);
        assert_eq!(reconstructed.rows.aliases, cached.snapshot.rows.aliases);
        assert_eq!(reconstructed.rows.edges, cached.snapshot.rows.edges);
        assert_eq!(reconstructed.rows.services, cached.snapshot.rows.services);
        assert_eq!(reconstructed.rows.service_aliases, cached.snapshot.rows.service_aliases);
        assert_eq!(reconstructed.rows.entity_services, cached.snapshot.rows.entity_services);
        assert_eq!(reconstructed.rows.maintenance, cached.snapshot.rows.maintenance);
        assert_eq!(reconstructed.rows.drifts, cached.snapshot.rows.drifts);
        let mut rec_a = reconstructed.records;
        let mut rec_b = cached.snapshot.records.clone();
        rec_a.sort_by(|x, y| (&x.source, &x.source_ref).cmp(&(&y.source, &y.source_ref)));
        rec_b.sort_by(|x, y| (&x.source, &x.source_ref).cmp(&(&y.source, &y.source_ref)));
        assert_eq!(rec_a, rec_b);
    }

    #[tokio::test]
    async fn cached_list_detail_array_escaping_and_multi_replica_notify() {
        let db = crate::TestDb::create().await;
        let replica_a = Store::connect(db.url(), 4).await.unwrap();
        replica_a.migrate().await.unwrap();
        let replica_b = Store::connect(db.url(), 4).await.unwrap();

        // Give the background PgListener a brief moment to subscribe on replica_b.
        tokio::time::sleep(Duration::from_millis(50)).await;

        let mut imp1 = Import::default();
        let mut e1 = EntityRecord::new("srv-1", "alpha.example.internal");
        e1.class = Some("host".into());
        e1.grp = Some("team-alpha".into());
        // Exercise tricky PG text[] array characters (quotes, backslash, comma, braces, literal "NULL").
        e1.org_path = vec!["prod".into(), r#"dept,"a\b"{x}"#.into(), "NULL".into()];
        e1.attrs.insert("region".into(), "eu-central".into());
        imp1.entities.push(e1);
        imp1.aliases.push(AliasRecord { entity_id: "srv-1".into(), alias: "alpha.example.internal".into(), kind: "fqdn".into() });
        imp1.aliases.push(AliasRecord { entity_id: "srv-1".into(), alias: "10.30.0.1".into(), kind: "ip".into() });

        replica_a.record_import("cmdb", "sql", &imp1, &BlastGuards::default()).await.unwrap();
        replica_a.merge_and_activate(&ReconcileModel::default(), &BlastGuards::default()).await.unwrap();

        // Verify PostgreSQL stored exact org_path elements via format_pg_text_array.
        let db_org_path: Vec<String> =
            sqlx::query_scalar("SELECT org_path FROM cadastrum.entity WHERE id = 'cmdb/srv-1'").fetch_one(replica_a.pool()).await.unwrap();
        assert_eq!(db_org_path, vec!["prod", r#"dept,"a\b"{x}"#, "NULL"]);

        // Warm replica_b cache on snapshot #1 and verify cached list_entities + get_entity_detail.
        let (items, total) =
            replica_b.list_entities(&EntityFilter { q: Some("10.30.0.1".into()), class: Some("host".into()), limit: 50, ..Default::default() }).await.unwrap();
        assert_eq!(total, 1);
        assert_eq!(items[0].id, "cmdb/srv-1");
        let detail = replica_b.get_entity_detail("cmdb/srv-1").await.unwrap().unwrap();
        assert_eq!(detail.entity.name, "alpha.example.internal");
        assert!(detail.aliases.iter().any(|(a, k)| a == "10.30.0.1" && k == "ip"));

        // Activate snapshot #2 on replica_a and verify replica_b invalidates via LISTEN/NOTIFY.
        let mut imp2 = imp1.clone();
        let mut e2 = EntityRecord::new("srv-2", "beta.example.internal");
        e2.class = Some("vm".into());
        imp2.entities.push(e2);
        replica_a.record_import("cmdb", "sql", &imp2, &BlastGuards::default()).await.unwrap();
        replica_a.merge_and_activate(&ReconcileModel::default(), &BlastGuards::default()).await.unwrap();

        let mut seen_snap_2 = false;
        for _ in 0..40 {
            if replica_b.active_snapshot_number().await.unwrap() == Some(2) {
                seen_snap_2 = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        assert!(seen_snap_2, "replica_b did not receive snapshot #2 notification");
        let (items2, total2) = replica_b.list_entities(&EntityFilter { limit: 50, ..Default::default() }).await.unwrap();
        assert_eq!(total2, 2);
        assert_eq!(items2.len(), 2);
    }
}
