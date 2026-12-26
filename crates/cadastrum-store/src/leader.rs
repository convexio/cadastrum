//! PostgreSQL advisory-lock leader election for the scheduled import loop.
//!
//! One replica holds a session-level advisory lock on a dedicated connection
//! and runs scheduled imports. Every other replica probes the same lock with
//! `pg_try_advisory_lock` on each scheduler tick and never blocks. PostgreSQL
//! releases the lock when the leader's session ends, so a standby takes over
//! on its next tick without any manual step.
//!
//! Session-level advisory locks need a direct PostgreSQL session. A pooler in
//! transaction mode hands each statement to a different backend, so
//! [`LeaderElection::tick`] confirms in `pg_locks` that its own backend still
//! holds the lock rather than trusting an earlier answer.

use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};

use crate::StoreError;

/// Domain string identifying the scheduled-import leader lock.
///
/// Changing it changes the lock key, which would let replicas of two releases
/// lead at the same time during a rolling upgrade. Keep it fixed.
pub const SCHEDULER_LOCK_DOMAIN: &str = "cadastrum.scheduler.leader.v1";

/// Derives a stable advisory-lock key from a domain string.
///
/// The key is the first eight bytes of `SHA-256(domain)` read as a big-endian
/// signed 64-bit integer. Advisory locks are scoped to one database, so
/// Cadastrum instances on separate databases never contend for the same lock.
pub fn advisory_lock_key(domain: &str) -> i64 {
    let digest = Sha256::digest(domain.as_bytes());
    let mut first = [0u8; 8];
    first.copy_from_slice(&digest[..8]);
    i64::from_be_bytes(first)
}

/// Leader election over one PostgreSQL session-level advisory lock.
pub struct LeaderElection {
    pool: PgPool,
    key: i64,
    conn: Option<PgConnection>,
    leader: bool,
}

impl LeaderElection {
    /// Election for the scheduled-import loop, keyed by [`SCHEDULER_LOCK_DOMAIN`].
    pub fn for_scheduler(pool: PgPool) -> Self {
        Self::with_key(pool, advisory_lock_key(SCHEDULER_LOCK_DOMAIN))
    }

    pub fn with_key(pool: PgPool, key: i64) -> Self {
        Self { pool, key, conn: None, leader: false }
    }

    pub fn key(&self) -> i64 {
        self.key
    }

    /// Whether the last [`tick`](Self::tick) found this replica holding the lock.
    pub fn is_leader(&self) -> bool {
        self.leader
    }

    /// Checks or claims leadership without blocking and returns the result.
    ///
    /// A leader confirms that its session still holds the lock. A standby
    /// tries to take it. Any database error drops the dedicated connection,
    /// which releases the lock if this session held it, and the next tick
    /// starts over with a fresh connection.
    pub async fn tick(&mut self) -> bool {
        let was_leader = self.leader;
        self.leader = match self.try_tick().await {
            Ok(leader) => leader,
            Err(err) => {
                tracing::warn!(error = %err, "scheduler leader election could not reach PostgreSQL; standing by");
                false
            }
        };
        if was_leader && !self.leader {
            // Never reuse a session that lost the lock.
            self.conn = None;
        }
        self.leader
    }

    async fn try_tick(&mut self) -> Result<bool, StoreError> {
        let key = self.key;
        if self.leader
            && let Some(conn) = self.conn.as_mut()
        {
            return Ok(holds_lock(conn, key).await?);
        }
        // Detached from the pool so the lock session never serves queries
        // and never returns to the pool while holding the lock.
        let mut conn = match self.conn.take() {
            Some(conn) => conn,
            None => self.pool.acquire().await?.detach(),
        };
        let acquired = sqlx::query_scalar::<_, bool>("SELECT pg_try_advisory_lock($1)").bind(key).fetch_one(&mut conn).await?;
        // Kept only after a successful round trip, so a broken session is dropped.
        self.conn = Some(conn);
        Ok(acquired)
    }

