//! Strictly read-only SQL source connector supporting PostgreSQL (`sqlx`) and
//! Microsoft SQL Server (`tiberius` pure-Rust TDS).
//!
//! Every connection executes inside an explicitly read-only / rolled-back
//! transaction with statement timeouts and configurable row caps.

use std::collections::BTreeMap;

use async_trait::async_trait;
use cadastrum_core::{
    AliasRecord, EdgeRecord, EntityRecord, EntityServiceRecord, EntityState, Import, MaintenanceRecord, ServiceAliasRecord, ServiceRecord, SourceConfig,
};
use futures_util::TryStreamExt;
use sqlx::postgres::{PgConnectOptions, PgRow};
use sqlx::{Column, Connection, Executor, PgConnection, Row, TypeInfo, ValueRef};
use tiberius::{AuthMethod, Client, Config as MssqlConfig, QueryItem};
use tokio::net::TcpStream;
use tokio_util::compat::TokioAsyncWriteCompatExt;

use crate::http_client::{opt_str, opt_u64};
use crate::{ConnectorError, FetchOutput, SourceConnector, enforce_egress_allowlist};

const DEFAULT_MAX_ROWS: usize = 250_000;

pub struct SqlConnector;

#[async_trait]
impl SourceConnector for SqlConnector {
    async fn fetch(&self, cfg: &SourceConfig, _cursor: Option<&str>) -> Result<FetchOutput, ConnectorError> {
        let dsn = cfg
            .url
            .as_ref()
            .ok_or_else(|| ConnectorError::Config { source_name: cfg.name.clone(), message: "sql source requires `url`".into() })?
            .resolve(&format!("sources.{}.url", cfg.name))?;
        enforce_egress_allowlist(cfg, &dsn)?;

        let driver =
            opt_str(cfg, "driver").unwrap_or_else(|| if dsn.starts_with("mssql://") || dsn.starts_with("sqlserver://") { "mssql" } else { "postgres" });
        let max_rows = opt_u64(cfg, "max_rows", DEFAULT_MAX_ROWS as u64) as usize;
        let timeout_ms = opt_u64(cfg, "statement_timeout_ms", 30_000);

        let import = match driver {
            "postgres" | "postgresql" => fetch_postgres(cfg, &dsn, max_rows, timeout_ms).await?,
            "mssql" | "sqlserver" => fetch_mssql(cfg, &dsn, max_rows).await?,
            other => {
                return Err(ConnectorError::Config {
                    source_name: cfg.name.clone(),
                    message: format!("unsupported sql driver '{other}' (expected 'postgres' or 'mssql')"),
                });
            }
        };

        Ok(FetchOutput { import, next_cursor: None })
    }
}

async fn fetch_postgres(cfg: &SourceConfig, dsn: &str, max_rows: usize, timeout_ms: u64) -> Result<Import, ConnectorError> {
    let opts: PgConnectOptions =
        dsn.parse().map_err(|e| ConnectorError::Config { source_name: cfg.name.clone(), message: format!("invalid postgres dsn: {e}") })?;
    let mut conn = PgConnection::connect_with(&opts).await.map_err(|e| ConnectorError::Transport(e.to_string()))?;

    conn.execute("BEGIN TRANSACTION READ ONLY").await.map_err(|e| ConnectorError::Transport(e.to_string()))?;
    conn.execute(sqlx::AssertSqlSafe(format!("SET LOCAL statement_timeout = '{timeout_ms}ms'"))).await.map_err(|e| ConnectorError::Transport(e.to_string()))?;
    conn.execute("SET LOCAL default_transaction_read_only = on").await.map_err(|e| ConnectorError::Transport(e.to_string()))?;

    let result = async {
        let mut import = Import::default();
        if let Some(q) = opt_str(cfg, "entities_query") {
            let rows = pg_query_maps(&mut conn, q, max_rows).await?;
            for row in rows {
                if let Some((entity, derived_aliases)) = map_entity_row(&row) {
                    import.entities.push(entity);
                    import.aliases.extend(derived_aliases);
                }
            }
        }
        if let Some(q) = opt_str(cfg, "aliases_query") {
            for row in pg_query_maps(&mut conn, q, max_rows).await? {
                if let Some(a) = map_alias_row(&row) {
                    import.aliases.push(a);
                }
            }
        }
        if let Some(q) = opt_str(cfg, "edges_query") {
            for row in pg_query_maps(&mut conn, q, max_rows).await? {
                if let Some(e) = map_edge_row(&row) {
                    import.edges.push(e);
                }
            }
        }
        if let Some(q) = opt_str(cfg, "services_query") {
            for row in pg_query_maps(&mut conn, q, max_rows).await? {
                if let Some(s) = map_service_row(&row) {
                    import.services.push(s);
                }
            }
        }
        if let Some(q) = opt_str(cfg, "service_aliases_query") {
            for row in pg_query_maps(&mut conn, q, max_rows).await? {
                if let Some(sa) = map_service_alias_row(&row) {
                    import.service_aliases.push(sa);
                }
            }
        }
        if let Some(q) = opt_str(cfg, "entity_services_query") {
            for row in pg_query_maps(&mut conn, q, max_rows).await? {
                if let Some(es) = map_entity_service_row(&row) {
                    import.entity_services.push(es);
                }
            }
        }
        if let Some(q) = opt_str(cfg, "maintenance_query") {
            for row in pg_query_maps(&mut conn, q, max_rows).await? {
                if let Some(m) = map_maintenance_row(&row) {
                    import.maintenance.push(m);
                }
            }
        }
        import.normalize();
        Ok::<_, ConnectorError>(import)
    }
    .await;

    let _ = conn.execute("ROLLBACK").await;
    let _ = conn.close().await;
    result
}

