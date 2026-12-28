//! `relay serve`: run a relay on this machine. The flags are parsed and checked as Go's `parseServe` does (same
//! flags, defaults, order of checks and messages); the relay is then served by `goat2_pen_relay::serve` backed by
//! [`goat2_pen_relay::CoreRelayFactory`]. The verb never opens the home.
//!
//! Owner: lane P3-D (serve and extensions), wired to the concrete core in P3-INT. Ports: the command half of
//! `pen/internal/cli/relaycmd.go:186-759,826-932` (`serveConfig`, `parseServe`, `runRelayServe`; `loopbackHost` and
//! `parseTrafficNodes` are in `goat2_pen_relay::serve::flags`) and the flag checks of `relaycmd_security.go` (also
//! there).

use std::future::Future;
use std::io::Write;
use std::net::IpAddr;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;

use goat2_pen_proto::control::goquote::go_quote;
use goat2_pen_proto::identity::valid_node_id;
use goat2_pen_proto::wire::relay_origin;
use goat2_pen_relay::accounting::{DEFAULT_CONTROL_BURST, DEFAULT_CONTROL_RATE, Meter};
use goat2_pen_relay::budget::{DEFAULT_MAX_QUEUED, DEFAULT_MAX_QUEUED_PER_SOURCE};
use goat2_pen_relay::contract::{ACTIVE_MAX, PENDING_MAX};
use goat2_pen_relay::policy::Token;
use goat2_pen_relay::serve::flags::{
    WebhookFlags, loopback_host, parse_quota_flags, parse_traffic_nodes, parse_trust_proxy_cidrs,
    parse_webhook_flags, parse_ws_ticket_allowed_origins, split_host_port, valid_room_id,
    validate_admin_config,
};
use goat2_pen_relay::serve::keys::read_entitlement_keys;
use goat2_pen_relay::serve::push_env::Getenv;
use goat2_pen_relay::serve::server::{
    EntitlementOptions, RelayFactory, ServeOptions, TlsMode, serve,
};
use goat2_pen_relay::serve::{LogSink, TrafficWriter};
use goat2_pen_relay::transport::{
    DEFAULT_MAX_PER_IP, DEFAULT_MAX_SOCKETS, DEFAULT_MAX_UNAUTH_PER_NODE,
};
use goat2_pen_relay::webhook_ingress::OfflineConfig;
use goat2_pen_relay::{Config, CoreRelayFactory, NoHooks};

use super::Io;

use super::goflag::{FlagSet, Parse};

static CORE_FACTORY: CoreRelayFactory = CoreRelayFactory;

/// The concrete relay core `relay serve` runs.
fn relay_core() -> &'static dyn RelayFactory {
    &CORE_FACTORY
}

/// What `run_with` needs besides the arguments; the production values come from [`run`].
pub(super) struct ServeEnv<'a> {
    pub core: &'a dyn RelayFactory,
    /// Ends the relay (Go's `signal.NotifyContext(os.Interrupt, syscall.SIGTERM)`); made inside the runtime.
    pub shutdown: Box<dyn FnOnce() -> Pin<Box<dyn Future<Output = ()> + Send>> + Send>,
    /// The operator log (stderr).
    pub log: LogSink,
    /// Optional fallible JSONL writer for traffic summaries (stderr under `relay serve`).
    pub traffic_writer: Option<TrafficWriter>,
    /// The push settings' environment; the process's when `None`.
    pub getenv: Option<Getenv>,
}

pub(super) fn run(args: &[String], io: &mut Io<'_>) -> i32 {
    let env = ServeEnv {
        core: relay_core(),
        shutdown: Box::new(stop_signals),
        log: Arc::new(|line: &str| {
            let mut e = std::io::stderr().lock();
            let _ = writeln!(e, "{line}");
        }),
        traffic_writer: Some(Arc::new(|bytes: &[u8]| {
            let mut e = std::io::stderr().lock();
            e.write_all(bytes)
        })),
        getenv: None,
    };
    run_with(args, io, env)
}

