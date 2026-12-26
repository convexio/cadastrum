//! Bounded retention pruning for snapshot history and `entity_change` rows.
//!
//! Every statement touches at most one batch of rows and commits on its own, so pruning
//! never holds a long lock. Batches claim rows with `FOR UPDATE SKIP LOCKED`: repeated
//! or concurrent runs do not block each other and each row is pruned once.

use std::time::Duration;

use cadastrum_core::RetentionConfig;
use serde::{Deserialize, Serialize};

use crate::store::{Store, StoreError};

/// Newest snapshots that pruning never touches, whatever `keep_snapshots` says, so snapshot diffs stay usable.
pub const MIN_KEEP_SNAPSHOTS: u32 = 2;

/// `entity_change` rows deleted per statement.
const CHANGE_BATCH_ROWS: i64 = 5_000;
/// Snapshot rows per statement. Smaller because each row can carry a full catalog archive.
const SNAPSHOT_BATCH_ROWS: i64 = 100;

/// Snapshot age test (`$1` = `snapshot_max_age` in seconds).
macro_rules! snapshot_expired {
    () => {
        "coalesce(s.activated_at, s.finished_at, s.started_at) < now() - make_interval(secs => $1)"
    };
}
/// Excludes the `$2` most recent numbered snapshots, which always include the active one.
macro_rules! outside_keep_window {
    () => {
        "s.id NOT IN (SELECT id FROM cadastrum.catalog_snapshot WHERE number IS NOT NULL ORDER BY number DESC LIMIT $2)"
    };
}
/// Inactive snapshots past `snapshot_max_age`: deleted outright.
macro_rules! deletable {
    () => {
        concat!("s.state IN ('superseded', 'expired', 'rejected') AND ", snapshot_expired!(), " AND ", outside_keep_window!())
    };
}
/// Younger superseded snapshots outside the keep window: the row stays, the archive goes.
macro_rules! releasable {
    () => {
        concat!("s.state = 'superseded' AND NOT (", snapshot_expired!(), ") AND ", outside_keep_window!())
    };
}
/// Claims one batch (`$3` rows) of snapshot candidates without waiting on rows another run holds.
macro_rules! claim_snapshots {
    ($candidates:expr) => {
        concat!("SELECT s.id FROM cadastrum.catalog_snapshot s WHERE ", $candidates, " ORDER BY s.started_at LIMIT $3 FOR UPDATE SKIP LOCKED")
    };
}

const COUNT_CHANGES: &str = "SELECT count(*) FROM cadastrum.entity_change WHERE changed_at < now() - make_interval(secs => $1)";
const COUNT_DELETABLE: &str = concat!("SELECT count(*) FROM cadastrum.catalog_snapshot s WHERE ", deletable!());
const COUNT_RELEASABLE: &str = concat!("SELECT count(*) FROM cadastrum.catalog_snapshot s WHERE ", releasable!());
const DELETE_CHANGES: &str = "DELETE FROM cadastrum.entity_change WHERE id IN ( \
     SELECT id FROM cadastrum.entity_change WHERE changed_at < now() - make_interval(secs => $1) \
     ORDER BY changed_at LIMIT $2 FOR UPDATE SKIP LOCKED)";
const DELETE_SNAPSHOTS: &str = concat!("DELETE FROM cadastrum.catalog_snapshot WHERE id IN (", claim_snapshots!(deletable!()), ")");
const RELEASE_ARCHIVES: &str =
    concat!("UPDATE cadastrum.catalog_snapshot SET state = 'expired', content = NULL WHERE id IN (", claim_snapshots!(releasable!()), ")");

/// What one pruning run may remove.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetentionPolicy {
    pub keep_snapshots: u32,
    pub snapshot_max_age: Duration,
    pub change_log_max_age: Duration,
}

impl From<&RetentionConfig> for RetentionPolicy {
    fn from(cfg: &RetentionConfig) -> Self {
        Self { keep_snapshots: cfg.keep_snapshots, snapshot_max_age: cfg.snapshot_max_age, change_log_max_age: cfg.change_log_max_age }
    }
}

/// Rows a pruning run removed, or would remove when `dry_run` is set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PruneReport {
    pub dry_run: bool,
    /// `entity_change` rows older than `change_log_max_age`.
    pub entity_changes: u64,
    /// Inactive snapshots older than `snapshot_max_age` and outside the keep window, deleted outright.
    pub snapshots: u64,
    /// Newer superseded snapshots outside the keep window that keep their row but release their archive.
    pub snapshot_archives: u64,
}

