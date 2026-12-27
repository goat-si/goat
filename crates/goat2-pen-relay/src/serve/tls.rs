//! TLS for the public listener from `--cert`/`--key` (`relaycmd.go:563-572`: `tls.LoadX509KeyPair`, TLS 1.2 and
//! up), and the server config both TLS modes share. `--autocert` builds its config in [`super::acme`].
//!
//! Go's `http.Server` also offers HTTP/2 over TLS; this listener offers HTTP/1.1 only (every relay route is
//! HTTP/1.1, and WebSocket upgrades need it), so ALPN names `http/1.1` alone.

use std::future::Future;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use rustls::ServerConfig;
use rustls::server::{ClientHello, ResolvesServerCert};
use rustls::sign::CertifiedKey;
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, PrivateKeyDer};
use sha2::{Digest, Sha256};

use super::LogSink;
use super::files::go_path_error;
use crate::Error;

/// The ALPN protocol the listener speaks.
pub const ALPN_HTTP1: &[u8] = b"http/1.1";

/// Default periodic hot-reload interval when watching TLS certificate/key files.
pub const DEFAULT_CERT_RELOAD_INTERVAL: Duration = Duration::from_secs(2);

/// Maximum byte size accepted for a single PEM certificate chain or private key file (1 MiB).
const MAX_TLS_PEM_BYTES: u64 = 1 << 20;

/// The crypto provider of every relay TLS config (ring, as `goat2-pen-net`).
#[allow(deprecated)] // rustls 0.23.48+ deprecates ring::default_provider for lack of PQ; GOAT 2 pins ring.
pub fn provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

#[cfg(target_os = "linux")]
const UNIX_O_NONBLOCK: i32 = 0o4000;
#[cfg(any(
    target_os = "macos",
    target_os = "ios",
    target_os = "freebsd",
    target_os = "openbsd",
    target_os = "netbsd",
    target_os = "dragonfly"
))]
const UNIX_O_NONBLOCK: i32 = 0x0004;

#[cfg(windows)]
fn is_windows_device_or_pipe_path(path: &Path) -> bool {
    let raw = path.to_string_lossy();
    let lower = raw.to_ascii_lowercase();
    if lower.starts_with(r"\\.\")
        || lower.starts_with(r"\\?\pipe\")
        || lower.starts_with("//./")
        || lower.starts_with("//?/pipe/")
    {
        return true;
    }
    path.file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|stem| {
            matches!(
                stem.to_ascii_uppercase().as_str(),
                "CON"
                    | "PRN"
                    | "AUX"
                    | "NUL"
                    | "COM1"
                    | "COM2"
                    | "COM3"
                    | "COM4"
                    | "COM5"
                    | "COM6"
                    | "COM7"
                    | "COM8"
                    | "COM9"
                    | "LPT1"
                    | "LPT2"
                    | "LPT3"
                    | "LPT4"
                    | "LPT5"
                    | "LPT6"
                    | "LPT7"
                    | "LPT8"
                    | "LPT9"
            )
        })
}

/// Opens `path` without blocking on FIFOs/named pipes/special files and verifies via the opened
/// file descriptor/handle that it is strictly a regular file (eliminating stat-then-open TOCTOU).
fn open_regular_pem_file(path: &Path) -> Result<std::fs::File, Error> {
    let file = {
        #[cfg(any(
            target_os = "linux",
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "dragonfly"
        ))]
        {
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(UNIX_O_NONBLOCK)
                .open(path)
                .map_err(|e| Error::Config(go_path_error("open", path, &e)))?
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
            const SECURITY_SQOS_PRESENT: u32 = 0x0010_0000;
            const MAX_SYMLINK_HOPS: usize = 8;

            let mut current = path.to_path_buf();
            let mut opened = None;
            for _ in 0..=MAX_SYMLINK_HOPS {
                if is_windows_device_or_pipe_path(&current) {
                    return Err(Error::Config(format!(
                        "open {}: not a regular file",
                        path.display()
                    )));
                }
                let file = std::fs::OpenOptions::new()
                    .read(true)
                    .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | SECURITY_SQOS_PRESENT)
                    .open(&current)
                    .map_err(|e| Error::Config(go_path_error("open", path, &e)))?;
                let meta = file
                    .metadata()
                    .map_err(|e| Error::Config(go_path_error("open", path, &e)))?;
                let ft = meta.file_type();
                if ft.is_symlink() {
                    let target = std::fs::read_link(&current)
                        .map_err(|e| Error::Config(go_path_error("open", path, &e)))?;
                    current = if target.is_absolute() {
                        target
                    } else {
                        current
                            .parent()
                            .ok_or_else(|| {
                                Error::Config(format!(
                                    "open {}: not a regular file",
                                    path.display()
                                ))
                            })?
                            .join(target)
                    };
                    continue;
                }
                if !ft.is_file() {
                    return Err(Error::Config(format!(
                        "open {}: not a regular file",
                        path.display()
                    )));
                }
                opened = Some(file);
                break;
            }
            opened.ok_or_else(|| {
                Error::Config(format!("open {}: too many symlink hops", path.display()))
            })?
        }
        #[cfg(not(any(
            target_os = "linux",
            target_os = "macos",
            target_os = "ios",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "dragonfly",
            windows
        )))]
        {
            return Err(Error::Config(format!(
                "open {}: non-blocking regular-file open unsupported on this platform",
                path.display()
            )));
        }
    };
    let meta = file
        .metadata()
        .map_err(|e| Error::Config(go_path_error("open", path, &e)))?;
    if !meta.file_type().is_file() {
        return Err(Error::Config(format!(
            "open {}: not a regular file",
            path.display()
        )));
    }
    if meta.len() > MAX_TLS_PEM_BYTES {
        return Err(Error::Config(format!(
            "tls: {} exceeds maximum PEM size",
            path.display()
        )));
    }
    Ok(file)
}

