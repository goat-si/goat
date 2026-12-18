//! `up`: start this node. Before Phase 4 only `up --foreground` runs (D6): goat2-pen-rust installs and rewrites no
//! OS service, so any other `up` (and `--spawn-daemon`, `--supervise`) exits 2.
//!
//! `up --foreground` runs Go's start in Go's order: the other channel's default folder is refused before the home is
//! opened (before any lock, write or socket). The node honours account and deletion state (D7a lifted: the account
//! lane P2-G and the clients lane P2-H are installed), so a signed-in or bound home starts as it does under Go. Then the
//! left marker, the identity, config.json (`--relay`, `--name`, `--default-relays`),
//! `CheckConfig`, a new mesh when there is none (`--owner`), the saved `pq-require` marker (`--require-pq` writes
//! it; an explicit `GOAT2_PEN_PQ` wins over it), and the daemon until `stop`, `impl.yield`, SIGINT or SIGTERM. A
//! start refused for the left marker or config.json exits 0 under a service manager (`--service`), as Go.
//!
//! The daemon runs every node lane (P2-B membership, P2-C relay links, P2-D sessions, P2-E services, P2-F discovery,
//! P2-G accounts, P2-H phones and browsers, P2-I dashboard and host keys), connected by
//! `goat2_pen_node::wiring::NodeLanes`, with Go's `daemonOptions` (`pen/internal/cli/common.go:153-196`): relay recovery
//! follows `GOAT2_PEN_RELAY_RECOVERY`, the signed direct addresses `GOAT2_PEN_DIRECT_ADDRS`, the host keys
//! `GOAT2_PEN_HOSTKEYS` and `GOAT2_PEN_SSH_USER`, `known_hosts` `GOAT2_PEN_SSH_DIR`, the push revocation of devices
//! `GOAT2_PEN_PUSH_URL`, and the ssh config is kept current on every view (`OnView`).
//!
//! Owner: lane P2-A (runtime + control). Ports: `pen/internal/cli/up.go`, `startconfig.go`, `proc_unix.go`,
//! `proc_windows.go` (the ready descriptor).

use std::sync::Arc;

use goat2_pen_node::account::{PushRevoker, new_http_push_revoker};
use goat2_pen_node::dashboard::{DashboardOptions, SshEnv};
use goat2_pen_node::runtime::direct::DirectRequest;
use goat2_pen_node::wiring::{NodeLanes, NodeOptions};
use goat2_pen_node::{Daemon, DaemonError, Options, channel_preflight};
use goat2_pen_proto::mesh::{owner, record};
use goat2_pen_proto::pq;
use goat2_pen_proto::tokens::invite::valid_relay_list;
use goat2_pen_proto::wire::compiled_relays;
use goat2_pen_store::Home;
use goat2_pen_store::config::Config;
use goat2_pen_store::dirs::{self, LEFT_MARKER};
use goat2_pen_store::mesh_file::MeshFile;

use super::Invocation;
use super::common::{Flags, default_name, env_bool, fail, tag, valid_name};
use crate::pq_flag::quote;

fn flags() -> Flags {
    Flags::new("up")
        .multi("relay", "relay URL (https://...); repeat for several relays")
        .string("name", "", "this node's name")
        .string("owner", "", "mesh owner name (only when initializing a new mesh)")
        .bool("foreground", false, "run the daemon in this process")
        .bool("service", false, "internal: for the systemd and launchd service and the Windows task's daemon; a start it refuses exits 0, so the caller cannot tell it failed")
        .bool("no-service", false, "never install a service (systemd, launchd or a Windows logon task)")
        .bool("spawn-daemon", false, "internal: start the daemon detached, print its pid and exit")
        .bool("supervise", false, "internal: the Windows logon task's action; runs the daemon and restarts it after a crash")
        .bool("zero-relay-anonymous", true, "open zero relay uplinks while anonymous (until signed in)")
        .bool("default-relays", false, "when config.json has no relay and none was removed on purpose (goat2-pen relay rm), use this build's relays (also GOAT2_PEN_DEFAULT_RELAYS=1)")
}