async fn pg_query_maps(conn: &mut PgConnection, sql: &str, max_rows: usize) -> Result<Vec<BTreeMap<String, serde_json::Value>>, ConnectorError> {
    let mut rows = Vec::new();
    let owned_sql = sqlx::AssertSqlSafe(sql.to_owned());
    let mut stream = sqlx::query(owned_sql).fetch(conn);
    while let Some(row) = stream.try_next().await.map_err(|e| ConnectorError::Transport(e.to_string()))? {
        if rows.len() >= max_rows {
            return Err(ConnectorError::Transport(format!("sql query exceeded max_rows limit of {max_rows}")));
        }
        rows.push(pg_row_to_map(&row));
    }
    Ok(rows)
}

fn pg_row_to_map(row: &PgRow) -> BTreeMap<String, serde_json::Value> {
    let mut map = BTreeMap::new();
    for (idx, col) in row.columns().iter().enumerate() {
        let key = col.name().to_lowercase();
        let Ok(raw) = row.try_get_raw(idx) else { continue };
        if raw.is_null() {
            continue;
        }
        let val = match col.type_info().name() {
            "JSON" | "JSONB" => row.try_get::<serde_json::Value, _>(idx).ok(),
            "INT2" => row.try_get::<i16, _>(idx).ok().map(serde_json::Value::from),
            "INT4" => row.try_get::<i32, _>(idx).ok().map(serde_json::Value::from),
            "INT8" => row.try_get::<i64, _>(idx).ok().map(serde_json::Value::from),
            "FLOAT4" => row.try_get::<f32, _>(idx).ok().and_then(|v| serde_json::Number::from_f64(f64::from(v))).map(serde_json::Value::Number),
            "FLOAT8" => row.try_get::<f64, _>(idx).ok().and_then(serde_json::Number::from_f64).map(serde_json::Value::Number),
            "BOOL" => row.try_get::<bool, _>(idx).ok().map(serde_json::Value::from),
            "TEXT[]" | "VARCHAR[]" => {
                row.try_get::<Vec<String>, _>(idx).ok().map(|v| serde_json::Value::Array(v.into_iter().map(serde_json::Value::String).collect()))
            }
            _ => row.try_get::<String, _>(idx).ok().map(serde_json::Value::String),
        };
        if let Some(v) = val {
            map.insert(key, v);
        }
    }
    map
}