fn read_pem_file(path: &Path) -> Result<Vec<u8>, Error> {
    let file = open_regular_pem_file(path)?;
    let mut buf = Vec::new();
    file.take(MAX_TLS_PEM_BYTES + 1)
        .read_to_end(&mut buf)
        .map_err(|e| Error::Config(go_path_error("read", path, &e)))?;
    if buf.len() as u64 > MAX_TLS_PEM_BYTES {
        return Err(Error::Config(format!(
            "tls: {} exceeds maximum PEM size",
            path.display()
        )));
    }
    Ok(buf)
}

type KeyPairDigests = ([u8; 32], [u8; 32]);

fn load_key_pair_with_digests(
    cert_file: &Path,
    key_file: &Path,
) -> Result<(Arc<CertifiedKey>, KeyPairDigests), Error> {
    let cert_pem = read_pem_file(cert_file)?;
    let key_pem = read_pem_file(key_file)?;
    let cert_digest: [u8; 32] = Sha256::digest(&cert_pem).into();
    let key_digest: [u8; 32] = Sha256::digest(&key_pem).into();
    let ck = certified_key(&cert_pem, &key_pem)?;
    Ok((ck, (cert_digest, key_digest)))
}

/// `tls.LoadX509KeyPair`: a PEM certificate chain and its PEM private key (PKCS#8, SEC1 or PKCS#1), checked to
/// belong together. Errors read as Go's.
pub fn load_key_pair(cert_file: &Path, key_file: &Path) -> Result<Arc<CertifiedKey>, Error> {
    load_key_pair_with_digests(cert_file, key_file).map(|(ck, _)| ck)
}

