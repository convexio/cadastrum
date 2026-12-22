//! PQC-enabled `rustls` (`X25519MLKEM768` via `aws-lc-rs`) inbound TLS/mTLS
//! acceptor with zero-downtime certificate hot-reload via `ArcSwap`.

use std::fs::File;
use std::io::BufReader;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use arc_swap::ArcSwap;
use cadastrum_core::TlsConfig;
use rustls::server::WebPkiClientVerifier;
use rustls::{RootCertStore, ServerConfig};
use rustls_pki_types::{CertificateDer, PrivateKeyDer, pem::PemObject};
use sha2::{Digest, Sha256};
use tokio_rustls::TlsAcceptor;

use crate::metrics::Metrics;

#[derive(Debug, thiserror::Error)]
pub enum TlsError {
    #[error("TLS I/O error for {path}: {source}")]
    Io { path: String, source: std::io::Error },
    #[error("TLS certificate/key error: {0}")]
    Parse(String),
    #[error("rustls config error: {0}")]
    Rustls(#[from] rustls::Error),
}

pub struct ReloadableTls {
    cfg: TlsConfig,
    acceptor: ArcSwap<TlsAcceptor>,
    last_fingerprint: ArcSwap<[u8; 32]>,
}

impl ReloadableTls {
    pub fn load(cfg: TlsConfig) -> Result<Arc<Self>, TlsError> {
        let (server_cfg, fp) = build_server_config(&cfg)?;
        Ok(Arc::new(Self { cfg, acceptor: ArcSwap::from_pointee(TlsAcceptor::from(Arc::new(server_cfg))), last_fingerprint: ArcSwap::from_pointee(fp) }))
    }

    pub fn current(&self) -> Arc<TlsAcceptor> {
        self.acceptor.load_full()
    }

    pub fn reload_if_changed(&self, metrics: &Metrics) -> Result<bool, TlsError> {
        let fp = fingerprint_files(&self.cfg)?;
        if **self.last_fingerprint.load() == fp {
            return Ok(false);
        }
        let (server_cfg, new_fp) = build_server_config(&self.cfg)?;
        self.acceptor.store(Arc::new(TlsAcceptor::from(Arc::new(server_cfg))));
        self.last_fingerprint.store(Arc::new(new_fp));
        metrics.tls_reloads_total.inc();
        Ok(true)
    }

    pub fn spawn_reloader(self: &Arc<Self>, metrics: Arc<Metrics>) {
        let this = Arc::clone(self);
        let interval = Duration::from_secs(this.cfg.reload_interval_seconds.max(5));
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(interval);
            ticker.tick().await;
            #[cfg(unix)]
            let mut sighup = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::hangup()).ok();
            loop {
                #[cfg(unix)]
                let trigger = if let Some(ref mut sig) = sighup {
                    tokio::select! {
                        _ = ticker.tick() => "poll",
                        _ = sig.recv() => "sighup",
                    }
                } else {
                    ticker.tick().await;
                    "poll"
                };
                #[cfg(not(unix))]
                let trigger = {
                    ticker.tick().await;
                    "poll"
                };
                match this.reload_if_changed(&metrics) {
                    Ok(true) => tracing::info!(trigger, "reloaded inbound TLS certificate material"),
                    Ok(false) => {
                        if trigger == "sighup" {
                            tracing::info!("received SIGHUP; TLS certificates unchanged");
                        }
                    }
                    Err(err) => tracing::warn!(trigger, error = %err, "TLS hot-reload failed; retaining active certificate"),
                }
            }
        });
    }
}

fn fingerprint_files(cfg: &TlsConfig) -> Result<[u8; 32], TlsError> {
    let mut h = Sha256::new();
    for path in [&cfg.cert_path, &cfg.key_path] {
        let bytes = std::fs::read(path).map_err(|source| TlsError::Io { path: path.clone(), source })?;
        h.update(&bytes);
        h.update([0]);
    }
    if let Some(ca) = &cfg.client_ca_path {
        let bytes = std::fs::read(ca).map_err(|source| TlsError::Io { path: ca.clone(), source })?;
        h.update(&bytes);
    }
    Ok(h.finalize().into())
}

fn build_server_config(cfg: &TlsConfig) -> Result<(ServerConfig, [u8; 32]), TlsError> {
    let fp = fingerprint_files(cfg)?;
    let certs = load_certs(Path::new(&cfg.cert_path))?;
    let key = load_key(Path::new(&cfg.key_path))?;

    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let builder = ServerConfig::builder_with_provider(provider.clone()).with_safe_default_protocol_versions()?;

    let mut server_cfg = if let Some(ca_path) = &cfg.client_ca_path {
        let ca_certs = load_certs(Path::new(ca_path))?;
        let mut roots = RootCertStore::empty();
        for c in ca_certs {
            roots.add(c).map_err(|e| TlsError::Parse(e.to_string()))?;
        }
        let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider).build().map_err(|e| TlsError::Parse(e.to_string()))?;
        builder.with_client_cert_verifier(verifier).with_single_cert(certs, key)?
    } else {
        builder.with_no_client_auth().with_single_cert(certs, key)?
    };
    server_cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];
    Ok((server_cfg, fp))
}

fn load_certs(path: &Path) -> Result<Vec<CertificateDer<'static>>, TlsError> {
    let file = File::open(path).map_err(|source| TlsError::Io { path: path.display().to_string(), source })?;
    let mut reader = BufReader::new(file);
    let certs: Vec<_> = CertificateDer::pem_reader_iter(&mut reader)
        .collect::<Result<_, _>>()
        .map_err(|e| TlsError::Parse(format!("failed reading certs from {}: {e}", path.display())))?;
    if certs.is_empty() {
        return Err(TlsError::Parse(format!("no certificates found in {}", path.display())));
    }
    Ok(certs)
}

fn load_key(path: &Path) -> Result<PrivateKeyDer<'static>, TlsError> {
    PrivateKeyDer::from_pem_file(path).map_err(|e| TlsError::Parse(format!("failed reading private key from {}: {e}", path.display())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loads_and_hot_reloads_pqc_tls_config() {
        let dir = tempfile::tempdir().unwrap();
        let cert_path = dir.path().join("cert.pem");
        let key_path = dir.path().join("key.pem");

        let ck1 = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        std::fs::write(&cert_path, ck1.cert.pem()).unwrap();
        std::fs::write(&key_path, ck1.signing_key.serialize_pem()).unwrap();

        let tls = ReloadableTls::load(TlsConfig {
            cert_path: cert_path.display().to_string(),
            key_path: key_path.display().to_string(),
            client_ca_path: None,
            reload_interval_seconds: 60,
        })
        .unwrap();
        let metrics = Metrics::new();
        assert!(!tls.reload_if_changed(&metrics).unwrap());

        let ck2 = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        std::fs::write(&cert_path, ck2.cert.pem()).unwrap();
        std::fs::write(&key_path, ck2.signing_key.serialize_pem()).unwrap();
        assert!(tls.reload_if_changed(&metrics).unwrap());
        assert_eq!(metrics.tls_reloads_total.get(), 1);
    }
}
