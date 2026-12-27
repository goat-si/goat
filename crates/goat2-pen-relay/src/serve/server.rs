//! `serve` and `serveOn` (`relaycmd.go:438-623`): build what the relay core takes, run the public listener (plain,
//! static TLS or ACME) and the admin listener, keep the meter state, reload the entitlement keys, and drain on
//! shutdown.
//!
//! The relay core is P3-A's. It plugs in through [`RelayFactory`]: `serve` hands it a [`RelayParts`] (the
//! settings, the hooks, the entitlement key store, the push service, the traffic log and the memory check) and the
//! core answers a [`BuiltRelay`]: its [`RelayService`], the accept-time caps of `listen.go` ([`Admission`]) and,
//! when it meters, its meter state.

use std::future::Future;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use futures_util::FutureExt;
use futures_util::future::Shared;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::JoinSet;
use tokio_rustls::TlsAcceptor;

use super::acme::{AutocertManager, prepare_cache};
use super::conn::{ConnSettings, DEFAULT_READ_TIMEOUT, Listener, WRITE_TIMEOUT, serve_conn};
use super::files::go_errno_text;
use super::flags::split_host_port;
use super::keys::{EntitlementKeyStore, EntitlementKeys};
use super::mempressure::CgroupMemoryPressure;
use super::meter::{MeterKeeper, MeterState};
use super::push_env::{Getenv, push_from_env};
use super::tls::reloading_server_config;
use super::{LogSink, TrafficWriter};
use crate::extensions::push::service::PushService;
use crate::hooks::Hooks;
use crate::service::{MemoryPressure, RelayService};
use crate::webhook_ingress::MAX_STORE_DEADLINE;
use crate::{Config, Error};

/// How long shutdown waits for requests in flight on both listeners (Go's `Shutdown` context, 5 s).
pub const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);
/// How often `--meter-state` is written when the counts changed (`meterSaveEvery`).
pub const DEFAULT_METER_SAVE_EVERY: Duration = Duration::from_secs(60);

/// The public listener's TLS (`--autocert`, `--cert`/`--key`, `--plain`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TlsMode {
    /// No TLS: on loopback, or behind a TLS terminator named by the public origin.
    Plain,
    /// A certificate and key from files.
    Files { cert: PathBuf, key: PathBuf },
    /// A certificate for one host from Let's Encrypt (TLS-ALPN-01), kept in `cache_dir`.
    Autocert { host: String, cache_dir: PathBuf },
}

/// Entitlement verification settings (`--entitlement-key`, `--entitlement-keys-file`, `--entitlement-issuer`,
/// `--entitlement-audience`, `--entitlement-room`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EntitlementOptions {
    /// The keys read at start (`parseEntitlementKeys`).
    pub keys: EntitlementKeys,
    /// The SHA-256 of the key file bytes `keys` came from ([`super::keys::read_entitlement_keys`]).
    pub keys_digest: Option<[u8; 32]>,
    /// The `--entitlement-key` flags, merged into every reload.
    pub key_flags: Vec<String>,
    /// `--entitlement-keys-file`, reloaded on change and on SIGHUP.
    pub keys_file: Option<PathBuf>,
    pub issuer: String,
    pub audience: String,
    pub room: String,
}

/// What the core's entitlement verifier is built from (Go's `EntitlementVerifier{Lookup, Issuer,
/// ExpectedAudience, ExpectedRoom}`).
#[derive(Clone, Debug)]
pub struct EntitlementVerifierSettings {
    /// `Lookup`: the trusted key of a kid.
    pub keys: Arc<EntitlementKeyStore>,
    pub issuer: String,
    pub expected_audience: String,
    pub expected_room: String,
}

/// Reads an environment variable (`os.Getenv`: empty when unset).
pub type EnvReader = Getenv;