/// [`load_key_pair`] over the files' bytes.
pub fn certified_key(cert_pem: &[u8], key_pem: &[u8]) -> Result<Arc<CertifiedKey>, Error> {
    let certs: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(cert_pem)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| Error::Config("tls: failed to parse certificate PEM".to_owned()))?;
    let pem_text = std::str::from_utf8(cert_pem)
        .map_err(|_| Error::Config("tls: failed to parse certificate PEM".to_owned()))?;
    let begin_cert_count = pem_text.matches("-----BEGIN CERTIFICATE-----").count();
    let end_cert_count = pem_text.matches("-----END CERTIFICATE-----").count();
    if certs.is_empty() {
        if begin_cert_count > 0 || end_cert_count > 0 {
            return Err(Error::Config(
                "tls: failed to parse certificate PEM".to_owned(),
            ));
        }
        return Err(Error::Config(
            "tls: failed to find any PEM data in certificate input".to_owned(),
        ));
    }
    // Strictly reject truncated/unclosed PEM blocks, mixed non-certificate PEM sections, and any
    // non-whitespace trailing/interleaved junk so a corrupt renewal can never be partially loaded.
    if begin_cert_count != end_cert_count || begin_cert_count != certs.len() {
        return Err(Error::Config(
            "tls: failed to parse certificate PEM".to_owned(),
        ));
    }
    let mut in_cert_block = false;
    for raw_line in pem_text.lines() {
        let line = raw_line.trim();
        if line == "-----BEGIN CERTIFICATE-----" {
            if in_cert_block {
                return Err(Error::Config(
                    "tls: failed to parse certificate PEM".to_owned(),
                ));
            }
            in_cert_block = true;
        } else if line == "-----END CERTIFICATE-----" {
            if !in_cert_block {
                return Err(Error::Config(
                    "tls: failed to parse certificate PEM".to_owned(),
                ));
            }
            in_cert_block = false;
        } else if !in_cert_block && !line.is_empty() {
            return Err(Error::Config(
                "tls: failed to parse certificate PEM".to_owned(),
            ));
        }
    }
    if in_cert_block {
        return Err(Error::Config(
            "tls: failed to parse certificate PEM".to_owned(),
        ));
    }
    let key = PrivateKeyDer::from_pem_slice(key_pem).map_err(|e| {
        Error::Config(match e {
            rustls_pki_types::pem::Error::NoItemsFound => {
                "tls: failed to find any PEM data in key input".to_owned()
            }
            _ => "tls: failed to parse private key".to_owned(),
        })
    })?;
    let signer = provider()
        .key_provider
        .load_private_key(key)
        .map_err(|_| Error::Config("tls: failed to parse private key".to_owned()))?;
    let ck = CertifiedKey::new(certs, signer);
    ck.keys_match()
        .map_err(|_| Error::Config("tls: private key does not match public key".to_owned()))?;
    Ok(Arc::new(ck))
}

struct ReloadState {
    loaded_digests: KeyPairDigests,
    last_failed_digests: Option<KeyPairDigests>,
    last_io_error_logged: bool,
}

/// Thread-safe hot-reloading TLS certificate resolver for `--cert`/`--key` files.
///
/// Serves the currently active valid certificate to every client using wait-free double-buffered
/// slot reads (`try_read` across two slots; the serialized writer only ever mutates the inactive
/// slot), and reloads updated cert/key files off the handshake thread via `watch()` (periodic
/// `spawn_blocking` + SIGHUP) or explicit [`Self::reload`]. If a reload encounters missing,
/// partial, malformed, non-regular (e.g. FIFO), or mismatched files, the last valid certificate
/// remains active so in-flight and new connections never fail.
pub struct ReloadingCertResolver {
    cert_file: PathBuf,
    key_file: PathBuf,
    log: Option<LogSink>,
    slots: [RwLock<Arc<CertifiedKey>>; 2],
    active: AtomicUsize,
    reload_state: Mutex<ReloadState>,
}

impl std::fmt::Debug for ReloadingCertResolver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ReloadingCertResolver")
            .field("cert_file", &self.cert_file)
            .field("key_file", &self.key_file)
            .finish_non_exhaustive()
    }
}

impl ReloadingCertResolver {
    /// Load the initial certificate/key pair from disk and construct a hot-reloading resolver.
    pub fn new(
        cert_file: &Path,
        key_file: &Path,
        log: Option<LogSink>,
    ) -> Result<Arc<Self>, Error> {
        let (ck, digests) = load_key_pair_with_digests(cert_file, key_file)?;
        Ok(Arc::new(Self {
            cert_file: cert_file.to_path_buf(),
            key_file: key_file.to_path_buf(),
            log,
            slots: [RwLock::new(Arc::clone(&ck)), RwLock::new(ck)],
            active: AtomicUsize::new(0),
            reload_state: Mutex::new(ReloadState {
                loaded_digests: digests,
                last_failed_digests: None,
                last_io_error_logged: false,
            }),
        }))
    }

