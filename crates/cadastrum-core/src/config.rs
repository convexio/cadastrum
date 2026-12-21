//! Declarative TOML configuration schema, fail-closed `file://` and `${ENV}`
//! secret resolution, and offline validation.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::model::{BlastGuards, ReconcileModel};

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("failed to read config file {path}: {source}")]
    Io { path: String, source: std::io::Error },
    #[error("invalid TOML configuration: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("configuration validation failed: {0}")]
    Validation(String),
    #[error("secret resolution failed for {field}: {reason}")]
    Secret { field: String, reason: String },
}

/// A secret reference that resolves from `file:///path`, `${ENV_VAR}`, or a literal (rejected in strict production checks if discouraged).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct SecretRef(pub String);

impl SecretRef {
    /// Resolves `file://...` or `${ENV_VAR}` references fail-closed.
    pub fn resolve(&self, field: &str) -> Result<String, ConfigError> {
        let raw = self.0.trim();
        if let Some(path) = raw.strip_prefix("file://") {
            let text =
                std::fs::read_to_string(path).map_err(|e| ConfigError::Secret { field: field.to_owned(), reason: format!("cannot read {path}: {e}") })?;
            let val = text.trim_end_matches(['\r', '\n']).to_owned();
            if val.is_empty() {
                return Err(ConfigError::Secret { field: field.to_owned(), reason: format!("secret file {path} is empty") });
            }
            return Ok(val);
        }
        if let Some(var) = raw.strip_prefix("${").and_then(|s| s.strip_suffix('}')) {
            let val =
                std::env::var(var).map_err(|_| ConfigError::Secret { field: field.to_owned(), reason: format!("environment variable {var} is not set") })?;
            if val.is_empty() {
                return Err(ConfigError::Secret { field: field.to_owned(), reason: format!("environment variable {var} is empty") });
            }
            return Ok(val);
        }
        if raw.is_empty() {
            return Err(ConfigError::Secret { field: field.to_owned(), reason: "secret reference is empty".to_owned() });
        }
        Ok(raw.to_owned())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CadastrumConfig {
    #[serde(default)]
    pub server: ServerConfig,
    pub database: DatabaseConfig,
    #[serde(default)]
    pub auth: AuthConfig,
    #[serde(default)]
    pub model: ModelConfig,
    #[serde(default)]
    pub retention: RetentionConfig,
    #[serde(default)]
    pub sources: Vec<SourceConfig>,
    #[serde(default)]
    pub enrichment: Vec<EnrichmentBundleConfig>,
    #[serde(default)]
    pub target_views: Vec<TargetViewConfig>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerConfig {
    #[serde(default = "default_listen")]
    pub listen: String,
    #[serde(default)]
    pub tls: Option<TlsConfig>,
    #[serde(default = "default_enable_ui")]
    pub enable_ui: bool,
    #[serde(default = "default_enable_mcp")]
    pub enable_mcp: bool,
    #[serde(default = "default_sync_poll_seconds")]
    pub sync_poll_seconds: u64,
}

fn default_listen() -> String {
    "0.0.0.0:8080".to_owned()
}
fn default_enable_ui() -> bool {
    true
}
fn default_enable_mcp() -> bool {
    true
}
fn default_sync_poll_seconds() -> u64 {
    30
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            listen: default_listen(),
            tls: None,
            enable_ui: default_enable_ui(),
            enable_mcp: default_enable_mcp(),
            sync_poll_seconds: default_sync_poll_seconds(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TlsConfig {
    pub cert_path: String,
    pub key_path: String,
    #[serde(default)]
    pub client_ca_path: Option<String>,
    #[serde(default = "default_tls_reload_seconds")]
    pub reload_interval_seconds: u64,
}

fn default_tls_reload_seconds() -> u64 {
    60
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DatabaseConfig {
    pub url: SecretRef,
    #[serde(default = "default_max_connections")]
    pub max_connections: u32,
}

fn default_max_connections() -> u32 {
    16
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthConfig {
    /// Bearer tokens granted read-only API/UI/MCP access.
    #[serde(default)]
    pub reader_tokens: Vec<SecretRef>,
    /// Bearer tokens granted `/api/v1/ingest/{source}` push access.
    #[serde(default)]
    pub ingester_tokens: Vec<SecretRef>,
    /// Bearer tokens granted administrative sync/maintenance access.
    #[serde(default)]
    pub admin_tokens: Vec<SecretRef>,
    /// Allow unauthenticated read-only access (local dev / trusted cluster network only).
    #[serde(default)]
    pub allow_anonymous_read: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ModelConfig {
    #[serde(flatten)]
    pub reconcile: ReconcileModel,
    #[serde(default)]
    pub guards: BlastGuards,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RetentionConfig {
    #[serde(default = "default_change_ttl_days")]
    pub change_log_days: u32,
    #[serde(default = "default_snapshot_keep")]
    pub snapshots_to_keep: u32,
}

fn default_change_ttl_days() -> u32 {
    90
}
fn default_snapshot_keep() -> u32 {
    30
}

impl Default for RetentionConfig {
    fn default() -> Self {
        Self { change_log_days: default_change_ttl_days(), snapshots_to_keep: default_snapshot_keep() }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    Sql,
    Ldap,
    Infoblox,
    Aap,
    K8s,
    Servicenow,
    Ucmdb,
    Netbox,
    Foreman,
    Strataplane,
    Push,
}

impl SourceKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sql => "sql",
            Self::Ldap => "ldap",
            Self::Infoblox => "infoblox",
            Self::Aap => "aap",
            Self::K8s => "k8s",
            Self::Servicenow => "servicenow",
            Self::Ucmdb => "ucmdb",
            Self::Netbox => "netbox",
            Self::Foreman => "foreman",
            Self::Strataplane => "strataplane",
            Self::Push => "push",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SourceConfig {
    pub name: String,
    pub kind: SourceKind,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    /// Poll interval in seconds (ignored for `push` sources).
    #[serde(default = "default_schedule_seconds")]
    pub schedule_seconds: u64,
    #[serde(default)]
    pub guards: BlastGuards,
    /// Optional egress allowlist of permitted target hostnames.
    #[serde(default)]
    pub allowed_hosts: Vec<String>,
    /// Connector-specific endpoint URL or DSN.
    #[serde(default)]
    pub url: Option<SecretRef>,
    /// Optional username.
    #[serde(default)]
    pub username: Option<String>,
    /// Optional password or bearer token.
    #[serde(default)]
    pub credential: Option<SecretRef>,
    /// Optional CA PEM file path for outbound TLS verification.
    #[serde(default)]
    pub ca_cert_path: Option<String>,
    /// Connector-specific key-value options (queries, LDAP base/filter, Infoblox views, etc.).
    #[serde(default)]
    pub options: BTreeMap<String, serde_json::Value>,
}

fn default_enabled() -> bool {
    true
}
fn default_schedule_seconds() -> u64 {
    900
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EnrichmentFormat {
    Csv,
    JsonV1,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnrichmentBundleConfig {
    pub name: String,
    pub format: EnrichmentFormat,
    /// Optional entity class filter (empty = all present entities).
    #[serde(default)]
    pub classes: Vec<String>,
    /// Columns included in CSV exports (ignored for `json_v1`).
    #[serde(default)]
    pub columns: Vec<String>,
    /// Expiry TTL in seconds stamped into bundle metadata.
    #[serde(default = "default_ttl_seconds")]
    pub ttl_seconds: u64,
    /// Sources that must have a fresh accepted import before publishing.
    #[serde(default)]
    pub required_sources: Vec<String>,
    /// Optional local file path for atomic rename publication.
    #[serde(default)]
    pub output_path: Option<String>,
    /// Optional OCI target (`registry/repo:tag`) for registry publication.
    #[serde(default)]
    pub oci_target: Option<String>,
}

fn default_ttl_seconds() -> u64 {
    1800
}

/// Named target projection exposed at `/api/v1/targets/{name}` (e.g. for Strataplane `Targets`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetViewConfig {
    pub name: String,
    #[serde(default)]
    pub classes: Vec<String>,
    #[serde(default)]
    pub where_attrs: BTreeMap<String, String>,
    /// Optional `org_path` prefix filter.
    #[serde(default)]
    pub org_prefix: Vec<String>,
    /// Prefer `ip`, `fqdn`, or `name` as the emitted target address.
    #[serde(default = "default_address_kind")]
    pub address_kind: String,
}

fn default_address_kind() -> String {
    "fqdn".to_owned()
}

impl CadastrumConfig {
    pub fn from_file(path: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Io { path: path.display().to_string(), source })?;
        Self::from_toml_str(&text)
    }

    pub fn from_toml_str(text: &str) -> Result<Self, ConfigError> {
        let cfg: Self = toml::from_str(text)?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        let mut names = BTreeSet::new();
        for src in &self.sources {
            if src.name.trim().is_empty() {
                return Err(ConfigError::Validation("source name must not be empty".into()));
            }
            if !names.insert(src.name.as_str()) {
                return Err(ConfigError::Validation(format!("duplicate source name '{}'", src.name)));
            }
            if src.kind != SourceKind::Push && src.schedule_seconds == 0 {
                return Err(ConfigError::Validation(format!("source '{}' schedule_seconds must be > 0", src.name)));
            }
            if let Some(pct) = src.guards.max_change_pct
                && !(0.0..=1.0).contains(&pct)
            {
                return Err(ConfigError::Validation(format!("source '{}' max_change_pct must be in 0.0..=1.0", src.name)));
            }
        }
        if let Some(pct) = self.model.guards.max_change_pct
            && !(0.0..=1.0).contains(&pct)
        {
            return Err(ConfigError::Validation("model.guards.max_change_pct must be in 0.0..=1.0".into()));
        }
        let mut bundles = BTreeSet::new();
        for b in &self.enrichment {
            if !bundles.insert(b.name.as_str()) {
                return Err(ConfigError::Validation(format!("duplicate enrichment bundle '{}'", b.name)));
            }
            if b.ttl_seconds == 0 {
                return Err(ConfigError::Validation(format!("enrichment bundle '{}' ttl_seconds must be > 0", b.name)));
            }
            for req in &b.required_sources {
                if !names.contains(req.as_str()) {
                    return Err(ConfigError::Validation(format!("enrichment bundle '{}' requires unknown source '{}'", b.name, req)));
                }
            }
        }
        let mut views = BTreeSet::new();
        for tv in &self.target_views {
            if !views.insert(tv.name.as_str()) {
                return Err(ConfigError::Validation(format!("duplicate target view '{}'", tv.name)));
            }
            if !matches!(tv.address_kind.as_str(), "fqdn" | "ip" | "name") {
                return Err(ConfigError::Validation(format!("target view '{}' address_kind must be fqdn, ip, or name", tv.name)));
            }
        }
        Ok(())
    }

    /// Resolves every configured `SecretRef` to verify secret files/env vars exist.
    pub fn validate_secrets(&self) -> Result<(), ConfigError> {
        self.database.url.resolve("database.url")?;
        for (i, t) in self.auth.reader_tokens.iter().enumerate() {
            t.resolve(&format!("auth.reader_tokens[{i}]"))?;
        }
        for (i, t) in self.auth.ingester_tokens.iter().enumerate() {
            t.resolve(&format!("auth.ingester_tokens[{i}]"))?;
        }
        for (i, t) in self.auth.admin_tokens.iter().enumerate() {
            t.resolve(&format!("auth.admin_tokens[{i}]"))?;
        }
        for s in &self.sources {
            if let Some(url) = &s.url {
                url.resolve(&format!("sources.{}.url", s.name))?;
            }
            if let Some(cred) = &s.credential {
                cred.resolve(&format!("sources.{}.credential", s.name))?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_validates_config_and_file_secrets() {
        let dir = tempfile::tempdir().unwrap();
        let secret_file = dir.path().join("db.secret");
        std::fs::write(&secret_file, "postgres://cadastrum@localhost/cadastrum\n").unwrap();

        let toml = format!(
            r#"
            [database]
            url = "file://{}"

            [auth]
            allow_anonymous_read = true

            [[sources]]
            name = "cmdb"
            kind = "sql"
            schedule_seconds = 600

            [[enrichment]]
            name = "network"
            format = "json_v1"
            required_sources = ["cmdb"]
            ttl_seconds = 1800

            [[target_views]]
            name = "switches"
            classes = ["network-device"]
            address_kind = "ip"
            "#,
            secret_file.display()
        );
        let cfg = CadastrumConfig::from_toml_str(&toml).unwrap();
        cfg.validate_secrets().unwrap();
        assert_eq!(cfg.database.url.resolve("database.url").unwrap(), "postgres://cadastrum@localhost/cadastrum");
    }
}