/// `serveConfig`: everything `relay serve` validated.
pub struct ServeOptions {
    /// `--listen`: `host:port`; an empty host listens on every address.
    pub listen: String,
    pub tls: TlsMode,
    /// The relay's settings, from the flags.
    pub config: Config,
    /// The read timeout of plain requests; zero means 30 s (tests shorten it).
    pub read_timeout: Duration,
    /// Where operator lines go (stderr under `relay serve`).
    pub traffic_log: Option<LogSink>,
    /// Optional fallible JSONL writer for traffic summaries (takes precedence over `traffic_log` for traffic records
    /// so write errors propagate to `linesDropped` and summary retries).
    pub traffic_writer: Option<TrafficWriter>,
    /// `--meter-state`.
    pub meter_state: Option<PathBuf>,
    /// How often the meter state is saved when it changed; zero means a minute.
    pub meter_save_every: Duration,
    /// Entitlement verification; `None` without trusted keys.
    pub entitlement: Option<EntitlementOptions>,
    /// How often the key file is checked; zero means 2 s.
    pub key_reload_every: Duration,
    /// `--admin-listen` after `validateAdminConfig`; empty for no admin listener.
    pub admin_listen: String,
    /// Called with the admin listener's address once it is bound.
    pub admin_ready: Option<Box<dyn FnOnce(SocketAddr) + Send>>,
    /// Called with the webhook listener's address once it is bound.
    pub webhook_ready: Option<Box<dyn FnOnce(SocketAddr) + Send>>,
    /// The `PEN_APNS_*`, `PEN_FCM_*` and `PEN_PUSH_STORE_PATH` settings; the process environment when `None`.
    pub getenv: Option<EnvReader>,
    /// The memory check the core asks before each upgrade; the process's cgroup when `None`.
    pub memory: Option<Arc<dyn MemoryPressure>>,
    /// How long shutdown gives requests in flight; zero means [`SHUTDOWN_GRACE`] (tests shorten it).
    pub shutdown_grace: Duration,
}

impl ServeOptions {
    /// Options for `listen` and `tls` with every other setting at its default.
    pub fn new(listen: impl Into<String>, tls: TlsMode) -> Self {
        ServeOptions {
            listen: listen.into(),
            tls,
            config: Config::default(),
            read_timeout: Duration::ZERO,
            traffic_log: None,
            traffic_writer: None,
            meter_state: None,
            meter_save_every: Duration::ZERO,
            entitlement: None,
            key_reload_every: Duration::ZERO,
            admin_listen: String::new(),
            admin_ready: None,
            webhook_ready: None,
            getenv: None,
            memory: None,
            shutdown_grace: Duration::ZERO,
        }
    }

    /// The mode `relay serve` names when it starts listening: `plain` or `tls`.
    pub fn mode(&self) -> &'static str {
        if self.tls == TlsMode::Plain {
            "plain"
        } else {
            "tls"
        }
    }
}

/// What `serve` builds for the core: Go's fields `serveOn` sets on `relayserver.Server` beside the settings.
pub struct RelayParts {
    /// The settings; `config.serve.disable_public_admin` is set when an admin listener runs.
    pub config: Config,
    /// `Hooks`.
    pub hooks: Arc<dyn Hooks>,
    /// `Entitlements`, when trusted keys are configured.
    pub entitlements: Option<EntitlementVerifierSettings>,
    /// `Push`, when `PEN_*` push settings are present.
    pub push: Option<Arc<PushService>>,
    /// `TrafficLog`.
    pub traffic_log: Option<LogSink>,
    /// Optional fallible JSONL writer for traffic summaries.
    pub traffic_writer: Option<TrafficWriter>,
    /// The cgroup check the core asks before each upgrade (Go's `memoryTight`).
    pub memory: Arc<dyn MemoryPressure>,
}

/// The accept-time caps of `listen.go` (`Server.Listen`): every accepted connection of the public listener asks
/// first, before any byte is read. `None` closes it at once; otherwise the returned guard holds its place in the
/// caps until it is dropped, when the connection ends. The core also sets the fixed socket buffers here.
pub trait Admission: Send + Sync {
    fn admit(&self, stream: &TcpStream, remote: SocketAddr) -> Option<Box<dyn Send>>;
}

/// The core `serve` runs.
pub struct BuiltRelay {
    pub service: Arc<dyn RelayService>,
    pub admission: Arc<dyn Admission>,
    /// The meter's state, for `--meter-state` (`RestoreMeter`, `TakeMeterChange`, ...).
    pub meter: Option<Arc<dyn MeterState>>,
    /// Set exactly when the config has a webhook listener.
    pub webhooks: Option<BuiltWebhookListener>,
}

/// The webhook listener's own service and caps: nothing of the relay's other routes.
pub struct BuiltWebhookListener {
    pub service: Arc<dyn RelayService>,
    pub admission: Arc<dyn Admission>,
}

/// Builds the relay core (`relayserver.New` and the fields `serveOn` sets). P3-A implements it.
pub trait RelayFactory: Send + Sync {
    fn build(&self, parts: RelayParts) -> Result<BuiltRelay, Error>;
}