    fn log(&self, line: &str) {
        if let Some(log) = &self.log {
            log(line);
        }
    }

    /// Return the currently active validated certificate without blocking on any writer lock.
    pub fn current_cert(&self) -> Arc<CertifiedKey> {
        loop {
            let idx = self.active.load(Ordering::Acquire);
            if let Ok(guard) = self.slots[idx].try_read() {
                return Arc::clone(&guard);
            }
            if let Ok(guard) = self.slots[1 - idx].try_read() {
                return Arc::clone(&guard);
            }
            std::hint::spin_loop();
        }
    }

    fn store_cert(&self, ck: Arc<CertifiedKey>) {
        // Always called under `self.reload_state` mutex, so only one writer mutates the inactive
        // slot before publishing via `Release` store.
        let next = 1 - self.active.load(Ordering::Acquire);
        match self.slots[next].write() {
            Ok(mut guard) => *guard = ck,
            Err(poisoned) => *poisoned.into_inner() = ck,
        }
        self.active.store(next, Ordering::Release);
    }

    /// Check the certificate and key files on disk and swap in the new pair when their content
    /// digests changed and parse cleanly. Returns `Ok(true)` if the certificate was swapped,
    /// `Ok(false)` if unchanged (or already known-failed with identical bytes), and `Err` on a
    /// newly observed failure while keeping the previous valid certificate active.
    pub fn check_and_reload(&self) -> Result<bool, Error> {
        let mut state = match self.reload_state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        self.check_and_reload_locked(&mut state, false)
    }

    /// Force an immediate reload (e.g. on SIGHUP). Keeps the previous valid certificate active
    /// if reading or validation fails.
    pub fn reload(&self) -> Result<(), Error> {
        let mut state = match self.reload_state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        self.check_and_reload_locked(&mut state, true).map(|_| ())
    }

    fn check_and_reload_locked(&self, state: &mut ReloadState, force: bool) -> Result<bool, Error> {
        let (cert_pem, key_pem) = match (
            read_pem_file(&self.cert_file),
            read_pem_file(&self.key_file),
        ) {
            (Ok(c), Ok(k)) => {
                state.last_io_error_logged = false;
                (c, k)
            }
            (Err(e), _) | (_, Err(e)) => {
                if force || !state.last_io_error_logged {
                    state.last_io_error_logged = true;
                    self.log(&format!(
                        "goat2-pen relay: TLS certificate hot-reload failed (keeping previous cert): {e}"
                    ));
                }
                return Err(e);
            }
        };
        let digests = (
            Sha256::digest(&cert_pem).into(),
            Sha256::digest(&key_pem).into(),
        );
        if !force && digests == state.loaded_digests {
            return Ok(false);
        }
        if !force && state.last_failed_digests == Some(digests) {
            return Ok(false);
        }
        match certified_key(&cert_pem, &key_pem) {
            Ok(ck) => {
                self.store_cert(ck);
                state.loaded_digests = digests;
                state.last_failed_digests = None;
                Ok(true)
            }
            Err(e) => {
                state.last_failed_digests = Some(digests);
                self.log(&format!(
                    "goat2-pen relay: TLS certificate hot-reload failed (keeping previous cert): {e}"
                ));
                Err(e)
            }
        }
    }