    /// Gives up leadership by closing the dedicated session.
    pub async fn resign(&mut self) {
        self.leader = false;
        if let Some(conn) = self.conn.take() {
            let _ = sqlx::Connection::close(conn).await;
        }
    }
}

/// Confirms in `pg_locks` that this backend holds the session-level lock.
///
/// A 64-bit key appears there as its high half in `classid` and its low half
/// in `objid`, with `objsubid = 1`.
async fn holds_lock(conn: &mut PgConnection, key: i64) -> Result<bool, sqlx::Error> {
    sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM pg_locks WHERE locktype = 'advisory' AND granted AND pid = pg_backend_pid() \
         AND database = (SELECT oid FROM pg_database WHERE datname = current_database()) \
         AND classid::bigint = (($1::bigint >> 32) & 4294967295) AND objid::bigint = ($1::bigint & 4294967295) AND objsubid = 1)",
    )
    .bind(key)
    .fetch_one(conn)
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::Connection;

    /// First eight bytes of `SHA-256("cadastrum.scheduler.leader.v1")`, big-endian.
    const PINNED_SCHEDULER_LOCK_KEY: i64 = -5_752_435_072_701_407_380;

    /// Ends the backend holding an advisory lock, as a dropped leader connection would.
    async fn drop_lock_holder_connection(url: &str) {
        let mut admin = PgConnection::connect(url).await.unwrap();
        let ended: Vec<bool> = sqlx::query_scalar(
            "SELECT pg_terminate_backend(pid, 5000) FROM pg_locks WHERE locktype = 'advisory' AND granted \
             AND database = (SELECT oid FROM pg_database WHERE datname = current_database())",
        )
        .fetch_all(&mut admin)
        .await
        .unwrap();
        assert_eq!(ended, vec![true], "exactly one session holds the leader lock");
        admin.close().await.ok();
    }

    #[test]
    fn scheduler_lock_key_is_stable_across_releases() {
        assert_eq!(advisory_lock_key(SCHEDULER_LOCK_DOMAIN), PINNED_SCHEDULER_LOCK_KEY);
        assert_ne!(advisory_lock_key(SCHEDULER_LOCK_DOMAIN), advisory_lock_key("cadastrum.scheduler.leader.v2"));
    }

    #[tokio::test]
    async fn only_one_replica_holds_the_scheduler_lock() {
        let db = crate::TestDb::create().await;
        let mut a = LeaderElection::for_scheduler(PgPool::connect(db.url()).await.unwrap());
        let mut b = LeaderElection::for_scheduler(PgPool::connect(db.url()).await.unwrap());

        assert!(a.tick().await);
        for _ in 0..3 {
            assert!(!b.tick().await, "standby must not acquire while the leader's session lives");
            assert!(a.tick().await, "leader keeps the lock across ticks");
        }
        assert!(a.is_leader() && !b.is_leader());

        // A different key in the same database is an independent lock.
        let mut other = LeaderElection::with_key(PgPool::connect(db.url()).await.unwrap(), a.key().wrapping_add(1));
        assert!(other.tick().await);

        a.resign().await;
        assert!(!a.is_leader());
        assert!(b.tick().await, "standby takes over after the leader resigns");
        assert!(!a.tick().await);
    }

    #[tokio::test]
    async fn standby_takes_over_when_leader_connection_drops() {
        let db = crate::TestDb::create().await;
        let mut leader = LeaderElection::for_scheduler(PgPool::connect(db.url()).await.unwrap());
        let mut standby = LeaderElection::for_scheduler(PgPool::connect(db.url()).await.unwrap());
        assert!(leader.tick().await);
        assert!(!standby.tick().await);

        drop_lock_holder_connection(db.url()).await;

        assert!(standby.tick().await, "standby acquires on its next tick once the leader's session is gone");
        assert!(!leader.tick().await, "former leader notices the lost session and stands by");
        assert!(!leader.tick().await, "former leader reconnects but cannot take the lock back");
        assert!(standby.tick().await);
    }
}