/// `net.Listen("tcp", addr)`: an empty host listens on every IPv4 and IPv6 address; a name listens on its first
/// address. The error reads as Go's.
pub async fn listen(addr: &str) -> Result<TcpListener, Error> {
    let fail = |why: String| Error::Config(format!("listen tcp {addr}: {why}"));
    let (host, port) = split_host_port(addr).map_err(fail)?;
    let port: u16 = port
        .parse()
        .map_err(|_| fail(format!("address {port}: invalid port")))?;
    if host.is_empty() {
        if let Ok(ln) = bind_dual_stack(port) {
            return Ok(ln);
        }
        return TcpListener::bind(("0.0.0.0", port))
            .await
            .map_err(|e| fail(format!("bind: {}", go_errno_text(&e))));
    }
    let target = match host.parse::<std::net::IpAddr>() {
        Ok(ip) => SocketAddr::new(ip, port),
        Err(_) => {
            let mut addrs = tokio::net::lookup_host((host.as_str(), port))
                .await
                .map_err(|e| fail(go_errno_text(&e)))?;
            addrs
                .next()
                .ok_or_else(|| fail("no suitable address found".to_owned()))?
        }
    };
    TcpListener::bind(target)
        .await
        .map_err(|e| fail(format!("bind: {}", go_errno_text(&e))))
}

/// A listener on `[::]:port` that also takes IPv4 (Go's wildcard listen).
fn bind_dual_stack(port: u16) -> std::io::Result<TcpListener> {
    use socket2::{Domain, Protocol, Socket, Type};
    let s = Socket::new(Domain::IPV6, Type::STREAM, Some(Protocol::TCP))?;
    s.set_only_v6(false)?;
    #[cfg(unix)]
    s.set_reuse_address(true)?;
    s.set_nonblocking(true)?;
    s.bind(&SocketAddr::from((std::net::Ipv6Addr::UNSPECIFIED, port)).into())?;
    s.listen(1024)?;
    TcpListener::from_std(s.into())
}

/// `serve`: listens on `opts.listen` and runs [`serve_on`].
pub async fn serve<S, R>(
    opts: ServeOptions,
    shutdown: S,
    ready: R,
    hooks: Arc<dyn Hooks>,
    factory: &dyn RelayFactory,
) -> Result<(), Error>
where
    S: Future<Output = ()> + Send + 'static,
    R: FnOnce(SocketAddr),
{
    let ln = listen(&opts.listen).await?;
    serve_on(opts, ln, shutdown, ready, hooks, factory).await
}

type StopSignal = Shared<futures_util::future::BoxFuture<'static, ()>>;

/// `serveOn`: runs the relay on `ln` until `shutdown` completes; `ready` gets the bound address just before the
/// first accept. At shutdown the core is closed, the meter state saved a last time, and both listeners stop accepting
/// and give requests in flight [`SHUTDOWN_GRACE`]. The final save's error is the result.
pub async fn serve_on<S, R>(
    mut opts: ServeOptions,
    ln: TcpListener,
    shutdown: S,
    ready: R,
    hooks: Arc<dyn Hooks>,
    factory: &dyn RelayFactory,
) -> Result<(), Error>
where
    S: Future<Output = ()> + Send + 'static,
    R: FnOnce(SocketAddr),
{
    let log = opts.traffic_log.clone();
    let say = |line: &str| {
        if let Some(log) = &log {
            log(line);
        }
    };

    // The entitlement key store and the verifier settings (serveOn: keyStore, rs.Entitlements).
    let mut key_store = None;
    let entitlements = opts.entitlement.take().and_then(|e| {
        if e.keys.is_empty() && e.keys_file.is_none() {
            return None;
        }
        let store = EntitlementKeyStore::new(
            &e.key_flags,
            e.keys_file.clone(),
            e.keys,
            e.keys_digest,
            log.clone(),
        );
        key_store = Some(Arc::clone(&store));
        Some(EntitlementVerifierSettings {
            keys: store,
            issuer: e.issuer,
            expected_audience: e.audience,
            expected_room: e.room,
        })
    });
    if entitlements.is_some() {
        say(if opts.config.policy.require_entitlement {
            "goat2-pen relay: entitlement mode enforce (--require-entitlement)"
        } else {
            "goat2-pen relay: entitlement mode observe (--allow-anonymous-uplink)"
        });
    }

    let getenv: Getenv = opts
        .getenv
        .clone()
        .unwrap_or_else(|| Arc::new(|k: &str| std::env::var(k).unwrap_or_default()));
    let push =
        push_from_env(&getenv, log.as_ref()).map_err(|e| Error::Config(format!("push: {e}")))?;
    if push.is_some() && entitlements.is_none() {
        say(
            "goat2-pen relay: push needs entitlement keys; without them every /v1/push request is refused",
        );
    }
    // Go's `defer push.Close()`: the push service is closed however serving ends.
    let result = run_relay(
        opts,
        ln,
        shutdown,
        ready,
        hooks,
        factory,
        entitlements,
        key_store,
        push.clone(),
    )
    .await;
    if let Some(p) = push {
        let _ = p.close().await;
    }
    result
}