    /// Watch for SIGHUP and periodic disk changes until `stop` completes.
    pub fn watch<F>(self: &Arc<Self>, interval: Duration, stop: F)
    where
        F: Future<Output = ()> + Clone + Send + 'static,
    {
        let interval = if interval.is_zero() {
            DEFAULT_CERT_RELOAD_INTERVAL
        } else {
            interval
        };
        let me = Arc::clone(self);
        tokio::spawn(super::sighup::watch_reload_signal(
            stop.clone(),
            move || {
                let me2 = Arc::clone(&me);
                drop(tokio::task::spawn_blocking(move || {
                    let _ = me2.reload();
                }));
            },
        ));
        let me = Arc::clone(self);
        tokio::spawn(async move {
            let mut tick =
                tokio::time::interval_at(tokio::time::Instant::now() + interval, interval);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            tokio::pin!(stop);
            loop {
                tokio::select! {
                    () = &mut stop => return,
                    _ = tick.tick() => {
                        let me2 = Arc::clone(&me);
                        let _ = tokio::task::spawn_blocking(move || {
                            let _ = me2.check_and_reload();
                        }).await;
                    }
                }
            }
        });
    }
}

impl ResolvesServerCert for ReloadingCertResolver {
    fn resolve(&self, _hello: ClientHello<'_>) -> Option<Arc<CertifiedKey>> {
        // Pure non-blocking in-memory read: disk I/O and PEM parsing run strictly off the
        // handshake thread via `watch()` (periodic `spawn_blocking` + SIGHUP) or explicit reload.
        Some(self.current_cert())
    }
}

/// A TLS 1.2-and-up server config that picks its certificate with `resolver` and offers `alpn`.
pub fn server_config(
    resolver: Arc<dyn ResolvesServerCert>,
    alpn: &[&[u8]],
) -> Result<Arc<ServerConfig>, Error> {
    let mut cfg = ServerConfig::builder_with_provider(provider())
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|e| Error::Config(format!("tls: {e}")))?
        .with_no_client_auth()
        .with_cert_resolver(resolver);
    cfg.alpn_protocols = alpn.iter().map(|p| p.to_vec()).collect();
    Ok(Arc::new(cfg))
}

/// Build a hot-reloading TLS server config for `--cert`/`--key` and return both the config and its
/// resolver handle (for SIGHUP/periodic watching).
pub fn reloading_server_config(
    cert_file: &Path,
    key_file: &Path,
    log: Option<LogSink>,
) -> Result<(Arc<ServerConfig>, Arc<ReloadingCertResolver>), Error> {
    let resolver = ReloadingCertResolver::new(cert_file, key_file, log)?;
    let cfg = server_config(
        Arc::clone(&resolver) as Arc<dyn ResolvesServerCert>,
        &[ALPN_HTTP1],
    )?;
    Ok((cfg, resolver))
}

