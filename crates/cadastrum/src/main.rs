//! Cadastrum CLI and server binary following the Convexio CLI contract.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use cadastrum_api::auth::AuthState;
use cadastrum_api::metrics::Metrics;
use cadastrum_api::{AppState, reconcile_and_publish, serve};
use cadastrum_core::{CadastrumConfig, EnrichmentFormat, Import, ReconcileModel, SourceImport, merge};
use cadastrum_enrich::{compile_bundle, write_atomic};
use cadastrum_sources::fetch_source;
use cadastrum_store::{MergeOutcome, PruneReport, RetentionPolicy, Store};
use clap::{ArgAction, CommandFactory, Parser, Subcommand, ValueEnum};
use clap_complete::Shell;
use jiff::Timestamp;
use tracing_subscriber::EnvFilter;

#[derive(Copy, Clone, Debug, ValueEnum, PartialEq, Eq)]
enum OutputFormat {
    Table,
    Json,
}

#[derive(Parser, Debug)]
#[command(name = "cadastrum", version, about = "Operational entity and enrichment catalog on PostgreSQL")]
struct Cli {
    #[arg(short = 'o', long = "output", global = true, value_enum, default_value = "table")]
    output: OutputFormat,

    #[command(subcommand)]
    command: Action,
}

#[derive(Subcommand, Debug)]
enum Action {
    /// Start the Cadastrum HTTP/HTTPS API server and cyclic source sync loop.
    Serve {
        #[arg(short = 'c', long, env = "CADASTRUM_CONFIG")]
        config: PathBuf,
        /// Run database migrations at startup. Use --migrate=false to skip them.
        #[arg(long, action = ArgAction::Set, num_args = 0..=1, require_equals = true, default_value_t = true, default_missing_value = "true")]
        migrate: bool,
    },
    /// Run PostgreSQL 18 schema migrations (`cadastrum` + `catalog_v1`).
    Migrate {
        #[arg(short = 'c', long, env = "CADASTRUM_CONFIG")]
        config: PathBuf,
    },
    /// Validate TOML configuration offline (and optionally verify secret resolution).
    CheckConfig {
        #[arg(short = 'c', long, env = "CADASTRUM_CONFIG")]
        config: PathBuf,
        #[arg(long)]
        resolve_secrets: bool,
    },
    /// Run an offline reconciliation dry-run over one or more JSON Import files.
    Explain {
        #[arg(short = 'c', long, env = "CADASTRUM_CONFIG")]
        config: Option<PathBuf>,
        /// `<source>=<path.json>` pairs to merge offline.
        #[arg(required = true)]
        inputs: Vec<String>,
    },
    /// Run cyclic pull syncs once for configured sources and activate a new snapshot.
    Sync {
        #[arg(short = 'c', long, env = "CADASTRUM_CONFIG")]
        config: PathBuf,
        /// Restrict sync to a single source name.
        #[arg(long)]
        source: Option<String>,
    },
    /// Prune expired snapshot history and entity changes per `[retention]`.
    Prune {
        #[arg(short = 'c', long, env = "CADASTRUM_CONFIG")]
        config: PathBuf,
        /// Report what would be pruned without changing the database.
        #[arg(long)]
        dry_run: bool,
    },
    /// Push a canonical Import JSON file (or stdin via `-`) into a running Cadastrum server.
    Push {
        #[arg(long, env = "CADASTRUM_SERVER")]
        server: String,
        #[arg(long)]
        source: String,
        /// Path to JSON Import file or `-` for stdin.
        #[arg(long)]
        file: PathBuf,
        /// Path to file containing bearer token (`0600`) or read from CADASTRUM_TOKEN_FILE / CADASTRUM_TOKEN.
        #[arg(long)]
        token_file: Option<PathBuf>,
    },
    /// Compile and export an enrichment bundle from the active snapshot.
    ExportEnrichment {
        #[arg(short = 'c', long, env = "CADASTRUM_CONFIG")]
        config: PathBuf,
        #[arg(long)]
        bundle: String,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Print machine-readable command registry with effect classes.
    Commands {
        #[arg(long)]
        json: bool,
    },
    /// Generate shell completions.
    Completions { shell: Shell },
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).json().init();
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    match run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err((code, msg)) => {
            eprintln!("error: {msg}");
            ExitCode::from(code)
        }
    }
}

