use std::collections::HashMap;
use std::fs;
use std::net::IpAddr;
use std::path::Path;
use std::sync::Arc;

use parking_lot::RwLock;
use rcgen::{
    BasicConstraints, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose, SanType,
};
use rustls::ServerConfig;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use thiserror::Error;

#[derive(Error, Debug)]
pub enum CaError {
    #[error("certificate generation error: {0}")]
    Rcgen(#[from] rcgen::Error),
    #[error("rustls configuration error: {0}")]
    Rustls(#[from] rustls::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// Dynamic Root Certificate Authority + in-memory LRU/cached leaf TLS `ServerConfig` minter.
pub struct MitmCa {
    ca_cert_pem: String,
    ca_key_pem: String,
    ca_cert_der: CertificateDer<'static>,
    issuer: Issuer<'static, KeyPair>,
    leaf_cache: RwLock<HashMap<String, Arc<ServerConfig>>>,
}

impl MitmCa {
    /// Generates a fresh ECDSA P-256 Root CA for hermetic CI / local MITM interception.
    pub fn generate() -> Result<Arc<Self>, CaError> {
        let mut params = CertificateParams::default();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params
            .distinguished_name
            .push(DnType::CommonName, "Oxium Mobile Automation Root CA");
        params
            .distinguished_name
            .push(DnType::OrganizationName, "Oxium Framework");
        params.key_usages = vec![
            KeyUsagePurpose::KeyCertSign,
            KeyUsagePurpose::CrlSign,
            KeyUsagePurpose::DigitalSignature,
        ];

        let ca_key = KeyPair::generate()?;
        let ca_cert = params.self_signed(&ca_key)?;
        let ca_cert_pem = ca_cert.pem();
        let ca_key_pem = ca_key.serialize_pem();
        let ca_cert_der = ca_cert.der().clone();
        let issuer = Issuer::new(params, ca_key);

        Ok(Arc::new(Self {
            ca_cert_pem,
            ca_key_pem,
            ca_cert_der,
            issuer,
            leaf_cache: RwLock::new(HashMap::new()),
        }))
    }

    pub fn write_ca_pem_files(&self, cert_path: &Path, key_path: &Path) -> Result<(), CaError> {
        if let Some(parent) = cert_path.parent() {
            fs::create_dir_all(parent)?;
        }
        if let Some(key_parent) = key_path.parent() {
            fs::create_dir_all(key_parent)?;
        }
        fs::write(cert_path, &self.ca_cert_pem)?;
        fs::write(key_path, &self.ca_key_pem)?;
        Ok(())
    }

    pub fn ca_cert_pem(&self) -> &str {
        &self.ca_cert_pem
    }

    pub fn ca_cert_der(&self) -> CertificateDer<'static> {
        self.ca_cert_der.clone()
    }

    /// Returns a cached `rustls::ServerConfig` presenting a valid leaf certificate for `host` (DNS or IP).
    pub fn server_config_for_host(&self, raw_host: &str) -> Result<Arc<ServerConfig>, CaError> {
        let host = raw_host
            .split_once(':')
            .map_or(raw_host, |(h, _)| h)
            .trim()
            .to_ascii_lowercase();

        if let Some(existing) = self.leaf_cache.read().get(&host) {
            return Ok(Arc::clone(existing));
        }

        let mut leaf_params = CertificateParams::default();
        leaf_params
            .distinguished_name
            .push(DnType::CommonName, host.clone());
        leaf_params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        leaf_params.key_usages = vec![KeyUsagePurpose::DigitalSignature];

        if let Ok(ip) = host.parse::<IpAddr>() {
            leaf_params.subject_alt_names.push(SanType::IpAddress(ip));
        } else if let Ok(ia5) = host.clone().try_into() {
            leaf_params.subject_alt_names.push(SanType::DnsName(ia5));
        }

        let leaf_key = KeyPair::generate()?;
        let leaf_cert = leaf_params.signed_by(&leaf_key, &self.issuer)?;

        let cert_chain = vec![leaf_cert.der().clone(), self.ca_cert_der.clone()];
        let priv_key =
            PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(leaf_key.serialize_der()));

        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut tls_cfg = ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(cert_chain, priv_key)?;
        tls_cfg.alpn_protocols = vec![b"h2".to_vec(), b"http/1.1".to_vec()];

        let arc_cfg = Arc::new(tls_cfg);
        let mut write_guard = self.leaf_cache.write();
        if write_guard.len() > 2048 {
            write_guard.clear();
        }
        write_guard.insert(host, Arc::clone(&arc_cfg));
        Ok(arc_cfg)
    }
}
