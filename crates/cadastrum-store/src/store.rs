//! PostgreSQL 18 store implementation: migrations, zstd import & snapshot
//! persistence, atomic delta activation, change-log auditing, and consumer queries.

use std::collections::{BTreeMap, HashMap};

use cadastrum_core::{
    BlastGuards, DriftDiff, EdgeRow, EntityRecordProvenance, EntityRow, EntityState, GuardError, Import, MaintenanceRow, MergeError, MergedSnapshot,
    QualityIssue, QualityIssueKind, ReconcileModel, ServiceRow, SnapshotRows, SourceImport, TargetViewConfig, evaluate_import_guards, evaluate_snapshot_guards,
    merge,
};
use serde::{Deserialize, Serialize};
use sqlx::{PgPool, Postgres, Row, Transaction};
use uuid::Uuid;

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
}

impl Store {
    pub fn new(pool: PgPool) -> Self {
        Self { pool }
    }

    pub async fn connect(database_url: &str, max_connections: u32) -> Result<Self, StoreError> {
        let pool = sqlx::postgres::PgPoolOptions::new().max_connections(max_connections).connect(database_url).await?;
        Ok(Self { pool })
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
        let (ndjson, hash) = import.to_canonical_ndjson()?;
        let counts = import.counts_json();
        let entity_count = import.entities.len() as u64;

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

        let compressed = zstd::bulk::compress(&ndjson, 3)?;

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

        let accepted: Vec<(Uuid, String, String, Vec<u8>)> =
            sqlx::query_as("SELECT id, source, source_kind, content FROM cadastrum.source_import WHERE state = 'accepted' ORDER BY source")
                .fetch_all(&mut *tx)
                .await?;

        let import_ids: Vec<Uuid> = accepted.iter().map(|(id, _, _, _)| *id).collect();

        // Check active snapshot.
        let active: Option<(Uuid, i64, Vec<Uuid>, serde_json::Value)> =
            sqlx::query_as("SELECT id, number, imports, counts FROM cadastrum.catalog_snapshot WHERE state = 'active'").fetch_optional(&mut *tx).await?;

        if let Some((_, active_number, ref active_imports, _)) = active
            && *active_imports == import_ids
        {
            tx.commit().await?;
            return Ok(MergeOutcome::Unchanged { active_number });
        }

        let mut decoded: Vec<(String, String, Import)> = Vec::with_capacity(accepted.len());
        for (_, source, kind, blob) in accepted {
            let raw = zstd::stream::decode_all(blob.as_slice())?;
            let imp = Import::from_ndjson(&raw)?;
            decoded.push((source, kind, imp));
        }

        // Load prior (source, source_ref) -> entity_id for stable IDs.
        let prior_rows: Vec<(String, String, String)> =
            sqlx::query_as("SELECT source, source_ref, entity_id FROM cadastrum.entity_record").fetch_all(&mut *tx).await?;
        let prior: HashMap<(String, String), String> = prior_rows.into_iter().map(|(s, r, e)| ((s, r), e)).collect();

        // Load previous active entity states for change-log delta calculation.
        let prev_entities: HashMap<String, (String, serde_json::Value)> =
            sqlx::query_as::<_, (String, String, serde_json::Value)>("SELECT id, state, attrs FROM cadastrum.entity")
                .fetch_all(&mut *tx)
                .await?
                .into_iter()
                .map(|(id, st, attrs)| (id, (st, attrs)))
                .collect();

        let source_imports: Vec<SourceImport<'_>> =
            decoded.iter().map(|(name, kind, imp)| SourceImport { name: name.as_str(), kind: kind.as_str(), import: imp }).collect();

        let snapshot_id = Uuid::now_v7();
        let merged = match merge(&source_imports, model, &model.precedence, &prior) {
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

        let prev_entity_count = active.as_ref().and_then(|(_, _, _, c)| c.get("entities").and_then(serde_json::Value::as_u64));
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

        // Compute transition changes against prior active entities.
        let mut created = 0usize;
        let mut updated = 0usize;
        let mut removed = 0usize;
        let mut change_entries: Vec<(String, &'static str, Option<String>, Option<String>, serde_json::Value)> = Vec::new();
        for (id, row) in &merged.rows.entities {
            let new_attrs = serde_json::to_value(&row.attrs)?;
            let new_state = row.state.as_str().to_owned();
            match prev_entities.get(id) {
                None => {
                    created += 1;
                    change_entries.push((id.clone(), "created", None, Some(new_state), serde_json::json!({ "class": row.class })));
                }
                Some((old_state, old_attrs)) if *old_state != new_state || *old_attrs != new_attrs => {
                    updated += 1;
                    change_entries.push((
                        id.clone(),
                        "updated",
                        Some(old_state.clone()),
                        Some(new_state),
                        serde_json::json!({ "old_attrs": old_attrs, "new_attrs": new_attrs }),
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

        let number: i64 = sqlx::query_scalar("SELECT nextval('cadastrum.catalog_snapshot_number')").fetch_one(&mut *tx).await?;

        if let Some((old_snap_id, _, _, _)) = active {
            sqlx::query("UPDATE cadastrum.catalog_snapshot SET state = 'superseded' WHERE id = $1").bind(old_snap_id).execute(&mut *tx).await?;
        }

        // Replace active reconciled tables atomically inside the transaction.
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

        for (id, ent) in &merged.rows.entities {
            sqlx::query(
                "INSERT INTO cadastrum.entity \
                 (id, name, class, source_type, subtype, state, owner_group, owner_group_source, org_path, attrs, provenance, updated_at) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, now())",
            )
            .bind(id)
            .bind(&ent.name)
            .bind(&ent.class)
            .bind(&ent.source_type)
            .bind(&ent.subtype)
            .bind(ent.state.as_str())
            .bind(&ent.owner_group)
            .bind(&ent.owner_group_source)
            .bind(&ent.org_path)
            .bind(serde_json::to_value(&ent.attrs)?)
            .bind(serde_json::to_value(&ent.provenance)?)
            .execute(&mut *tx)
            .await?;
        }

        for rec in &merged.records {
            sqlx::query(
                "INSERT INTO cadastrum.entity_record (source, source_ref, entity_id, desired_spec, actual_result, observed_at) \
                 VALUES ($1, $2, $3, $4, $5, $6)",
            )
            .bind(&rec.source)
            .bind(&rec.source_ref)
            .bind(&rec.entity_id)
            .bind(&rec.desired_spec)
            .bind(&rec.actual_result)
            .bind(&rec.observed_at)
            .execute(&mut *tx)
            .await?;
        }

        for ((alias, entity_id), kind) in &merged.rows.aliases {
            sqlx::query("INSERT INTO cadastrum.entity_alias (alias, entity_id, kind) VALUES ($1, $2, $3)")
                .bind(alias)
                .bind(entity_id)
                .bind(kind)
                .execute(&mut *tx)
                .await?;
        }

        for edge in &merged.rows.edges {
            sqlx::query("INSERT INTO cadastrum.entity_edge (from_id, to_id, kind, source, attrs) VALUES ($1, $2, $3, $4, $5)")
                .bind(&edge.from_id)
                .bind(&edge.to_id)
                .bind(&edge.kind)
                .bind(&edge.source)
                .bind(serde_json::to_value(&edge.attrs)?)
                .execute(&mut *tx)
                .await?;
        }

        for (id, svc) in &merged.rows.services {
            sqlx::query(
                "INSERT INTO cadastrum.service \
                 (id, name, criticality, hours, owner_group, owner_group_source, itsm_ref, parent_id, org_path, attrs) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
            )
            .bind(id)
            .bind(&svc.name)
            .bind(svc.criticality)
            .bind(&svc.hours)
            .bind(&svc.owner_group)
            .bind(&svc.owner_group_source)
            .bind(&svc.itsm_ref)
            .bind(&svc.parent_id)
            .bind(&svc.org_path)
            .bind(serde_json::to_value(&svc.attrs)?)
            .execute(&mut *tx)
            .await?;
        }

        for (alias, service_id) in &merged.rows.service_aliases {
            sqlx::query("INSERT INTO cadastrum.service_alias (alias, service_id) VALUES ($1, $2)").bind(alias).bind(service_id).execute(&mut *tx).await?;
        }

        for (entity_id, service_id) in &merged.rows.entity_services {
            sqlx::query("INSERT INTO cadastrum.entity_service (entity_id, service_id) VALUES ($1, $2)")
                .bind(entity_id)
                .bind(service_id)
                .execute(&mut *tx)
                .await?;
        }

        for (id, m) in &merged.rows.maintenance {
            sqlx::query(
                "INSERT INTO cadastrum.maintenance_window (id, entity_id, service_id, starts_at, ends_at, reason) \
                 VALUES ($1, $2, $3, to_timestamp($4::double precision / 1000000.0), to_timestamp($5::double precision / 1000000.0), $6)",
            )
            .bind(id)
            .bind(&m.entity_id)
            .bind(&m.service_id)
            .bind(m.starts_at_micros)
            .bind(m.ends_at_micros)
            .bind(&m.reason)
            .execute(&mut *tx)
            .await?;
        }

        for drift in &merged.rows.drifts {
            sqlx::query(
                "INSERT INTO cadastrum.entity_drift (entity_id, source, source_ref, field_path, desired, actual) \
                 VALUES ($1, $2, $3, $4, $5, $6)",
            )
            .bind(&drift.entity_id)
            .bind(&drift.source)
            .bind(&drift.source_ref)
            .bind(&drift.field_path)
            .bind(&drift.desired)
            .bind(&drift.actual)
            .execute(&mut *tx)
            .await?;
        }

        for issue in &merged.rows.quality_issues {
            sqlx::query(
                "INSERT INTO cadastrum.quality_issue (snapshot_number, source, issue_kind, entity_id, detail) \
                 VALUES ($1, $2, $3, $4, $5)",
            )
            .bind(number)
            .bind(&issue.source)
            .bind(issue.kind.as_str())
            .bind(&issue.entity_id)
            .bind(&issue.detail)
            .execute(&mut *tx)
            .await?;
        }

        for (entity_id, change_kind, old_state, new_state, diff) in change_entries {
            sqlx::query(
                "INSERT INTO cadastrum.entity_change (snapshot_number, entity_id, change_kind, old_state, new_state, diff) \
                 VALUES ($1, $2, $3, $4, $5, $6)",
            )
            .bind(number)
            .bind(entity_id)
            .bind(change_kind)
            .bind(old_state)
            .bind(new_state)
            .bind(diff)
            .execute(&mut *tx)
            .await?;
        }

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
        let snapshot_bytes = serde_json::to_vec(&merged)?;
        let snapshot_blob = zstd::bulk::compress(&snapshot_bytes, 3)?;

        sqlx::query(
            "INSERT INTO cadastrum.catalog_snapshot \
             (id, number, state, imports, counts, changes, report, content, finished_at, activated_at) \
             VALUES ($1, $2, 'active', $3, $4, $5, $6, $7, now(), now())",
        )
        .bind(snapshot_id)
        .bind(number)
        .bind(&import_ids)
        .bind(&counts)
        .bind(&changes)
        .bind(serde_json::to_value(&merged.report)?)
        .bind(&snapshot_blob)
        .execute(&mut *tx)
        .await?;

        tx.commit().await?;
        Ok(MergeOutcome::Activated { snapshot_id, number, entity_count: merged.rows.entities.len() })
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
        let Some(from_snap) = self.load_snapshot_by_number(from_number).await? else { return Ok(None) };
        let Some(to_snap) = self.load_snapshot_by_number(to_number).await? else { return Ok(None) };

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

    pub async fn active_snapshot_meta(&self) -> Result<Option<ActiveSnapshotMeta>, StoreError> {
        let row = sqlx::query(
            "SELECT id, number, to_char(activated_at AT TIME ZONE 'UTC', 'YYYY-MM-DD\"T\"HH24:MI:SS\"Z\"') AS activated_at, \
             counts, changes, report FROM cadastrum.catalog_snapshot WHERE state = 'active'",
        )
        .fetch_optional(&self.pool)
        .await?;

        Ok(row.map(|r| ActiveSnapshotMeta {
            id: r.get("id"),
            number: r.get("number"),
            activated_at: r.get("activated_at"),
            counts: r.get("counts"),
            changes: r.get("changes"),
            report: r.get("report"),
        }))
    }

    /// Loads the full active [`MergedSnapshot`] (for enrichment compilation, Excubio export, or graph queries).
    pub async fn load_active_snapshot(&self) -> Result<Option<(ActiveSnapshotMeta, MergedSnapshot)>, StoreError> {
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
        let mut rows = SnapshotRows::default();
        let ent_rows = sqlx::query(
            "SELECT id, name, class, source_type, subtype, state, owner_group, owner_group_source, org_path, attrs, provenance \
             FROM cadastrum.entity ORDER BY id",
        )
        .fetch_all(&self.pool)
        .await?;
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
        let alias_rows: Vec<(String, String, String)> =
            sqlx::query_as("SELECT alias, entity_id, kind FROM cadastrum.entity_alias").fetch_all(&self.pool).await?;
        for (a, e, k) in alias_rows {
            rows.aliases.insert((a, e), k);
        }
        let edge_rows = sqlx::query("SELECT from_id, to_id, kind, source, attrs FROM cadastrum.entity_edge").fetch_all(&self.pool).await?;
        for r in edge_rows {
            rows.edges.insert(EdgeRow {
                from_id: r.get("from_id"),
                to_id: r.get("to_id"),
                kind: r.get("kind"),
                source: r.get("source"),
                attrs: serde_json::from_value(r.get("attrs"))?,
            });
        }
        let svc_rows =
            sqlx::query("SELECT id, name, criticality, hours, owner_group, owner_group_source, itsm_ref, parent_id, org_path, attrs FROM cadastrum.service")
                .fetch_all(&self.pool)
                .await?;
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
        let sa_rows: Vec<(String, String)> = sqlx::query_as("SELECT alias, service_id FROM cadastrum.service_alias").fetch_all(&self.pool).await?;
        rows.service_aliases.extend(sa_rows);
        let es_rows: Vec<(String, String)> = sqlx::query_as("SELECT entity_id, service_id FROM cadastrum.entity_service").fetch_all(&self.pool).await?;
        rows.entity_services.extend(es_rows);

        let maint_rows: Vec<(Uuid, Option<String>, Option<String>, i64, i64, Option<String>)> = sqlx::query_as(
            "SELECT id, entity_id, service_id, (EXTRACT(EPOCH FROM starts_at) * 1000000)::bigint, \
             (EXTRACT(EPOCH FROM ends_at) * 1000000)::bigint, reason FROM cadastrum.maintenance_window",
        )
        .fetch_all(&self.pool)
        .await?;
        for (id, entity_id, service_id, starts_at_micros, ends_at_micros, reason) in maint_rows {
            rows.maintenance.insert(id, MaintenanceRow { entity_id, service_id, starts_at_micros, ends_at_micros, reason });
        }

        let rec_rows = sqlx::query("SELECT source, source_ref, entity_id, desired_spec, actual_result, observed_at FROM cadastrum.entity_record")
            .fetch_all(&self.pool)
            .await?;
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
        let limit = filter.limit.clamp(1, 250);
        let offset = filter.offset.max(0);
        let q_like = filter.q.as_deref().map(|s| format!("%{}%", s.trim().to_lowercase()));

        let total: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM cadastrum.entity e \
             WHERE ($1::text IS NULL OR e.class = $1) \
               AND ($2::text IS NULL OR e.owner_group = $2) \
               AND ($3::text IS NULL OR e.state = $3) \
               AND ($4::text IS NULL OR array_to_string(e.org_path, '/') LIKE ($4 || '%')) \
               AND ($5::text IS NULL OR lower(e.id) LIKE $5 OR lower(e.name) LIKE $5 \
                    OR EXISTS (SELECT 1 FROM cadastrum.entity_alias a WHERE a.entity_id = e.id AND a.alias LIKE $5))",
        )
        .bind(&filter.class)
        .bind(&filter.owner_group)
        .bind(&filter.state)
        .bind(&filter.org_prefix)
        .bind(&q_like)
        .fetch_one(&self.pool)
        .await?;

        let rows = sqlx::query(
            "SELECT id, name, class, source_type, subtype, state, owner_group, owner_group_source, org_path, attrs, provenance \
             FROM cadastrum.entity e \
             WHERE ($1::text IS NULL OR e.class = $1) \
               AND ($2::text IS NULL OR e.owner_group = $2) \
               AND ($3::text IS NULL OR e.state = $3) \
               AND ($4::text IS NULL OR array_to_string(e.org_path, '/') LIKE ($4 || '%')) \
               AND ($5::text IS NULL OR lower(e.id) LIKE $5 OR lower(e.name) LIKE $5 \
                    OR EXISTS (SELECT 1 FROM cadastrum.entity_alias a WHERE a.entity_id = e.id AND a.alias LIKE $5)) \
             ORDER BY e.name, e.id LIMIT $6 OFFSET $7",
        )
        .bind(&filter.class)
        .bind(&filter.owner_group)
        .bind(&filter.state)
        .bind(&filter.org_prefix)
        .bind(&q_like)
        .bind(limit)
        .bind(offset)
        .fetch_all(&self.pool)
        .await?;

        let mut items = Vec::with_capacity(rows.len());
        for r in rows {
            items.push(EntitySummary {
                id: r.get("id"),
                name: r.get("name"),
                class: r.get("class"),
                source_type: r.get("source_type"),
                subtype: r.get("subtype"),
                state: r.get("state"),
                owner_group: r.get("owner_group"),
                owner_group_source: r.get("owner_group_source"),
                org_path: r.get("org_path"),
                attrs: serde_json::from_value(r.get("attrs"))?,
                provenance: serde_json::from_value(r.get("provenance"))?,
            });
        }
        Ok((items, total))
    }

    pub async fn get_entity_detail(&self, id: &str) -> Result<Option<EntityDetail>, StoreError> {
        let Some(r) = sqlx::query(
            "SELECT id, name, class, source_type, subtype, state, owner_group, owner_group_source, org_path, attrs, provenance \
             FROM cadastrum.entity WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await?
        else {
            return Ok(None);
        };

        let entity = EntitySummary {
            id: r.get("id"),
            name: r.get("name"),
            class: r.get("class"),
            source_type: r.get("source_type"),
            subtype: r.get("subtype"),
            state: r.get("state"),
            owner_group: r.get("owner_group"),
            owner_group_source: r.get("owner_group_source"),
            org_path: r.get("org_path"),
            attrs: serde_json::from_value(r.get("attrs"))?,
            provenance: serde_json::from_value(r.get("provenance"))?,
        };

        let aliases: Vec<(String, String)> =
            sqlx::query_as("SELECT alias, kind FROM cadastrum.entity_alias WHERE entity_id = $1 ORDER BY kind, alias").bind(id).fetch_all(&self.pool).await?;

        let rec_rows = sqlx::query(
            "SELECT source, source_ref, entity_id, desired_spec, actual_result, observed_at \
             FROM cadastrum.entity_record WHERE entity_id = $1 ORDER BY source, source_ref",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?;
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

        let out_rows = sqlx::query("SELECT from_id, to_id, kind, source, attrs FROM cadastrum.entity_edge WHERE from_id = $1 ORDER BY kind, to_id")
            .bind(id)
            .fetch_all(&self.pool)
            .await?;
        let mut outbound_edges = Vec::with_capacity(out_rows.len());
        for r in out_rows {
            outbound_edges.push(EdgeRow {
                from_id: r.get("from_id"),
                to_id: r.get("to_id"),
                kind: r.get("kind"),
                source: r.get("source"),
                attrs: serde_json::from_value(r.get("attrs"))?,
            });
        }

        let in_rows = sqlx::query("SELECT from_id, to_id, kind, source, attrs FROM cadastrum.entity_edge WHERE to_id = $1 ORDER BY kind, from_id")
            .bind(id)
            .fetch_all(&self.pool)
            .await?;
        let mut inbound_edges = Vec::with_capacity(in_rows.len());
        for r in in_rows {
            inbound_edges.push(EdgeRow {
                from_id: r.get("from_id"),
                to_id: r.get("to_id"),
                kind: r.get("kind"),
                source: r.get("source"),
                attrs: serde_json::from_value(r.get("attrs"))?,
            });
        }

        let services: Vec<String> = sqlx::query_scalar("SELECT service_id FROM cadastrum.entity_service WHERE entity_id = $1 ORDER BY service_id")
            .bind(id)
            .fetch_all(&self.pool)
            .await?;

        let drift_rows = sqlx::query(
            "SELECT entity_id, source, source_ref, field_path, desired, actual \
             FROM cadastrum.entity_drift WHERE entity_id = $1 ORDER BY source, field_path",
        )
        .bind(id)
        .fetch_all(&self.pool)
        .await?;
        let drifts = drift_rows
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

        Ok(Some(EntityDetail { entity, aliases, records, outbound_edges, inbound_edges, services, drifts }))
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
        let Some((_, snap)) = self.load_active_snapshot().await? else {
            return Ok(Vec::new());
        };
        let mut by_entity_fqdn: HashMap<&str, &str> = HashMap::new();
        let mut by_entity_ip: HashMap<&str, &str> = HashMap::new();
        for ((alias, eid), kind) in &snap.rows.aliases {
            if kind == "fqdn" {
                by_entity_fqdn.entry(eid.as_str()).or_insert(alias.as_str());
            } else if kind == "ip" {
                by_entity_ip.entry(eid.as_str()).or_insert(alias.as_str());
            }
        }
        let mut out = Vec::new();
        for (eid, ent) in &snap.rows.entities {
            if ent.state != EntityState::Present {
                continue;
            }
            if !classes.is_empty() && !classes.iter().any(|c| c == &ent.class) {
                continue;
            }
            let fqdn = by_entity_fqdn.get(eid.as_str()).map(|s| (*s).to_owned());
            let ip = by_entity_ip.get(eid.as_str()).map(|s| (*s).to_owned());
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
        Ok(out)
    }

    /// Evaluates a named [`TargetViewConfig`] against the active snapshot (for Strataplane `Targets`).
    pub async fn query_targets(&self, view: &TargetViewConfig) -> Result<Vec<TargetRow>, StoreError> {
        let Some((_, snap)) = self.load_active_snapshot().await? else {
            return Ok(Vec::new());
        };
        let mut fqdns: HashMap<&str, &str> = HashMap::new();
        let mut ips: HashMap<&str, &str> = HashMap::new();
        for ((alias, eid), kind) in &snap.rows.aliases {
            if kind == "fqdn" {
                fqdns.entry(eid.as_str()).or_insert(alias.as_str());
            } else if kind == "ip" {
                ips.entry(eid.as_str()).or_insert(alias.as_str());
            }
        }
        let mut out = Vec::new();
        for (eid, ent) in &snap.rows.entities {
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
                "ip" => ips.get(eid.as_str()).copied(),
                "fqdn" => fqdns.get(eid.as_str()).copied().or_else(|| ips.get(eid.as_str()).copied()),
                _ => Some(ent.name.as_str()),
            };
            let Some(address) = address else { continue };
            out.push(TargetRow {
                key: address.to_lowercase(),
                address: address.to_lowercase(),
                name: ent.name.clone(),
                entity_id: eid.clone(),
                attrs: ent.attrs.clone(),
            });
        }
        out.sort_by(|a, b| a.key.cmp(&b.key));
        out.dedup_by(|a, b| a.key == b.key);
        Ok(out)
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
}
