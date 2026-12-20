//! AutocertManager: autocert.Manager{Prompt: AcceptTOS, HostPolicy: HostWhitelist(host), Cache: DirCache(dir)}
//! (pen/internal/cli/relaycmd.go:429-436) and its TLSConfig (autocert.go:226-236), as a rustls ServerConfig and
//! a background loop.
//!
//! Lifecycle. with_options loads a valid cached certificate (cacheGet and validCert); run, which the server spawns
//! and aborts at shutdown, obtains a certificate at once when there is none and otherwise sleeps until the renewal
//! time (schedule::renew_at), then orders a new one with the same key, retrying with backoff after a failure. Go's
//! Manager instead obtains the first certificate on demand, inside the first ClientHello for the host, which then
//! waits for the whole order; here that ClientHello is refused until the background order has finished, so no
//! handshake waits on the CA.

use std::fmt;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use rustls::crypto::CryptoProvider;
use rustls::pki_types::ServerName;

use super::cache::{self, DirCache, ValidCert};
use super::challenge::{ACME_TLS_ALPN, Installed, Resolver, Slots};
use super::http::AcmeHttpClient;
use super::schedule;
use super::{LETS_ENCRYPT_DIRECTORY, issue};
use crate::Error;
use crate::clock::{Clock, SystemClock};
use crate::serve::LogSink;

/// The longest single sleep of the loop, so a wall-clock change (suspend, NTP step) is noticed within the hour.
const MAX_SLEEP: Duration = Duration::from_secs(3600);

/// The waits of the certificate loop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RetryTimings {
    /// The wait after the first failure without a valid certificate; doubled per failure up to max_retry.
    /// Default 1 minute (createCertRetryAfter, autocert.go:45).
    pub first_retry: Duration,
    /// The longest wait without a valid certificate. Default 30 minutes.
    pub max_retry: Duration,
    /// The wait after a failed renewal while the certificate is valid, plus up to as much again.
    /// Default 30 minutes (renewal.go:77-80).
    pub renew_retry: Duration,
    /// The deadline of one whole order, registration to certificate. Default 10 minutes (renewal.go:72).
    pub issue_timeout: Duration,
    /// The first wait when polling an order, doubled per poll. Default 1 second.
    pub poll_initial: Duration,
    /// How long one order is polled for readiness, and then for its certificate. Default 5 minutes.
    pub poll_timeout: Duration,
}

impl Default for RetryTimings {
    fn default() -> Self {
        Self {
            first_retry: Duration::from_secs(60),
            max_retry: Duration::from_secs(30 * 60),
            renew_retry: Duration::from_secs(30 * 60),
            issue_timeout: Duration::from_secs(10 * 60),
            poll_initial: Duration::from_secs(1),
            poll_timeout: Duration::from_secs(5 * 60),
        }
    }
}

/// What AutocertManager::new fixes and tests change.
#[derive(Clone)]
pub struct AutocertOptions {
    /// The ACME directory. Default: Let's Encrypt production (autocert.DefaultACMEDirectory, autocert.go:39).
    pub directory_url: String,
    /// The roots the ACME HTTP client trusts. Default: webpki-roots.
    pub roots: Arc<rustls::RootCertStore>,
    /// The wall clock certificates are checked and renewals planned against. Default: SystemClock.
    pub clock: Arc<dyn Clock>,
    pub timings: RetryTimings,
}

impl Default for AutocertOptions {
    fn default() -> Self {
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        Self {
            directory_url: LETS_ENCRYPT_DIRECTORY.to_owned(),
            roots: Arc::new(roots),
            clock: Arc::new(SystemClock),
            timings: RetryTimings::default(),
        }
    }
}

impl fmt::Debug for AutocertOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AutocertOptions")
            .field("directory_url", &self.directory_url)
            .field("roots", &self.roots.len())
            .field("timings", &self.timings)
            .finish_non_exhaustive()
    }
}

/// Certificates for one host from an ACME CA over TLS-ALPN-01, kept in an autocert DirCache.
pub struct AutocertManager {
    pub(super) host: String,
    pub(super) cache: DirCache,
    log: Option<LogSink>,
    pub(super) directory_url: String,
    pub(super) http: AcmeHttpClient,
    pub(super) clock: Arc<dyn Clock>,
    pub(super) timings: RetryTimings,
    pub(super) provider: Arc<CryptoProvider>,
    pub(super) slots: Arc<Slots>,
    config: Arc<rustls::ServerConfig>,
    running: AtomicBool,
}

