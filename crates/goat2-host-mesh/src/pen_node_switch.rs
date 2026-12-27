//! The host side of `GOAT_PEN_IMPL` for this machine's Pen node (Phase 0 blueprint
//! docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md): the Windows logon task lookup, the refresh guard,
//! what answers on the control socket and what the supervisor does about it. Moved out of pen_node.rs unchanged;
//! pen_node.rs re-exports every public item.

use super::*;

/// The Windows logon task `goat2-pen up` registers for `account` (`MACHINE\name` or `DOMAIN\name`):
/// `goat2-pen-<short name>-<hash>` (`goat2-dev-pen-` for Dev), the short name lowercased with every run of other
/// characters than `a-z0-9._-` turned into one `-`, and the hash the first 4 bytes of SHA-256 of the lowercased account
/// in hex (pen/internal/cli/service_task.go:41-64 taskName, pen/internal/state/names.go TaskPrefix).
pub fn task_name(channel: PenChannel, account: &str) -> String {
    use sha2::Digest as _;
    // Go lowercases rune by rune (unicode.ToLower gives one rune); the first char of Rust's lowercase is that rune
    let lower = |s: &str| -> String {
        s.chars()
            .map(|c| c.to_lowercase().next().unwrap_or(c))
            .collect()
    };
    let short = &account[account.rfind('\\').map_or(0, |i| i + 1)..];
    let mut name = String::new();
    let mut dash = false;
    for c in lower(short).chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | '-') {
            name.push(c);
            dash = false;
        } else if !dash {
            name.push('-');
            dash = true;
        }
    }
    let sum = sha2::Sha256::digest(lower(account).as_bytes());
    let hash: String = sum[..4].iter().map(|b| format!("{b:02x}")).collect();
    let prefix = match channel {
        PenChannel::Release => "goat2-pen-",
        PenChannel::Dev => "goat2-dev-pen-",
    };
    format!("{prefix}{name}-{hash}")
}

/// This user's account as Windows names it from the process token: `whoami` prints `domain\name` (lowercase), the
/// name Go's user.Current answers (pen/internal/cli/service_task.go:32-39). [task_name] lowercases the account, so
/// the case does not change the task. None when `whoami` gives nothing.
pub async fn windows_account(commands: &dyn ServiceCommands) -> Option<String> {
    let out = commands.run("whoami", Vec::new()).await.ok()?;
    let account = out.trim();
    (!account.is_empty() && !account.contains('\n')).then(|| account.to_owned())
}

/// Whether the Windows logon task that runs this channel's Go node for `account` exists (`schtasks /Query /TN <name>`
/// succeeds, as pen/internal/cli/service.go:107 installedService asks). Only the `GOAT_PEN_IMPL=rust` supervisor asks,
/// so a Rust opt-in never starts a node beside a Go task; the default path keeps today's launchd/systemd lookup.
pub async fn windows_task_installed(
    channel: PenChannel,
    account: &str,
    commands: &dyn ServiceCommands,
) -> bool {
    let name = task_name(channel, account);
    commands
        .run("schtasks", os(&["/Query", "/TN", &name], None))
        .await
        .is_ok()
}

/// Why the host leaves the Pen service alone under `selection`: Phase 4 reconciles OS Pen services cleanly in both
/// directions (`go <-> rust`), so neither selection is refused here.
pub fn refresh_refused(_selection: &goat2_mesh::pen::ImplSelection) -> Option<&'static str> {
    None
}

// GOAT_PEN_IMPL: what answers on the node's control socket, and what the supervisor does about it (Phase 0 blueprint
// docs/design/devlog/2026-12-18-pen-host-rust-migration-phase0.md, "Supervisor and service loop when rust is selected"
// and "On the default path").

use goat2_contracts::PenImplFallbackReason;
pub use goat2_mesh::pen::NodeStatus;
use goat2_mesh::pen::{ControlError, ImplFallback, PenImpl, PenNode};

/// What answered on a node's control socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeAnswer {
    /// A daemon without the Rust marker: Go (on the Rust path, one that failed the check).
    Go(NodeStatus),
    /// A Rust daemon: its `status` carried `impl` (default path), or it passed the check (Rust path).
    Rust(NodeStatus),
    /// Nothing answers for certain: no socket, nothing accepts on it, or no node folder of this channel.
    Absent(String),
    /// A socket that answered nothing usable: no answer in time, a broken or refused status (default path), or a check
    /// that neither passed nor failed (Rust path). The default supervisor treats it as before the switch (not alive),
    /// unless it knows a Rust daemon there.
    Unverified(String),
}