const NO_SERVICE: &str =
    "pen: goat2-pen-rust installs no OS service before Phase 4; use up --foreground";

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    if !inv.args.iter().any(|a| a == "--foreground") {
        eprintln!("{NO_SERVICE}");
        return 2;
    }
    let mut f = flags();
    if f.parse(inv.args).is_err() {
        return 2;
    }
    if !f.get_bool("foreground") || f.get_bool("spawn-daemon") || f.get_bool("supervise") {
        eprintln!("{NO_SERVICE}");
        return 2;
    }
    let ch = tag(inv.channel);
    let env = |name: &str| format!("{}{name}", inv.channel.prefix());
    let default_relays = if f.passed("default-relays") {
        f.get_bool("default-relays")
    } else {
        env_bool(false, &[env("DEFAULT_RELAYS")])
    };
    let owner_name = f.get_str("owner");
    let owner_set = f.passed("owner");
    if owner_set && !owner::valid_owner_name(&owner_name) {
        return fail(format!(
            "invalid --owner {}: must be 1 to 64 characters, non-empty, and contain no control characters",
            quote(&owner_name)
        ));
    }
    // On the folder alone, before the home is opened, locked or written.
    let dir = match dirs::dir(ch) {
        Ok(d) => d,
        Err(e) => return fail(e),
    };
    if let Err(e) = channel_preflight(ch, &dir) {
        return fail(e);
    }
    let home = match Home::open_dir(ch, &dir) {
        Ok(h) => h,
        Err(e) => return fail(e),
    };
    if owner_set {
        match MeshFile::load(&home) {
            Ok(Some(_)) => return fail("--owner can only be used when initializing a new mesh"),
            Ok(None) => {}
            Err(e) => return fail(e),
        }
    }
    let as_service = f.get_bool("service") || started_by_service(inv);
    let mut zero_relay = f.get_bool("zero-relay-anonymous");
    if as_service && !f.passed("zero-relay-anonymous") {
        zero_relay = service_zero_relay(&home, zero_relay);
    }
    let refused = |e: &dyn std::fmt::Display| {
        if as_service {
            eprintln!("pen: {e}");
            0
        } else {
            fail(e)
        }
    };
    match home.has(LEFT_MARKER) {
        Ok(true) => {
            return refused(
                &"this node left its mesh; run goat2-pen up or goat2-pen join to start again",
            );
        }
        Ok(false) => {}
        Err(e) => return fail(e),
    }
    let id = match home.ensure_identity_clearing("") {
        Ok((id, _)) => id,
        Err(e) => return fail(e),
    };
    let cfg = match start_config(
        &home,
        &f.get_multi("relay"),
        &f.get_str("name"),
        default_relays,
    ) {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    if let Err(e) = goat2_pen_node::runtime::check_config(&cfg) {
        return refused(&e);
    }
    let now = chrono::Utc::now().timestamp_millis();
    match MeshFile::load(&home) {
        Ok(Some(_)) if owner_set => {
            return fail("--owner can only be used when initializing a new mesh");
        }
        Ok(Some(_)) => {}
        Ok(None) => {
            let founded = if owner_set {
                MeshFile::found_with_owner(&home, &id, &cfg.name, &owner_name, "", "", now)
            } else {
                MeshFile::found(&home, record::EPOCH_SHARED, &id, &cfg.name, now)
            };
            if let Err(e) = founded {
                return fail(e);
            }
        }
        Err(e) => return fail(e),
    }
    if inv.require_pq
        && let Err(e) = home.save_pq_require()
    {
        return fail(e);
    }
    let pq_env = std::env::var_os(pq::env_name(ch)).map(|v| v.to_string_lossy().into_owned());
    let marker = home.read_bytes(pq::MARKER_FILE).ok().flatten();
    let policy = pq::up_policy(
        pq_env.as_deref().map(str::as_bytes),
        inv.require_pq,
        marker.as_deref(),
    );
    if inv.require_pq {
        eprintln!("{}", pq::REQUIRE_NOTE);
    }
    let mut opts = Options::new(home);
    opts.log = Arc::new(|m: &str| {
        eprintln!("{} {m}", chrono::Local::now().format("%Y/%m/%d %H:%M:%S"));
    });
    opts.zero_relay_anonymous = zero_relay;
    opts.strict_relay_entitlement = env_bool(false, &[env("STRICT_RELAY_ENTITLEMENT")]);
    opts.honour_accounts = true;
    opts.pq_mode = policy.mode;
    opts.direct = DirectRequest::from_env(&std::env::var(env("DIRECT")).unwrap_or_default(), ch);
    if let Some(mut ready) = ready_file(&env("READY_FD")) {
        opts.ready = Some(Box::new(move || {
            let _ = std::io::Write::write_all(&mut ready, b"ready\n");
        }));
    }
    let mut node = NodeOptions::new(ch, env_bool(true, &[env("RELAY_RECOVERY")]));
    node.dashboard = match DashboardOptions::from_env(ch) {
        Ok(d) => d,
        Err(e) => return fail(e),
    };
    match SshEnv::from_env(ch) {
        Ok(ssh) => node.dashboard = node.dashboard.ssh_config(ssh),
        // Go's OnView has no such case; a folder name this build refuses to write to keeps the refresh off
        Err(e) => eprintln!("pen: the ssh config is not kept current: {e}"),
    }
    node.account.local.on_push_revoke =
        push_revoker(&std::env::var(env("PUSH_URL")).unwrap_or_default(), id);
    run_foreground(opts, node)
}