/// Registers SIGINT and SIGTERM listeners synchronously before returning the future so signals arriving
/// immediately after the `listening on` announcement are never missed.
fn stop_signals() -> Pin<Box<dyn Future<Output = ()> + Send>> {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let sigint = signal(SignalKind::interrupt()).ok();
        let sigterm = signal(SignalKind::terminate()).ok();
        Box::pin(async move {
            match (sigint, sigterm) {
                (Some(mut int), Some(mut term)) => {
                    tokio::select! {
                        _ = int.recv() => {}
                        _ = term.recv() => {}
                    }
                }
                (None, Some(mut term)) => {
                    tokio::select! {
                        _ = tokio::signal::ctrl_c() => {}
                        _ = term.recv() => {}
                    }
                }
                (Some(mut int), None) => {
                    let _ = int.recv().await;
                }
                (None, None) => {
                    let _ = tokio::signal::ctrl_c().await;
                }
            }
        })
    }
    #[cfg(not(unix))]
    {
        Box::pin(async {
            let _ = tokio::signal::ctrl_c().await;
        })
    }
}

/// `runRelayServe`.
pub(super) fn run_with(args: &[String], io: &mut Io<'_>, env: ServeEnv<'_>) -> i32 {
    let mut opts = match parse_serve(args, io.err) {
        Ok(opts) => opts,
        Err(Failure::Help) => return 0,
        Err(Failure::Bad(e)) => return io.fail(e),
    };
    let core = env.core;
    opts.traffic_log = Some(env.log);
    opts.traffic_writer = env.traffic_writer;
    opts.getenv = env.getenv;
    let mode = opts.mode();
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => return io.fail(e),
    };
    let out = &mut *io.out;
    let result = rt.block_on(async {
        let shutdown = (env.shutdown)();
        serve(
            opts,
            shutdown,
            |addr| {
                let _ = writeln!(out, "goat2-pen relay listening on {addr} ({mode})");
                let _ = out.flush();
            },
            Arc::new(NoHooks),
            core,
        )
        .await
    });
    // Connections still draining past the grace period are dropped with the runtime.
    rt.shutdown_background();
    match result {
        Ok(()) => 0,
        Err(e) => io.fail(e),
    }
}

/// Why parsing stopped.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Failure {
    /// `-h` or `-help`: the usage was printed (exit 0).
    Help,
    /// Go's error text; the flag package already printed its own line and the usage for flag syntax errors.
    Bad(String),
}

fn bad(msg: impl Into<String>) -> Failure {
    Failure::Bad(msg.into())
}