/// The prefix of a Rust daemon's `status` (`impl` is its first member), recognised in a reply over the probe's cap.
const RUST_STATUS_PREFIX: &[u8] = b"{\"impl\":\"rust\"";
/// The probe reads at most this much of a `status` reply (crates/goat2-host/src/pen_supervisor/probe.rs before P1-C).
const STATUS_CAP: usize = 64 * 1024;

/// One status probe within `timeout`. Default (Go): today's `{"op":"status"}` request with its 64 KiB cap and error
/// texts; a reply whose `impl` is anything but go, or a reply over the cap that starts with `{"impl":"rust"`, is
/// [NodeAnswer::Rust]; a failed connect is [NodeAnswer::Absent], and any later failure or no answer in time is
/// [NodeAnswer::Unverified] (both "not alive" to the default supervisor, as before). Rust: the same-connection check
/// and its compact status, sending nothing else; a Go daemon is [NodeAnswer::Go], no socket is [NodeAnswer::Absent],
/// and no answer in time or any other failure is [NodeAnswer::Unverified].
pub async fn probe_node(node: &PenNode, implementation: PenImpl, timeout: Duration) -> NodeAnswer {
    match implementation {
        PenImpl::Go => {
            let probe = async {
                let stream = match goat2_mesh::pen::connect_with(node, PenImpl::Go).await {
                    Ok((stream, _)) => stream,
                    Err(e) => return connect_failure(node, e),
                };
                match query_status(stream).await {
                    Ok((status, true)) => NodeAnswer::Rust(status),
                    Ok((status, false)) => NodeAnswer::Go(status),
                    Err(e) => NodeAnswer::Unverified(e),
                }
            };
            tokio::time::timeout(timeout, probe)
                .await
                .unwrap_or_else(|_| {
                    NodeAnswer::Unverified("control socket probe timed out".to_owned())
                })
        }
        PenImpl::Rust => {
            match tokio::time::timeout(timeout, goat2_mesh::pen::connect_with(node, PenImpl::Rust))
                .await
            {
                Ok(Ok((_, Some(status)))) => NodeAnswer::Rust(status),
                Ok(Ok((_, None))) => NodeAnswer::Unverified("no status from the check".into()),
                Ok(Err(ControlError::ImplMismatch)) => NodeAnswer::Go(NodeStatus::default()),
                Ok(Err(
                    e @ (ControlError::NoNode(_) | ControlError::Node(_) | ControlError::Io(_)),
                )) => connect_failure(node, e),
                Ok(Err(e)) => NodeAnswer::Unverified(e.to_string()),
                Err(_) => NodeAnswer::Unverified(ControlError::ImplUnverified.to_string()),
            }
        }
    }
}

/// The default path's status request (moved from goat2-host's ControlSocketProbe, texts kept): the status and whether
/// it carries the Rust marker.
async fn query_status(
    mut stream: goat2_mesh::pen::ControlStream,
) -> Result<(NodeStatus, bool), String> {
    use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
    stream
        .write_all(b"{\"op\":\"status\"}\n")
        .await
        .map_err(|err| format!("control socket probe write failed: {err}"))?;
    stream
        .flush()
        .await
        .map_err(|err| format!("control socket probe flush failed: {err}"))?;
    let mut reader = BufReader::new(stream).take(STATUS_CAP as u64);
    let mut line = Vec::new();
    let n = reader
        .read_until(b'\n', &mut line)
        .await
        .map_err(|err| format!("control socket probe read failed: {err}"))?;
    if n == 0 {
        return Err("control socket closed before status reply".to_owned());
    }
    // a Rust daemon with many sessions can pass the cap: its first bytes still say what it is (no competing spawn)
    if line.len() >= STATUS_CAP
        && line.last() != Some(&b'\n')
        && line.starts_with(RUST_STATUS_PREFIX)
    {
        return Ok((NodeStatus::default(), true));
    }
    let line = String::from_utf8(line).map_err(|_| {
        "control socket probe read failed: stream did not contain valid UTF-8".to_owned()
    })?;
    let value: serde_json::Value = serde_json::from_str(line.trim())
        .map_err(|err| format!("control socket status reply invalid JSON: {err}"))?;
    let obj = value
        .as_object()
        .ok_or_else(|| "control socket status reply is not a JSON object".to_owned())?;
    for key in ["err", "error"] {
        if let Some(msg) = obj.get(key).and_then(serde_json::Value::as_str)
            && !msg.trim().is_empty()
        {
            return Err(format!("control socket status error: {msg}"));
        }
    }
    let status = NodeStatus {
        version: obj
            .get("version")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned),
        pid: obj
            .get("pid")
            .and_then(serde_json::Value::as_u64)
            .and_then(|p| u32::try_from(p).ok()),
        features: obj
            .get("features")
            .and_then(|f| serde_json::from_value::<Vec<String>>(f.clone()).ok()),
    };
    Ok((status, goat2_mesh::pen::marked_rust(&value)))
}