async fn fetch_mssql(cfg: &SourceConfig, dsn: &str, max_rows: usize) -> Result<Import, ConnectorError> {
    let parsed = url::Url::parse(dsn).map_err(|e| ConnectorError::Config { source_name: cfg.name.clone(), message: format!("invalid mssql url: {e}") })?;
    let host = parsed.host_str().ok_or_else(|| ConnectorError::Config { source_name: cfg.name.clone(), message: "mssql url missing host".into() })?;
    let port = parsed.port().unwrap_or(1433);
    let database = parsed.path().trim_start_matches('/');
    let username =
        cfg.username.as_deref().filter(|s| !s.is_empty()).or_else(|| if parsed.username().is_empty() { None } else { Some(parsed.username()) }).unwrap_or("sa");
    let password = match &cfg.credential {
        Some(c) => c.resolve(&format!("sources.{}.credential", cfg.name))?,
        None => parsed.password().unwrap_or_default().to_owned(),
    };

    let mut mcfg = MssqlConfig::new();
    mcfg.host(host);
    mcfg.port(port);
    if !database.is_empty() {
        mcfg.database(database);
    }
    mcfg.authentication(AuthMethod::sql_server(username, password));
    mcfg.readonly(true);
    if let Some(ca_path) = &cfg.ca_cert_path {
        mcfg.trust_cert_ca(ca_path);
    }
    if cfg.options.get("trust_server_certificate").and_then(serde_json::Value::as_bool).unwrap_or(false) {
        mcfg.trust_cert();
    }

    let tcp = TcpStream::connect(mcfg.get_addr()).await.map_err(|e| ConnectorError::Transport(format!("mssql connect failed: {e}")))?;
    tcp.set_nodelay(true).ok();
    let mut client = Client::connect(mcfg, tcp.compat_write()).await.map_err(|e| ConnectorError::Transport(format!("mssql handshake failed: {e}")))?;

    client
        .simple_query("SET TRANSACTION ISOLATION LEVEL READ UNCOMMITTED; BEGIN TRAN;")
        .await
        .map_err(|e| ConnectorError::Transport(e.to_string()))?
        .into_results()
        .await
        .map_err(|e| ConnectorError::Transport(e.to_string()))?;

    let result = async {
        let mut import = Import::default();
        if let Some(q) = opt_str(cfg, "entities_query") {
            for row in mssql_query_maps(&mut client, q, max_rows).await? {
                if let Some((entity, derived_aliases)) = map_entity_row(&row) {
                    import.entities.push(entity);
                    import.aliases.extend(derived_aliases);
                }
            }
        }
        if let Some(q) = opt_str(cfg, "aliases_query") {
            for row in mssql_query_maps(&mut client, q, max_rows).await? {
                if let Some(a) = map_alias_row(&row) {
                    import.aliases.push(a);
                }
            }
        }
        if let Some(q) = opt_str(cfg, "edges_query") {
            for row in mssql_query_maps(&mut client, q, max_rows).await? {
                if let Some(e) = map_edge_row(&row) {
                    import.edges.push(e);
                }
            }
        }
        if let Some(q) = opt_str(cfg, "services_query") {
            for row in mssql_query_maps(&mut client, q, max_rows).await? {
                if let Some(s) = map_service_row(&row) {
                    import.services.push(s);
                }
            }
        }
        if let Some(q) = opt_str(cfg, "service_aliases_query") {
            for row in mssql_query_maps(&mut client, q, max_rows).await? {
                if let Some(sa) = map_service_alias_row(&row) {
                    import.service_aliases.push(sa);
                }
            }
        }
        if let Some(q) = opt_str(cfg, "entity_services_query") {
            for row in mssql_query_maps(&mut client, q, max_rows).await? {
                if let Some(es) = map_entity_service_row(&row) {
                    import.entity_services.push(es);
                }
            }
        }
        if let Some(q) = opt_str(cfg, "maintenance_query") {
            for row in mssql_query_maps(&mut client, q, max_rows).await? {
                if let Some(m) = map_maintenance_row(&row) {
                    import.maintenance.push(m);
                }
            }
        }
        import.normalize();
        Ok::<_, ConnectorError>(import)
    }
    .await;

    let _ = client.simple_query("IF @@TRANCOUNT > 0 ROLLBACK TRAN;").await;
    result
}

async fn mssql_query_maps(
    client: &mut Client<tokio_util::compat::Compat<TcpStream>>,
    sql: &str,
    max_rows: usize,
) -> Result<Vec<BTreeMap<String, serde_json::Value>>, ConnectorError> {
    let mut rows = Vec::new();
    let mut stream = client.simple_query(sql).await.map_err(|e| ConnectorError::Transport(e.to_string()))?;
    while let Some(item) = stream.try_next().await.map_err(|e| ConnectorError::Transport(e.to_string()))? {
        if let QueryItem::Row(row) = item {
            if rows.len() >= max_rows {
                return Err(ConnectorError::Transport(format!("mssql query exceeded max_rows limit of {max_rows}")));
            }
            let mut map = BTreeMap::new();
            for (idx, col) in row.columns().iter().enumerate() {
                let key = col.name().to_lowercase();
                let val = if let Ok(Some(s)) = row.try_get::<&str, _>(idx) {
                    Some(serde_json::Value::String(s.to_owned()))
                } else if let Ok(Some(n)) = row.try_get::<i64, _>(idx) {
                    Some(serde_json::Value::from(n))
                } else if let Ok(Some(n)) = row.try_get::<i32, _>(idx) {
                    Some(serde_json::Value::from(n))
                } else if let Ok(Some(n)) = row.try_get::<i16, _>(idx) {
                    Some(serde_json::Value::from(n))
                } else if let Ok(Some(b)) = row.try_get::<bool, _>(idx) {
                    Some(serde_json::Value::from(b))
                } else {
                    None
                };
                if let Some(v) = val {
                    map.insert(key, v);
                }
            }
            rows.push(map);
        }
    }
    Ok(rows)
}