impl fmt::Debug for AutocertManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AutocertManager")
            .field("host", &self.host)
            .field("directory_url", &self.directory_url)
            .finish_non_exhaustive()
    }
}

impl AutocertManager {
    /// A manager for host on Let's Encrypt production, caching in cache_dir (call prepare_cache on it first, as
    /// relaycmd.go:545 does). Loads a valid cached certificate now; fails when the cached file exists but cannot
    /// be read.
    pub fn new(host: &str, cache_dir: &Path, log: Option<LogSink>) -> Result<Arc<Self>, Error> {
        Self::with_options(host, cache_dir, log, AutocertOptions::default())
    }

    /// new with another directory, roots, clock or timings.
    pub fn with_options(
        host: &str,
        cache_dir: &Path,
        log: Option<LogSink>,
        options: AutocertOptions,
    ) -> Result<Arc<Self>, Error> {
        let host = normalize_host(host)?;
        let provider = crate::serve::tls::provider();
        let slots = Arc::new(Slots::default());
        let resolver = Resolver {
            host: host.clone(),
            slots: slots.clone(),
        };
        let mut config = rustls::ServerConfig::builder_with_provider(provider.clone())
            .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
            .map_err(|e| Error::Config(format!("autocert TLS configuration: {e}")))?
            .with_no_client_auth()
            .with_cert_resolver(Arc::new(resolver));
        // autocert's TLSConfig offers "h2", "http/1.1", "acme-tls/1"; the relay's listener speaks HTTP/1.1 only.
        config.alpn_protocols = vec![b"http/1.1".to_vec(), ACME_TLS_ALPN.to_vec()];
        let manager = Self {
            cache: DirCache::new(cache_dir),
            log,
            directory_url: options.directory_url,
            http: AcmeHttpClient::new(options.roots)?,
            clock: options.clock,
            timings: options.timings,
            provider,
            slots,
            config: Arc::new(config),
            running: AtomicBool::new(false),
            host,
        };
        let now = manager.clock.now();
        if let Some(data) = manager.cache.get(&manager.host)? {
            match manager.check_cached(&data, now) {
                Ok(valid) => {
                    manager.log(format_args!(
                        "using the cached certificate, valid until {}",
                        stamp(valid.not_after)
                    ));
                    manager.install(valid);
                }
                Err(reason) => {
                    manager.log(format_args!("ignoring the cached certificate: {reason}"))
                }
            }
        }
        Ok(Arc::new(manager))
    }

    /// The host, lowercased (HostWhitelist's idna.Lookup.ToASCII form).
    pub fn host(&self) -> &str {
        &self.host
    }

    /// The listener's TLS configuration: TLS 1.2 and 1.3, ALPN http/1.1 and acme-tls/1, certificates from this
    /// manager. The same Arc for the manager's life; certificates change behind it.
    pub fn server_config(self: &Arc<Self>) -> Arc<rustls::ServerConfig> {
        self.config.clone()
    }

    /// The served certificate's notBefore and notAfter, if one is served.
    pub fn certificate_validity(&self) -> Option<(SystemTime, SystemTime)> {
        self.slots.current().map(|c| (c.not_before, c.not_after))
    }

