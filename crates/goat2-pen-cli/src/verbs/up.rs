//! Run the node in the foreground or start a service or detached daemon for `up`, `join` and `login`.
//! Reject the other channel's default home before opening state. Explicit `GOAT2_PEN_PQ` wins
//! over the saved `pq-require` marker. Service refusals for leave or config exit 0 to prevent restarts.

use std::io::Write;
use std::sync::Arc;

use goat2_pen_node::account::{PushRevoker, new_http_push_revoker};
use goat2_pen_node::dashboard::{DashboardOptions, SshEnv};
use goat2_pen_node::runtime::direct::DirectRequest;
use goat2_pen_node::wiring::{NodeLanes, NodeOptions};
use goat2_pen_node::{Daemon, DaemonError, Options, channel_preflight};
use goat2_pen_proto::identity::PenIdentity;
use goat2_pen_proto::mesh::{owner, record};
use goat2_pen_proto::pq;
use goat2_pen_proto::tokens::invite::valid_relay_list;
use goat2_pen_proto::wire::compiled_relays;
use goat2_pen_store::Home;
use goat2_pen_store::config::Config;
use goat2_pen_store::dirs::{self, DOWN_MARKER, LEFT_MARKER};
use goat2_pen_store::mesh_file::MeshFile;

use serde_json::{Value, json};

use super::Invocation;
use super::common::{Flags, default_name, env_bool, fail, tag, valid_name};
use super::os_service::{self as svc, Answer, Mode, Sys as _};
use super::revoke::{CallError, call, str_of};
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

const OP_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