/// `parseServe`: the flags into [`ServeOptions`], checked in Go's order with Go's messages. Flag syntax errors and
/// `-h` print to `err` as Go's flag package does.
pub(super) fn parse_serve(args: &[String], err: &mut dyn Write) -> Result<ServeOptions, Failure> {
    let mut fs = FlagSet::new("goat2-pen relay serve");
    fs.string("listen", ":443", "address to listen on");
    fs.string(
        "autocert",
        "",
        "get a certificate for this host from Let's Encrypt (TLS-ALPN-01 on :443)",
    );
    fs.string("cache", "", "autocert certificate cache directory");
    fs.string("cert", "", "TLS certificate file");
    fs.string("key", "", "TLS key file");
    fs.bool(
        "plain",
        false,
        "serve without TLS (tests, or behind a TLS terminator)",
    );
    fs.string(
        "public-origin",
        "",
        "origin uplinks sign, e.g. wss://relay.example (behind a TLS terminator)",
    );
    fs.int(
        "max-sockets",
        DEFAULT_MAX_SOCKETS as i64,
        "most sockets the relay holds at once",
    );
    fs.int(
        "max-per-ip",
        DEFAULT_MAX_PER_IP as i64,
        "most sockets from one IPv4 address or IPv6 /64",
    );
    fs.int(
        "max-unauth-per-node",
        DEFAULT_MAX_UNAUTH_PER_NODE as i64,
        "most unauthenticated uplinks per node id (a newer one evicts the oldest)",
    );
    fs.int(
        "max-active-per-node",
        ACTIVE_MAX as i64,
        "most active client sessions per node",
    );
    fs.int("max-pending-per-node", PENDING_MAX as i64, "most pending client sessions per node (past it the oldest from the busiest source ends 4429)");
    fs.bool(
        "enable-v2-tunnel",
        false,
        "enable multiplexed /v2/tunnel/<nodeId> client WebSockets",
    );
    fs.bool("require-browser-workspace-claim", true, "require browserWorkspace:true entitlement claim on POST /v2/ws-ticket (fail-closed default)");
    fs.string("ws-ticket-allowed-origins", "", "comma-separated CORS origins allowed for POST /v2/ws-ticket (empty uses relayserver defaults)");
    fs.int("max-queued-mib", (DEFAULT_MAX_QUEUED >> 20) as i64, "most MiB all sockets' queued and partly read messages hold together; data past it ends its session 4408");
    fs.int("max-queued-per-source-mib", (DEFAULT_MAX_QUEUED_PER_SOURCE >> 20) as i64, "most of --max-queued-mib one IPv4 address's or IPv6 /64's sockets hold; data past it ends the session that holds it 4408");
    fs.string("traffic-nodes", "", "comma-separated node ids that get byte totals and session lines on stderr (relay-wide totals need none)");
    fs.int("metered-cap-mib", 0, "metered MiB (terminal, files, tcp) one account may relay per UTC month; past it its metered sessions close 4430 and control keeps working (0: no metering)");
    fs.int("control-rate-kib", (DEFAULT_CONTROL_RATE as i64) >> 10, "KiB per second of an account's free control allowance; control bytes past it count as metered");
    fs.int(
        "control-burst-mib",
        (DEFAULT_CONTROL_BURST as i64) >> 20,
        "MiB an account's free control allowance holds",
    );
    fs.string("meter-state", "", "file that keeps metered counts across restarts (written every minute when they changed, and at shutdown); needs --metered-cap-mib");
    fs.multi(
        "entitlement-key",
        "trusted Ed25519 entitlement public key in kid=base64url form (repeatable)",
    );
    fs.string("entitlement-keys-file", "", "file of trusted Ed25519 entitlement public keys (JSON/JWKS or kid=base64url lines; hot-reloaded on change/SIGHUP)");
    fs.string(
        "entitlement-issuer",
        "",
        "required iss claim for entitlement tokens",
    );
    fs.string(
        "entitlement-audience",
        "",
        "required aud claim for entitlement tokens",
    );
    fs.string(
        "entitlement-room",
        "",
        "optional required signed mesh ID (restricts this relay process to one mesh)",
    );
    fs.bool(
        "require-entitlement",
        false,
        "refuse uplinks, clients and tunnels without a verified relay-allowed entitlement",
    );
    fs.bool(
        "allow-anonymous-uplink",
        false,
        "observe token-less uplinks, clients and tunnels while verifying presented tokens",
    );
    fs.float(
        "quota-rate-mib",
        0.0,
        "post-auth sustained payload rate limit per account in MiB/s (0: off)",
    );
    fs.float(
        "quota-fps",
        0.0,
        "post-auth sustained frame rate limit per account in frames/s (0: off)",
    );
    fs.float(
        "quota-sessions-per-sec",
        0.0,
        "post-auth sustained session admission rate limit per account in sessions/s (0: off)",
    );
    fs.string("admin-listen", "", "dedicated admin HTTP listen address for /revocations/* and /owner-slot* (loopback default when --admin-token is set; non-loopback requires --admin-token)");
    fs.string(
        "admin-token",
        "",
        "bearer token for admin endpoints (/revocations/push, /owner-slot*)",
    );
    fs.string(
        "admin-stream-token",
        "",
        "bearer token for GET /revocations/stream (must differ from --admin-token)",
    );
    fs.string("trust-proxy-cidrs", "", "comma-separated proxy CIDRs whose X-Forwarded-For header is trusted (empty: ignore proxy headers)");
    fs.bool("trust-cf-connecting-ip", false, "honor CF-Connecting-IP header from peers matching --trust-proxy-cidrs (enable only behind Cloudflare)");
    fs.string("webhook-listen", "", "address of the public webhook listener (empty: none); it serves POST /v1/hooks/<token> and GET /healthz only and needs entitlement keys");
    fs.string(
        "webhook-host",
        "",
        "DNS name senders use for webhooks without a custom domain",
    );
    fs.string(
        "webhook-state",
        "",
        "file that keeps the webhook routes across restarts (it holds token hashes, never tokens)",
    );
    fs.int(
        "webhook-store-deadline-ms",
        5000,
        "how long a sender waits for the host to store a webhook, 2000 to 10000",
    );
    fs.string("webhook-cert", "", "TLS certificate file of the webhook listener; without one it listens on loopback only, for a TLS proxy");
    fs.string("webhook-key", "", "TLS key file of the webhook listener");
    let offline = OfflineConfig::default();
    fs.int("webhook-offline-ttl-secs", 0, "how long at most a webhook for an offline host is kept, encrypted, next to --webhook-state, up to 259200 (72 hours); 0 keeps none");
    fs.int(
        "webhook-offline-route-items",
        offline.route_items as i64,
        "most webhooks one address may have waiting for its host",
    );
    fs.int(
        "webhook-offline-route-mib",
        (offline.route_bytes >> 20) as i64,
        "most MiB one address may have waiting for its host",
    );
    fs.int(
        "webhook-offline-items",
        offline.total_items as i64,
        "most webhooks waiting for offline hosts in all; one account may use a quarter",
    );
    fs.int(
        "webhook-offline-mib",
        (offline.total_bytes >> 20) as i64,
        "most MiB waiting for offline hosts in all; one account may use a quarter",
    );
    fs.string("webhook-offline-key", "", "file of the 32-byte key that waiting webhooks are encrypted with; made when missing (default: --webhook-state with .offline-key added)");
    fs.int(
        "webhook-offline-status",
        i64::from(offline.accepted_status),
        "HTTP status a sender gets for a webhook that waits for its host, 200 or 202",
    );
    let rest = match fs.parse(args, err) {
        Parse::Ok(rest) => rest,
        Parse::Help => return Err(Failure::Help),
        Parse::Err(e) => return Err(bad(e)),
    };
    if let Some(first) = rest.first() {
        return Err(bad(format!("unexpected argument {}", q(first))));
    }

    let listen = fs.str("listen");
    let autocert_host = fs.str("autocert");
    let cache_dir = fs.str("cache");
    let cert_file = fs.str("cert");
    let key_file = fs.str("key");
    let plain = fs.flag("plain");
    let mut public_origin = fs.str("public-origin");
    let (max_sockets, max_per_ip, max_unauth) = (
        fs.num("max-sockets"),
        fs.num("max-per-ip"),
        fs.num("max-unauth-per-node"),
    );
    let (max_active, max_pending) = (
        fs.num("max-active-per-node"),
        fs.num("max-pending-per-node"),
    );
    let (max_queued_mib, max_share_mib) = (
        fs.num("max-queued-mib"),
        fs.num("max-queued-per-source-mib"),
    );
    let (cap_mib, control_rate_kib, control_burst_mib) = (
        fs.num("metered-cap-mib"),
        fs.num("control-rate-kib"),
        fs.num("control-burst-mib"),
    );
    let meter_state = fs.str("meter-state");
    let entitlement_room = fs.str("entitlement-room");
    let mut require_entitlement = fs.flag("require-entitlement");
    let allow_anonymous = fs.flag("allow-anonymous-uplink");
    let (issuer, audience) = (fs.str("entitlement-issuer"), fs.str("entitlement-audience"));
    let (admin_listen, admin_token, admin_stream_token) = (
        fs.str("admin-listen"),
        fs.str("admin-token"),
        fs.str("admin-stream-token"),
    );

    let traffic_nodes = parse_traffic_nodes(&fs.str("traffic-nodes")).map_err(bad)?;
    let key_flags = fs.multi_values("entitlement-key");
    let keys_file = fs.str("entitlement-keys-file");
    let keys_path = (!keys_file.is_empty()).then(|| PathBuf::from(&keys_file));
    let (keys, keys_digest) =
        read_entitlement_keys(&key_flags, keys_path.as_deref()).map_err(|e| bad(e.to_string()))?;
    if !entitlement_room.is_empty()
        && (!valid_room_id(&entitlement_room) || !valid_node_id(&entitlement_room))
    {
        return Err(bad("invalid --entitlement-room"));
    }
    if !entitlement_room.is_empty() && keys.is_empty() {
        return Err(bad("--entitlement-room needs trusted entitlement keys"));
    }
    if !entitlement_room.is_empty() {
        require_entitlement = true;
    }
    let origins =
        parse_ws_ticket_allowed_origins(&fs.str("ws-ticket-allowed-origins")).map_err(bad)?;
    if keys.is_empty() && (require_entitlement || allow_anonymous) {
        return Err(bad(
            "--require-entitlement and --allow-anonymous-uplink need at least one --entitlement-key or --entitlement-keys-file",
        ));
    }
    if !keys.is_empty() && require_entitlement == allow_anonymous {
        return Err(bad(
            "choose exactly one of --require-entitlement or --allow-anonymous-uplink",
        ));
    }
    if (!issuer.is_empty() || !audience.is_empty()) && keys.is_empty() {
        return Err(bad(
            "--entitlement-issuer and --entitlement-audience need at least one --entitlement-key or --entitlement-keys-file",
        ));
    }
    let quota = parse_quota_flags(
        fs.real("quota-rate-mib"),
        fs.real("quota-fps"),
        fs.real("quota-sessions-per-sec"),
    )
    .map_err(bad)?;
    let cidrs = parse_trust_proxy_cidrs(&fs.str("trust-proxy-cidrs")).map_err(bad)?;
    let admin_listen =
        validate_admin_config(&admin_listen, &admin_token, &admin_stream_token).map_err(bad)?;
    if max_sockets < 1
        || max_per_ip < 1
        || max_unauth < 1
        || max_active < 1
        || max_pending < 1
        || max_queued_mib < 1
        || max_share_mib < 1
    {
        return Err(bad(
            "--max-sockets, --max-per-ip, --max-unauth-per-node, --max-active-per-node, --max-pending-per-node, --max-queued-mib and --max-queued-per-source-mib must be at least 1",
        ));
    }
    if cap_mib < 0 || control_rate_kib < 1 || control_burst_mib < 1 {
        return Err(bad(
            "--metered-cap-mib must be at least 0, --control-rate-kib and --control-burst-mib at least 1",
        ));
    }
    // Go shifts ints, so values past 63 bits wrap as Go's do.
    let meter = Meter {
        cap: (cap_mib as u64).wrapping_shl(20),
        control_rate: control_rate_kib.wrapping_shl(10) as f64,
        control_burst: control_burst_mib.wrapping_shl(20) as f64,
    };
    if !meter_state.is_empty() && cap_mib == 0 {
        return Err(bad(
            "--meter-state keeps metered counts: it needs --metered-cap-mib",
        ));
    }
    let modes = [
        !autocert_host.is_empty(),
        !cert_file.is_empty() || !key_file.is_empty(),
        plain,
    ]
    .iter()
    .filter(|on| **on)
    .count();
    if modes != 1 {
        return Err(bad(
            "choose exactly one of --autocert <host>, --cert/--key or --plain",
        ));
    }
    if !autocert_host.is_empty() {
        if cache_dir.is_empty() {
            return Err(bad(
                "--autocert needs --cache <dir> to keep the certificate",
            ));
        }
        if autocert_host.contains([':', '/'])
            || autocert_host.parse::<IpAddr>().is_ok()
            || !autocert_host.contains('.')
        {
            return Err(bad(format!(
                "--autocert wants a DNS name such as 203-0-113-7.sslip.io, not {}",
                q(&autocert_host)
            )));
        }
        // TLS-ALPN-01 validates on port 443 only.
        if !matches!(split_host_port(&listen), Ok((_, port)) if port == "443") {
            return Err(bad("--autocert needs --listen on port 443 (TLS-ALPN-01)"));
        }
        let origin = format!("wss://{}", autocert_host.to_lowercase());
        if !public_origin.is_empty() && public_origin != origin {
            return Err(bad(format!(
                "--autocert {autocert_host} serves {origin}; --public-origin {public_origin} differs"
            )));
        }
        public_origin = origin;
    } else if !cache_dir.is_empty() {
        return Err(bad("--cache is only for --autocert"));
    }
    if cert_file.is_empty() != key_file.is_empty() {
        return Err(bad("--cert and --key go together"));
    }
    if !public_origin.is_empty()
        && relay_origin(&public_origin).ok().as_deref() != Some(public_origin.as_str())
    {
        return Err(bad(format!(
            "--public-origin must be ws://host or wss://host[:port] exactly, got {}",
            q(&public_origin)
        )));
    }
    if !cert_file.is_empty() && public_origin.is_empty() {
        return Err(bad(
            "--cert needs --public-origin wss://<host the certificate names>",
        ));
    }
    if plain && public_origin.is_empty() {
        let on_loopback = matches!(split_host_port(&listen), Ok((host, _)) if loopback_host(&host));
        if !on_loopback {
            return Err(bad(
                "--plain without --public-origin listens on loopback only (e.g. --listen 127.0.0.1:8080)",
            ));
        }
    }

    let tls = if !autocert_host.is_empty() {
        TlsMode::Autocert {
            host: autocert_host,
            cache_dir: PathBuf::from(cache_dir),
        }
    } else if !cert_file.is_empty() {
        TlsMode::Files {
            cert: PathBuf::from(cert_file),
            key: PathBuf::from(key_file),
        }
    } else {
        TlsMode::Plain
    };
    let mut webhook_ingress = parse_webhook_flags(
        WebhookFlags {
            listen: fs.str("webhook-listen"),
            host: fs.str("webhook-host"),
            state: fs.str("webhook-state"),
            store_deadline_ms: fs.num("webhook-store-deadline-ms"),
            cert: fs.str("webhook-cert"),
            key: fs.str("webhook-key"),
        },
        !keys.is_empty() || keys_path.is_some(),
    )
    .map_err(bad)?;
    let offline = offline_config(&fs)?;
    match &mut webhook_ingress {
        Some(webhooks) => webhooks.offline = offline,
        None if offline != OfflineConfig::default() => {
            return Err(bad("the --webhook-offline flags need --webhook-listen"));
        }
        None => {}
    }
    let mut config = Config {
        webhook_ingress,
        ..Config::default()
    };
    config.transport.public_origin = public_origin;
    config.transport.max_sockets = max_sockets as usize;
    config.transport.max_per_ip = max_per_ip as usize;
    config.transport.max_unauth_per_node = max_unauth as usize;
    config.room.max_active_per_node = max_active as usize;
    config.room.max_pending_per_node = max_pending as usize;
    config.budget.max_queued = (max_queued_mib as usize).wrapping_shl(20);
    config.budget.max_queued_per_source = (max_share_mib as usize).wrapping_shl(20);
    config.tunnel.enable_v2 = fs.flag("enable-v2-tunnel");
    config.policy.require_entitlement = require_entitlement;
    config.policy.require_browser_workspace_claim = fs.flag("require-browser-workspace-claim");
    config.policy.ws_ticket_allowed_origins = origins;
    // Go hands the flag values over untrimmed; validate_admin_config trimmed only to check them.
    config.policy.revocation_admin_token = Token::new(admin_token);
    config.policy.revocation_stream_token = Token::new(admin_stream_token);
    config.policy.trust_proxy_cidrs = cidrs;
    config.policy.trust_cf_connecting_ip = fs.flag("trust-cf-connecting-ip");
    config.accounting.meter = meter;
    config.accounting.quota = quota;
    config.accounting.traffic_nodes = traffic_nodes;

    let mut opts = ServeOptions::new(listen, tls);
    opts.config = config;
    opts.meter_state = (!meter_state.is_empty()).then(|| PathBuf::from(meter_state));
    opts.admin_listen = admin_listen;
    opts.entitlement = (!keys.is_empty() || keys_path.is_some()).then_some(EntitlementOptions {
        keys,
        keys_digest,
        key_flags,
        keys_file: keys_path,
        issuer,
        audience,
        room: entitlement_room,
    });
    Ok(opts)
}