/// Sends the Rust-only `impl.yield` (served to any client, no check) and reads its answer within `timeout`: the daemon
/// stops without writing the `down` marker. A refusal or a socket that closes before answering is an error; a Go
/// daemon answers `unknown op`, an error too.
pub async fn yield_node(node: &PenNode, timeout: Duration) -> Result<(), String> {
    use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
    let send = async {
        let (mut stream, _) = goat2_mesh::pen::connect_with(node, PenImpl::Go)
            .await
            .map_err(|e| e.to_string())?;
        stream
            .write_all(goat2_mesh::pen::IMPL_YIELD_LINE)
            .await
            .map_err(|e| e.to_string())?;
        let mut line = Vec::new();
        BufReader::new(stream)
            .take(STATUS_CAP as u64)
            .read_until(b'\n', &mut line)
            .await
            .map_err(|e| e.to_string())?;
        let answer: serde_json::Value =
            serde_json::from_slice(&line).map_err(|_| "no answer to impl.yield".to_owned())?;
        match answer.get("error").and_then(|e| e.as_str()) {
            Some(e) => Err(e.to_owned()),
            None => Ok(()),
        }
    };
    tokio::time::timeout(timeout, send)
        .await
        .map_err(|_| "no answer to impl.yield in time".to_owned())?
}

/// What the `GOAT_PEN_IMPL=rust` supervisor does with a node (rows 2 to 7 of the precedence; row 1, no Rust
/// executable, never starts a supervisor).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RustRule {
    /// Row 3: a Rust daemon passed the check; adopt it (no catch-up, no replacement).
    Adopt(NodeStatus),
    /// Row 7: nothing answers, no marker, no Go service: start `goat2-pen-rust up --foreground --service ...`.
    Spawn,
    /// Rows 2, 4, 5 and 6: no spawn, no stop, no registration; the reason goes to diagnostics, and the rules run
    /// again on the probe interval.
    Standby(String),
}

/// The precedence of the `rust` supervisor when no service reconciliation ran; the first match wins.
pub fn rust_rule(stop_marker: bool, answer: NodeAnswer, installed: &InstalledService) -> RustRule {
    if stop_marker {
        return RustRule::Standby("the Pen node was stopped (down or left marker)".into());
    }
    match answer {
        NodeAnswer::Rust(status) => RustRule::Adopt(status),
        NodeAnswer::Go(_) => RustRule::Standby(goat2_mesh::pen::IMPL_MISMATCH_GO.into()),
        NodeAnswer::Unverified(why) => RustRule::Standby(format!(
            "pen impl rust requested: the daemon on the control socket did not pass the implementation check ({why})"
        )),
        NodeAnswer::Absent(_) if installed.is_go() => RustRule::Standby(
            "pen impl mismatch: rust requested, a Go goat2-pen service is installed for this node; run the opt-in on a scratch data home or remove the Go service first".into(),
        ),
        NodeAnswer::Absent(_) if installed.is_rust() => {
            RustRule::Standby(RUST_SERVICE_WAIT.into())
        }
        NodeAnswer::Absent(_) => RustRule::Spawn,
    }
}

/// The diagnostics note for an adopted Rust daemon: both versions (row 3), and when the daemon is older than the Rust
/// executable the host found, that the operator restarts it (the host never does, D6).
pub fn rust_adopt_note(running: Option<&str>, bundled: Option<&str>) -> String {
    let older = running
        .zip(bundled)
        .and_then(|(r, b)| compare_versions(r, b))
        .is_some_and(|o| o == Ordering::Less);
    let (running, bundled) = (
        running.unwrap_or("an unversioned build"),
        bundled.unwrap_or("an unversioned build"),
    );
    let mut note =
        format!("adopted the goat2-pen-rust daemon: it runs {running}, the host found {bundled}");
    if older {
        note.push_str("; it is older, restart it to update");
    }
    note
}

/// Reports an adopted Rust daemon: a problem for diagnostics only when it does not run the version the host found (Rust
/// is the default, so a node in step is no news).
fn report_adopted(cx: &SwitchContext<'_>, status: &NodeStatus) {
    let running = status.version.as_deref();
    let in_step = running
        .zip(cx.bundled)
        .and_then(|(r, b)| compare_versions(r, b))
        .is_some_and(|o| o == Ordering::Equal);
    (cx.report)((!in_step).then(|| rust_adopt_note(running, cx.bundled)));
}