fn get_str(row: &BTreeMap<String, serde_json::Value>, keys: &[&str]) -> Option<String> {
    for k in keys {
        if let Some(v) = row.get(*k) {
            match v {
                serde_json::Value::String(s) if !s.trim().is_empty() => return Some(s.trim().to_owned()),
                serde_json::Value::Number(n) => return Some(n.to_string()),
                serde_json::Value::Bool(b) => return Some(b.to_string()),
                _ => {}
            }
        }
    }
    None
}

fn get_i64(row: &BTreeMap<String, serde_json::Value>, keys: &[&str]) -> Option<i64> {
    for k in keys {
        if let Some(v) = row.get(*k) {
            if let Some(n) = v.as_i64() {
                return Some(n);
            }
            if let Some(s) = v.as_str()
                && let Ok(n) = s.trim().parse::<i64>()
            {
                return Some(n);
            }
        }
    }
    None
}

fn parse_org_path(val: Option<&serde_json::Value>) -> Vec<String> {
    match val {
        Some(serde_json::Value::Array(arr)) => {
            arr.iter().filter_map(serde_json::Value::as_str).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect()
        }
        Some(serde_json::Value::String(s)) => s.split(['/', ',', '>']).map(|p| p.trim().to_owned()).filter(|p| !p.is_empty()).collect(),
        _ => Vec::new(),
    }
}

fn parse_attrs(row: &BTreeMap<String, serde_json::Value>, reserved: &[&str]) -> BTreeMap<String, String> {
    let mut attrs = BTreeMap::new();
    if let Some(v) = row.get("attrs") {
        let parsed = match v {
            serde_json::Value::Object(map) => Some(map.clone()),
            serde_json::Value::String(s) => serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(s).ok(),
            _ => None,
        };
        if let Some(map) = parsed {
            for (k, val) in map {
                let s = match val {
                    serde_json::Value::String(s) => s,
                    serde_json::Value::Null => continue,
                    other => other.to_string(),
                };
                if !s.is_empty() {
                    attrs.insert(k, s);
                }
            }
        }
    }
    for (k, v) in row {
        if reserved.contains(&k.as_str()) {
            continue;
        }
        let s = match v {
            serde_json::Value::String(s) => s.trim().to_owned(),
            serde_json::Value::Number(n) => n.to_string(),
            serde_json::Value::Bool(b) => b.to_string(),
            _ => continue,
        };
        if !s.is_empty() {
            attrs.entry(k.clone()).or_insert(s);
        }
    }
    attrs
}

fn parse_state(raw: &str) -> EntityState {
    match raw.trim().to_lowercase().as_str() {
        "absent" | "retired" | "decommissioned" | "deleted" | "offline" | "disposed" => EntityState::Absent,
        _ => EntityState::Present,
    }
}