    /// Keeps a valid certificate until aborted: obtains one when there is none, renews it inside the renewal window,
    /// retries failures with backoff, logs each step through the LogSink (never key material). A second run on the
    /// same manager while one is running returns at once.
    pub async fn run(self: Arc<Self>) {
        if self.running.swap(true, Ordering::SeqCst) {
            self.log(format_args!("the certificate loop is already running"));
            return;
        }
        let _running = RunningFlag(&self.running);
        let mut account = None;
        let mut failures: u32 = 0;
        let mut announced = None;
        loop {
            let now = self.clock.now();
            if let Some(current) = self.slots.current()
                && now <= current.not_after
                && now < current.renew_at
            {
                if announced != Some(current.renew_at) {
                    announced = Some(current.renew_at);
                    self.log(format_args!(
                        "certificate valid until {}, renewal after {}",
                        stamp(current.not_after),
                        stamp(current.renew_at)
                    ));
                }
                let wait = current.renew_at.duration_since(now).unwrap_or_default();
                tokio::time::sleep(wait.min(MAX_SLEEP)).await;
                continue;
            }
            if self.adopt_cached(now) {
                failures = 0;
                continue;
            }
            let outcome = tokio::time::timeout(
                self.timings.issue_timeout,
                issue::obtain(&self, &mut account),
            )
            .await;
            let result = outcome.unwrap_or_else(|_| {
                Err(format!(
                    "acme/autocert: the order timed out after {:?}",
                    self.timings.issue_timeout
                ))
            });
            match result {
                Ok(valid) => {
                    failures = 0;
                    self.store(&valid).await;
                    self.log(format_args!(
                        "obtained a certificate, valid until {}",
                        stamp(valid.not_after)
                    ));
                    self.install(valid);
                }
                Err(reason) => {
                    failures = failures.saturating_add(1);
                    let now = self.clock.now();
                    let still_valid = self.slots.current().is_some_and(|c| now <= c.not_after);
                    let wait = if still_valid {
                        schedule::renew_backoff(&self.timings, rand::random::<f64>())
                    } else {
                        schedule::missing_backoff(&self.timings, failures)
                    };
                    self.log(format_args!(
                        "obtaining a certificate failed: {reason}; retrying after {}",
                        stamp(now + wait)
                    ));
                    tokio::time::sleep(wait).await;
                }
            }
        }
    }

    /// One line through the LogSink: "autocert <host>: <message>".
    pub(super) fn log(&self, message: fmt::Arguments<'_>) {
        if let Some(log) = &self.log {
            log(&format!("autocert {}: {message}", self.host));
        }
    }

    fn check_cached(&self, data: &[u8], now: SystemTime) -> Result<ValidCert, String> {
        let file = cache::parse_cert_file(data)?;
        cache::valid_cert(&self.host, file.chain, file.key_pkcs8, now, &self.provider)
    }

    /// Serves valid from now on and plans its renewal.
    fn install(&self, valid: ValidCert) {
        let renew_at = schedule::renew_at(valid.not_before, valid.not_after, rand::random::<f64>());
        self.slots.set_current(Installed::new(valid, renew_at));
    }

    /// Before ordering, takes a newer cached certificate that is not due for renewal, as autocert's renewal does
    /// when another process sharing the directory renewed first (renewal.go:103-121).
    fn adopt_cached(&self, now: SystemTime) -> bool {
        let data = match self.cache.get(&self.host) {
            Ok(Some(data)) => data,
            Ok(None) => return false,
            Err(e) => {
                self.log(format_args!("reading the cache failed: {e}"));
                return false;
            }
        };
        let Ok(valid) = self.check_cached(&data, now) else {
            return false;
        };
        let newer = self
            .slots
            .current()
            .is_none_or(|c| valid.not_after > c.not_after);
        if !newer || schedule::renew_at(valid.not_before, valid.not_after, 0.0) <= now {
            return false;
        }
        self.log(format_args!(
            "using a newer cached certificate, valid until {}",
            stamp(valid.not_after)
        ));
        self.install(valid);
        true
    }

    /// Writes the certificate file in Go's format. A failure is logged and the certificate still served: issuing it
    /// again would only spend the CA's rate limits.
    async fn store(&self, valid: &ValidCert) {
        let data = match cache::encode_cert_file(&valid.certified.cert, &valid.key_pkcs8) {
            Ok(data) => data,
            Err(e) => {
                self.log(format_args!("caching the certificate failed: {e}"));
                return;
            }
        };
        let cache = self.cache.clone();
        let host = self.host.clone();
        match tokio::task::spawn_blocking(move || cache.put(&host, &data)).await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => self.log(format_args!("caching the certificate failed: {e}")),
            Err(e) => self.log(format_args!("caching the certificate failed: {e}")),
        }
    }
}

/// Clears the running flag when run ends or is aborted.
struct RunningFlag<'a>(&'a AtomicBool);

impl Drop for RunningFlag<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// HostWhitelist(host) after parseServe's check (relaycmd.go:373-375): a DNS name with a dot, not an IP address,
/// without ':' or '/', converted to its lowercase ASCII (punycode) form as idna.Lookup.ToASCII does.
fn normalize_host(host: &str) -> Result<String, Error> {
    let refuse = || {
        Error::Config(format!(
            "--autocert wants a DNS name such as 203-0-113-7.sslip.io, not {host:?}"
        ))
    };
    if host.contains([':', '/']) {
        return Err(refuse());
    }
    let Ok(url::Host::Domain(ascii)) = url::Host::parse(host) else {
        return Err(refuse());
    };
    if !ascii.contains('.')
        || !matches!(
            ServerName::try_from(ascii.as_str()),
            Ok(ServerName::DnsName(_))
        )
    {
        return Err(refuse());
    }
    Ok(ascii)
}