/// The public listener's config for `--cert`/`--key`, backed by [`ReloadingCertResolver`].
pub fn static_server_config(cert_file: &Path, key_file: &Path) -> Result<Arc<ServerConfig>, Error> {
    reloading_server_config(cert_file, key_file, None).map(|(cfg, _)| cfg)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn self_signed(names: &[&str]) -> (String, String) {
        let ck = rcgen::generate_simple_self_signed(
            names.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>(),
        )
        .unwrap();
        (ck.cert.pem(), ck.signing_key.serialize_pem())
    }

    #[test]
    fn p3d_a_matching_pair_loads_and_go_errors_are_kept() {
        let dir = tempfile::tempdir().unwrap();
        let (cert, key) = self_signed(&["127.0.0.1"]);
        let (_, other_key) = self_signed(&["127.0.0.1"]);
        let c = dir.path().join("cert.pem");
        let k = dir.path().join("key.pem");
        let k2 = dir.path().join("other.pem");
        std::fs::write(&c, &cert).unwrap();
        std::fs::write(&k, &key).unwrap();
        std::fs::write(&k2, &other_key).unwrap();
        assert!(static_server_config(&c, &k).is_ok());
        let err = |a: &Path, b: &Path| static_server_config(a, b).unwrap_err().to_string();
        assert_eq!(err(&c, &k2), "tls: private key does not match public key");
        assert_eq!(
            err(&k, &k),
            "tls: failed to find any PEM data in certificate input"
        );
        assert_eq!(err(&c, &c), "tls: failed to find any PEM data in key input");
        let missing = dir.path().join("missing.pem");
        assert!(err(&missing, &k).starts_with(&format!("open {}: ", missing.display())));
        let junk = dir.path().join("junk.pem");
        std::fs::write(
            &junk,
            "-----BEGIN PRIVATE KEY-----\nAAAA\n-----END PRIVATE KEY-----\n",
        )
        .unwrap();
        assert_eq!(err(&c, &junk), "tls: failed to parse private key");
    }

    #[test]
    fn p3d_a_sec1_ec_key_as_go_writes_it_loads() {
        // Go's selfSigned test helper writes "EC PRIVATE KEY" (SEC1); rcgen writes PKCS#8. Convert by re-encoding
        // through ring is not possible, so use a fixed SEC1 P-256 key and a certificate made from it.
        let key_pair = rcgen::KeyPair::generate_for(&rcgen::PKCS_ECDSA_P256_SHA256).unwrap();
        let params = rcgen::CertificateParams::new(vec!["relay.test".to_owned()]).unwrap();
        let cert = params.self_signed(&key_pair).unwrap();
        let pkcs8 = key_pair.serialize_der();
        let sec1 = sec1_from_pkcs8_p256(&pkcs8);
        let sec1_pem = format!(
            "-----BEGIN EC PRIVATE KEY-----\n{}\n-----END EC PRIVATE KEY-----\n",
            base64_lines(&sec1)
        );
        assert!(certified_key(cert.pem().as_bytes(), sec1_pem.as_bytes()).is_ok());
    }

    /// The SEC1 `ECPrivateKey` inside a P-256 PKCS#8 `PrivateKeyInfo` (its OCTET STRING payload).
    fn sec1_from_pkcs8_p256(pkcs8: &[u8]) -> Vec<u8> {
        // PrivateKeyInfo ::= SEQUENCE { version INTEGER, algorithm SEQUENCE, privateKey OCTET STRING }.
        let mut i = 0;
        let read_len = |b: &[u8], i: &mut usize| -> usize {
            let first = b[*i];
            *i += 1;
            if first < 0x80 {
                return first as usize;
            }
            let n = (first & 0x7f) as usize;
            let mut len = 0usize;
            for _ in 0..n {
                len = (len << 8) | b[*i] as usize;
                *i += 1;
            }
            len
        };
        assert_eq!(pkcs8[i], 0x30);
        i += 1;
        read_len(pkcs8, &mut i);
        for _ in 0..2 {
            i += 1;
            let l = read_len(pkcs8, &mut i);
            i += l;
        }
        assert_eq!(pkcs8[i], 0x04);
        i += 1;
        let l = read_len(pkcs8, &mut i);
        pkcs8[i..i + l].to_vec()
    }

    fn base64_lines(der: &[u8]) -> String {
        use base64::Engine;
        let b = base64::engine::general_purpose::STANDARD.encode(der);
        b.as_bytes()
            .chunks(64)
            .map(|c| std::str::from_utf8(c).unwrap())
            .collect::<Vec<_>>()
            .join("\n")
    }

    async fn presented_leaf_der(cfg: &Arc<ServerConfig>, trusted_cert_pem: &str) -> Vec<u8> {
        let mut roots = rustls::RootCertStore::empty();
        for cert in CertificateDer::pem_slice_iter(trusted_cert_pem.as_bytes()) {
            roots.add(cert.unwrap()).unwrap();
        }
        let client_cfg = rustls::ClientConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let acceptor = tokio_rustls::TlsAcceptor::from(Arc::clone(cfg));
        let connector = tokio_rustls::TlsConnector::from(Arc::new(client_cfg));
        let (server_io, client_io) = tokio::io::duplex(64 * 1024);
        let server_task = tokio::spawn(async move { acceptor.accept(server_io).await.unwrap() });
        let server_name = rustls_pki_types::ServerName::try_from("127.0.0.1").unwrap();
        let client_tls = connector.connect(server_name, client_io).await.unwrap();
        let (_, conn) = client_tls.get_ref();
        let leaf = conn.peer_certificates().unwrap()[0].as_ref().to_vec();
        let _ = server_task.await.unwrap();
        leaf
    }

    fn leaf_der(cert_pem: &str) -> Vec<u8> {
        CertificateDer::pem_slice_iter(cert_pem.as_bytes())
            .next()
            .unwrap()
            .unwrap()
            .as_ref()
            .to_vec()
    }

    #[tokio::test]
    async fn hot_reload_swaps_certificate_on_file_update_without_restart() {
        let dir = tempfile::tempdir().unwrap();
        let (cert_a, key_a) = self_signed(&["127.0.0.1"]);
        let (cert_b, key_b) = self_signed(&["127.0.0.1"]);
        let c = dir.path().join("cert.pem");
        let k = dir.path().join("key.pem");
        std::fs::write(&c, &cert_a).unwrap();
        std::fs::write(&k, &key_a).unwrap();

        let (cfg, resolver) = reloading_server_config(&c, &k, None).unwrap();
        assert_eq!(presented_leaf_der(&cfg, &cert_a).await, leaf_der(&cert_a));

        // Rotate cert + key on disk: resolve() never performs synchronous disk I/O during
        // handshakes, so cert_a remains active until background watch() or reload runs.
        std::fs::write(&c, &cert_b).unwrap();
        std::fs::write(&k, &key_b).unwrap();
        assert_eq!(presented_leaf_der(&cfg, &cert_a).await, leaf_der(&cert_a));

        // Background watcher reloads the updated pair off the handshake thread without restart.
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let stop = async move {
            let _ = stop_rx.await;
        };
        let stop_shared = futures_util::FutureExt::shared(Box::pin(stop));
        resolver.watch(Duration::from_millis(20), stop_shared);

        let want = leaf_der(&cert_b);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while resolver.current_cert().cert[0].as_ref() != want.as_slice() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "background watcher must hot-reload updated TLS certificate"
            );
            tokio::task::yield_now().await;
        }
        assert_eq!(presented_leaf_der(&cfg, &cert_b).await, want);
        let _ = stop_tx.send(());
    }

    #[tokio::test]
    async fn hot_reload_keeps_last_valid_cert_on_malformed_partial_truncated_chain_or_missing_files()
     {
        let dir = tempfile::tempdir().unwrap();
        let (cert_a, key_a) = self_signed(&["127.0.0.1"]);
        let (cert_b, key_b) = self_signed(&["127.0.0.1"]);
        let c = dir.path().join("cert.pem");
        let k = dir.path().join("key.pem");
        std::fs::write(&c, &cert_a).unwrap();
        std::fs::write(&k, &key_a).unwrap();

        let (cfg, resolver) = reloading_server_config(&c, &k, None).unwrap();
        assert_eq!(presented_leaf_der(&cfg, &cert_a).await, leaf_der(&cert_a));

        // Partial rotation: new cert written while old key is still on disk (mismatch).
        std::fs::write(&c, &cert_b).unwrap();
        assert!(resolver.check_and_reload().is_err());
        assert_eq!(presented_leaf_der(&cfg, &cert_a).await, leaf_der(&cert_a));

        // Malformed/truncated cert file: previous valid cert stays active.
        std::fs::write(&c, "-----BEGIN CERTIFICATE-----\nTRUNCATED").unwrap();
        assert!(resolver.check_and_reload().is_err());
        assert_eq!(presented_leaf_der(&cfg, &cert_a).await, leaf_der(&cert_a));

        // Valid leaf followed by a malformed/truncated intermediate PEM entry must fail reload
        // instead of publishing a truncated chain.
        let malformed_chain = format!(
            "{cert_b}\n-----BEGIN CERTIFICATE-----\n!!!INVALID_BASE64!!!\n-----END CERTIFICATE-----\n"
        );
        std::fs::write(&c, &malformed_chain).unwrap();
        std::fs::write(&k, &key_b).unwrap();
        assert!(resolver.check_and_reload().is_err());
        assert_eq!(presented_leaf_der(&cfg, &cert_a).await, leaf_der(&cert_a));

        let truncated_chain = format!("{cert_b}\n-----BEGIN CERTIFICATE-----\nMIIBIjANBg");
        std::fs::write(&c, &truncated_chain).unwrap();
        assert!(resolver.check_and_reload().is_err());
        assert_eq!(presented_leaf_der(&cfg, &cert_a).await, leaf_der(&cert_a));

        // Mixed non-certificate PEM blocks or trailing junk must also fail reload strictly.
        let trailing_junk = format!("{cert_b}\nGARBAGE_TRAILING_LINE\n");
        std::fs::write(&c, &trailing_junk).unwrap();
        assert!(resolver.check_and_reload().is_err());
        assert_eq!(presented_leaf_der(&cfg, &cert_a).await, leaf_der(&cert_a));

        let mixed_key_in_cert = format!("{cert_b}\n{key_b}");
        std::fs::write(&c, &mixed_key_in_cert).unwrap();
        assert!(resolver.check_and_reload().is_err());
        assert_eq!(presented_leaf_der(&cfg, &cert_a).await, leaf_der(&cert_a));

        // Temporarily missing cert file during non-atomic replacement: previous cert stays active.
        std::fs::remove_file(&c).unwrap();
        assert!(resolver.check_and_reload().is_err());
        assert_eq!(presented_leaf_der(&cfg, &cert_a).await, leaf_der(&cert_a));

        // Complete renewal with valid matching pair: reload swaps in cert_b cleanly.
        std::fs::write(&c, &cert_b).unwrap();
        std::fs::write(&k, &key_b).unwrap();
        assert!(resolver.check_and_reload().unwrap());
        assert_eq!(presented_leaf_der(&cfg, &cert_b).await, leaf_der(&cert_b));
    }

    #[test]
    fn hot_reload_explicit_reload_logs_once_per_broken_pair_and_is_thread_safe() {
        let dir = tempfile::tempdir().unwrap();
        let (cert_a, key_a) = self_signed(&["127.0.0.1"]);
        let (cert_b, key_b) = self_signed(&["127.0.0.1"]);
        let c = dir.path().join("cert.pem");
        let k = dir.path().join("key.pem");
        std::fs::write(&c, &cert_a).unwrap();
        std::fs::write(&k, &key_a).unwrap();

        let logs = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink: LogSink = {
            let logs = Arc::clone(&logs);
            Arc::new(move |line: &str| {
                logs.lock().unwrap().push(line.to_owned());
            })
        };
        let resolver = ReloadingCertResolver::new(&c, &k, Some(sink)).unwrap();
        assert_eq!(resolver.current_cert().cert[0].as_ref(), leaf_der(&cert_a));

        // Corrupt cert: first check fails and logs once; repeated identical check does not spam logs.
        std::fs::write(&c, "not-pem").unwrap();
        assert!(resolver.check_and_reload().is_err());
        assert_eq!(logs.lock().unwrap().len(), 1);
        assert!(!resolver.check_and_reload().unwrap());
        assert_eq!(logs.lock().unwrap().len(), 1);
        assert_eq!(resolver.current_cert().cert[0].as_ref(), leaf_der(&cert_a));

        // Forced reload surfaces the error while still preserving the active cert.
        assert!(resolver.reload().is_err());
        assert_eq!(resolver.current_cert().cert[0].as_ref(), leaf_der(&cert_a));

        // Concurrent readers never observe a missing or invalid cert during rotations.
        let valid_ders = [leaf_der(&cert_a), leaf_der(&cert_b)];
        std::thread::scope(|scope| {
            let r_writer = Arc::clone(&resolver);
            let c_w = c.clone();
            let k_w = k.clone();
            let writer = scope.spawn(move || {
                for i in 0..20 {
                    let (cert, key) = if i % 2 == 0 {
                        (&cert_b, &key_b)
                    } else {
                        (&cert_a, &key_a)
                    };
                    std::fs::write(&c_w, cert).unwrap();
                    std::fs::write(&k_w, key).unwrap();
                    let _ = r_writer.check_and_reload();
                }
            });
            for _ in 0..4 {
                let r = Arc::clone(&resolver);
                let allowed = &valid_ders;
                scope.spawn(move || {
                    for _ in 0..50 {
                        let ck = r.current_cert();
                        assert!(allowed.iter().any(|d| d.as_slice() == ck.cert[0].as_ref()));
                    }
                });
            }
            writer.join().unwrap();
        });
    }
}