/// One periodic probe of an attached daemon: `Some(healthy)` to stay attached, None when the other implementation took
/// the socket (the switch's rules decide again). A Rust daemon the default host sees is recorded at once
/// ([goat2_mesh::pen::report_rust_daemon]), so a socket that then answers nothing usable stays that daemon's (standby,
/// no pipe), never an absent node with a Go spawn beside it.
pub fn attached_check(
    implementation: PenImpl,
    home: &Path,
    answer: Option<NodeAnswer>,
) -> Option<bool> {
    match (implementation, answer) {
        (PenImpl::Go, Some(NodeAnswer::Rust(_))) => {
            goat2_mesh::pen::report_rust_daemon(home, true);
            None
        }
        (PenImpl::Rust, Some(NodeAnswer::Go(_))) => None,
        (_, Some(NodeAnswer::Go(_) | NodeAnswer::Rust(_))) => Some(true),
        _ => Some(false),
    }
}

/// A connect failure as the switch sees it: `Absent` only when it proves no daemon listens there (no socket, a socket
/// nothing accepts on, or a fresh folder with no channel record and no socket); any other failure (a folder of the
/// other channel, an unreadable record, a socket file of a folder without a record) is `Unverified`.
fn connect_failure(node: &PenNode, e: ControlError) -> NodeAnswer {
    use goat2_mesh::pen::NodeError;
    match e {
        ControlError::NoNode(_) => NodeAnswer::Absent(e.to_string()),
        ControlError::Node(NodeError::NoRecord(_))
            if matches!(node.socket_path().try_exists(), Ok(false)) =>
        {
            NodeAnswer::Absent(e.to_string())
        }
        e => NodeAnswer::Unverified(e.to_string()),
    }
}

/// A future the switch's probe answers with.
pub type ProbeFuture<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// The host supervisor's probe, as the switch step and the catch-up helpers below ask it (goat2-host adapts its
/// HealthProbe to it).
pub trait SwitchProbe: Send + Sync {
    /// What answers on the control socket ([probe_node] for the real probe).
    fn identify(&self) -> ProbeFuture<'_, NodeAnswer>;
    /// Sends the Rust-only `impl.yield` ([yield_node] for the real probe).
    fn yield_rust(&self) -> ProbeFuture<'_, Result<(), String>>;
    /// Ends an unmanaged node with `pid` without marking it down.
    fn stop_external(&self, pid: Option<u32>) -> ProbeFuture<'_, Result<(), String>>;
}

/// A callback that receives one report (diagnostics), Debug for the configs that carry it.
#[derive(Clone)]
pub struct Report<T>(pub std::sync::Arc<dyn Fn(T) + Send + Sync>);

impl<T> std::fmt::Debug for Report<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Report(..)")
    }
}

/// What the supervisor knows when it runs one switch step.
pub struct SwitchContext<'a> {
    pub implementation: PenImpl,
    /// The node's folder (the key of [goat2_mesh::pen::report_rust_daemon]).
    pub pen_home: &'a Path,
    pub probe_timeout: Duration,
    /// How long a yielded Rust daemon may take to go away (the supervisor's graceful stop time).
    pub graceful: Duration,
    /// The version of the executable the host found (for the adopted Rust daemon's note).
    pub bundled: Option<&'a str>,
    /// GOAT_PEN_IMPL problems for diagnostics (None: none).
    pub report: &'a (dyn Fn(Option<String>) + Sync),
    /// The goat2-pen the host found (a rolled-back goat2-pen-rust service is pointed at it, Phase 4a-1).
    pub binary: &'a Path,
    /// The service manager commands that rollback runs.
    pub commands: &'a dyn ServiceCommands,
    /// Whether a Rust that cannot take this node gives way to Go ([SwitchStep::FallBack]); false when
    /// `GOAT_PEN_IMPL=rust` forced it, which stays in standby and fails closed.
    pub may_fall_back: bool,
    /// Whether Go may run as the host's child although a service is installed ([SwitchStep::SpawnOwn]).
    pub may_run_own: bool,
}