async fn run(cli: Cli) -> Result<(), (u8, String)> {
    match cli.command {
        Action::Commands { json } => {
            let registry = serde_json::json!([
                { "name": "serve", "effect": "remote-run", "description": "Start API server and scheduler" },
                { "name": "migrate", "effect": "remote-write", "description": "Apply PostgreSQL schema migrations" },
                { "name": "check-config", "effect": "local-read", "description": "Validate configuration file" },
                { "name": "explain", "effect": "local-read", "description": "Offline reconciliation dry-run" },
                { "name": "sync", "effect": "remote-run", "description": "Run source connectors and activate snapshot" },
                { "name": "prune", "effect": "remote-write", "description": "Prune expired snapshot history and entity changes" },
                { "name": "push", "effect": "remote-write", "description": "Push normalized Import JSON to /api/v1/ingest/{source}" },
                { "name": "export-enrichment", "effect": "local-stage", "description": "Compile and write enrichment artifact" },
                { "name": "completions", "effect": "local-read", "description": "Generate shell completions" },
            ]);
            if json || matches!(cli.output, OutputFormat::Json) {
                println!("{}", serde_json::to_string_pretty(&registry).unwrap());
            } else {
                println!("{:<20} {:<14} DESCRIPTION", "COMMAND", "EFFECT");
                for row in registry.as_array().unwrap() {
                    println!("{:<20} {:<14} {}", row["name"].as_str().unwrap(), row["effect"].as_str().unwrap(), row["description"].as_str().unwrap());
                }
            }
            Ok(())
        }
        Action::Completions { shell } => {
            let mut cmd = Cli::command();
            clap_complete::generate(shell, &mut cmd, "cadastrum", &mut std::io::stdout());
            Ok(())
        }
        Action::CheckConfig { config, resolve_secrets } => {
            let cfg = CadastrumConfig::from_file(&config).map_err(|e| (3, e.to_string()))?;
            if resolve_secrets {
                cfg.validate_secrets().map_err(|e| (3, e.to_string()))?;
            }
            let summary = serde_json::json!({
                "valid": true,
                "sources": cfg.sources.len(),
                "enrichment_bundles": cfg.enrichment.len(),
                "target_views": cfg.target_views.len(),
                "secrets_checked": resolve_secrets,
            });
            if matches!(cli.output, OutputFormat::Json) {
                println!("{}", serde_json::to_string_pretty(&summary).unwrap());
            } else {
                println!(
                    "ok: {} valid ({} sources, {} enrichment bundles, {} target views)",
                    config.display(),
                    cfg.sources.len(),
                    cfg.enrichment.len(),
                    cfg.target_views.len()
                );
            }
            Ok(())
        }
        Action::Explain { config, inputs } => {
            let model = match config {
                Some(p) => CadastrumConfig::from_file(&p).map_err(|e| (3, e.to_string()))?.model.reconcile,
                None => ReconcileModel::default(),
            };
            let mut loaded: Vec<(String, Import)> = Vec::new();
            for spec in inputs {
                let (name, path) = spec.split_once('=').ok_or_else(|| (2, format!("expected <source>=<path>, got '{spec}'")))?;
                let bytes = std::fs::read(path).map_err(|e| (1, format!("read {path}: {e}")))?;
                let imp: Import = serde_json::from_slice(&bytes).map_err(|e| (3, format!("parse {path}: {e}")))?;
                loaded.push((name.to_owned(), imp));
            }
            let prec = if model.precedence.is_empty() { loaded.iter().map(|(n, _)| n.clone()).collect() } else { model.precedence.clone() };
            let src_imports: Vec<SourceImport<'_>> = loaded.iter().map(|(n, imp)| SourceImport { name: n.as_str(), kind: "push", import: imp }).collect();
            let merged = merge(&src_imports, &model, &prec, &std::collections::HashMap::new()).map_err(|e| (3, e.to_string()))?;
            if matches!(cli.output, OutputFormat::Json) {
                println!("{}", serde_json::to_string_pretty(&merged).unwrap());
            } else {
                println!(
                    "entities={} services={} edges={} drifts={} quality_issues={}",
                    merged.rows.entities.len(),
                    merged.rows.services.len(),
                    merged.rows.edges.len(),
                    merged.rows.drifts.len(),
                    merged.rows.quality_issues.len()
                );
            }
            Ok(())
        }
        Action::Migrate { config } => {
            init_tracing();
            let cfg = CadastrumConfig::from_file(&config).map_err(|e| (3, e.to_string()))?;
            let db_url = cfg.database.url.resolve("database.url").map_err(|e| (3, e.to_string()))?;
            let store = Store::connect(&db_url, cfg.database.max_connections).await.map_err(|e| (1, e.to_string()))?;
            store.migrate().await.map_err(|e| (1, e.to_string()))?;
            println!("{}", format_migrate_output(cli.output));
            Ok(())
        }
        Action::Sync { config, source } => {
            init_tracing();
            let cfg = CadastrumConfig::from_file(&config).map_err(|e| (3, e.to_string()))?;
            let db_url = cfg.database.url.resolve("database.url").map_err(|e| (3, e.to_string()))?;
            let store = Store::connect(&db_url, cfg.database.max_connections).await.map_err(|e| (1, e.to_string()))?;
            store.migrate().await.map_err(|e| (1, e.to_string()))?;
            let state = AppState {
                auth: AuthState::from_config(&cfg.auth).map_err(|e| (3, e.to_string()))?,
                config: Arc::new(cfg.clone()),
                store: store.clone(),
                metrics: Arc::new(Metrics::new()),
            };
            let targets: Vec<_> = cfg
                .sources
                .iter()
                .filter(|s| s.enabled && s.kind != cadastrum_core::SourceKind::Push && source.as_ref().is_none_or(|only| &s.name == only))
                .cloned()
                .collect();
            let mut set = tokio::task::JoinSet::new();
            for s in targets {
                let store = store.clone();
                set.spawn(async move {
                    let cursor = store.get_cursor(&s.name).await.map_err(|e| (1u8, e.to_string()))?;
                    match fetch_source(&s, cursor.as_ref().map(|c| c.cursor_value.as_str())).await {
                        Ok(out) => {
                            let _ = store.record_import(&s.name, s.kind.as_str(), &out.import, &s.guards).await.map_err(|e| (1u8, e.to_string()))?;
                            if let Some(next) = out.next_cursor {
                                store.set_cursor(&s.name, &next).await.map_err(|e| (1u8, e.to_string()))?;
                            }
                            Ok(())
                        }
                        Err(err) => {
                            let _ = store.record_failed_import(&s.name, s.kind.as_str(), &err.to_string()).await;
                            eprintln!("warning: source '{}' failed: {err}", s.name);
                            Ok(())
                        }
                    }
                });
            }
            while let Some(res) = set.join_next().await {
                res.map_err(|e| (1u8, e.to_string()))??;
            }
            let merge_out = reconcile_and_publish(&state).await.map_err(|e| (1, e))?;
            println!("{}", format_sync_output(cli.output, &merge_out));
            Ok(())
        }
        Action::Prune { config, dry_run } => {
            let cfg = CadastrumConfig::from_file(&config).map_err(|e| (3, e.to_string()))?;
            let db_url = cfg.database.url.resolve("database.url").map_err(|e| (3, e.to_string()))?;
            let store = Store::connect(&db_url, cfg.database.max_connections).await.map_err(|e| (1, e.to_string()))?;
            let report = store.prune_history(&RetentionPolicy::from(&cfg.retention), dry_run).await.map_err(|e| (1, e.to_string()))?;
            println!("{}", format_prune_output(cli.output, &report));
            Ok(())
        }
        Action::Push { server, source, file, token_file } => {
            let token = resolve_cli_token(token_file)?;
            let mut raw = Vec::new();
            if file.as_os_str() == "-" {
                std::io::stdin().read_to_end(&mut raw).map_err(|e| (1, format!("read stdin: {e}")))?;
            } else {
                raw = std::fs::read(&file).map_err(|e| (1, format!("read {}: {e}", file.display())))?;
            }
            let import: Import = serde_json::from_slice(&raw).map_err(|e| (3, format!("invalid Import JSON: {e}")))?;
            let url = format!("{}/api/v1/ingest/{source}", server.trim_end_matches('/'));
            let client = reqwest::Client::new();
            let mut req = client.post(&url).json(&import);
            if let Some(t) = token {
                req = req.bearer_auth(t);
            }
            let resp = req.send().await.map_err(|e| (1, e.to_string()))?;
            let status = resp.status();
            let body = resp.text().await.map_err(|e| (1, e.to_string()))?;
            if !status.is_success() {
                let code = if status.as_u16() == 422 || status.as_u16() == 409 { 3 } else { 1 };
                return Err((code, format!("HTTP {}: {body}", status.as_u16())));
            }
            println!("{}", format_push_output(cli.output, &body));
            Ok(())
        }
        Action::ExportEnrichment { config, bundle, out } => {
            let cfg = CadastrumConfig::from_file(&config).map_err(|e| (3, e.to_string()))?;
            let bcfg = cfg.enrichment.iter().find(|b| b.name == bundle).ok_or_else(|| (3, format!("unknown enrichment bundle '{bundle}'")))?;
            let db_url = cfg.database.url.resolve("database.url").map_err(|e| (3, e.to_string()))?;
            let store = Store::connect(&db_url, cfg.database.max_connections).await.map_err(|e| (1, e.to_string()))?;
            let Some((meta, snap)) = store.load_active_snapshot().await.map_err(|e| (1, e.to_string()))? else {
                return Err((3, "no active snapshot".into()));
            };
            let generated_at = meta.activated_at.parse::<Timestamp>().unwrap_or_else(|_| Timestamp::now());
            let exp = generated_at + jiff::SignedDuration::from_secs(bcfg.ttl_seconds as i64);
            let compiled = compile_bundle(bcfg, meta.number, &snap, &generated_at.to_string(), &exp.to_string()).map_err(|e| (3, e.to_string()))?;
            if let Some(target) = out.or_else(|| bcfg.output_path.as_ref().map(PathBuf::from)) {
                let written = write_atomic(&compiled, &target).map_err(|e| (1, e.to_string()))?;
                println!("{}", format_export_written_output(cli.output, &compiled.name, &compiled.sha256, compiled.entry_count, written, &target));
            } else {
                let text = String::from_utf8_lossy(&compiled.bytes);
                if matches!(cli.output, OutputFormat::Json) && compiled.format != EnrichmentFormat::JsonV1 {
                    println!(
                        "{}",
                        serde_json::to_string_pretty(&serde_json::json!({
                            "bundle": compiled.name,
                            "format": compiled.format,
                            "sha256": compiled.sha256,
                            "entries": compiled.entry_count,
                            "content": text,
                        }))
                        .unwrap()
                    );
                } else {
                    print!("{text}");
                }
            }
            Ok(())
        }
        Action::Serve { config, migrate } => {
            init_tracing();
            let cfg = CadastrumConfig::from_file(&config).map_err(|e| (3, e.to_string()))?;
            let db_url = cfg.database.url.resolve("database.url").map_err(|e| (3, e.to_string()))?;
            let store = Store::connect(&db_url, cfg.database.max_connections).await.map_err(|e| (1, e.to_string()))?;
            if migrate {
                store.migrate().await.map_err(|e| (1, e.to_string()))?;
            }
            let state = AppState {
                auth: AuthState::from_config(&cfg.auth).map_err(|e| (3, e.to_string()))?,
                config: Arc::new(cfg),
                store,
                metrics: Arc::new(Metrics::new()),
            };
            serve(state).await.map_err(|e| (1, e.to_string()))
        }
    }
}

