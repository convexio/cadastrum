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
//!
//! A leader whose node vanishes never closes its session. [`LOCK_SESSION_SETUP`]
//! makes PostgreSQL drop that session, and with it the lock, after about 90
//! seconds instead of the operating system's default of roughly two hours.

use sha2::{Digest, Sha256};
use sqlx::{PgConnection, PgPool};

use crate::StoreError;

/// Domain string identifying the scheduled-import leader lock.
///
/// Changing it changes the lock key, which would let replicas of two releases
/// lead at the same time during a rolling upgrade. Keep it fixed.
pub const SCHEDULER_LOCK_DOMAIN: &str = "cadastrum.scheduler.leader.v1";

/// TCP settings PostgreSQL applies to its end of the lock session.
///
/// PostgreSQL releases the lock only when it sees the session end. After a
/// hard node or network loss nothing closes the connection, and with Linux
/// defaults the first keepalive probe goes out after two hours. These settings
/// bound that wait to about 90 seconds on Linux:
///
/// - An idle session is probed after 60 seconds, then every 10 seconds, and
///   dropped after three unanswered probes (60 s + 3 x 10 s).
/// - `tcp_user_timeout` covers a reply the leader never acknowledged, which
///   keepalive does not probe, with the same 90 seconds.
///
/// PostgreSQL ignores all four on Unix-domain sockets, where the peer cannot
/// vanish without the kernel closing the socket.
const LOCK_SESSION_SETUP: &str = "SET tcp_keepalives_idle = 60; SET tcp_keepalives_interval = 10; SET tcp_keepalives_count = 3; SET tcp_user_timeout = 90000";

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
            None => {
                let mut conn = self.pool.acquire().await?.detach();
                sqlx::raw_sql(LOCK_SESSION_SETUP).execute(&mut conn).await?;
                conn
            }
        };
        let acquired = sqlx::query_scalar::<_, bool>("SELECT pg_try_advisory_lock($1)").bind(key).fetch_one(&mut conn).await?;
        // Kept only after a successful round trip, so a broken session is dropped.
        self.conn = Some(conn);
        Ok(acquired)
    }

    /// Drops the dedicated session without waiting on it and stands by.
    ///
    /// Call this after cancelling a [`tick`](Self::tick) that did not answer
    /// in time. The session may be half-open or in the middle of a query, so
    /// it is not reused and gets no graceful close that could hang again.
    /// Closing the socket ends the session and releases the lock. If
    /// PostgreSQL cannot see the close, [`LOCK_SESSION_SETUP`] bounds how long
    /// the lock stays held.
    pub fn abandon(&mut self) {
        self.leader = false;
        self.conn = None;
    }

    /// Gives up leadership: releases the lock, then closes the dedicated session.
    ///
    /// Closing a session only asks PostgreSQL to end it, and the lock stays
    /// held until that backend has exited, which can be after the close
    /// returns. Releasing the lock first lets a standby take it as soon as
    /// this call returns. If the release fails, closing the session still
    /// releases the lock once the backend is gone.
    pub async fn resign(&mut self) {
        self.leader = false;
        if let Some(mut conn) = self.conn.take() {
            // The session is dedicated to this lock, so it holds no other advisory lock.
            if let Err(err) = sqlx::query("SELECT pg_advisory_unlock_all()").execute(&mut conn).await {
                tracing::warn!(error = %err, "scheduler leader lock was not released explicitly; closing the lock session releases it");
            }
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

        // A standby that resigns ends only its own session.
        b.resign().await;
        assert!(a.tick().await, "a resigning standby leaves the leader's lock alone");
        assert!(!b.tick().await);

        // Resigning releases the lock before it returns, so the very next
        // standby tick takes over without waiting for the session to end.
        a.resign().await;
        assert!(!a.is_leader());
        assert!(b.tick().await, "standby takes over after the leader resigns");
        assert!(!a.tick().await);
    }

    #[tokio::test]
    async fn lock_session_bounds_dead_leader_detection() {
        let db = crate::TestDb::create().await;
        let mut leader = LeaderElection::for_scheduler(PgPool::connect(db.url()).await.unwrap());
        assert!(leader.tick().await);

        let (over_tcp, settings): (bool, String) = sqlx::query_as(
            "SELECT inet_server_addr() IS NOT NULL, concat_ws('/', current_setting('tcp_keepalives_idle'), \
             current_setting('tcp_keepalives_interval'), current_setting('tcp_keepalives_count'), current_setting('tcp_user_timeout'))",
        )
        .fetch_one(leader.conn.as_mut().unwrap())
        .await
        .unwrap();
        // PostgreSQL reports zero for all four on Unix-domain sockets.
        assert_eq!(settings, if over_tcp { "60/10/3/90000" } else { "0/0/0/0" });
        assert!(leader.tick().await, "the lock session keeps the lock after setup");
    }

    #[tokio::test]
    async fn abandoning_the_lock_session_releases_the_lock() {
        let db = crate::TestDb::create().await;
        let mut leader = LeaderElection::for_scheduler(PgPool::connect(db.url()).await.unwrap());
        let mut standby = LeaderElection::for_scheduler(PgPool::connect(db.url()).await.unwrap());
        assert!(leader.tick().await);
        assert!(!standby.tick().await);

        leader.abandon();
        assert!(!leader.is_leader());

        // PostgreSQL ends the session as soon as it reads the closed socket.
        let start = std::time::Instant::now();
        while !standby.tick().await {
            assert!(start.elapsed() < std::time::Duration::from_secs(20), "the abandoned session still holds the lock");
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        assert!(!leader.tick().await, "the former leader reconnects as a standby");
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