/// The `--webhook-offline-*` flags.
fn offline_config(fs: &FlagSet) -> Result<OfflineConfig, Failure> {
    // A negative or huge value ends up outside what validate accepts.
    let count = |name: &str| usize::try_from(fs.num(name)).unwrap_or(0);
    let mib = |name: &str| {
        let bytes = u64::try_from(fs.num(name))
            .ok()
            .and_then(|n| n.checked_mul(1 << 20));
        bytes.unwrap_or(0)
    };
    let key_file = fs.str("webhook-offline-key");
    let config = OfflineConfig {
        max_ttl_secs: u32::try_from(fs.num("webhook-offline-ttl-secs")).unwrap_or(u32::MAX),
        route_items: count("webhook-offline-route-items"),
        route_bytes: mib("webhook-offline-route-mib"),
        total_items: count("webhook-offline-items"),
        total_bytes: mib("webhook-offline-mib"),
        key_file: (!key_file.is_empty()).then(|| PathBuf::from(key_file)),
        accepted_status: u16::try_from(fs.num("webhook-offline-status")).unwrap_or(0),
    };
    config
        .validate()
        .map_err(|e| bad(format!("--webhook-offline flags: {e}")))?;
    Ok(config)
}

fn q(s: &str) -> String {
    go_quote(s.as_bytes())
}

#[cfg(test)]
mod tests;
