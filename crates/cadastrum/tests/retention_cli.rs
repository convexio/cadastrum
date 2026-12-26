//! `cadastrum prune` and `cadastrum check-config` retention behavior against PostgreSQL 18.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use cadastrum_store::{Store, TestDb};

fn cadastrum(args: &[&str], config: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_cadastrum")).args(args).arg("--config").arg(config).output().expect("run cadastrum")
}

/// Writes a config with the given `[retention]` body under Cargo's per-target scratch directory.
fn write_config(name: &str, database_url: &str, retention: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("retention-cli-{name}.toml"));
    std::fs::write(&path, format!("[database]\nurl = \"{database_url}\"\n\n[retention]\n{retention}\n")).unwrap();
    path
}

fn stdout_json(output: &Output) -> serde_json::Value {
    assert!(output.status.success(), "stderr: {}", String::from_utf8_lossy(&output.stderr));
    serde_json::from_slice(&output.stdout).expect("stdout is one JSON document")
}

/// Rows left as `(numbered snapshots, entity changes)`.
async fn history(store: &Store) -> (usize, usize) {
    (store.list_snapshots(200).await.unwrap().len(), store.list_changes(200).await.unwrap().len())
}

#[tokio::test]
async fn prune_dry_run_reports_exact_candidates_and_deletes_nothing() {
    let db = TestDb::create().await;
    let store = Store::connect(db.url(), 2).await.unwrap();
    store.migrate().await.unwrap();
    // Six daily snapshots (number 6 is active and current) with one entity change each.
    db.execute(
        "WITH snap AS ( \
           INSERT INTO cadastrum.catalog_snapshot (id, number, state, content, started_at, finished_at, activated_at) \
           SELECT gen_random_uuid(), n, (CASE WHEN n = 6 THEN 'active' ELSE 'superseded' END)::cadastrum.snapshot_state, '\\x00'::bytea, t, t, t \
           FROM generate_series(1, 6) AS n, LATERAL (SELECT now() - make_interval(days => 6 - n)) AS at(t) \
           RETURNING number, activated_at) \
         INSERT INTO cadastrum.entity_change (snapshot_number, entity_id, change_kind, changed_at) \
         SELECT number, 'cmdb/srv-' || number, 'updated', activated_at FROM snap",
    )
    .await;
    let config = write_config("prune", db.url(), "keep_snapshots = 2\nsnapshot_max_age = \"60h\"\nchange_log_max_age = \"36h\"");

    // Snapshots 1..=3 are older than 60h, 4 is outside the keep window, changes 1..=4 are older than 36h.
    let expected = serde_json::json!({ "dry_run": true, "entity_changes": 4, "snapshots": 3, "snapshot_archives": 1 });
    for _ in 0..2 {
        assert_eq!(stdout_json(&cadastrum(&["prune", "--dry-run", "-o", "json"], &config)), expected);
        assert_eq!(history(&store).await, (6, 6), "a dry run must not delete rows");
    }

    let pruned = stdout_json(&cadastrum(&["prune", "-o", "json"], &config));
    assert_eq!(pruned, serde_json::json!({ "dry_run": false, "entity_changes": 4, "snapshots": 3, "snapshot_archives": 1 }));
    assert_eq!(history(&store).await, (3, 2));
    assert_eq!(store.active_snapshot_number().await.unwrap(), Some(6));

    let table = cadastrum(&["prune"], &config);
    assert_eq!(String::from_utf8_lossy(&table.stdout), "pruned: entity_changes=0 snapshots=0 snapshot_archives=0\n");
}

#[test]
fn check_config_validates_retention_bounds() {
    let url = "postgres://cadastrum@db.example.internal/cadastrum";

    let valid =
        write_config("valid", url, "enabled = true\nkeep_snapshots = 1\nsnapshot_max_age = \"30d\"\nchange_log_max_age = \"2w\"\nprune_interval = \"6h\"");
    assert_eq!(stdout_json(&cadastrum(&["check-config", "-o", "json"], &valid))["valid"], true);

    for (retention, expected) in [
        ("keep_snapshots = 0", "retention.keep_snapshots must be >= 1"),
        ("snapshot_max_age = \"10m\"", "retention.snapshot_max_age must be between 1h and 3650d"),
        ("change_log_max_age = \"0d\"", "retention.change_log_max_age must be between 1h and 3650d"),
        ("prune_interval = \"5s\"", "retention.prune_interval must be between 1m and 30d"),
        ("prune_interval = \"soon\"", "invalid duration 'soon'"),
        ("snapshots_to_keep = 30", "unknown field `snapshots_to_keep`"),
    ] {
        let rejected = cadastrum(&["check-config"], &write_config("rejected", url, retention));
        let stderr = String::from_utf8_lossy(&rejected.stderr);
        assert_eq!(rejected.status.code(), Some(3), "{retention}: {stderr}");
        assert!(stderr.contains(expected), "{retention}: expected '{expected}' in '{stderr}'");
        assert!(rejected.stdout.is_empty(), "{retention}: a rejected config prints nothing to stdout");
    }
}