fn resolve_cli_token(token_file: Option<PathBuf>) -> Result<Option<String>, (u8, String)> {
    if let Some(path) = token_file {
        let s = std::fs::read_to_string(&path).map_err(|e| (3, format!("read token file {}: {e}", path.display())))?;
        return Ok(Some(s.trim().to_owned()));
    }
    if let Ok(path) = std::env::var("CADASTRUM_TOKEN_FILE")
        && !path.is_empty()
    {
        let s = std::fs::read_to_string(&path).map_err(|e| (3, format!("read CADASTRUM_TOKEN_FILE {path}: {e}")))?;
        return Ok(Some(s.trim().to_owned()));
    }
    if let Ok(tok) = std::env::var("CADASTRUM_TOKEN")
        && !tok.is_empty()
    {
        return Ok(Some(tok));
    }
    Ok(None)
}

fn format_migrate_output(output: OutputFormat) -> String {
    match output {
        OutputFormat::Json => serde_json::to_string_pretty(&serde_json::json!({
            "status": "ok",
            "migrations_applied": true,
        }))
        .unwrap(),
        OutputFormat::Table => "migrations applied".to_owned(),
    }
}

fn format_sync_output(output: OutputFormat, merge_out: &MergeOutcome) -> String {
    match output {
        OutputFormat::Json => serde_json::to_string_pretty(merge_out).unwrap(),
        OutputFormat::Table => match merge_out {
            MergeOutcome::Activated { snapshot_id, number, entity_count } => {
                format!("activated snapshot #{number} ({snapshot_id}, entities={entity_count})")
            }
            MergeOutcome::Unchanged { active_number } => format!("unchanged (active snapshot #{active_number})"),
            MergeOutcome::Rejected { snapshot_id, reason } => format!("rejected snapshot {snapshot_id}: {reason}"),
        },
    }
}