impl SwitchContext<'_> {
    /// The goat2-pen-rust `service` could not be pointed back at Go (the reason is reported already): Go runs as the host's
    /// child. The service is stopped first, its definition untouched: a daemon of it that hangs holds daemon.lock, and one
    /// that loses the lock would be started again and again behind Go.
    async fn go_without_service(
        &self,
        probe: &dyn SwitchProbe,
        service: &InstalledService,
    ) -> SwitchStep {
        if !self.may_run_own {
            return SwitchStep::Standby;
        }
        if let Err(e) = stop_service(service, self.commands).await {
            tracing::warn!(target: "goat2_host::pen_supervisor", error = %e, "stopping the goat2-pen-rust service failed");
        }
        ImplProbeReady::new(probe, self.probe_timeout, PenImpl::Rust, None)
            .wait_gone()
            .await;
        SwitchStep::SpawnOwn
    }

    /// Rust cannot take this node and trying again will not help: give way to Go when allowed, else stay in standby
    /// (the reason is reported already).
    fn give_up_rust(&self, reason: PenImplFallbackReason, why: String) -> SwitchStep {
        if self.may_fall_back {
            SwitchStep::FallBack(ImplFallback::new(reason, why))
        } else {
            SwitchStep::Standby
        }
    }
}

/// What the supervisor does next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwitchStep {
    /// Attach to the daemon that answered (as for any external node before the switch).
    Attach(NodeStatus),
    /// Go on as if nothing answered (the stop marker and service checks, then a spawn).
    Spawn,
    /// Start Go as the host's child although a service of this node is installed: that service runs goat2-pen-rust and
    /// could not be pointed back, so waiting for it would leave this machine without Pen. Only with
    /// [SwitchContext::may_run_own].
    SpawnOwn,
    /// Stay stopped, start nothing, and run the step again after one probe interval.
    Standby,
    /// Rust was selected by default and cannot take this node: the host moves to Go. Only with
    /// [SwitchContext::may_fall_back].
    FallBack(ImplFallback),
}

/// Reads a running Go daemon's pid via read-only `status` when the Rust impl check returned `ImplMismatch` without a
/// pid and an unmanaged Go daemon needs to be stopped for a `go -> rust` swap.
async fn resolve_go_pid(pen_home: &Path, timeout: Duration) -> Option<u32> {
    let channel = match std::fs::read_to_string(pen_home.join("channel"))
        .ok()?
        .trim()
    {
        "release" => PenChannel::Release,
        "dev" => PenChannel::Dev,
        _ => return None,
    };
    let node = PenNode {
        dir: pen_home.to_path_buf(),
        channel,
    };
    match probe_node(&node, PenImpl::Go, timeout).await {
        NodeAnswer::Go(status) => status.pid,
        _ => None,
    }
}

/// The file name of this channel's Go program, without Windows' `.exe`.
pub fn go_program(channel: PenChannel) -> &'static str {
    match channel {
        PenChannel::Release => "goat2-pen",
        PenChannel::Dev => "goat2-dev-pen",
    }
}

/// Whether the executable at `image` (a Windows path) is this channel's Go program: what may be ended for a Rust node.
pub fn is_go_program(channel: PenChannel, image: &Path) -> bool {
    let image = image.to_string_lossy().to_ascii_lowercase();
    let name = image.rsplit(['/', '\\']).next().unwrap_or_default();
    name.strip_suffix(".exe") == Some(go_program(channel))
}

/// Stops an unmanaged Go daemon (SIGTERM on Unix, terminated on Windows, no `down` marker) so the supervisor can spawn or boot
/// `goat2-pen-rust`. Bounded by the process anti-loop tracker so a stubborn process never loops.
async fn stop_mismatched_go_daemon(
    cx: &SwitchContext<'_>,
    probe: &dyn SwitchProbe,
    pid: Option<u32>,
) -> Result<(), String> {
    if let Err(cached) = claim_reconcile_attempt(cx.pen_home, PenImpl::Rust) {
        let why = cached.unwrap_or_else(|| goat2_mesh::pen::IMPL_MISMATCH_GO.to_owned());
        (cx.report)(Some(why.clone()));
        return Err(why);
    }
    let pid = match pid {
        Some(p) => Some(p),
        None => resolve_go_pid(cx.pen_home, cx.probe_timeout).await,
    };
    match stop_unmanaged(probe, pid, cx.probe_timeout, cx.graceful).await {
        Ok(_) => Ok(()),
        Err(err) => {
            let why = format!(
                "{}; stopping the running Go daemon failed: {err}",
                goat2_mesh::pen::IMPL_MISMATCH_GO
            );
            record_reconcile_error(cx.pen_home, PenImpl::Rust, why.clone());
            (cx.report)(Some(why.clone()));
            Err(why)
        }
    }
}

/// The Rust executable went away after the host's start found it, while a Go daemon runs: that daemon is left alone.
fn rust_binary_gone(cx: &SwitchContext<'_>) -> SwitchStep {
    (cx.report)(Some(goat2_mesh::pen::IMPL_MISMATCH_GO.into()));
    cx.give_up_rust(
        PenImplFallbackReason::BinaryMissing,
        format!("{} is missing or not executable", cx.binary.display()),
    )
}

