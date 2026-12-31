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
use rustls::pki_types::pem::PemObject;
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

    /// Loads an existing Root CA from PEM strings so debug APKs and proxy sessions share trust.
    pub fn load_from_pem(cert_pem: &str, key_pem: &str) -> Result<Arc<Self>, CaError> {
        let ca_key = KeyPair::from_pem(key_pem)?;
        let issuer = Issuer::from_ca_cert_pem(cert_pem, ca_key)?;
        let ca_cert_der = CertificateDer::from_pem_slice(cert_pem.as_bytes())
            .map_err(|e| CaError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, e)))?;

        Ok(Arc::new(Self {
            ca_cert_pem: cert_pem.to_string(),
            ca_key_pem: key_pem.to_string(),
            ca_cert_der,
            issuer,
            leaf_cache: RwLock::new(HashMap::new()),
        }))
    }

    /// Loads a persisted Root CA from `cert_path` and `key_path`, or generates & saves one if missing.
    ///
    /// Uses a stale-aware lock file, atomic temp-file writes, and Unix `0600` private-key
    /// permissions so concurrent workers never observe truncated or mismatched cert/key pairs.
    pub fn load_or_generate(cert_path: &Path, key_path: &Path) -> Result<Arc<Self>, CaError> {
        let lock_path = key_path.with_file_name(".oxium-ca.lock");
        let _lock = acquire_ca_lock(&lock_path)?;

        if cert_path.exists() && key_path.exists() {
            let cert_pem = fs::read_to_string(cert_path)?;
            let key_pem = fs::read_to_string(key_path)?;
            match Self::load_from_pem(&cert_pem, &key_pem) {
                Ok(ca) => return Ok(ca),
                Err(err) => {
                    tracing::warn!(
                        error = %err,
                        cert_path = %cert_path.display(),
                        key_path = %key_path.display(),
                        "cached Oxium Root CA could not be loaded; regenerating"
                    );
                }
            }
        }
        let ca = Self::generate()?;
        ca.write_ca_pem_files(cert_path, key_path)?;
        Ok(ca)
    }

    pub fn write_ca_pem_files(&self, cert_path: &Path, key_path: &Path) -> Result<(), CaError> {
        write_file_atomic(cert_path, self.ca_cert_pem.as_bytes(), false)?;
        write_file_atomic(key_path, self.ca_key_pem.as_bytes(), true)?;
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
        let (bare, _) = crate::split_host_and_port(raw_host);
        let host = bare.to_ascii_lowercase();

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

struct CaLockGuard(std::path::PathBuf);
impl Drop for CaLockGuard {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn ensure_parent_dir(path: &Path, secret: bool) -> Result<(), std::io::Error> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
        if secret {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = fs::set_permissions(parent, fs::Permissions::from_mode(0o700));
            }
        }
    }
    Ok(())
}

fn acquire_ca_lock(lock_path: &Path) -> Result<CaLockGuard, std::io::Error> {
    ensure_parent_dir(lock_path, true)?;
    let stale_after = std::time::Duration::from_secs(30);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(lock_path)
        {
            Ok(_) => return Ok(CaLockGuard(lock_path.to_path_buf())),
            Err(err)
                if err.kind() == std::io::ErrorKind::AlreadyExists
                    || (cfg!(windows) && err.kind() == std::io::ErrorKind::PermissionDenied) =>
            {
                // On Windows, concurrent create_new / delete on the same lock file can return
                // ERROR_ACCESS_DENIED (PermissionDenied) instead of AlreadyExists.
                if err.kind() == std::io::ErrorKind::AlreadyExists
                    && let Ok(meta) = fs::metadata(lock_path)
                    && let Ok(modified) = meta.modified()
                    && modified.elapsed().map(|age| age >= stale_after).unwrap_or(false)
                {
                    let _ = fs::remove_file(lock_path);
                    continue;
                }
                if std::time::Instant::now() >= deadline {
                    if err.kind() == std::io::ErrorKind::PermissionDenied {
                        return Err(err);
                    }
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::TimedOut,
                        format!("timed out waiting for CA lock {}", lock_path.display()),
                    ));
                }
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            Err(err) => return Err(err),
        }
    }
}

fn write_file_atomic(path: &Path, bytes: &[u8], secret: bool) -> Result<(), std::io::Error> {
    ensure_parent_dir(path, secret)?;
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp_name = format!(
        ".{}.tmp-{}-{}",
        path.file_name().and_then(|n| n.to_str()).unwrap_or("ca"),
        pid,
        nanos
    );
    let tmp_path = path.with_file_name(tmp_name);

    {
        use std::io::Write;
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(if secret { 0o600 } else { 0o644 });
        }
        let mut file = opts.open(&tmp_path)?;
        file.write_all(bytes)?;
        file.sync_all()?;
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TempDirGuard(std::path::PathBuf);
    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn load_or_generate_reuses_persisted_root_ca() {
        let guard = TempDirGuard(
            std::env::temp_dir().join(format!("oxium-ca-test-{}", std::process::id())),
        );
        let _ = fs::remove_dir_all(&guard.0);
        let cert_path = guard.0.join("oxium-root-ca.pem");
        let key_path = guard.0.join("oxium-root-ca-key.pem");

        let first = MitmCa::load_or_generate(&cert_path, &key_path).unwrap();
        let second = MitmCa::load_or_generate(&cert_path, &key_path).unwrap();
        assert_eq!(first.ca_cert_pem(), second.ca_cert_pem());
        assert_eq!(first.ca_cert_der().as_ref(), second.ca_cert_der().as_ref());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&key_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "private key must be owner-read/write only");
        }

        // Minting a leaf cert with the reloaded CA must succeed.
        let _leaf = second
            .server_config_for_host("jsonplaceholder.typicode.com")
            .unwrap();
    }

    #[test]
    fn load_or_generate_is_consistent_across_concurrent_threads() {
        let guard = TempDirGuard(std::env::temp_dir().join(format!(
            "oxium-ca-race-test-{}",
            std::process::id()
        )));
        let _ = fs::remove_dir_all(&guard.0);
        let cert_path = guard.0.join("oxium-root-ca.pem");
        let key_path = guard.0.join("oxium-root-ca-key.pem");

        let mut handles = Vec::new();
        for _ in 0..8 {
            let c = cert_path.clone();
            let k = key_path.clone();
            handles.push(std::thread::spawn(move || {
                MitmCa::load_or_generate(&c, &k)
                    .unwrap()
                    .ca_cert_pem()
                    .to_string()
            }));
        }

        let results: Vec<String> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        let first = &results[0];
        assert!(
            results.iter().all(|pem| pem == first),
            "all concurrent workers must observe the exact same persisted Root CA"
        );
    }
}
