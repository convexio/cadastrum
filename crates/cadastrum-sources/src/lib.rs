//! Read-only cyclic source connectors and dispatch registry.
//!
//! Supported enterprise connectors:
//! - [`sql::SqlConnector`] — PostgreSQL (`sqlx`) & MSSQL (`tiberius`) read-only transactions
//! - [`ldap::LdapConnector`] — LDAPS / AD / eDirectory (`ldap3` + RFC 4515 filter escaping)
//! - [`infoblox::InfobloxConnector`] — Infoblox WAPI (`record:host`, `ipv4address`, network views)
//! - [`aap::AapConnector`] — Ansible Automation Platform / AWX (`extra_vars` vs `artifacts` drift feed)
//! - [`k8s::K8sConnector`] — Kubernetes / OpenShift (nodes, namespaces, egress IPs, workloads)
//! - [`servicenow::ServiceNowConnector`] — ServiceNow Table API (`cmdb_ci_*`, `cmdb_rel_ci`)
//! - [`ucmdb::UcmdbConnector`] — OpenText / Micro Focus UCMDB REST topology
//! - [`netbox::NetboxConnector`] — NetBox DCIM & Virtualization API
//! - [`foreman::ForemanConnector`] — Foreman / Satellite Hosts API
//! - [`strataplane::StrataplaneConnector`] — Strataplane live fleet discovery feed

pub mod aap;
pub mod foreman;
pub mod http_client;
pub mod infoblox;
pub mod k8s;
pub mod ldap;
pub mod netbox;
pub mod servicenow;
pub mod sql;
pub mod strataplane;
pub mod ucmdb;

use async_trait::async_trait;
use cadastrum_core::{Import, SourceConfig, SourceKind};
use url::Url;