/// The rest of `serveOn`, once the push service exists.
#[allow(
    clippy::too_many_arguments,
    reason = "serveOn's state, handed on once the push service exists"
)]
async fn run_relay<S, R>(
    mut opts: ServeOptions,
    ln: TcpListener,
    shutdown: S,
    ready: R,
    hooks: Arc<dyn Hooks>,
    factory: &dyn RelayFactory,
    entitlements: Option<EntitlementVerifierSettings>,
    key_store: Option<Arc<EntitlementKeyStore>>,
    push: Option<Arc<PushService>>,
) -> Result<(), Error>
where
    S: Future<Output = ()> + Send + 'static,
    R: FnOnce(SocketAddr),
{
    let log = opts.traffic_log.clone();

    if !opts.admin_listen.is_empty() {
        opts.config.serve.disable_public_admin = true;
    }
    let metering = opts.config.accounting.meter.metering();
    let memory = opts
        .memory
        .clone()
        .unwrap_or_else(|| Arc::new(CgroupMemoryPressure::system()));
    let built = factory.build(RelayParts {
        config: opts.config.clone(),
        hooks,
        entitlements,
        push,
        traffic_log: log.clone(),
        traffic_writer: opts.traffic_writer.clone(),
        memory,
    })?;
    let keeper = Arc::new(MeterKeeper::start(
        opts.meter_state.as_deref(),
        metering,
        built.meter.clone(),
        log.as_ref(),
    )?);

    let read_timeout = if opts.read_timeout.is_zero() {
        DEFAULT_READ_TIMEOUT
    } else {
        opts.read_timeout
    };
    let admin_ln = if opts.admin_listen.is_empty() {
        None
    } else {
        Some(listen(&opts.admin_listen).await.map_err(|e| {
            let shown = e.to_string();
            Error::Config(format!("--admin-listen {}: {shown}", opts.admin_listen))
        })?)
    };

    let mut cert_resolvers = Vec::new();
    let webhook = match (&opts.config.webhook_ingress, built.webhooks) {
        (Some(config), Some(listener)) => {
            let ln = listen(&config.listen)
                .await
                .map_err(|e| Error::Config(format!("--webhook-listen {}: {e}", config.listen)))?;
            let tls = match &config.tls {
                None => None,
                Some((cert, key)) => {
                    let (cfg, resolver) = reloading_server_config(cert, key, log.clone())?;
                    cert_resolvers.push(resolver);
                    Some(TlsAcceptor::from(cfg))
                }
            };
            Some((ln, tls, listener))
        }
        _ => None,
    };

    let mut acme = None;
    let tls = match &opts.tls {
        TlsMode::Plain => None,
        TlsMode::Files { cert, key } => {
            let (cfg, resolver) = reloading_server_config(cert, key, log.clone())?;
            cert_resolvers.push(resolver);
            Some(TlsAcceptor::from(cfg))
        }
        TlsMode::Autocert { host, cache_dir } => {
            prepare_cache(cache_dir)?;
            let m = AutocertManager::new(host, cache_dir, log.clone())?;
            let cfg = m.server_config();
            acme = Some(m);
            Some(TlsAcceptor::from(cfg))
        }
    };

    // From here on the relay runs; everything below stops when `stop` fires.
    let (stop_tx, stop_rx) = watch::channel(false);
    let stop: StopSignal = {
        let mut rx = stop_rx.clone();
        async move {
            let _ = rx.wait_for(|s| *s).await;
        }
        .boxed()
        .shared()
    };
    let mut tasks = JoinSet::new();
    if let Some(store) = &key_store {
        store.watch(opts.key_reload_every, stop.clone());
    }
    for resolver in &cert_resolvers {
        resolver.watch(opts.key_reload_every, stop.clone());
    }
    if let Some(m) = acme {
        let stop = stop.clone();
        tasks.spawn(async move {
            tokio::select! {
                () = m.run() => {}
                () = stop => {}
            }
        });
    }
    if let Some(admin_ln) = admin_ln {
        if let (Some(ready), Ok(addr)) = (opts.admin_ready.take(), admin_ln.local_addr()) {
            ready(addr);
        }
        let settings = ConnSettings {
            listener: Listener::Admin,
            tls: None,
            read_timeout,
            write_timeout: None,
        };
        let relay = Arc::clone(&built.service);
        let rx = stop_rx.clone();
        // Go ignores the admin server's own Serve error (`_ = adminSrv.Serve(adminLn)`).
        tasks.spawn(async move {
            let _ = accept_loop(admin_ln, settings, relay, None, rx).await;
        });
    }
    if let Some((ln, tls, listener)) = webhook {
        if let (Some(ready), Ok(addr)) = (opts.webhook_ready.take(), ln.local_addr()) {
            ready(addr);
        }
        let settings = ConnSettings {
            listener: Listener::Public,
            tls,
            read_timeout,
            // Reading a body and waiting for the Hub are bounded by the ingress itself.
            write_timeout: Some(WRITE_TIMEOUT + MAX_STORE_DEADLINE),
        };
        let rx = stop_rx.clone();
        let log = log.clone();
        tasks.spawn(async move {
            let served =
                accept_loop(ln, settings, listener.service, Some(listener.admission), rx).await;
            if let (Err(e), Some(log)) = (served, &log) {
                log(&format!(
                    "goat2-pen relay: the webhook listener stopped: {e}"
                ));
            }
        });
    }
    if keeper.keeps_state() {
        let every = if opts.meter_save_every.is_zero() {
            DEFAULT_METER_SAVE_EVERY
        } else {
            opts.meter_save_every
        };
        let keeper = Arc::clone(&keeper);
        let log = log.clone();
        let stop = stop.clone();
        tasks.spawn(async move {
            let mut tick = tokio::time::interval_at(tokio::time::Instant::now() + every, every);
            tokio::pin!(stop);
            loop {
                tokio::select! {
                    () = &mut stop => return,
                    _ = tick.tick() => {
                        let k = Arc::clone(&keeper);
                        let saved = tokio::task::spawn_blocking(move || k.save(false)).await;
                        if let (Ok(Err(e)), Some(log)) = (saved, &log) {
                            log(&format!(
                                "goat2-pen relay: meter state not saved (kept in memory, tried again in {}): {}",
                                go_duration(every),
                                go_errno_text(&e)
                            ));
                        }
                    }
                }
            }
        });
    }
    if let Ok(addr) = ln.local_addr() {
        ready(addr);
    }
    let settings = ConnSettings {
        listener: Listener::Public,
        tls,
        read_timeout,
        write_timeout: Some(WRITE_TIMEOUT),
    };
    let mut public = tokio::spawn(accept_loop(
        ln,
        settings,
        Arc::clone(&built.service),
        Some(Arc::clone(&built.admission)),
        stop_rx.clone(),
    ));

    // Serve failing for any reason also ends the relay, so the shutdown below always runs (relaycmd.go:567-569).
    let serve_error = tokio::select! {
        () = shutdown => None,
        ended = &mut public => Some(match ended {
            Ok(Err(e)) => e,
            Ok(Ok(())) => "the public listener stopped".to_owned(),
            Err(e) => format!("the public listener failed: {e}"),
        }),
    };

    // Go: rs.Close(), the final save, then Shutdown of both servers bounded by one 5 s context.
    let grace = tokio::time::Instant::now()
        + if opts.shutdown_grace.is_zero() {
            SHUTDOWN_GRACE
        } else {
            opts.shutdown_grace
        };
    let _ = stop_tx.send(true);
    built.service.close().await;
    let k = Arc::clone(&keeper);
    let saved = tokio::task::spawn_blocking(move || k.save(true))
        .await
        .unwrap_or_else(|e| Err(std::io::Error::other(e.to_string())));
    // The public loop is awaited at most once to its end: `public_done` records whether that happened.
    let mut public_done = serve_error.is_some();
    if !public_done && tokio::time::timeout_at(grace, &mut public).await.is_ok() {
        public_done = true;
    }
    let tasks_done =
        tokio::time::timeout_at(grace, async { while tasks.join_next().await.is_some() {} })
            .await
            .is_ok();
    // Past the grace period every connection still open is dropped: aborting an accept loop drops the connection
    // tasks it owns.
    if !public_done {
        public.abort();
        let _ = public.await;
    }
    if !tasks_done {
        tasks.abort_all();
        while tasks.join_next().await.is_some() {}
    }
    let saved =
        saved.map_err(|e| format!("meter state not saved at shutdown: {}", go_errno_text(&e)));
    // Go: errors.Join(serveErr, saveErr), one per line.
    match (serve_error, saved) {
        (None, Ok(())) => Ok(()),
        (Some(e), Ok(())) | (None, Err(e)) => Err(Error::Config(e)),
        (Some(a), Err(b)) => Err(Error::Config(format!("{a}\n{b}"))),
    }
}