fn format_prune_output(output: OutputFormat, report: &PruneReport) -> String {
    match output {
        OutputFormat::Json => serde_json::to_string_pretty(report).unwrap(),
        OutputFormat::Table => format!(
            "{}: entity_changes={} snapshots={} snapshot_archives={}",
            if report.dry_run { "would prune" } else { "pruned" },
            report.entity_changes,
            report.snapshots,
            report.snapshot_archives
        ),
    }
}

fn format_push_output(output: OutputFormat, body: &str) -> String {
    match output {
        OutputFormat::Json => {
            if serde_json::from_str::<serde_json::Value>(body).is_ok() {
                body.to_owned()
            } else {
                serde_json::to_string_pretty(&serde_json::json!({ "status": "ok", "body": body })).unwrap()
            }
        }
        OutputFormat::Table => {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(body)
                && let (Some(imp), Some(merge)) = (val.get("import"), val.get("merge"))
            {
                let imp_summary = imp.as_object().and_then(|m| m.keys().next()).map(String::as_str).unwrap_or("ok");
                let merge_summary = merge.as_object().and_then(|m| m.keys().next()).map(String::as_str).unwrap_or("ok");
                return format!("ok: import={imp_summary} merge={merge_summary}");
            }
            body.to_owned()
        }
    }
}