/// A wall-clock time as RFC 3339 UTC to the second.
pub(super) fn stamp(t: SystemTime) -> String {
    chrono::DateTime::<chrono::Utc>::from(t).to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::serve::acme::testdata::{GO_CACHE_FILE, HOST, utc};

    #[derive(Debug)]
    struct Fixed(SystemTime);

    impl Clock for Fixed {
        fn now(&self) -> SystemTime {
            self.0
        }
    }

    #[test]
    fn p3d_manager_normalizes_hosts() {
        assert_eq!(normalize_host("Relay.Example.Test").unwrap(), HOST);
        assert_eq!(
            normalize_host("bücher.example").unwrap(),
            "xn--bcher-kva.example"
        );
        for bad in [
            "1.2.3.4",
            "localhost",
            "a:b.c",
            "a/b.c",
            "",
            "[::1]",
            "a b.example",
        ] {
            assert!(normalize_host(bad).is_err(), "{bad}");
        }
    }

    /// While an order runs, a client offering only acme-tls/1 gets the challenge certificate and any other client
    /// of the host still gets the current certificate, through real handshakes.
    #[tokio::test]
    async fn p3d_manager_resolver_picks_challenge_or_current() {
        use tokio::io::AsyncReadExt as _;
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join(HOST), GO_CACHE_FILE).unwrap();
        let options = AutocertOptions {
            clock: Arc::new(Fixed(utc(2026, 10, 1))),
            ..AutocertOptions::default()
        };
        let m = AutocertManager::with_options(HOST, tmp.path(), None, options).unwrap();
        let challenge =
            super::super::challenge::challenge_cert(HOST, &[9; 32], utc(2026, 10, 1), &m.provider)
                .unwrap();
        let challenge_der = challenge.cert[0].clone();
        let current_der = m.slots.current().unwrap().certified.cert[0].clone();
        let _guard = m.slots.serve_challenge(challenge);

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(m.server_config());
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    if let Ok(mut tls) = acceptor.accept(tcp).await {
                        let _ = tls.read(&mut [0u8; 8]).await;
                    }
                });
            }
        });
        let seen = |alpn: Vec<Vec<u8>>, name: &'static str| async move {
            let mut config =
                rustls::ClientConfig::builder_with_provider(crate::serve::tls::provider())
                    .with_safe_default_protocol_versions()
                    .unwrap()
                    .dangerous()
                    .with_custom_certificate_verifier(Arc::new(AcceptAny))
                    .with_no_client_auth();
            config.alpn_protocols = alpn;
            let tcp = tokio::net::TcpStream::connect(addr).await.unwrap();
            let tls = tokio_rustls::TlsConnector::from(Arc::new(config))
                .connect(ServerName::try_from(name).unwrap(), tcp)
                .await
                .ok()?;
            tls.get_ref().1.peer_certificates().map(|c| c[0].clone())
        };
        assert_eq!(
            seen(vec![ACME_TLS_ALPN.to_vec()], HOST).await,
            Some(challenge_der)
        );
        assert_eq!(
            seen(vec![b"http/1.1".to_vec()], HOST).await,
            Some(current_der.clone())
        );
        assert_eq!(seen(vec![], HOST).await, Some(current_der));
        assert_eq!(
            seen(vec![ACME_TLS_ALPN.to_vec()], "attacker.example").await,
            None
        );
        assert_eq!(seen(vec![], "attacker.example").await, None);
    }

    /// Accepts any certificate; the test checks which one was chosen.
    #[derive(Debug)]
    struct AcceptAny;

    impl rustls::client::danger::ServerCertVerifier for AcceptAny {
        fn verify_server_cert(
            &self,
            _: &rustls::pki_types::CertificateDer<'_>,
            _: &[rustls::pki_types::CertificateDer<'_>],
            _: &ServerName<'_>,
            _: &[u8],
            _: rustls::pki_types::UnixTime,
        ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        }
        fn verify_tls12_signature(
            &self,
            _: &[u8],
            _: &rustls::pki_types::CertificateDer<'_>,
            _: &rustls::DigitallySignedStruct,
        ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
            Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
        }
        fn verify_tls13_signature(
            &self,
            _: &[u8],
            _: &rustls::pki_types::CertificateDer<'_>,
            _: &rustls::DigitallySignedStruct,
        ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
            Ok(rustls::client::danger::HandshakeSignatureValid::assertion())
        }
        fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
            crate::serve::tls::provider()
                .signature_verification_algorithms
                .supported_schemes()
        }
    }

    #[tokio::test(start_paused = true)]
    async fn p3d_manager_run_waits_for_the_renewal_window_with_an_injected_clock() {
        // The Go fixture at 2026-10-01: renewal is due 2026-10-31 (+ up to 1 hour), so run only plans and sleeps;
        // the directory URL points nowhere, so any ACME traffic would log a failure.
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join(HOST), GO_CACHE_FILE).unwrap();
        let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let sink_lines = lines.clone();
        let log: LogSink = Arc::new(move |l: &str| sink_lines.lock().unwrap().push(l.to_owned()));
        let options = AutocertOptions {
            clock: Arc::new(Fixed(utc(2026, 10, 1))),
            directory_url: "https://127.0.0.1:9/directory".into(),
            ..AutocertOptions::default()
        };
        let m = AutocertManager::with_options(HOST, tmp.path(), Some(log), options).unwrap();
        let run = tokio::spawn(m.clone().run());
        tokio::time::sleep(Duration::from_secs(5 * 3600)).await;
        run.abort();
        let lines = lines.lock().unwrap();
        assert_eq!(lines.len(), 2, "{lines:?}");
        assert!(lines[0].starts_with("autocert relay.example.test: using the cached certificate, valid until 2026-11-30T00:00:00Z"));
        assert!(lines[1].starts_with("autocert relay.example.test: certificate valid until 2026-11-30T00:00:00Z, renewal after 2026-10-31T0"), "{}", lines[1]);
    }

    #[tokio::test(start_paused = true)]
    async fn p3d_manager_run_backs_off_without_a_certificate() {
        // No certificate and a directory URL that fails synchronously inside AcmeHttpClient (no OS TCP connect, so
        // Windows loopback SYN retry cannot race paused-time auto-advance past REQUEST_TIMEOUT): the loop logs each
        // failure and waits 1, 2, 4... minutes.
        let tmp = tempfile::tempdir().unwrap();
        let lines = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        let sink_lines = lines.clone();
        let log: LogSink = Arc::new(move |l: &str| sink_lines.lock().unwrap().push(l.to_owned()));
        let options = AutocertOptions {
            clock: Arc::new(Fixed(utc(2026, 10, 1))),
            directory_url: "http://127.0.0.1:9/directory".into(),
            ..AutocertOptions::default()
        };
        let m = AutocertManager::with_options(HOST, tmp.path(), Some(log), options).unwrap();
        let run = tokio::spawn(m.clone().run());
        let mut waits = Vec::new();
        for _ in 0..200 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let lines = lines.lock().unwrap();
            waits = lines
                .iter()
                .filter_map(|l| l.split("retrying after ").nth(1).map(str::to_owned))
                .collect();
            if waits.len() >= 3 {
                break;
            }
        }
        run.abort();
        // The clock is fixed, so "retrying after" shows the backoff itself: now + 1, 2 and 4 minutes.
        assert!(
            waits.len() >= 3,
            "expected at least 3 backoff retries, got {waits:?} (logs: {:?})",
            lines.lock().unwrap()
        );
        assert_eq!(
            waits[..3],
            [
                "2026-10-01T00:01:00Z",
                "2026-10-01T00:02:00Z",
                "2026-10-01T00:04:00Z"
            ]
        );
        let lines = lines.lock().unwrap();
        assert!(lines.iter().all(|l| !l.contains("PRIVATE")));
        // The account key was created once, in Go's format, and kept for the next attempts.
        let key = std::fs::read_to_string(tmp.path().join("acme_account+key")).unwrap();
        assert!(key.starts_with("-----BEGIN EC PRIVATE KEY-----\n"));
        assert_eq!(
            lines
                .iter()
                .filter(|l| l.contains("created a new ACME account key"))
                .count(),
            1
        );
    }
}