/// `GOAT2_PEN_PUSH_URL` wires the signed push revocation of devices on delete, logout and revoke
/// (`pen/internal/cli/common.go:178-186`): a URL the revoker refuses still installs one, which answers its error.
fn push_revoker(url: &str, id: goat2_pen_proto::identity::PenIdentity) -> Option<PushRevoker> {
    let url = url.trim();
    if url.is_empty() {
        return None;
    }
    Some(
        new_http_push_revoker(url, Some(id), None).unwrap_or_else(|e| {
            PushRevoker(Arc::new(move |_, _, _| {
                let e = e.clone();
                Box::pin(async move { Err(e) })
            }))
        }),
    )
}

fn run_foreground(opts: Options, node: NodeOptions) -> i32 {
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(e) => return fail(e),
    };
    let mut daemon = match Daemon::new(opts) {
        Ok(d) => d,
        Err(e) => return fail(e),
    };
    // Every lane of the node (P2-B to P2-F), connected; built inside the runtime, which their network setup needs.
    let lanes = {
        let _rt = rt.enter();
        NodeLanes::new(node)
    };
    if let Err(e) = lanes.install(&mut daemon) {
        return fail(e);
    }
    match rt.block_on(daemon.run(stop_signals())) {
        Ok(_) => 0,
        Err(DaemonError::Config(e)) => fail(e),
        Err(e) => fail(e),
    }
}

/// SIGINT or SIGTERM (Ctrl-C on Windows); a platform without them never resolves.
async fn stop_signals() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let mut term = signal(SignalKind::terminate()).ok();
        let terminated = async {
            match term.as_mut() {
                Some(t) => {
                    t.recv().await;
                }
                None => std::future::pending::<()>().await,
            }
        };
        tokio::select! {
            r = tokio::signal::ctrl_c() => if r.is_err() { std::future::pending::<()>().await },
            () = terminated => {}
        }
    }
    #[cfg(not(unix))]
    {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

/// `readyFile`: the ready pipe a starting `up` handed down (a descriptor number, or a handle value on Windows).
fn ready_file(var: &str) -> Option<std::fs::File> {
    let n: u64 = std::env::var(var).ok()?.parse().ok()?;
    #[cfg(unix)]
    {
        use std::os::fd::FromRawFd as _;
        let fd = i32::try_from(n).ok()?;
        // SAFETY: the parent passed this descriptor for this process to own (Go's os.NewFile of the same number).
        Some(unsafe { std::fs::File::from_raw_fd(fd) })
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::FromRawHandle as _;
        let h = usize::try_from(n).ok()?;
        // SAFETY: the parent made this handle inheritable for this process to own (Go's os.NewFile of the same value).
        Some(unsafe { std::fs::File::from_raw_handle(h as *mut std::ffi::c_void) })
    }
}

/// `startedByService`: systemd (`SYSTEMD_EXEC_PID` is this pid) or launchd (`XPC_SERVICE_NAME` is the job label).
fn started_by_service(inv: &Invocation<'_>) -> bool {
    let label = match inv.channel {
        crate::channel::Channel::Release => "si.goat.goat2.pen",
        crate::channel::Channel::Dev => "si.goat.goat2.dev.pen",
    };
    std::env::var("SYSTEMD_EXEC_PID").ok() == Some(std::process::id().to_string())
        || std::env::var("XPC_SERVICE_NAME").ok().as_deref() == Some(label)
}

/// `serviceZeroRelay`: the setting saved when the service was installed.
fn service_zero_relay(home: &Home, fallback: bool) -> bool {
    let Ok(Some(b)) = home.read_bytes("zero-relay-anonymous") else {
        return fallback;
    };
    match String::from_utf8_lossy(&b).trim() {
        "1" | "t" | "T" | "TRUE" | "true" | "True" => true,
        "0" | "f" | "F" | "FALSE" | "false" | "False" => false,
        _ => fallback,
    }
}

/// `startConfig`: `--relay` (when given) and `--name` applied to config.json in one change under the state lock.
fn start_config(
    home: &Home,
    relays: &[String],
    name: &str,
    default_relays: bool,
) -> Result<Config, String> {
    let list: Vec<String> = relays
        .iter()
        .map(|u| u.trim_end_matches('/').to_owned())
        .collect();
    if !list.is_empty() {
        valid_relay_list(&list).map_err(|e| e.to_string())?;
    }
    let mut bad = None;
    let mut out = Config::default();
    home.update_config(|c| {
        let mut next = c.clone();
        if !list.is_empty() {
            next.set_relays(&list);
        } else if default_relays && next.relay_list().is_empty() && !next.relays_off {
            next.set_relays(&compiled_relays(home.channel()));
        }
        if !name.is_empty() {
            next.name = name.to_owned();
        }
        if next.name.is_empty() {
            next.name = default_name();
        }
        if valid_name(&next.name) {
            *c = next;
        } else {
            bad = Some(format!(
                "invalid name {} (1-32 of a-z 0-9 - _ ., starting with a letter or digit)",
                quote(&next.name)
            ));
        }
        out = c.clone();
    })
    .map_err(|e| e.to_string())?;
    bad.map_or(Ok(out), Err)
}
