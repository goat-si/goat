//! What answers on this machine's Pen node, and what the supervisor does about it. The host runs goat2-pen-rust alone. A
//! machine can still have the Go goat2-pen of an earlier GOAT version running or installed as its service (launchd, systemd or
//! a Windows logon task), and the steps here move that node to Rust without losing its state. What cannot be moved keeps
//! running and is used as it is, so an update never cuts a machine off.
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
/// succeeds, as pen/internal/cli/service.go:107 installedService asks).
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

pub use goat2_mesh::pen::NodeStatus;
use goat2_mesh::pen::{ControlError, LEGACY_GO_DAEMON, PenNode};

/// What answered on a node's control socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NodeAnswer {
    /// A daemon whose `status` carried no `impl`: a Go goat2-pen.
    Go(NodeStatus),
    /// A Rust daemon.
    Rust(NodeStatus),
    /// Nothing answers for certain: no socket, nothing accepts on it, or no node folder of this channel.
    Absent(String),
    /// A socket that answered nothing usable: no answer in time, or a broken or refused status.
    Unverified(String),
}

/// The probe reads at most this much of a `status` reply.
const STATUS_CAP: usize = 64 * 1024;

/// One status probe within `timeout` ([goat2_mesh::pen::STATUS_PROBE_LINE]). A failed connect is [NodeAnswer::Absent] when
/// it proves that nothing listens; any later failure or no answer in time is [NodeAnswer::Unverified].
pub async fn probe_node(node: &PenNode, timeout: Duration) -> NodeAnswer {
    let probe = async {
        let stream = match goat2_mesh::pen::connect(node).await {
            Ok(stream) => stream,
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
        .unwrap_or_else(|_| NodeAnswer::Unverified("control socket probe timed out".to_owned()))
}

/// The status and whether it carries the Rust marker.
async fn query_status(
    mut stream: goat2_mesh::pen::ControlStream,
) -> Result<(NodeStatus, bool), String> {
    use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
    stream
        .write_all(goat2_mesh::pen::STATUS_PROBE_LINE)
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

/// Sends the Rust-only `impl.yield` and reads its answer within `timeout`: the daemon
/// stops without writing the `down` marker. A refusal or a socket that closes before answering is an error; a Go
/// daemon answers `unknown op`, an error too.
pub async fn yield_node(node: &PenNode, timeout: Duration) -> Result<(), String> {
    use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
    let send = async {
        let mut stream = goat2_mesh::pen::connect(node)
            .await
            .map_err(|e| e.to_string())?;
        stream
            .write_all(goat2_mesh::pen::YIELD_LINE)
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

/// The host's reporter of Pen problems into diagnostics, with the goat2-pen-rust it found. A missing one is reported at once:
/// the host then starts no node, and still uses one that runs.
pub fn problem_report(
    channel: PenChannel,
    diagnostics: Option<&goat2_host_diagnostics::HostDiagnostics>,
) -> Option<Report<Option<String>>> {
    let binary = crate::pen_links::pen_binary(channel).map(|b| b.display().to_string());
    let missing = binary
        .is_none()
        .then(|| format!("{} not found", goat2_mesh::pen::binary_name(channel)));
    let diagnostics = diagnostics?.clone();
    let report = Report(std::sync::Arc::new(move |problem: Option<String>| {
        diagnostics.report_pen(problem.map(|problem| goat2_host_diagnostics::PenProblem {
            binary: binary.clone(),
            problem,
        }));
    })
        as std::sync::Arc<dyn Fn(Option<String>) + Send + Sync>);
    (report.0)(missing);
    Some(report)
}

/// What the supervisor knows when it runs one switch step.
pub struct SwitchContext<'a> {
    pub channel: PenChannel,
    /// The node's folder.
    pub pen_home: &'a Path,
    pub probe_timeout: Duration,
    /// How long a daemon that was asked to stop may take to go away (the supervisor's graceful stop time).
    pub graceful: Duration,
    /// The version of the executable the host found (for the adopted daemon's note).
    pub bundled: Option<&'a str>,
    /// Pen problems for diagnostics (None: none).
    pub report: &'a (dyn Fn(Option<String>) + Sync),
    /// The goat2-pen-rust the host found.
    pub binary: &'a Path,
    /// The service manager commands that move a service.
    pub commands: &'a dyn ServiceCommands,
    /// Nothing usable has answered for so long that waiting for the installed service no longer makes sense.
    pub overdue: bool,
}

/// What the supervisor does next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SwitchStep {
    /// Attach to the daemon that answered: a Rust one, or a Go one that this host cannot replace.
    Attach(NodeStatus),
    /// Start goat2-pen-rust as the host's child.
    Spawn,
    /// As [SwitchStep::Spawn] although a service of this node is installed: it does not bring the node up, and waiting for it
    /// would leave this machine without Pen.
    SpawnOwn,
    /// Stay stopped, start nothing, and run the step again after one probe interval.
    Standby,
}

/// Row 6 of the switch: nothing answers, and the service installed for this node starts it.
const SERVICE_WAIT: &str = "nothing answers yet; the goat2-pen-rust service installed for this node starts it (the host waits for it)";

impl SwitchContext<'_> {
    fn binary_found(&self) -> bool {
        crate::pen_links::is_executable_file(self.binary)
    }

    /// Uses the Go daemon that answered, because this host could not replace it.
    fn keep_go(&self, status: NodeStatus, why: &str) -> SwitchStep {
        (self.report)(Some(format!("{LEGACY_GO_DAEMON}: {why}")));
        SwitchStep::Attach(status)
    }

    /// Moves or restarts `service` and attaches to the Rust daemon it starts; None when that failed (reported already).
    async fn move_service(
        &self,
        probe: &dyn SwitchProbe,
        service: InstalledService,
        old_pid: Option<u32>,
    ) -> Result<SwitchStep, String> {
        let status = reconcile_service(self, probe, service, old_pid).await?;
        report_adopted(self, &status);
        Ok(SwitchStep::Attach(status))
    }

    /// Nothing usable answers although `service` is installed. The host waits for the service manager, then restarts the
    /// service once, and at last runs the node itself. The service is stopped first, its definition untouched: a daemon of
    /// it that hangs holds daemon.lock, and one that loses the lock would be started again and again. A service the host must
    /// not stop keeps the node while anything holds its socket.
    async fn service_down(
        &self,
        probe: &dyn SwitchProbe,
        service: InstalledService,
        answer: &NodeAnswer,
        why: String,
    ) -> SwitchStep {
        (self.report)(Some(why));
        if !self.overdue || !self.binary_found() {
            return SwitchStep::Standby;
        }
        if let Ok(step) = self.move_service(probe, service.clone(), None).await {
            return step;
        }
        if let Err(e) = stop_service(&service, self.commands).await {
            tracing::warn!(target: "goat2_host::pen_supervisor", error = %e, "the Pen service was not stopped");
            // what still runs under it keeps the node
            if !matches!(answer, NodeAnswer::Absent(_)) {
                return SwitchStep::Standby;
            }
        }
        RustReady::new(probe, self.probe_timeout, None)
            .wait_gone()
            .await;
        SwitchStep::SpawnOwn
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

/// Stops a Go daemon no service runs (SIGTERM on Unix, terminated on Windows, no `down` marker) so the supervisor can start
/// goat2-pen-rust. Tried once per host process, so a stubborn process never loops.
async fn stop_go_daemon(
    cx: &SwitchContext<'_>,
    probe: &dyn SwitchProbe,
    pid: Option<u32>,
) -> Result<(), String> {
    if !cx.binary_found() {
        return Err(format!(
            "{} is missing or not executable",
            cx.binary.display()
        ));
    }
    claim_reconcile_attempt(cx.pen_home).map_err(|earlier| {
        earlier.unwrap_or_else(|| "it came back after this host replaced it once".to_owned())
    })?;
    match stop_unmanaged(probe, pid, cx.probe_timeout, cx.graceful).await {
        Ok(_) => Ok(()),
        Err(err) => {
            let why = format!("stopping it failed: {err}");
            record_reconcile_error(cx.pen_home, why.clone());
            Err(why)
        }
    }
}

/// Yields a running Rust daemon and waits until its socket is gone.
async fn yield_rust_daemon(cx: &SwitchContext<'_>, probe: &dyn SwitchProbe) -> Result<(), String> {
    let deadline = tokio::time::Instant::now() + cx.graceful;
    let within = || {
        cx.probe_timeout
            .min(deadline.saturating_duration_since(tokio::time::Instant::now()))
            .max(Duration::from_millis(5))
    };
    tokio::time::timeout(within(), probe.yield_rust())
        .await
        .map_err(|_| "impl.yield timed out".to_owned())??;
    loop {
        if let Ok(NodeAnswer::Absent(_)) = tokio::time::timeout(within(), probe.identify()).await {
            return Ok(());
        }
        if tokio::time::Instant::now() >= deadline {
            return Err("its socket did not go away after impl.yield".to_owned());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// One switch step for what answered: brings the node, its OS service (macOS LaunchAgent, Linux systemd `--user` unit or
/// Windows logon task) or its unmanaged daemon onto this host's goat2-pen-rust. It respects the stop markers (`down`,
/// `left`), touches nothing while the executable is missing, and moves a service at most once per host process.
pub async fn switch_step(
    cx: &SwitchContext<'_>,
    probe: &dyn SwitchProbe,
    answer: NodeAnswer,
    stop_marker: bool,
    installed: impl std::future::Future<Output = InstalledService>,
) -> SwitchStep {
    if stop_marker {
        (cx.report)(Some(
            "the Pen node was stopped (down or left marker)".into(),
        ));
        return SwitchStep::Standby;
    }
    let service = installed.await;
    match answer {
        NodeAnswer::Rust(status) => {
            let behind = staleness(
                status.version.as_deref(),
                status.features.as_deref(),
                cx.bundled,
            )
            .is_some();
            // The service of a running Rust daemon still starts Go at the next login: the daemon yields and the service is
            // moved. A service that is behind the host's goat2-pen-rust is restarted onto it.
            if service.can_move() && (service.is_go() || behind) && may_reconcile(cx, &service) {
                let ready = match check_movable(cx, &service).await {
                    Ok(()) if service.is_go() => yield_rust_daemon(cx, probe)
                        .await
                        .map_err(|why| format!("the running Pen node did not yield: {why}")),
                    checked => checked,
                };
                if let Err(why) = ready {
                    (cx.report)(Some(why));
                    return SwitchStep::Attach(status);
                }
                return cx
                    .move_service(probe, service, status.pid)
                    .await
                    .unwrap_or(SwitchStep::Standby);
            }
            // One no service runs (left behind by a host that ended without stopping it) is replaced by the bundled one: it
            // yields without a `down` marker and the supervisor starts the new one.
            if service == InstalledService::None
                && behind
                && cx.binary_found()
                && claim_reconcile_attempt(cx.pen_home).is_ok()
                && yield_rust_daemon(cx, probe).await.is_ok()
            {
                (cx.report)(None);
                return SwitchStep::Spawn;
            }
            report_adopted(cx, &status);
            SwitchStep::Attach(status)
        }
        NodeAnswer::Go(status) => {
            let moved = match &service {
                InstalledService::Go(ServiceKind::External)
                | InstalledService::Rust(ServiceKind::External) => {
                    Err("a service manager this host does not change runs it".to_owned())
                }
                InstalledService::Go(_) => {
                    cx.move_service(probe, service.clone(), status.pid).await
                }
                InstalledService::Rust(_) => {
                    let mut stopped = check_movable(cx, &service).await;
                    if stopped.is_ok() {
                        stopped = stop_go_daemon(cx, probe, status.pid).await;
                    }
                    match stopped {
                        Ok(()) => {
                            return cx
                                .move_service(probe, service.clone(), status.pid)
                                .await
                                .unwrap_or(SwitchStep::Standby);
                        }
                        Err(why) => Err(why),
                    }
                }
                InstalledService::None => stop_go_daemon(cx, probe, status.pid).await.map(|()| {
                    (cx.report)(None);
                    SwitchStep::Spawn
                }),
            };
            moved.unwrap_or_else(|why| cx.keep_go(status, &why))
        }
        ref absent @ NodeAnswer::Absent(_) => {
            // A Go service moves to Rust. A Rust one whose program is gone (an app moved or deleted, an old version removed)
            // can never start it, so it is pointed at this host's instead of waited for.
            if service.can_move() && (service.is_go() || service.program_missing()) {
                return match cx.move_service(probe, service.clone(), None).await {
                    Ok(step) => step,
                    Err(why) => cx.service_down(probe, service, absent, why).await,
                };
            }
            if service == InstalledService::None {
                (cx.report)(None);
                return SwitchStep::Spawn;
            }
            cx.service_down(probe, service, absent, SERVICE_WAIT.into())
                .await
        }
        ref hung @ NodeAnswer::Unverified(ref why) => {
            let why = format!("the daemon on the Pen control socket gave no usable status ({why})");
            if service == InstalledService::None {
                (cx.report)(Some(why));
                // waited long enough: a daemon that still lives holds daemon.lock, which refuses a second one
                return if cx.overdue {
                    SwitchStep::Spawn
                } else {
                    SwitchStep::Standby
                };
            }
            cx.service_down(probe, service, hung, why).await
        }
    }
}

/// Stops a node no service manager runs, so the supervisor starts its own goat2-pen-rust; an error when it still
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