/// Whether an accept error is one Go's `Serve` retries (a `Temporary` error: a connection that went away before it
/// was accepted, or a lack of descriptors, buffers or memory) rather than one that ends serving.
fn temporary_accept_error(e: &std::io::Error) -> bool {
    use std::io::ErrorKind::*;
    if matches!(
        e.kind(),
        ConnectionAborted | ConnectionReset | Interrupted | WouldBlock | TimedOut | OutOfMemory
    ) {
        return true;
    }
    // EMFILE, ENFILE and ENOMEM everywhere; ENOBUFS on Linux (105) and macOS (55); WSAEMFILE and WSAENOBUFS.
    matches!(
        e.raw_os_error(),
        Some(12 | 23 | 24 | 105 | 55 | 10024 | 10055)
    )
}

/// Accepts until `stop` turns true, serving each connection on its own task; then waits for them (the caller
/// bounds the wait, and aborting this task drops them). With `admission` (the public listener) each connection must
/// be admitted first; one past a cap is closed at once, and an admitted one holds its place until its stream is
/// dropped. Temporary accept errors are retried after a pause that grows to 1 s, as Go's `Serve` does; any other
/// ends the loop with Go's `accept` error text.
async fn accept_loop(
    ln: TcpListener,
    settings: ConnSettings,
    relay: Arc<dyn RelayService>,
    admission: Option<Arc<dyn Admission>>,
    mut stop: watch::Receiver<bool>,
) -> Result<(), String> {
    let addr = ln.local_addr().map(|a| a.to_string()).unwrap_or_default();
    let mut conns = JoinSet::new();
    let mut backoff = Duration::ZERO;
    loop {
        let accepted = tokio::select! {
            r = ln.accept() => r,
            _ = stop.wait_for(|s| *s) => break,
        };
        let (stream, remote) = match accepted {
            Ok(a) => {
                backoff = Duration::ZERO;
                a
            }
            Err(e) if !temporary_accept_error(&e) => {
                drop(ln);
                return Err(format!("accept tcp {addr}: {}", go_errno_text(&e)));
            }
            Err(_) => {
                backoff = if backoff.is_zero() {
                    Duration::from_millis(5)
                } else {
                    (backoff * 2).min(Duration::from_secs(1))
                };
                tokio::select! {
                    () = tokio::time::sleep(backoff) => continue,
                    _ = stop.wait_for(|s| *s) => break,
                }
            }
        };
        let guard = match &admission {
            Some(a) => match a.admit(&stream, remote) {
                Some(g) => Some(g),
                None => continue,
            },
            None => None,
        };
        let settings = settings.clone();
        let relay = Arc::clone(&relay);
        let rx = stop.clone();
        conns.spawn(serve_conn(stream, remote, settings, relay, rx, guard));
        // Reap finished connections so the set does not grow with the relay's lifetime.
        while conns.try_join_next().is_some() {}
    }
    drop(ln);
    while conns.join_next().await.is_some() {}
    Ok(())
}

/// Go's `time.Duration.String` for the whole-millisecond durations the relay prints (`1m0s`, `2s`, `1h0m0s`,
/// `250ms`).
pub fn go_duration(d: Duration) -> String {
    let ms = d.as_millis();
    if ms == 0 {
        return "0s".to_owned();
    }
    if ms < 1000 {
        return format!("{ms}ms");
    }
    let (h, rest) = (ms / 3_600_000, ms % 3_600_000);
    let (m, rest) = (rest / 60_000, rest % 60_000);
    let (s, frac) = (rest / 1000, rest % 1000);
    let secs = if frac == 0 {
        format!("{s}s")
    } else {
        let f = format!("{frac:03}");
        format!("{s}.{}s", f.trim_end_matches('0'))
    };
    if h > 0 {
        format!("{h}h{m}m{secs}")
    } else if m > 0 {
        format!("{m}m{secs}")
    } else {
        secs
    }
}

#[cfg(test)]
mod tests;