#[derive(Debug, thiserror::Error)]
pub enum ConnectorError {
    #[error("configuration error for source '{source_name}': {message}")]
    Config { source_name: String, message: String },
    #[error("egress denied for host '{host}' (not in allowed_hosts for source '{source_name}')")]
    EgressDenied { source_name: String, host: String },
    #[error("secret error: {0}")]
    Secret(#[from] cadastrum_core::ConfigError),
    #[error("transport error: {0}")]
    Transport(String),
    #[error("source '{source_name}' connector '{kind}' is not runnable via pull")]
    UnsupportedPull { source_name: String, kind: String },
}

/// Result returned by a connector sync run, including an optional incremental cursor.
#[derive(Clone, Debug)]
pub struct FetchOutput {
    pub import: Import,
    pub next_cursor: Option<String>,
}

/// Trait implemented by all read-only pull source connectors.
#[async_trait]
pub trait SourceConnector: Send + Sync {
    async fn fetch(&self, cfg: &SourceConfig, cursor: Option<&str>) -> Result<FetchOutput, ConnectorError>;
}

/// Verifies outbound target host against `cfg.allowed_hosts` (when non-empty).
pub fn enforce_egress_allowlist(cfg: &SourceConfig, raw_url: &str) -> Result<Url, ConnectorError> {
    let parsed = Url::parse(raw_url).map_err(|e| ConnectorError::Config { source_name: cfg.name.clone(), message: format!("invalid url: {e}") })?;
    let host = parsed.host_str().ok_or_else(|| ConnectorError::Config { source_name: cfg.name.clone(), message: "url missing host".into() })?;
    if !cfg.allowed_hosts.is_empty() && !cfg.allowed_hosts.iter().any(|h| h.eq_ignore_ascii_case(host)) {
        return Err(ConnectorError::EgressDenied { source_name: cfg.name.clone(), host: host.to_owned() });
    }
    Ok(parsed)
}

/// Dispatches a pull sync for the configured source kind.
pub async fn fetch_source(cfg: &SourceConfig, cursor: Option<&str>) -> Result<FetchOutput, ConnectorError> {
    tracing::debug!(source = %cfg.name, kind = cfg.kind.as_str(), "running source connector");
    match cfg.kind {
        SourceKind::Sql => sql::SqlConnector.fetch(cfg, cursor).await,
        SourceKind::Ldap => ldap::LdapConnector.fetch(cfg, cursor).await,
        SourceKind::Infoblox => infoblox::InfobloxConnector.fetch(cfg, cursor).await,
        SourceKind::Aap => aap::AapConnector.fetch(cfg, cursor).await,
        SourceKind::K8s => k8s::K8sConnector.fetch(cfg, cursor).await,
        SourceKind::Servicenow => servicenow::ServiceNowConnector.fetch(cfg, cursor).await,
        SourceKind::Ucmdb => ucmdb::UcmdbConnector.fetch(cfg, cursor).await,
        SourceKind::Netbox => netbox::NetboxConnector.fetch(cfg, cursor).await,
        SourceKind::Foreman => foreman::ForemanConnector.fetch(cfg, cursor).await,
        SourceKind::Strataplane => strataplane::StrataplaneConnector.fetch(cfg, cursor).await,
        SourceKind::Push => Err(ConnectorError::UnsupportedPull { source_name: cfg.name.clone(), kind: "push".into() }),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::{BTreeMap, HashMap};

    use axum::routing::get;
    use axum::{Json, Router};
    use cadastrum_core::{BlastGuards, ReconcileModel, SecretRef, SourceConfig, SourceImport, SourceKind, merge};
    use cadastrum_store::testdb::TestDb;
    use sqlx::{Connection, Executor, PgConnection};

    use super::*;

    async fn spawn_mock(app: Router) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        format!("http://{addr}")
    }

    fn base_cfg(name: &str, kind: SourceKind, url: String) -> SourceConfig {
        SourceConfig {
            name: name.into(),
            kind,
            enabled: true,
            schedule_seconds: 300,
            guards: BlastGuards::default(),
            allowed_hosts: vec!["127.0.0.1".into()],
            url: Some(SecretRef(url)),
            username: None,
            credential: Some(SecretRef("test-token".into())),
            ca_cert_path: None,
            options: BTreeMap::new(),
        }
    }

    #[test]
    fn egress_allowlist_blocks_unapproved_hosts() {
        let mut cfg = base_cfg("ibx", SourceKind::Infoblox, "https://evil.example.net".into());
        cfg.allowed_hosts = vec!["infoblox.internal".into()];
        let err = enforce_egress_allowlist(&cfg, "https://evil.example.net/wapi").unwrap_err();
        assert!(matches!(err, ConnectorError::EgressDenied { .. }));
    }

    #[test]
    fn ldap_filter_escaping_nested_groups_and_ou_extraction() {
        assert_eq!(ldap::escape_ldap_filter("srv*(a\\b)"), "srv\\2a\\28a\\5cb\\29");
        assert!(ldap::ad_nested_groups_filter("CN=app01,DC=example,DC=internal").contains("1.2.840.113556.1.4.1941"));
        assert!(ldap::group_of_names_filter("CN=app01,DC=example,DC=internal").contains("groupOfNames"));
        assert_eq!(ldap::extract_ou_path("CN=app01,OU=Payments,OU=Prod,DC=example,DC=internal"), vec!["Prod", "Payments"]);
        let entry = ldap3::SearchEntry {
            dn: "CN=app01,OU=Payments,OU=Prod,DC=example,DC=internal".into(),
            attrs: HashMap::from([
                ("cn".into(), vec!["app01".into()]),
                ("dNSHostName".into(), vec!["app01.example.internal".into()]),
                ("operatingSystem".into(), vec!["Linux".into()]),
                ("memberOf".into(), vec!["CN=team-payments,OU=Groups,DC=example,DC=internal".into()]),
                ("userAccountControl".into(), vec!["4096".into()]),
            ]),
            bin_attrs: HashMap::new(),
        };
        let (entity, aliases) = ldap::entry_to_entity(&entry, "host", Some("team-")).unwrap();
        assert_eq!(entity.grp.as_deref(), Some("team-payments"));
        assert_eq!(entity.org_path, vec!["Prod", "Payments"]);
        assert!(aliases.iter().any(|a| a.kind == "fqdn" && a.alias == "app01.example.internal"));

        // Verify bulk in-memory transitive group resolution (including cyclic group nesting).
        let mut ent = entity;
        ent.grp = None;
        ent.attrs.remove("ldap_groups");
        let mut entities = vec![ent];
        let groups = vec![
            ldap3::SearchEntry {
                dn: "CN=grp-direct,OU=Groups,DC=example,DC=internal".into(),
                attrs: HashMap::from([
                    ("cn".into(), vec!["grp-direct".into()]),
                    (
                        "member".into(),
                        vec!["CN=app01,OU=Payments,OU=Prod,DC=example,DC=internal".into(), "CN=team-parent,OU=Groups,DC=example,DC=internal".into()],
                    ),
                ]),
                bin_attrs: HashMap::new(),
            },
            ldap3::SearchEntry {
                dn: "CN=team-parent,OU=Groups,DC=example,DC=internal".into(),
                attrs: HashMap::from([
                    ("cn".into(), vec!["team-parent".into()]),
                    ("uniqueMember".into(), vec!["CN=grp-direct,OU=Groups,DC=example,DC=internal".into()]),
                ]),
                bin_attrs: HashMap::new(),
            },
        ];
        ldap::apply_group_memberships(&mut entities, &groups, true, Some("team-"));
        assert_eq!(entities[0].grp.as_deref(), Some("team-parent"));
        assert_eq!(entities[0].attrs.get("ldap_groups").map(String::as_str), Some("grp-direct,team-parent"));
    }

    #[tokio::test]
    async fn postgres_sql_connector_reads_only_and_normalizes() {
        let db = TestDb::create().await;
        let mut conn = PgConnection::connect(db.url()).await.unwrap();
        conn.execute(
            "CREATE TABLE mock_ci (id text, name text, class text, fqdn text, ip text, owner_group text, org_path text, region text); \
             INSERT INTO mock_ci VALUES ('ci-1', 'db01', 'host', 'DB01.Example.Internal', '10.9.0.5', 'team-db', 'prod/data', 'eu-central');",
        )
        .await
        .unwrap();
        conn.close().await.ok();

        let mut cfg = base_cfg("pg-cmdb", SourceKind::Sql, db.url().to_owned());
        cfg.allowed_hosts = vec![url::Url::parse(db.url()).unwrap().host_str().unwrap().to_owned()];
        cfg.options.insert("entities_query".into(), serde_json::json!("SELECT * FROM mock_ci"));
        let out = fetch_source(&cfg, None).await.unwrap();
        assert_eq!(out.import.entities.len(), 1);
        assert_eq!(out.import.entities[0].org_path, vec!["prod", "data"]);
        assert_eq!(out.import.entities[0].attrs.get("region").map(String::as_str), Some("eu-central"));
        assert!(out.import.aliases.iter().any(|a| a.kind == "fqdn" && a.alias == "db01.example.internal"));
        assert!(out.import.aliases.iter().any(|a| a.kind == "host" && a.alias == "db01"));
        assert!(out.import.aliases.iter().any(|a| a.kind == "ip" && a.alias == "10.9.0.5"));

        // Verify read-only enforcement rejects DML queries!
        cfg.options.insert("entities_query".into(), serde_json::json!("DELETE FROM mock_ci"));
        assert!(fetch_source(&cfg, None).await.is_err());
    }

    #[tokio::test]
    async fn http_connectors_parse_infoblox_aap_k8s_servicenow_ucmdb_netbox_foreman_strataplane() {
        let app = Router::new()
            .route(
                "/wapi/v2.12/record:host",
                get(|| async {
                    Json(serde_json::json!({
                        "result": [{
                            "_ref": "record:host/1:web01.example.internal/default",
                            "name": "web01.example.internal",
                            "ipv4addrs": [{"ipv4addr": "10.10.1.10", "mac": "aa:bb:cc:dd:ee:01"}],
                            "extattrs": {"Site": {"value": "dc-north"}, "owner_group": {"value": "team-web"}}
                        }]
                    }))
                }),
            )
            .route(
                "/wapi/v2.12/ipv4address",
                get(|| async { Json(serde_json::json!({ "result": [] })) }),
            )
            .route(
                "/api/v2/jobs/",
                get(|| async {
                    Json(serde_json::json!({
                        "results": [{
                            "finished": "2026-12-21T12:00:00Z",
                            "limit": "web01.example.internal",
                            "extra_vars": "{\"ntp_server\": \"10.0.0.1\", \"cpu\": 4}",
                            "artifacts": {"ntp_server": "10.0.0.1", "cpu": 2}
                        }],
                        "next": null
                    }))
                }),
            )
            .route(
                "/api/v2/hosts/",
                get(|| async {
                    Json(serde_json::json!({
                        "results": [{
                            "id": 7,
                            "name": "web01.example.internal",
                            "enabled": true,
                            "variables": "{\"ansible_host\": \"10.10.1.10\"}",
                            "summary_fields": {"inventory": {"name": "prod-linux"}}
                        }],
                        "next": null
                    }))
                }),
            )
            .route(
                "/api/v1/nodes",
                get(|| async {
                    Json(serde_json::json!({
                        "items": [{
                            "metadata": {"name": "node01.k8s.internal", "uid": "u-node-1", "labels": {"team": "platform"}},
                            "status": {
                                "addresses": [{"type": "InternalIP", "address": "10.30.0.11"}],
                                "nodeInfo": {"osImage": "Linux", "kubeletVersion": "v1.34.0"}
                            }
                        }]
                    }))
                }),
            )
            .route(
                "/api/v1/namespaces",
                get(|| async {
                    Json(serde_json::json!({
                        "items": [{
                            "metadata": {
                                "name": "payments",
                                "uid": "u-ns-1",
                                "labels": {"owner": "team-pay"},
                                "annotations": {"k8s.ovn.org/egress-ips": "[\"10.30.99.5\"]"}
                            }
                        }]
                    }))
                }),
            )
            .route(
                "/apis/apps/v1/deployments",
                get(|| async {
                    Json(serde_json::json!({
                        "items": [{
                            "metadata": {"name": "checkout", "namespace": "payments", "uid": "u-dep-1"},
                            "spec": {"replicas": 3},
                            "status": {"readyReplicas": 2}
                        }]
                    }))
                }),
            )
            .route("/apis/apps/v1/statefulsets", get(|| async { Json(serde_json::json!({ "items": [] })) }))
            .route(
                "/apis/networking.k8s.io/v1/ingresses",
                get(|| async {
                    Json(serde_json::json!({
                        "items": [{
                            "metadata": {"name": "checkout-ing", "namespace": "payments"},
                            "spec": {"rules": [{"host": "checkout.example.internal"}]}
                        }]
                    }))
                }),
            )
            .route(
                "/apis/route.openshift.io/v1/routes",
                get(|| async {
                    Json(serde_json::json!({
                        "items": [{
                            "metadata": {"name": "checkout-route", "namespace": "payments"},
                            "spec": {"host": "pay.apps.example.internal", "to": {"name": "checkout"}}
                        }]
                    }))
                }),
            )
            .route(
                "/api/now/table/cmdb_ci_server",
                get(|| async {
                    Json(serde_json::json!({
                        "result": [{
                            "sys_id": "sn-001",
                            "name": "web01",
                            "fqdn": "web01.example.internal",
                            "ip_address": "10.10.1.10",
                            "sys_class_name": "cmdb_ci_linux_server",
                            "support_group": {"display_value": "team-cmdb"},
                            "install_status": "1"
                        }]
                    }))
                }),
            )
            .route("/api/now/table/cmdb_rel_ci", get(|| async { Json(serde_json::json!({ "result": [] })) }))
            .route("/api/now/table/cmdb_ci_service", get(|| async { Json(serde_json::json!({ "result": [] })) }))
            .route(
                "/rest-api/topology",
                get(|| async {
                    Json(serde_json::json!({
                        "cis": [{"ucmdbId": "u1", "type": "unix", "properties": {"name": "web01", "primary_dns_name": "web01.example.internal"}}],
                        "relations": []
                    }))
                }),
            )
            .route(
                "/api/dcim/devices/",
                get(|| async {
                    Json(serde_json::json!({
                        "results": [{"id": 1, "name": "sw01.example.internal", "status": {"value": "active"}, "role": {"name": "Core Switch"}, "primary_ip4": {"address": "10.10.0.1/24"}}],
                        "next": null
                    }))
                }),
            )
            .route("/api/virtualization/virtual-machines/", get(|| async { Json(serde_json::json!({ "results": [], "next": null })) }))
            .route(
                "/api/v2/hosts",
                get(|| async {
                    Json(serde_json::json!({
                        "results": [{"id": 9, "name": "web01.example.internal", "ip": "10.10.1.10", "enabled": true, "hostgroup_title": "Prod/Web", "owner_name": "team-ops"}]
                    }))
                }),
            )
            .route(
                "/api/v1/hosts",
                get(|| async {
                    Json(serde_json::json!([
                        {"id": "sp-1", "hostname": "web01.example.internal", "ips": ["10.10.1.10"], "labels": {"env": "prod", "team": "platform"}}
                    ]))
                }),
            );

        let url = spawn_mock(app).await;

        let mut ibx_cfg = base_cfg("infoblox", SourceKind::Infoblox, url.clone());
        ibx_cfg.options.insert("cidr_allowlist".into(), serde_json::json!(["10.10.0.0/16"]));
        let ibx = fetch_source(&ibx_cfg, None).await.unwrap();
        assert_eq!(ibx.import.entities.len(), 1);
        ibx_cfg.options.insert("cidr_allowlist".into(), serde_json::json!(["192.168.0.0/16"]));
        let ibx_filtered = fetch_source(&ibx_cfg, None).await.unwrap();
        assert_eq!(ibx_filtered.import.entities.len(), 0);

        let aap = fetch_source(&base_cfg("aap", SourceKind::Aap, url.clone()), None).await.unwrap();
        assert_eq!(aap.import.entities.len(), 1);
        assert_eq!(aap.next_cursor.as_deref(), Some("2026-12-21T12:00:00Z"));

        // Merge Infoblox + AAP + ServiceNow and verify drift + provenance!
        let sn = fetch_source(&base_cfg("servicenow", SourceKind::Servicenow, url.clone()), None).await.unwrap();
        let merged = merge(
            &[
                SourceImport { name: "servicenow", kind: "servicenow", import: &sn.import },
                SourceImport { name: "infoblox", kind: "infoblox", import: &ibx.import },
                SourceImport { name: "aap", kind: "aap", import: &aap.import },
            ],
            &ReconcileModel::default(),
            &["servicenow".into(), "infoblox".into(), "aap".into()],
            &HashMap::new(),
        )
        .unwrap();
        assert_eq!(merged.rows.entities.len(), 1);
        assert_eq!(merged.rows.drifts.len(), 1);
        assert_eq!(merged.rows.drifts[0].field_path, "cpu");

        let k8s = fetch_source(&base_cfg("k8s", SourceKind::K8s, url.clone()), None).await.unwrap();
        assert_eq!(k8s.import.entities.len(), 6); // cluster + node + ns + deployment + ingress + route
        assert!(k8s.import.aliases.iter().any(|a| a.kind == "ip" && a.alias == "10.30.99.5"));
        assert!(k8s.import.edges.iter().any(|e| e.kind == "routes_to"));

        let ucmdb = fetch_source(&base_cfg("ucmdb", SourceKind::Ucmdb, url.clone()), None).await.unwrap();
        assert_eq!(ucmdb.import.entities.len(), 1);

        let netbox = fetch_source(&base_cfg("netbox", SourceKind::Netbox, url.clone()), None).await.unwrap();
        assert_eq!(netbox.import.entities[0].class.as_deref(), Some("network"));

        let foreman = fetch_source(&base_cfg("foreman", SourceKind::Foreman, url.clone()), None).await.unwrap();
        assert_eq!(foreman.import.entities[0].org_path, vec!["Prod", "Web"]);

        let sp = fetch_source(&base_cfg("strataplane", SourceKind::Strataplane, url), None).await.unwrap();
        assert_eq!(sp.import.entities.len(), 1);
    }
}
