//! Constant-time scoped bearer authentication (`reader`, `ingester`, `admin`).

use std::collections::BTreeSet;

use axum::http::HeaderMap;
use cadastrum_core::{AuthConfig, ConfigError};
use sha2::{Digest, Sha256};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Read,
    Ingest,
    Admin,
}

#[derive(Clone, Debug, Default)]
pub struct AuthState {
    reader_hashes: BTreeSet<[u8; 32]>,
    ingester_hashes: BTreeSet<[u8; 32]>,
    admin_hashes: BTreeSet<[u8; 32]>,
    allow_anonymous_read: bool,
}

impl AuthState {
    pub fn from_config(cfg: &AuthConfig) -> Result<Self, ConfigError> {
        let mut reader_hashes = BTreeSet::new();
        for (i, t) in cfg.reader_tokens.iter().enumerate() {
            let v = t.resolve(&format!("auth.reader_tokens[{i}]"))?;
            reader_hashes.insert(hash_token(&v));
        }
        let mut ingester_hashes = BTreeSet::new();
        for (i, t) in cfg.ingester_tokens.iter().enumerate() {
            let v = t.resolve(&format!("auth.ingester_tokens[{i}]"))?;
            ingester_hashes.insert(hash_token(&v));
        }
        let mut admin_hashes = BTreeSet::new();
        for (i, t) in cfg.admin_tokens.iter().enumerate() {
            let v = t.resolve(&format!("auth.admin_tokens[{i}]"))?;
            admin_hashes.insert(hash_token(&v));
        }
        Ok(Self { reader_hashes, ingester_hashes, admin_hashes, allow_anonymous_read: cfg.allow_anonymous_read })
    }

    pub fn authorize(&self, headers: &HeaderMap, required: Scope) -> bool {
        if required == Scope::Read && self.allow_anonymous_read {
            return true;
        }
        let Some(token) = extract_bearer(headers) else {
            return false;
        };
        let digest = hash_token(token);
        match required {
            Scope::Read => self.reader_hashes.contains(&digest) || self.admin_hashes.contains(&digest),
            Scope::Ingest => self.ingester_hashes.contains(&digest) || self.admin_hashes.contains(&digest),
            Scope::Admin => self.admin_hashes.contains(&digest),
        }
    }
}

fn extract_bearer(headers: &HeaderMap) -> Option<&str> {
    let val = headers.get(axum::http::header::AUTHORIZATION)?.to_str().ok()?;
    val.strip_prefix("Bearer ").map(str::trim).filter(|s| !s.is_empty())
}

fn hash_token(token: &str) -> [u8; 32] {
    Sha256::digest(token.as_bytes()).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use cadastrum_core::SecretRef;

    #[test]
    fn enforces_scoped_bearer_tokens() {
        let state = AuthState::from_config(&AuthConfig {
            reader_tokens: vec![SecretRef("r-tok".into())],
            ingester_tokens: vec![SecretRef("i-tok".into())],
            admin_tokens: vec![SecretRef("a-tok".into())],
            allow_anonymous_read: false,
        })
        .unwrap();

        let mk = |t: &str| {
            let mut h = HeaderMap::new();
            h.insert("authorization", format!("Bearer {t}").parse().unwrap());
            h
        };

        assert!(!state.authorize(&HeaderMap::new(), Scope::Read));
        assert!(state.authorize(&mk("r-tok"), Scope::Read));
        assert!(!state.authorize(&mk("r-tok"), Scope::Ingest));
        assert!(state.authorize(&mk("i-tok"), Scope::Ingest));
        assert!(!state.authorize(&mk("i-tok"), Scope::Admin));
        assert!(state.authorize(&mk("a-tok"), Scope::Read));
        assert!(state.authorize(&mk("a-tok"), Scope::Ingest));
        assert!(state.authorize(&mk("a-tok"), Scope::Admin));
    }
}