impl Store {
    /// Prunes expired `entity_change` rows and snapshot history in bounded batches.
    ///
    /// The active snapshot and the `keep_snapshots` most recent snapshots (at least
    /// [`MIN_KEEP_SNAPSHOTS`]) are never touched. Outside that window, superseded,
    /// expired and rejected snapshots older than `snapshot_max_age` are deleted, and
    /// newer superseded ones are marked `expired` with their archive released. With
    /// `dry_run` the candidates are counted in one read-only transaction and nothing changes.
    pub async fn prune_history(&self, policy: &RetentionPolicy, dry_run: bool) -> Result<PruneReport, StoreError> {
        let change_age = policy.change_log_max_age.as_secs_f64();
        let snapshot_age = policy.snapshot_max_age.as_secs_f64();
        let keep = i64::from(policy.keep_snapshots.max(MIN_KEEP_SNAPSHOTS));
        let pool = self.pool();

        if dry_run {
            let mut tx = pool.begin().await?;
            sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY").execute(&mut *tx).await?;
            let changes: i64 = sqlx::query_scalar(COUNT_CHANGES).bind(change_age).fetch_one(&mut *tx).await?;
            let snapshots: i64 = sqlx::query_scalar(COUNT_DELETABLE).bind(snapshot_age).bind(keep).fetch_one(&mut *tx).await?;
            let archives: i64 = sqlx::query_scalar(COUNT_RELEASABLE).bind(snapshot_age).bind(keep).fetch_one(&mut *tx).await?;
            tx.commit().await?;
            return Ok(PruneReport {
                dry_run,
                entity_changes: changes.unsigned_abs(),
                snapshots: snapshots.unsigned_abs(),
                snapshot_archives: archives.unsigned_abs(),
            });
        }

        let mut report = PruneReport::default();
        loop {
            let rows = sqlx::query(DELETE_CHANGES).bind(change_age).bind(CHANGE_BATCH_ROWS).execute(pool).await?.rows_affected();
            report.entity_changes += rows;
            if rows < CHANGE_BATCH_ROWS.unsigned_abs() {
                break;
            }
        }
        for (statement, pruned) in [(DELETE_SNAPSHOTS, &mut report.snapshots), (RELEASE_ARCHIVES, &mut report.snapshot_archives)] {
            loop {
                let rows = sqlx::query(statement).bind(snapshot_age).bind(keep).bind(SNAPSHOT_BATCH_ROWS).execute(pool).await?.rows_affected();
                *pruned += rows;
                if rows < SNAPSHOT_BATCH_ROWS.unsigned_abs() {
                    break;
                }
            }
        }
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: Duration = Duration::from_secs(86_400);

    /// Activates snapshots `1..=count` one day apart (the newest is active and `newest_age_days` old)
    /// and logs one `entity_change` per snapshot at its activation time.
    async fn seed_history(store: &Store, count: i32, newest_age_days: i32) {
        sqlx::query(
            "WITH snap AS ( \
               INSERT INTO cadastrum.catalog_snapshot (id, number, state, content, started_at, finished_at, activated_at) \
               SELECT gen_random_uuid(), n, (CASE WHEN n = $1 THEN 'active' ELSE 'superseded' END)::cadastrum.snapshot_state, '\\x00'::bytea, t, t, t \
               FROM generate_series(1, $1) AS n, LATERAL (SELECT now() - make_interval(days => $2 + $1 - n)) AS at(t) \
               RETURNING number, activated_at) \
             INSERT INTO cadastrum.entity_change (snapshot_number, entity_id, change_kind, changed_at) \
             SELECT number, 'cmdb/srv-' || number, 'updated', activated_at FROM snap",
        )
        .bind(count)
        .bind(newest_age_days)
        .execute(store.pool())
        .await
        .unwrap();
    }

    /// `number:state:has_archive` for every snapshot, oldest first and unnumbered (rejected) ones last.
    async fn snapshots(store: &Store) -> Vec<String> {
        let rows = "SELECT concat_ws(':', coalesce(number::text, '-'), state, content IS NOT NULL) FROM cadastrum.catalog_snapshot ORDER BY number";
        sqlx::query_scalar(rows).fetch_all(store.pool()).await.unwrap()
    }

    /// Snapshot numbers of the remaining `entity_change` rows.
    async fn changes(store: &Store) -> Vec<i64> {
        sqlx::query_scalar("SELECT snapshot_number FROM cadastrum.entity_change ORDER BY 1").fetch_all(store.pool()).await.unwrap()
    }

    async fn migrated_store(db: &crate::TestDb) -> Store {
        let store = Store::connect(db.url(), 4).await.unwrap();
        store.migrate().await.unwrap();
        store
    }

    #[tokio::test]
    async fn prunes_expired_history_and_preserves_active_and_recent_snapshots() {
        let db = crate::TestDb::create().await;
        let store = migrated_store(&db).await;
        // Snapshots 1..=8 are 7..=0 days old and number 8 is active. Two rejected snapshots are 10 days and 1 day old.
        seed_history(&store, 8, 0).await;
        db.execute(
            "INSERT INTO cadastrum.catalog_snapshot (id, state, started_at, finished_at) \
             SELECT gen_random_uuid(), 'rejected', t, t FROM (VALUES (now() - interval '10 days'), (now() - interval '1 day')) AS at(t)",
        )
        .await;
        let policy = RetentionPolicy { keep_snapshots: 3, snapshot_max_age: 4 * DAY + DAY / 2, change_log_max_age: 2 * DAY + DAY / 2 };

        let preview = store.prune_history(&policy, true).await.unwrap();
        assert_eq!(preview, PruneReport { dry_run: true, entity_changes: 5, snapshots: 4, snapshot_archives: 2 });
        assert_eq!((snapshots(&store).await.len(), changes(&store).await.len()), (10, 8), "a dry run deletes nothing");

        let pruned = store.prune_history(&policy, false).await.unwrap();
        assert_eq!(pruned, PruneReport { dry_run: false, ..preview }, "a run prunes exactly what the dry run announced");
        // 1..=3 and the old rejected snapshot are deleted, 4..=5 lose their archive, 6..=8 are the keep window.
        let kept = ["4:expired:f", "5:expired:f", "6:superseded:t", "7:superseded:t", "8:active:t", "-:rejected:f"];
        assert_eq!(snapshots(&store).await, kept);
        assert_eq!(changes(&store).await, [6, 7, 8]);

        // Repeating the run is a no-op.
        assert_eq!(store.prune_history(&policy, false).await.unwrap(), PruneReport::default());
    }

    #[tokio::test]
    async fn never_prunes_the_active_snapshot_or_the_two_newest_even_when_all_are_expired() {
        let db = crate::TestDb::create().await;
        let store = migrated_store(&db).await;
        // Every snapshot, the active one included, is far older than the cutoff.
        seed_history(&store, 4, 400).await;
        let policy = RetentionPolicy { keep_snapshots: 1, snapshot_max_age: DAY, change_log_max_age: DAY };

        let pruned = store.prune_history(&policy, false).await.unwrap();
        assert_eq!(pruned, PruneReport { dry_run: false, entity_changes: 4, snapshots: 2, snapshot_archives: 0 });
        assert_eq!(snapshots(&store).await, ["3:superseded:t", "4:active:t"], "keep_snapshots = 1 still keeps two snapshots");
    }

    #[tokio::test]
    async fn prunes_in_bounded_batches_and_concurrent_runs_prune_each_row_once() {
        let db = crate::TestDb::create().await;
        let store = migrated_store(&db).await;
        seed_history(&store, 2, 0).await;
        // More than two batches of expired rows of each kind.
        let changes_seeded = db
            .execute(
                "INSERT INTO cadastrum.entity_change (snapshot_number, entity_id, change_kind, changed_at) \
                 SELECT 1, 'cmdb/srv-' || n, 'updated', now() - interval '30 days' FROM generate_series(1, 10007) AS n",
            )
            .await;
        let snapshots_seeded = db
            .execute(
                "INSERT INTO cadastrum.catalog_snapshot (id, state, started_at, finished_at) \
                 SELECT gen_random_uuid(), 'rejected', now() - interval '30 days', now() - interval '30 days' FROM generate_series(1, 203)",
            )
            .await;
        assert!(changes_seeded > 2 * CHANGE_BATCH_ROWS.unsigned_abs() && snapshots_seeded > 2 * SNAPSHOT_BATCH_ROWS.unsigned_abs());
        let policy = RetentionPolicy { keep_snapshots: 2, snapshot_max_age: 2 * DAY, change_log_max_age: 2 * DAY };

        let (a, b) = tokio::join!(store.prune_history(&policy, false), store.prune_history(&policy, false));
        let (a, b) = (a.unwrap(), b.unwrap());
        assert_eq!((a.entity_changes + b.entity_changes, a.snapshots + b.snapshots), (changes_seeded, snapshots_seeded));
        assert_eq!((snapshots(&store).await.len(), changes(&store).await.len()), (2, 2));
    }
}
