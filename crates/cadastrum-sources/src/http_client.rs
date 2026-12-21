//! Shared HTTP transport utilities with egress allowlist enforcement, custom
//! CA bundle support, and Basic / Bearer authentication.

use std::time::Duration;

use cadastrum_core::SourceConfig;
use reqwest::redirect::Policy;
use reqwest::{Certificate, Client, RequestBuilder};
use url::Url;

use crate::{ConnectorError, enforce_egress_allowlist};

/// Builds a TLS-hardened HTTP client enforcing `cfg.allowed_hosts` on redirects.
pub fn build_http_client(cfg: &SourceConfig) -> Result<Client, ConnectorError> {
    let timeout_secs = cfg.options.get("timeout_seconds").and_then(serde_json::Value::as_u64).unwrap_or(30).clamp(1, 300);

    let allowed_hosts = cfg.allowed_hosts.clone();
    let redirect = Policy::custom(move |attempt| {
        if attempt.previous().len() >= 5 {
            return attempt.error("too many redirects");
        }
        if !allowed_hosts.is_empty() {
            let Some(host) = attempt.url().host_str().map(str::to_owned) else {
                return attempt.error("redirect URL missing host");
            };
            if !allowed_hosts.iter().any(|h| h.eq_ignore_ascii_case(&host)) {
                return attempt.error(format!("redirect host '{host}' not in allowed_hosts"));
            }
        }
        attempt.follow()
    });

    let mut builder =
        Client::builder().timeout(Duration::from_secs(timeout_secs)).redirect(redirect).user_agent(concat!("cadastrum/", env!("CARGO_PKG_VERSION")));

    if let Some(ca_path) = &cfg.ca_cert_path {
        let pem = std::fs::read(ca_path)
            .map_err(|e| ConnectorError::Config { source_name: cfg.name.clone(), message: format!("failed reading ca_cert_path {ca_path}: {e}") })?;
        let certs = Certificate::from_pem_bundle(&pem)
            .map_err(|e| ConnectorError::Config { source_name: cfg.name.clone(), message: format!("invalid PEM in ca_cert_path {ca_path}: {e}") })?;
        for c in certs {
            builder = builder.add_root_certificate(c);
        }
    }

    builder.build().map_err(|e| ConnectorError::Transport(e.to_string()))
}

/// Resolves and validates `cfg.url` against `cfg.allowed_hosts`.
pub fn resolve_base_url(cfg: &SourceConfig) -> Result<Url, ConnectorError> {
    let raw = cfg
        .url
        .as_ref()
        .ok_or_else(|| ConnectorError::Config { source_name: cfg.name.clone(), message: "missing required `url`".into() })?
        .resolve(&format!("sources.{}.url", cfg.name))?;
    enforce_egress_allowlist(cfg, &raw)
}

/// Applies Basic Auth (if `username` is set) or Bearer token auth (if only `credential` is set).
pub fn apply_auth(req: RequestBuilder, cfg: &SourceConfig) -> Result<RequestBuilder, ConnectorError> {
    let cred = match &cfg.credential {
        Some(c) => Some(c.resolve(&format!("sources.{}.credential", cfg.name))?),
        None => None,
    };
    Ok(match (&cfg.username, cred) {
        (Some(user), pass) => req.basic_auth(user, pass),
        (None, Some(token)) => req.bearer_auth(token),
        (None, None) => req,
    })
}

/// Executes a GET request and decodes the JSON response body.
pub async fn get_json(client: &Client, cfg: &SourceConfig, url: &str) -> Result<serde_json::Value, ConnectorError> {
    enforce_egress_allowlist(cfg, url)?;
    let req = apply_auth(client.get(url).header("accept", "application/json"), cfg)?;
    let resp = req.send().await.map_err(|e| ConnectorError::Transport(e.to_string()))?;
    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        return Err(ConnectorError::Transport(format!("GET {url} returned HTTP {}: {}", status.as_u16(), truncate(&body, 300))));
    }
    resp.json::<serde_json::Value>().await.map_err(|e| ConnectorError::Transport(format!("invalid JSON from {url}: {e}")))
}

/// Reads an optional string option from `cfg.options`.
pub fn opt_str<'a>(cfg: &'a SourceConfig, key: &str) -> Option<&'a str> {
    cfg.options.get(key).and_then(serde_json::Value::as_str).map(str::trim).filter(|s| !s.is_empty())
}

/// Reads an optional `u64` option from `cfg.options`.
pub fn opt_u64(cfg: &SourceConfig, key: &str, default: u64) -> u64 {
    cfg.options.get(key).and_then(serde_json::Value::as_u64).unwrap_or(default)
}

/// Reads an optional string-array option from `cfg.options`.
pub fn opt_str_list(cfg: &SourceConfig, key: &str) -> Vec<String> {
    cfg.options
        .get(key)
        .and_then(serde_json::Value::as_array)
        .map(|arr| arr.iter().filter_map(serde_json::Value::as_str).map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect())
        .unwrap_or_default()
}

/// Simple wildcard (`*`, `?`) case-insensitive glob matcher.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_pi, mut star_ti) = (None::<usize>, 0usize);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max { s.to_owned() } else { format!("{}...", &s[..max]) }
}
