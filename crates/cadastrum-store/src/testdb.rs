//! Throwaway PostgreSQL 18 databases for integration tests.
//!
//! Uses `CADASTRUM_TEST_DATABASE_URL` in CI (Postgres 18 service container) or
//! starts a temporary local `postgres:18-alpine` Docker container on first use
//! that stops automatically when the test binary exits.

use std::io::Read;
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use sqlx::{Connection, Executor, PgConnection};
use uuid::Uuid;

const DEFAULT_IMAGE: &str = "docker.io/library/postgres:18-alpine";

struct ContainerGuard {
    url: String,
    _stdin: ChildStdin,
    _child: Child,
}

static SHARED_SERVER: OnceLock<String> = OnceLock::new();
static CONTAINER: OnceLock<ContainerGuard> = OnceLock::new();

fn external_url() -> Option<String> {
    std::env::var("CADASTRUM_TEST_DATABASE_URL").ok().filter(|s| !s.is_empty())
}

fn server_url() -> String {
    SHARED_SERVER
        .get_or_init(|| {
            if let Some(ext) = external_url() {
                return ext;
            }
            let guard = CONTAINER.get_or_init(start_docker_postgres);
            guard.url.clone()
        })
        .clone()
}

fn start_docker_postgres() -> ContainerGuard {
    let image = std::env::var("CADASTRUM_TEST_POSTGRES_IMAGE").unwrap_or_else(|_| DEFAULT_IMAGE.to_owned());
    let name = format!("cadastrum-testdb-{}", Uuid::new_v4().simple());
    // Keep container lifetime bound to this test process stdin pipe.
    let mut child = Command::new("docker")
        .args([
            "run",
            "--rm",
            "-i",
            "--name",
            &name,
            "-e",
            "POSTGRES_HOST_AUTH_METHOD=trust",
            "-p",
            "127.0.0.1::5432",
            &image,
            "sh",
            "-c",
            "docker-entrypoint.sh postgres -c fsync=off -c synchronous_commit=off -c full_page_writes=off & pg=$!; cat >/dev/null; kill -TERM $pg; wait $pg",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to launch docker postgres:18-alpine (set CADASTRUM_TEST_DATABASE_URL or start Docker)");
    let stdin = child.stdin.take().expect("stdin piped");

    let deadline = Instant::now() + Duration::from_secs(30);
    let port = loop {
        let out = Command::new("docker").args(["port", &name, "5432/tcp"]).output().expect("docker port");
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            if let Some(port) = text.lines().next().and_then(|l| l.rsplit(':').next()).map(str::trim)
                && !port.is_empty()
            {
                break port.to_owned();
            }
        }
        if Instant::now() > deadline {
            let mut err = String::new();
            if let Some(mut s) = child.stderr.take() {
                let _ = s.read_to_string(&mut err);
            }
            panic!("timed out waiting for postgres test container port: {err}");
        }
        std::thread::sleep(Duration::from_millis(150));
    };

    let url = format!("postgres://postgres@127.0.0.1:{port}/postgres");
    let probe_url = url.clone();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("rt");
        rt.block_on(async {
            loop {
                if let Ok(conn) = PgConnection::connect(&probe_url).await {
                    let _ = conn.close().await;
                    break;
                }
                if Instant::now() > deadline {
                    panic!("timed out waiting for postgres test container at {probe_url}");
                }
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
        });
    })
    .join()
    .expect("postgres readiness thread panicked");

    ContainerGuard { url, _stdin: stdin, _child: child }
}

/// An isolated throwaway PostgreSQL 18 database dropped automatically on [`Drop`].
pub struct TestDb {
    server: String,
    name: String,
    url: String,
}

impl TestDb {
    pub async fn create() -> Self {
        let server = server_url();
        let name = format!("cad_{}", &Uuid::new_v4().simple().to_string()[..16]);
        let mut admin = PgConnection::connect(&server).await.expect("connect test postgres");
        admin.execute(sqlx::AssertSqlSafe(format!("CREATE DATABASE {name}"))).await.expect("create test database");
        admin.close().await.ok();
        let url = replace_db_name(&server, &name);
        Self { server, name, url }
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    /// Runs one SQL statement, for seeding rows that tests in other crates cannot create through [`crate::Store`].
    pub async fn execute(&self, sql: &'static str) -> u64 {
        let mut conn = PgConnection::connect(&self.url).await.expect("connect db");
        let done = conn.execute(sql).await.expect("execute test SQL");
        conn.close().await.ok();
        done.rows_affected()
    }

    /// Creates a non-superuser login role granted the specified group roles (e.g. `cadastrum_reader`).
    pub async fn create_login(&self, suffix: &str, roles: &[&str]) -> String {
        let role_name = format!("{}_{}", self.name, suffix);
        let password = "test-reader-password";
        let mut admin = PgConnection::connect(&self.url).await.expect("connect db");
        admin.execute(sqlx::AssertSqlSafe(format!("CREATE ROLE {role_name} LOGIN PASSWORD '{password}'"))).await.expect("create login role");
        for r in roles {
            admin.execute(sqlx::AssertSqlSafe(format!("GRANT {r} TO {role_name}"))).await.expect("grant role");
        }
        admin.close().await.ok();

        let without_scheme = self.url.strip_prefix("postgres://").expect("postgres:// url");
        let host_and_db = without_scheme.split_once('@').map(|(_, rest)| rest).unwrap_or(without_scheme);
        format!("postgres://{role_name}:{password}@{host_and_db}")
    }
}

impl Drop for TestDb {
    fn drop(&mut self) {
        let server = self.server.clone();
        let name = self.name.clone();
        let _ = std::thread::spawn(move || {
            let Ok(rt) = tokio::runtime::Builder::new_current_thread().enable_all().build() else { return };
            rt.block_on(async {
                let Ok(mut admin) = PgConnection::connect(&server).await else { return };
                let _ = admin.execute(sqlx::AssertSqlSafe(format!("DROP DATABASE IF EXISTS {name} WITH (FORCE)"))).await;
                if let Ok(roles) = sqlx::query_scalar::<_, String>("SELECT rolname::text FROM pg_roles WHERE rolname LIKE $1")
                    .bind(format!("{name}\\_%"))
                    .fetch_all(&mut admin)
                    .await
                {
                    for r in roles {
                        let _ = admin.execute(sqlx::AssertSqlSafe(format!("DROP ROLE IF EXISTS {r}"))).await;
                    }
                }
                admin.close().await.ok();
            });
        })
        .join();
    }
}

fn replace_db_name(url: &str, db: &str) -> String {
    let (base, query) = match url.split_once('?') {
        Some((b, q)) => (b, Some(q)),
        None => (url, None),
    };
    let prefix = base.rsplit_once('/').map(|(p, _)| p).unwrap_or(base);
    match query {
        Some(q) => format!("{prefix}/{db}?{q}"),
        None => format!("{prefix}/{db}"),
    }
}
