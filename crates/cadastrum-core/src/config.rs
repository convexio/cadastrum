//! Declarative TOML configuration schema, fail-closed `file://` and `${ENV}`
//! secret resolution, and offline validation.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::time::Duration;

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

/// Lifecycle retention for snapshot history and `entity_change` rows.
///
/// Unknown keys are rejected so a retired or misspelled setting cannot silently fall back to a default.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetentionConfig {
    /// Prune on `prune_interval` inside `cadastrum serve`. Manual pruning works either way.
    #[serde(default)]
    pub enabled: bool,
    /// Most recent snapshots that keep their archive and are never deleted. Values below 2 behave as 2.
    #[serde(default = "default_keep_snapshots")]
    pub keep_snapshots: u32,
    /// Inactive snapshots older than this are deleted once they fall outside `keep_snapshots`.
    #[serde(default = "default_max_age", with = "duration_text")]
    pub snapshot_max_age: Duration,
    /// `entity_change` rows older than this are deleted.
    #[serde(default = "default_max_age", with = "duration_text")]
    pub change_log_max_age: Duration,
    /// Pause between scheduled pruning runs.
    #[serde(default = "default_prune_interval", with = "duration_text")]
    pub prune_interval: Duration,
}

const MINUTE: u64 = 60;
const HOUR: u64 = 60 * MINUTE;
const DAY: u64 = 24 * HOUR;

fn default_keep_snapshots() -> u32 {
    30
}
fn default_max_age() -> Duration {
    Duration::from_secs(90 * DAY)
}
fn default_prune_interval() -> Duration {
    Duration::from_secs(HOUR)
}

impl Default for RetentionConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            keep_snapshots: default_keep_snapshots(),
            snapshot_max_age: default_max_age(),
            change_log_max_age: default_max_age(),
            prune_interval: default_prune_interval(),
        }
    }
}

impl RetentionConfig {
    fn validate(&self) -> Result<(), ConfigError> {
        let within = |key: &str, value: Duration, min: u64, max: u64| {
            if (min..=max).contains(&value.as_secs()) {
                return Ok(());
            }
            let (min, max) = (duration_text::format(Duration::from_secs(min)), duration_text::format(Duration::from_secs(max)));
            Err(ConfigError::Validation(format!("retention.{key} must be between {min} and {max}")))
        };
        if self.keep_snapshots < 1 {
            return Err(ConfigError::Validation("retention.keep_snapshots must be >= 1".into()));
        }
        within("snapshot_max_age", self.snapshot_max_age, HOUR, 3650 * DAY)?;
        within("change_log_max_age", self.change_log_max_age, HOUR, 3650 * DAY)?;
        within("prune_interval", self.prune_interval, MINUTE, 30 * DAY)
    }
}

/// Durations written as a whole number and a unit: `45s`, `30m`, `6h`, `90d`, `2w`.
mod duration_text {
    use std::time::Duration;

    use serde::{Deserialize, Deserializer, Serializer};

    const UNITS: [(&str, u64); 5] = [("w", 604_800), ("d", 86_400), ("h", 3_600), ("m", 60), ("s", 1)];

    pub(super) fn parse(text: &str) -> Option<Duration> {
        let (unit, seconds) = UNITS.iter().find(|(unit, _)| text.ends_with(unit))?;
        let digits = text.strip_suffix(unit)?;
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        digits.parse::<u64>().ok()?.checked_mul(*seconds).map(Duration::from_secs)
    }

    /// Renders the largest unit that divides the duration exactly.
    pub(super) fn format(value: Duration) -> String {
        let secs = value.as_secs();
        let (unit, seconds) = UNITS.iter().find(|(_, seconds)| secs > 0 && secs.is_multiple_of(*seconds)).unwrap_or(&UNITS[4]);
        format!("{}{unit}", secs / seconds)
    }

    pub(super) fn serialize<S: Serializer>(value: &Duration, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&format(*value))
    }

    pub(super) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Duration, D::Error> {
        let text = String::deserialize(deserializer)?;
        parse(&text)
            .ok_or_else(|| serde::de::Error::custom(format!("invalid duration '{text}': expected a whole number and a unit (s, m, h, d, w), e.g. \"90d\"")))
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
        self.retention.validate()?;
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

    fn retention(body: &str) -> Result<RetentionConfig, ConfigError> {
        CadastrumConfig::from_toml_str(&format!("[database]\nurl = \"postgres://localhost/cadastrum\"\n[retention]\n{body}")).map(|cfg| cfg.retention)
    }

    #[test]
    fn retention_defaults_are_opt_in_and_durations_parse() {
        let defaults = retention("").unwrap();
        assert_eq!(defaults, RetentionConfig::default());
        assert!(!defaults.enabled, "scheduled pruning must be opt-in");

        let cfg = retention("enabled = true\nkeep_snapshots = 1\nsnapshot_max_age = \"2w\"\nchange_log_max_age = \"36h\"\nprune_interval = \"15m\"").unwrap();
        let (snapshots, changes, interval) = (Duration::from_secs(14 * DAY), Duration::from_secs(36 * HOUR), Duration::from_secs(15 * MINUTE));
        assert_eq!(
            cfg,
            RetentionConfig { enabled: true, keep_snapshots: 1, snapshot_max_age: snapshots, change_log_max_age: changes, prune_interval: interval }
        );
        assert_eq!(serde_json::to_value(&cfg).unwrap()["change_log_max_age"], "36h");
    }

    #[test]
    fn retention_rejects_out_of_bounds_and_unknown_settings() {
        for (body, expected) in [
            ("keep_snapshots = 0", "retention.keep_snapshots must be >= 1"),
            ("keep_snapshots = -1", "invalid value"),
            ("snapshot_max_age = \"59m\"", "retention.snapshot_max_age must be between 1h and 3650d"),
            ("change_log_max_age = \"3651d\"", "retention.change_log_max_age must be between 1h and 3650d"),
            ("prune_interval = \"59s\"", "retention.prune_interval must be between 1m and 30d"),
            ("prune_interval = \"31d\"", "retention.prune_interval must be between 1m and 30d"),
            ("prune_interval = \"hourly\"", "invalid duration 'hourly'"),
            ("prune_interval = 3600", "invalid type"),
            ("snapshot_max_age = \"1.5d\"", "invalid duration '1.5d'"),
            ("change_log_days = 90", "unknown field `change_log_days`"),
        ] {
            let err = retention(body).expect_err(body).to_string();
            assert!(err.contains(expected), "{body}: expected '{expected}' in '{err}'");
        }
    }
}