fn format_export_written_output(output: OutputFormat, name: &str, sha256: &str, entries: usize, written: bool, path: &Path) -> String {
    match output {
        OutputFormat::Json => serde_json::to_string_pretty(&serde_json::json!({
            "bundle": name,
            "sha256": sha256,
            "entries": entries,
            "written": written,
            "path": path,
        }))
        .unwrap(),
        OutputFormat::Table => format!("bundle={name} entries={entries} written={written} sha256={sha256} path={}", path.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn serve_migrates_unless_explicitly_disabled() {
        for (flag, expected) in [(None, true), (Some("--migrate"), true), (Some("--migrate=false"), false), (Some("--migrate=true"), true)] {
            let args = ["cadastrum", "serve", "--config", "cadastrum.toml"].into_iter().chain(flag);
            let cli = Cli::try_parse_from(args).expect("parse serve");
            let Action::Serve { migrate, .. } = cli.command else {
                panic!("expected serve");
            };
            assert_eq!(migrate, expected, "flag: {flag:?}");
        }
    }

    #[test]
    fn serve_rejects_invalid_migrate_value() {
        let err = Cli::try_parse_from(["cadastrum", "serve", "--config", "cadastrum.toml", "--migrate=nope"]).unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::InvalidValue);
    }

    #[test]
    fn standalone_migrate_parses() {
        let cli = Cli::try_parse_from(["cadastrum", "migrate", "--config", "cadastrum.toml"]).expect("parse migrate");
        assert!(matches!(cli.command, Action::Migrate { .. }));
    }

    #[test]
    fn migrate_output_respects_format() {
        assert_eq!(format_migrate_output(OutputFormat::Table), "migrations applied");

        let json_str = format_migrate_output(OutputFormat::Json);
        let parsed: serde_json::Value = serde_json::from_str(&json_str).expect("valid migrate JSON");
        assert_eq!(parsed, serde_json::json!({ "status": "ok", "migrations_applied": true }));
    }

    #[test]
    fn cli_parses_global_output_json_on_migrate() {
        for args in [
            vec!["cadastrum", "-o", "json", "migrate", "-c", "cadastrum.toml"],
            vec!["cadastrum", "migrate", "-c", "cadastrum.toml", "-o", "json"],
            vec!["cadastrum", "migrate", "-c", "cadastrum.toml", "--output", "json"],
        ] {
            let cli = Cli::try_parse_from(args).expect("parse migrate with -o json");
            assert_eq!(cli.output, OutputFormat::Json);
            assert!(matches!(cli.command, Action::Migrate { .. }));
        }
    }

    #[test]
    fn sync_output_respects_format() {
        let outcome = MergeOutcome::Unchanged { active_number: 42 };
        assert_eq!(format_sync_output(OutputFormat::Table, &outcome), "unchanged (active snapshot #42)");

        let json_str = format_sync_output(OutputFormat::Json, &outcome);
        let parsed: serde_json::Value = serde_json::from_str(&json_str).expect("valid sync JSON");
        assert_eq!(parsed["unchanged"]["active_number"], 42);
    }

    #[test]
    fn push_output_respects_format() {
        let raw = r#"{"import":{"accepted":{"import_id":"1"}},"merge":{"unchanged":{"active_number":3}}}"#;
        assert_eq!(format_push_output(OutputFormat::Json, raw), raw);
        assert_eq!(format_push_output(OutputFormat::Table, raw), "ok: import=accepted merge=unchanged");

        let wrapped = format_push_output(OutputFormat::Json, "accepted");
        let parsed: serde_json::Value = serde_json::from_str(&wrapped).expect("valid fallback push JSON");
        assert_eq!(parsed, serde_json::json!({ "status": "ok", "body": "accepted" }));
    }

    #[test]
    fn export_written_output_respects_format() {
        let path = Path::new("/tmp/bundle.csv");
        let table = format_export_written_output(OutputFormat::Table, "hosts", "abc123", 10, true, path);
        assert_eq!(table, "bundle=hosts entries=10 written=true sha256=abc123 path=/tmp/bundle.csv");

        let json_str = format_export_written_output(OutputFormat::Json, "hosts", "abc123", 10, true, path);
        let parsed: serde_json::Value = serde_json::from_str(&json_str).expect("valid export JSON");
        assert_eq!(
            parsed,
            serde_json::json!({
                "bundle": "hosts",
                "sha256": "abc123",
                "entries": 10,
                "written": true,
                "path": "/tmp/bundle.csv",
            })
        );
    }
}