fn map_entity_row(row: &BTreeMap<String, serde_json::Value>) -> Option<(EntityRecord, Vec<AliasRecord>)> {
    let id = get_str(row, &["id", "ci_id", "entity_id"])?;
    let name = get_str(row, &["name", "hostname", "fqdn"]).unwrap_or_else(|| id.clone());
    let state = get_str(row, &["state", "status"]).as_deref().map(parse_state).unwrap_or(EntityState::Present);
    let reserved = [
        "id",
        "ci_id",
        "entity_id",
        "name",
        "class",
        "source_type",
        "subtype",
        "state",
        "status",
        "grp",
        "owner_group",
        "org_path",
        "attrs",
        "desired_spec",
        "actual_result",
        "observed_at",
        "fqdn",
        "ip",
        "ip_address",
        "mac",
        "cmdb_id",
    ];
    let entity = EntityRecord {
        id: id.clone(),
        name,
        class: get_str(row, &["class"]),
        r#type: get_str(row, &["source_type", "type"]),
        subtype: get_str(row, &["subtype"]),
        state,
        grp: get_str(row, &["grp", "owner_group"]),
        org_path: parse_org_path(row.get("org_path")),
        attrs: parse_attrs(row, &reserved),
        desired_spec: parse_json_col(row.get("desired_spec")),
        actual_result: parse_json_col(row.get("actual_result")),
        observed_at: get_str(row, &["observed_at"]),
    };
    let mut aliases = Vec::new();
    if let Some(fqdn) = get_str(row, &["fqdn"]) {
        aliases.push(AliasRecord { entity_id: id.clone(), alias: fqdn, kind: "fqdn".into() });
    }
    if let Some(ip) = get_str(row, &["ip", "ip_address"]) {
        aliases.push(AliasRecord { entity_id: id.clone(), alias: ip, kind: "ip".into() });
    }
    if let Some(mac) = get_str(row, &["mac"]) {
        aliases.push(AliasRecord { entity_id: id.clone(), alias: mac, kind: "mac".into() });
    }
    if let Some(cid) = get_str(row, &["cmdb_id"]) {
        aliases.push(AliasRecord { entity_id: id, alias: cid, kind: "cmdb_id".into() });
    }
    Some((entity, aliases))
}

fn parse_json_col(val: Option<&serde_json::Value>) -> Option<serde_json::Value> {
    match val? {
        serde_json::Value::String(s) => serde_json::from_str(s).ok(),
        serde_json::Value::Null => None,
        other => Some(other.clone()),
    }
}

fn map_alias_row(row: &BTreeMap<String, serde_json::Value>) -> Option<AliasRecord> {
    Some(AliasRecord {
        entity_id: get_str(row, &["entity_id", "ci_id", "id"])?,
        alias: get_str(row, &["alias", "value"])?,
        kind: get_str(row, &["kind", "alias_kind"]).unwrap_or_else(|| "host".into()),
    })
}

fn map_edge_row(row: &BTreeMap<String, serde_json::Value>) -> Option<EdgeRecord> {
    let from_id = get_str(row, &["from_id", "parent_id", "src_id"])?;
    let to_id = get_str(row, &["to_id", "child_id", "dst_id"])?;
    let kind = get_str(row, &["kind", "relation_type"]).unwrap_or_else(|| "depends_on".into());
    let attrs = parse_attrs(row, &["from_id", "parent_id", "src_id", "to_id", "child_id", "dst_id", "kind", "relation_type", "attrs"]);
    Some(EdgeRecord { from_id, to_id, kind, attrs })
}

fn map_service_row(row: &BTreeMap<String, serde_json::Value>) -> Option<ServiceRecord> {
    let id = get_str(row, &["id", "service_id"])?;
    let name = get_str(row, &["name"]).unwrap_or_else(|| id.clone());
    let reserved = ["id", "service_id", "name", "criticality", "hours", "grp", "owner_group", "itsm_ref", "parent_id", "org_path", "attrs"];
    Some(ServiceRecord {
        id,
        name,
        criticality: get_i64(row, &["criticality"]).map(|v| v as i32),
        hours: get_str(row, &["hours"]),
        grp: get_str(row, &["grp", "owner_group"]),
        itsm_ref: get_str(row, &["itsm_ref"]),
        parent_id: get_str(row, &["parent_id"]),
        org_path: parse_org_path(row.get("org_path")),
        attrs: parse_attrs(row, &reserved),
    })
}

fn map_service_alias_row(row: &BTreeMap<String, serde_json::Value>) -> Option<ServiceAliasRecord> {
    Some(ServiceAliasRecord { service_id: get_str(row, &["service_id", "id"])?, alias: get_str(row, &["alias", "value"])? })
}

fn map_entity_service_row(row: &BTreeMap<String, serde_json::Value>) -> Option<EntityServiceRecord> {
    Some(EntityServiceRecord { entity_id: get_str(row, &["entity_id", "ci_id"])?, service_id: get_str(row, &["service_id"])? })
}

fn map_maintenance_row(row: &BTreeMap<String, serde_json::Value>) -> Option<MaintenanceRecord> {
    Some(MaintenanceRecord {
        entity_id: get_str(row, &["entity_id"]),
        service_id: get_str(row, &["service_id"]),
        starts_at_micros: get_i64(row, &["starts_at_micros"])?,
        ends_at_micros: get_i64(row, &["ends_at_micros"])?,
        reason: get_str(row, &["reason"]),
    })
}