/// Yields a running Rust daemon within `cx.graceful` and waits until the socket is gone or Go answers.
async fn yield_rust_daemon(
    cx: &SwitchContext<'_>,
    probe: &dyn SwitchProbe,
) -> Result<SwitchStep, String> {
    let deadline = tokio::time::Instant::now() + cx.graceful;
    let within = || {
        cx.probe_timeout
            .min(deadline.saturating_duration_since(tokio::time::Instant::now()))
            .max(Duration::from_millis(5))
    };
    let yielded = tokio::time::timeout(within(), probe.yield_rust())
        .await
        .map_err(|_| "impl.yield timed out".to_owned())
        .and_then(|r| r);
    match yielded {
        Err(e) => Err(e),
        Ok(()) => loop {
            match tokio::time::timeout(within(), probe.identify()).await {
                Ok(NodeAnswer::Absent(_)) => break Ok(SwitchStep::Spawn),
                Ok(NodeAnswer::Go(status)) => break Ok(SwitchStep::Attach(status)),
                _ => {}
            }
            if tokio::time::Instant::now() >= deadline {
                break Err("its socket did not go away after impl.yield".to_owned());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        },
    }
}

/// One switch step for what answered: reconciles both OS background services (macOS LaunchAgent, Linux systemd
/// `--user`, Windows Task Scheduler logon task) and direct unmanaged daemons cleanly in BOTH directions
/// (`go -> rust` AND `rust -> go`), respecting stop markers (`down`/`left`), fail-closed binary checks, and
/// anti-loop bounds.
pub async fn switch_step(
    cx: &SwitchContext<'_>,
    probe: &dyn SwitchProbe,
    answer: NodeAnswer,
    stop_marker: bool,
    installed: impl std::future::Future<Output = InstalledService>,
) -> SwitchStep {
    let report = cx.report;
    if cx.implementation == PenImpl::Rust {
        if stop_marker {
            report(Some(
                "the Pen node was stopped (down or left marker)".into(),
            ));
            return SwitchStep::Standby;
        }
        return match answer {
            NodeAnswer::Rust(status) => {
                let service = installed.await;
                let unserviced = service == InstalledService::None;
                if matches!(
                    service,
                    InstalledService::Go(ServiceKind::File(..) | ServiceKind::WindowsTask(..))
                ) && crate::pen_links::is_executable_file(cx.binary)
                    && yield_rust_daemon(cx, probe).await.is_ok()
                {
                    // Running daemon was Rust, but the installed OS service still pointed to Go: after yielding
                    // cleanly, reconcile the service definition to Rust so reboots/restarts keep running Rust.
                    return match reconcile_service(cx, probe, service, status.pid).await {
                        ReconcileOutcome::Switched(next) => {
                            report_adopted(cx, &next);
                            SwitchStep::Attach(next)
                        }
                        ReconcileOutcome::Failed(why) => {
                            cx.give_up_rust(PenImplFallbackReason::SwapFailed, why)
                        }
                        ReconcileOutcome::NotNeeded => SwitchStep::Standby,
                    };
                }
                // Auto-update catch-up (vA -> vB): when an installed Rust Pen service is strictly behind the
                // bundled `goat2-pen-rust`, repoint and restart it onto the new Rust binary (never reverting to Go).
                if matches!(
                    service,
                    InstalledService::Rust(ServiceKind::File(..) | ServiceKind::WindowsTask(..))
                ) && staleness(
                    status.version.as_deref(),
                    status.features.as_deref(),
                    cx.bundled,
                )
                .is_some()
                    && crate::pen_links::is_executable_file(cx.binary)
                    && let ReconcileOutcome::Switched(next) =
                        reconcile_service(cx, probe, service, status.pid).await
                {
                    report_adopted(cx, &next);
                    return SwitchStep::Attach(next);
                }
                // One no service runs (left behind by a host that ended without stopping it) is replaced by the bundled one,
                // as catch_up_node does for Go: it yields without a `down` marker and the supervisor starts the new one.
                if unserviced
                    && staleness(
                        status.version.as_deref(),
                        status.features.as_deref(),
                        cx.bundled,
                    )
                    .is_some()
                    && crate::pen_links::is_executable_file(cx.binary)
                    && claim_reconcile_attempt(cx.pen_home, PenImpl::Rust).is_ok()
                    && let Ok(step) = yield_rust_daemon(cx, probe).await
                {
                    report(None);
                    return step;
                }
                report_adopted(cx, &status);
                SwitchStep::Attach(status)
            }
            NodeAnswer::Go(go_status) => {
                let service = installed.await;
                match service {
                    InstalledService::Go(ServiceKind::File(..) | ServiceKind::WindowsTask(..)) => {
                        match reconcile_service(cx, probe, service, go_status.pid).await {
                            ReconcileOutcome::Switched(status) => {
                                report_adopted(cx, &status);
                                SwitchStep::Attach(status)
                            }
                            ReconcileOutcome::Failed(why) => {
                                cx.give_up_rust(PenImplFallbackReason::SwapFailed, why)
                            }
                            ReconcileOutcome::NotNeeded => SwitchStep::Standby,
                        }
                    }
                    InstalledService::Rust(
                        ServiceKind::File(..) | ServiceKind::WindowsTask(..),
                    ) => {
                        if !crate::pen_links::is_executable_file(cx.binary) {
                            return rust_binary_gone(cx);
                        }
                        if let Err(why) = stop_mismatched_go_daemon(cx, probe, go_status.pid).await
                        {
                            return cx.give_up_rust(PenImplFallbackReason::SwapFailed, why);
                        }
                        match reconcile_service(cx, probe, service, go_status.pid).await {
                            ReconcileOutcome::Switched(status) => {
                                report_adopted(cx, &status);
                                SwitchStep::Attach(status)
                            }
                            ReconcileOutcome::Failed(why) => {
                                cx.give_up_rust(PenImplFallbackReason::SwapFailed, why)
                            }
                            ReconcileOutcome::NotNeeded => SwitchStep::Standby,
                        }
                    }
                    InstalledService::Go(ServiceKind::External)
                    | InstalledService::Rust(ServiceKind::External) => {
                        report(Some(goat2_mesh::pen::IMPL_MISMATCH_GO.into()));
                        cx.give_up_rust(
                            PenImplFallbackReason::SwapFailed,
                            format!(
                                "{}, under a service manager this host does not change",
                                goat2_mesh::pen::IMPL_MISMATCH_GO
                            ),
                        )
                    }
                    InstalledService::None => {
                        // Fail-closed: never stop a running Go daemon if the requested Rust binary is missing or not
                        // executable.
                        if !crate::pen_links::is_executable_file(cx.binary) {
                            return rust_binary_gone(cx);
                        }
                        match stop_mismatched_go_daemon(cx, probe, go_status.pid).await {
                            Ok(()) => {
                                report(None);
                                SwitchStep::Spawn
                            }
                            Err(why) => cx.give_up_rust(PenImplFallbackReason::SwapFailed, why),
                        }
                    }
                }
            }
            NodeAnswer::Absent(_) => {
                let service = installed.await;
                // A Go service moves to Rust; a Rust one whose program is gone (an app moved or deleted, an old version
                // removed) can never start it, so it is pointed at this host's instead of waited for.
                if matches!(
                    service,
                    InstalledService::Go(ServiceKind::File(..) | ServiceKind::WindowsTask(..))
                ) || service.program_missing()
                {
                    return match reconcile_service(cx, probe, service, None).await {
                        ReconcileOutcome::Switched(status) => {
                            report_adopted(cx, &status);
                            SwitchStep::Attach(status)
                        }
                        ReconcileOutcome::Failed(why) => {
                            cx.give_up_rust(PenImplFallbackReason::SwapFailed, why)
                        }
                        ReconcileOutcome::NotNeeded => SwitchStep::Standby,
                    };
                }
                match rust_rule(false, answer, &service) {
                    RustRule::Adopt(status) => {
                        report_adopted(cx, &status);
                        SwitchStep::Attach(status)
                    }
                    RustRule::Spawn => {
                        report(None);
                        SwitchStep::Spawn
                    }
                    RustRule::Standby(why) => {
                        report(Some(why.clone()));
                        if service.is_go() {
                            // a Go service the host cannot repoint: it will start Go, never Rust
                            cx.give_up_rust(PenImplFallbackReason::SwapFailed, why)
                        } else {
                            SwitchStep::Standby
                        }
                    }
                }
            }
            NodeAnswer::Unverified(why) => {
                report(Some(format!(
                    "pen impl rust requested: the daemon on the control socket did not pass the implementation check ({why})"
                )));
                SwitchStep::Standby
            }
        };
    }

    let home = cx.pen_home;
    let gone = |step| {
        goat2_mesh::pen::report_rust_daemon(home, false);
        report(None);
        step
    };
    match answer {
        NodeAnswer::Go(status) => {
            let step = gone(SwitchStep::Attach(status.clone()));
            if !stop_marker {
                let service = installed.await;
                if matches!(
                    service,
                    InstalledService::Rust(ServiceKind::File(..) | ServiceKind::WindowsTask(..))
                ) && crate::pen_links::is_executable_file(cx.binary)
                    && let ReconcileOutcome::Switched(next) =
                        reconcile_service(cx, probe, service, status.pid).await
                {
                    return SwitchStep::Attach(next);
                }
            }
            return step;
        }
        NodeAnswer::Absent(_) => {
            let step = gone(SwitchStep::Spawn);
            // A node the operator stopped (down) or that left keeps its service as it is.
            if !stop_marker {
                let installed = installed.await;
                if installed.is_rust() {
                    return match back_to_go(cx, probe, installed.clone()).await {
                        ReconcileOutcome::Switched(status) => SwitchStep::Attach(status),
                        ReconcileOutcome::Failed(_) => {
                            cx.go_without_service(probe, &installed).await
                        }
                        ReconcileOutcome::NotNeeded => step,
                    };
                }
            }
            return step;
        }
        // A socket that answers nothing usable: not alive, as before the switch, unless a Rust daemon was seen there
        // and never seen to go (its pause and its diagnostic stay). A goat2-pen-rust service that hangs like that never
        // makes room for Go by itself, so it is pointed back first (once, as any rollback).
        NodeAnswer::Unverified(_) => {
            if !stop_marker {
                let installed = installed.await;
                if installed.is_rust() {
                    match back_to_go(cx, probe, installed.clone()).await {
                        ReconcileOutcome::Switched(status) => {
                            return gone(SwitchStep::Attach(status));
                        }
                        ReconcileOutcome::Failed(_) if cx.may_run_own => {
                            return cx.go_without_service(probe, &installed).await;
                        }
                        ReconcileOutcome::Failed(_) | ReconcileOutcome::NotNeeded => {}
                    }
                }
            }
            return if goat2_mesh::pen::rust_daemon_reported(home) {
                SwitchStep::Standby
            } else {
                SwitchStep::Spawn
            };
        }
        NodeAnswer::Rust(_) => {}
    }

    goat2_mesh::pen::report_rust_daemon(home, true);
    match yield_rust_daemon(cx, probe).await {
        Ok(step) => {
            let step = gone(step);
            if !stop_marker {
                let installed = installed.await;
                if installed.is_rust() {
                    return match back_to_go(cx, probe, installed.clone()).await {
                        ReconcileOutcome::Switched(status) => SwitchStep::Attach(status),
                        ReconcileOutcome::Failed(_) => match step {
                            SwitchStep::Attach(status) => SwitchStep::Attach(status),
                            _ => cx.go_without_service(probe, &installed).await,
                        },
                        ReconcileOutcome::NotNeeded => step,
                    };
                }
            }
            step
        }
        Err(e) => {
            report(Some(format!(
                "a goat2-pen-rust daemon runs this node and did not yield ({e}); run goat2-pen-rust yield"
            )));
            SwitchStep::Standby
        }
    }
}

/// A restarted service node is up once a node other than `old_pid` answers status, within 20 s.
pub struct ProbeReady<'a> {
    pub probe: &'a dyn SwitchProbe,
    pub timeout: Duration,
    pub old_pid: Option<u32>,
}