pub(super) fn run(inv: &Invocation<'_>) -> i32 {
    let mut f = flags();
    if f.parse(inv.args).is_err() {
        return 2;
    }
    let foreground = f.get_bool("foreground");
    let supervise = f.get_bool("supervise");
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
    let as_service = f.get_bool("service") || supervise || started_by_service(inv);
    let mut zero_relay = f.get_bool("zero-relay-anonymous");
    // service managers restart the process without the original command line
    if as_service && !f.passed("zero-relay-anonymous") {
        zero_relay = service_zero_relay(&home, zero_relay);
    }
    if f.get_bool("spawn-daemon") {
        let ready = ready_file(&env("READY_FD"));
        return match svc::spawn_detached(&home, ready, &mut std::io::stdout()) {
            Ok(()) => 0,
            Err(e) => fail(e),
        };
    }
    if !foreground && !supervise {
        let s = Start {
            relays: f.get_multi("relay"),
            name: f.get_str("name"),
            owner: owner_set.then_some(owner_name),
            no_service: f.get_bool("no-service"),
            default_relays,
            zero_relay,
            require_pq: inv.require_pq,
        };
        return start(&home, &s, &mut std::io::stdout(), &mut std::io::stderr());
    }
    let sys = svc::System::new();
    // Read the request ID before checking for refusals so the waiting start can match the result.
    let req = if supervise {
        svc::start_request_of(&home)
    } else {
        std::env::var(env("START_REQUEST")).unwrap_or_default()
    };
    let refused = |e: &dyn std::fmt::Display| {
        if as_service {
            svc::note_refused(
                &sys,
                &home,
                &req,
                supervise,
                &e.to_string(),
                &mut std::io::stderr(),
            );
            0
        } else {
            fail(e)
        }
    };
    // a service manager restarting the daemon after goat2-pen leave must not mint a new node
    match home.has(LEFT_MARKER) {
        Ok(true) => {
            return refused(
                &"this node left its mesh; run goat2-pen up or goat2-pen join to start again",
            );
        }
        Ok(false) => {}
        Err(e) => return fail(e),
    }
    let (id, _) = match prepare(
        &home,
        &f.get_multi("relay"),
        &f.get_str("name"),
        default_relays,
        owner_set.then_some(owner_name.as_str()),
        "",
    ) {
        Ok(ready) => ready,
        Err(NotReady::Config(e)) => return refused(&e),
        Err(NotReady::Failed(e)) => return fail(e),
    };
    if inv.require_pq
        && let Err(e) = home.save_pq_require()
    {
        return fail(e);
    }
    if supervise {
        if inv.require_pq {
            eprintln!("{}", pq::REQUIRE_NOTE);
        }
        return svc::run_supervised(&home, &mut std::io::stderr(), &req, inv.require_pq);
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

#[derive(Debug, Clone, Default)]
pub(super) struct Start {
    pub relays: Vec<String>,
    pub name: String,
    pub owner: Option<String>,
    pub no_service: bool,
    pub default_relays: bool,
    pub zero_relay: bool,
    pub require_pq: bool,
}

impl Start {
    /// After join or login, use the channel and home defaults except for `--no-service`.
    pub(super) fn after(inv: &Invocation<'_>, home: &Home, no_service: bool) -> Start {
        Start {
            no_service,
            default_relays: env_bool(false, &[format!("{}DEFAULT_RELAYS", inv.channel.prefix())]),
            zero_relay: !started_by_service(inv) || service_zero_relay(home, true),
            require_pq: inv.require_pq,
            ..Start::default()
        }
    }
}

/// Before writing, reject Go or unverified daemons and conflicting installed services.
pub(super) fn may_start(home: &Home, no_service: bool) -> Result<(), String> {
    may_start_on(&svc::System::new(), home, no_service)
}

fn may_start_on(sys: &svc::System, home: &Home, no_service: bool) -> Result<(), String> {
    match sys.probe(home) {
        Answer::Go(e) | Answer::Unverified(e) => Err(e),
        Answer::Rust(_) => Ok(()),
        Answer::None => guard(sys, home, no_service).map(drop),
    }
}

fn guard(sys: &svc::System, home: &Home, no_service: bool) -> Result<Mode, String> {
    let ch = home.channel();
    let mode = svc::service_mode(sys, ch, no_service);
    svc::up_guard(mode, svc::installed(sys, ch, home.dir()).as_ref())?;
    Ok(mode)
}

/// `up` without `--foreground`: the exit code, the node's status on `out` and everything else on `err`.
pub(super) fn start(home: &Home, s: &Start, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    match try_start(home, s, out, err) {
        Ok(()) => 0,
        Err(e) => {
            let _ = writeln!(err, "pen: {e}");
            1
        }
    }
}

fn try_start(
    home: &Home,
    s: &Start,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<(), String> {
    let sys = svc::System::new();
    // Hold the shared task turn through service startup.
    let _turn = if svc::task_turn_applies(&sys, home) {
        Some(svc::task_turn(&sys, home, "goat2-pen up", err)?)
    } else {
        None
    };
    may_start_on(&sys, home, s.no_service)?;
    // a person starting Pen ends a goat2-pen down, also when Pen then runs without the service
    home.remove(DOWN_MARKER).map_err(|e| e.to_string())?;
    // Clear the left marker under the same state lock as identity creation.
    let (_, cfg) = prepare(
        home,
        &s.relays,
        &s.name,
        s.default_relays,
        s.owner.as_deref(),
        LEFT_MARKER,
    )
    .map_err(|e| match e {
        NotReady::Config(e) | NotReady::Failed(e) => e,
    })?;
    if s.require_pq {
        // a running daemon keeps the policy it started with: refuse before the marker changes the next start
        if matches!(sys.probe(home), Answer::Rust(_)) {
            return Err("--require-pq does not change a node that is already running; goat2-pen down, then goat2-pen --require-pq up".into());
        }
        home.save_pq_require().map_err(|e| e.to_string())?;
    }
    // Only a missing listener permits a new daemon. A failed check may mean one is running.
    match call(home, &json!({"op": "status"}), Some(svc::PROBE_TIMEOUT)) {
        Err(CallError::NotRunning) => {}
        Err(e) => return Err(e.text()),
        Ok(status) => {
            answer_running(home, &cfg, status, out);
            return Ok(());
        }
    }
    // asked again for the start itself (in the turn, after the last look at the socket)
    let mode = guard(&sys, home, s.no_service)?;
    if mode == Mode::None {
        svc::start_detached(home, s.zero_relay, s.require_pq)?;
    } else {
        let zero_relay = s.zero_relay.to_string();
        home.write_atomic("zero-relay-anonymous", zero_relay.as_bytes(), 0o600)
            .map_err(|e| e.to_string())?;
        svc::start_service(&sys, home, mode)?;
    }
    let status =
        call(home, &json!({"op": "status"}), Some(svc::PROBE_TIMEOUT)).map_err(|e| e.text())?;
    print_status(&status, out);
    let opted_out = svc::opted_out(&sys, home.channel(), s.no_service);
    if let Some(note) = svc::start_note(&sys, mode, opted_out) {
        let _ = writeln!(err, "{note}");
    }
    if s.require_pq {
        let _ = writeln!(err, "{}", pq::REQUIRE_NOTE);
    }
    Ok(())
}

enum NotReady {
    /// config.json does not let it start; a service start records this instead of failing.
    Config(String),
    Failed(String),
}

/// Ensure the identity and clear its marker under one state lock, then prepare config and mesh.
fn prepare(
    home: &Home,
    relays: &[String],
    name: &str,
    default_relays: bool,
    owner: Option<&str>,
    marker: &str,
) -> Result<(PenIdentity, Config), NotReady> {
    let failed = |e: &dyn std::fmt::Display| NotReady::Failed(e.to_string());
    let (id, _) = home
        .ensure_identity_clearing(marker)
        .map_err(|e| failed(&e))?;
    let cfg = start_config(home, relays, name, default_relays).map_err(|e| failed(&e))?;
    goat2_pen_node::runtime::check_config(&cfg).map_err(|e| NotReady::Config(e.to_string()))?;
    let now = chrono::Utc::now().timestamp_millis();
    match (MeshFile::load(home).map_err(|e| failed(&e))?, owner) {
        (Some(_), Some(_)) => {
            return Err(failed(
                &"--owner can only be used when initializing a new mesh",
            ));
        }
        (Some(_), None) => {}
        (None, Some(owner)) => {
            MeshFile::found_with_owner(home, &id, &cfg.name, owner, "", "", now)
                .map_err(|e| failed(&e))?;
        }
        (None, None) => {
            MeshFile::found(home, record::EPOCH_SHARED, &id, &cfg.name, now)
                .map_err(|e| failed(&e))?;
        }
    }
    Ok((id, cfg))
}

/// A running Rust daemon gets this start's name and relays, and its status is printed (Go's `up` on a running node).
fn answer_running(home: &Home, cfg: &Config, mut s: Value, out: &mut dyn Write) {
    if str_of(&s, "name") != cfg.name {
        let reply = call(
            home,
            &json!({"op": "name", "name": cfg.name}),
            Some(OP_TIMEOUT),
        );
        merge(&mut s, reply.ok());
    }
    if str_of(&s, "uplink") == "replaced" || !same_relays(&s["relays"], &cfg.relay_list()) {
        let reply = call(home, &json!({"op": "reconnect"}), Some(OP_TIMEOUT));
        merge(&mut s, reply.ok());
    }
    print_status(&s, out);
}

fn print_status(s: &Value, out: &mut dyn Write) {
    let _ = writeln!(
        out,
        "node         {} ({})",
        str_of(s, "nodeId"),
        str_of(s, "name")
    );
    let _ = writeln!(out, "fingerprint  {}", str_of(s, "fingerprint"));
    for r in s["relays"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        let _ = writeln!(
            out,
            "relay        {} (uplink {})",
            str_of(r, "url"),
            str_of(r, "uplink")
        );
    }
    let _ = writeln!(
        out,
        "mesh         {}, {} member(s)",
        str_of(s, "meshId"),
        s["members"].as_i64().unwrap_or(0)
    );
}

/// An op's reply over the status it answers for (Go decodes each reply into the same `Status`).
fn merge(s: &mut Value, reply: Option<Value>) {
    if let (Some(Value::Object(r)), Some(s)) = (reply, s.as_object_mut()) {
        s.extend(r);
    }
}

/// `sameRelays`: the daemon's configured relays (no `source`) are `want`, in order.
pub(super) fn same_relays(states: &Value, want: &[String]) -> bool {
    let urls: Vec<&str> = states
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(&[])
        .iter()
        .filter(|r| str_of(r, "source").is_empty())
        .map(|r| str_of(r, "url"))
        .collect();
    urls.len() == want.len() && urls.iter().zip(want).all(|(a, b)| *a == b)
}

/// Keep an invalid push URL's error visible through the installed revoker.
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

/// Mirror the host's soft limit cap without adding a host dependency.
#[cfg(target_os = "macos")]
fn open_file_cap() -> u64 {
    const OPEN_MAX: u64 = 10_240;
    let mut per_proc: libc::c_int = 0;
    let mut len = std::mem::size_of::<libc::c_int>();
    // SAFETY: reads one c_int sysctl into a local of exactly that size.
    let rc = unsafe {
        libc::sysctlbyname(
            c"kern.maxfilesperproc".as_ptr(),
            (&raw mut per_proc).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    match u64::try_from(per_proc) {
        Ok(per_proc) if rc == 0 && per_proc > 0 => OPEN_MAX.min(per_proc),
        _ => OPEN_MAX,
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn open_file_cap() -> u64 {
    65_536
}

#[cfg(unix)]
fn open_file_limits() -> std::io::Result<(u64, u64)> {
    let mut lim = libc::rlimit {
        rlim_cur: 0,
        rlim_max: 0,
    };
    // SAFETY: getrlimit writes one rlimit into a local.
    if unsafe { libc::getrlimit(libc::RLIMIT_NOFILE, &mut lim) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok((lim.rlim_cur, lim.rlim_max))
}

/// Raise only the soft limit, best effort. launchd's default of 256 can cause EMFILE on accept.
#[cfg(unix)]
fn raise_open_file_limit() -> (u64, u64) {
    let (soft, hard) = match open_file_limits() {
        Ok(limits) => limits,
        Err(e) => {
            eprintln!("pen: could not read open file limit: {e}");
            return (0, 0);
        }
    };
    let want = hard.min(open_file_cap());
    if soft >= want {
        return (soft, soft);
    }
    let lim = libc::rlimit {
        rlim_cur: want,
        rlim_max: hard,
    };
    // SAFETY: setrlimit reads one rlimit from a local; only the soft limit changes.
    if unsafe { libc::setrlimit(libc::RLIMIT_NOFILE, &lim) } != 0 {
        let e = std::io::Error::last_os_error();
        eprintln!("pen: could not raise open file limit from {soft} to {want}: {e}");
        return (soft, soft);
    }
    (soft, open_file_limits().map_or(want, |(after, _)| after))
}

#[cfg(not(unix))]
fn raise_open_file_limit() -> (u64, u64) {
    (u64::MAX, u64::MAX)
}

/// Env flag set by `PenSupervisor` so a host-managed `goat2-pen-rust` shuts down cleanly when
/// its parent host exits or crashes (stdin pipe EOF on macOS/Linux, plus `PR_SET_PDEATHSIG` on Linux).
const EXIT_ON_STDIN_EOF_ENV: &str = "GOAT2_PEN_EXIT_ON_STDIN_EOF";

fn exit_on_stdin_eof_enabled() -> bool {
    std::env::var_os(EXIT_ON_STDIN_EOF_ENV).is_some_and(|v| v == "1")
}

#[cfg(target_os = "linux")]
fn arm_parent_death_signal() {
    // SAFETY: prctl(PR_SET_PDEATHSIG, SIGTERM) takes integer args only and asks the kernel to
    // deliver SIGTERM if the spawning parent thread/process dies.
    unsafe {
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM, 0, 0, 0);
    }
}

#[cfg(not(target_os = "linux"))]
fn arm_parent_death_signal() {}

/// Resolves once `reader` hits EOF (or read error), without polling or waking when idle.
async fn wait_reader_eof<R: std::io::Read + Send + 'static>(mut reader: R) {
    let (tx, rx) = tokio::sync::oneshot::channel::<()>();
    let _ = std::thread::Builder::new()
        .name("pen-parent-eof".into())
        .spawn(move || {
            let mut buf = [0u8; 64];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) => break,
                    Ok(_) => continue,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
            let _ = tx.send(());
        });
    let _ = rx.await;
}

fn run_foreground(opts: Options, node: NodeOptions) -> i32 {
    let _ = raise_open_file_limit();
    let watch_stdin_eof = exit_on_stdin_eof_enabled();
    if watch_stdin_eof {
        arm_parent_death_signal();
    }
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
    // Initialize node networking inside the runtime.
    let lanes = {
        let _rt = rt.enter();
        NodeLanes::new(node)
    };
    if let Err(e) = lanes.install(&mut daemon) {
        return fail(e);
    }
    match rt.block_on(daemon.run(stop_signals(watch_stdin_eof))) {
        Ok(_) => 0,
        Err(DaemonError::Config(e)) => fail(e),
        Err(e) => fail(e),
    }
}

/// SIGINT or SIGTERM (Ctrl-C on Windows), plus optional stdin EOF when supervised by `goat2-host`.
async fn stop_signals(watch_stdin_eof: bool) {
    let stdin_eof = async {
        if watch_stdin_eof {
            wait_reader_eof(std::io::stdin()).await;
        } else {
            std::future::pending::<()>().await;
        }
    };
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
            () = stdin_eof => {}
        }
    }
    #[cfg(not(unix))]
    {
        tokio::select! {
            r = tokio::signal::ctrl_c() => if r.is_err() { std::future::pending::<()>().await },
            () = stdin_eof => {}
        }
    }
}

/// Duplicate stdin for `READY_FD=0`. Take ownership of any other inherited descriptor or handle.
pub(super) fn ready_file(var: &str) -> Option<std::fs::File> {
    let n: u64 = std::env::var(var).ok()?.parse().ok()?;
    if n == 0 {
        #[cfg(unix)]
        let own = std::os::fd::AsFd::as_fd(&std::io::stdin()).try_clone_to_owned();
        #[cfg(windows)]
        let own = std::os::windows::io::AsHandle::as_handle(&std::io::stdin()).try_clone_to_owned();
        return own.ok().map(std::fs::File::from);
    }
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

/// Apply name and relay changes under one state lock. Respect explicit removal of all relays.
pub(super) fn start_config(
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

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn raise_open_file_limit_raises_toward_cap_without_lowering() {
        let (soft_before, hard_before) = open_file_limits().unwrap();
        let cap = open_file_cap();
        assert!(cap >= 10_240 || cfg!(target_os = "macos"));
        let (before, after) = raise_open_file_limit();
        assert_eq!(before, soft_before);
        assert!(after >= before, "must never lower soft limit");
        assert!(after <= hard_before);
        if hard_before >= cap {
            assert!(
                after >= cap,
                "soft limit {after} should reach cap {cap} when hard={hard_before}"
            );
        }
        // Idempotent second call never lowers the limit.
        let (b2, a2) = raise_open_file_limit();
        assert_eq!(b2, after);
        assert_eq!(a2, after);
    }

    #[tokio::test]
    async fn parent_death_pipe_eof_resolves_wait_reader_eof_promptly() {
        let (reader, writer) = std::io::pipe().unwrap();
        let wait = tokio::spawn(wait_reader_eof(reader));
        tokio::task::yield_now().await;
        assert!(
            !wait.is_finished(),
            "must wait while parent write end is open"
        );
        drop(writer);
        tokio::time::timeout(std::time::Duration::from_secs(2), wait)
            .await
            .expect("closing parent pipe write end must trigger EOF promptly")
            .unwrap();
    }
}
