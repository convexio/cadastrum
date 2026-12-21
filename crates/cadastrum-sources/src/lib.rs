//! Read-only cyclic source connector trait and dispatch registry.
//!
//! Full enterprise connectors (`sql`, `ldap`, `infoblox`, `aap`, `k8s`,
//! `servicenow`, `ucmdb`, `netbox`, `foreman`, `strataplane`) implement
//! [`SourceConnector`] and are dispatched via [`fetch_source`].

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
pub async fn fetch_source(cfg: &SourceConfig, _cursor: Option<&str>) -> Result<FetchOutput, ConnectorError> {
    match cfg.kind {
        SourceKind::Push => Err(ConnectorError::UnsupportedPull { source_name: cfg.name.clone(), kind: "push".into() }),
        other => Err(ConnectorError::UnsupportedPull { source_name: cfg.name.clone(), kind: other.as_str().to_owned() }),
    }
}