impl NodeReady for ProbeReady<'_> {
    fn wait_ready<'b>(&'b self) -> ProbeFuture<'b, bool> {
        Box::pin(async move {
            let deadline = std::time::Instant::now() + Duration::from_secs(20);
            while std::time::Instant::now() < deadline {
                let answer = tokio::time::timeout(self.timeout, self.probe.identify()).await;
                if let Ok(NodeAnswer::Go(s) | NodeAnswer::Rust(s)) = answer
                    && (s.pid.is_none() || s.pid != self.old_pid)
                {
                    return true;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            false
        })
    }
}

/// Stops a node no service manager runs, so the supervisor starts the bundled goat2-pen; an error when it still
/// answers after `graceful`.
pub async fn stop_unmanaged(
    probe: &dyn SwitchProbe,
    pid: Option<u32>,
    probe_timeout: Duration,
    graceful: Duration,
) -> Result<String, String> {
    probe.stop_external(pid).await?;
    let deadline = std::time::Instant::now() + graceful;
    let alive = || async {
        matches!(
            tokio::time::timeout(
                probe_timeout.max(Duration::from_millis(5)),
                probe.identify()
            )
            .await,
            Ok(NodeAnswer::Go(_) | NodeAnswer::Rust(_))
        )
    };
    while alive().await {
        if std::time::Instant::now() >= deadline {
            return Err("the node still answers after it was asked to stop".into());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Ok("stopped it".into())
}
