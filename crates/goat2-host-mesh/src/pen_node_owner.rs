//! Phase 4a-1 & bidirectional Pen service reconciliation (macOS launchd, Linux systemd, Windows Task Scheduler):
//!
//! - The Labs setting: [init_from_settings] fixes this host process's Pen implementation from `GOAT_PEN_IMPL` (it always
//!   wins) and `HostSettings.penImpl`, once at start, before anything reads the selection; [impl_status] is what
//!   `host_status.penImpl` reports.
//! - Whose Pen service is installed ([installed_service]): preserves the concrete definition handle (launchd plist,
//!   systemd user unit, or Windows logon task XML) for BOTH Go and Rust services so [reconcile_service] can swap
//!   `goat2-pen <-> goat2-pen-rust` cleanly in either direction without state loss.
//! - Fail-closed safety: never tears down or rewrites an existing service if the requested target binary is missing or
//!   not executable.
//! - Anti-loop guard: bounds reconciliation attempts per `(service target, wanted PenImpl)` per process so a crashing
//!   binary cannot tight-loop `launchctl`, `systemctl`, or `schtasks`.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use goat2_contracts::{PenImplChoice, PenImplStatus};
use goat2_mesh::pen::PenImpl;

use super::*;

/// The arguments every Pen Windows logon task runs its executable with (`pen/install/pen-task.xml`).
pub const WINDOWS_TASK_ARGS: &str = "up --supervise";

/// Maximum reconciliation attempts per `(service target, wanted implementation)` per host process.
pub const MAX_RECONCILE_ATTEMPTS: u32 = 1;

/// Fixes this host process's Pen implementation from `GOAT_PEN_IMPL` and the Labs setting in `<data_dir>/settings.json`
/// (a file this build cannot read counts as Rust, its defaults). Called once by the host's start before anything reads
/// the selection; one read before it keeps the selection it made, and the setting applies at the next start.
pub fn init_from_settings(data_dir: &Path) {
    let setting = setting_in(data_dir);
    note_init(setting, goat2_mesh::pen::init_impl_selection(Some(setting)));
}

/// The Labs choice stored in `<data_dir>/settings.json`: Rust when it is absent, and when the file is missing or cannot be
/// read (its defaults).
pub fn setting_in(data_dir: &Path) -> PenImplChoice {
    goat2_host_kit::settings::SettingsStore::open(data_dir)
        .get()
        .pen_impl
}

fn note_init(
    setting: PenImplChoice,
    init: Result<&'static goat2_mesh::pen::ResolvedImpl, &'static goat2_mesh::pen::ResolvedImpl>,
) {
    match init {
        Ok(r) => tracing::info!(
            target: "goat2_host::pen_impl",
            implementation = r.selection.requested.as_str(),
            source = ?r.source,
            setting = setting.as_str(),
            "pen implementation"
        ),
        Err(r) => tracing::warn!(
            target: "goat2_host::pen_impl",
            implementation = r.selection.requested.as_str(),
            setting = setting.as_str(),
            "the pen implementation was read before the Labs setting; the setting applies at the next start"
        ),
    }
}

/// `host_status.penImpl`: what this process runs, why, and for Rust whether it is not running (Phase 4a-2).
pub fn impl_status() -> PenImplStatus {
    goat2_mesh::pen::impl_status()
}

/// This channel's Rust executable name, without .exe.
fn rust_binary(channel: PenChannel) -> &'static str {
    match channel {
        PenChannel::Release => "goat2-pen-rust",
        PenChannel::Dev => "goat2-dev-pen-rust",
    }
}

/// Whether `program` (a path as a service names it, Windows separators too) is this channel's goat2-pen-rust.
pub fn starts_rust(channel: PenChannel, program: &str) -> bool {
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let stem = name
        .len()
        .checked_sub(4)
        .filter(|&i| name.is_char_boundary(i) && name[i..].eq_ignore_ascii_case(".exe"))
        .map_or(name, |i| &name[..i]);
    stem.eq_ignore_ascii_case(rust_binary(channel))
}

/// XML character data read back (the entities goat2-pen writes: Go's xml.EscapeText).
fn xml_unescape(s: &str) -> String {
    s.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&#34;", "\"")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// XML character data escaping matching Go's `xml.EscapeText`.
fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("&#34;"),
            '\'' => out.push_str("&#39;"),
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            c => out.push(c),
        }
    }
    out
}

/// The text of the first `<tag>…</tag>` after `from`.
fn element(xml: &str, from: usize, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let start = from + xml.get(from..)?.find(&open)? + open.len();
    let end = start + xml[start..].find(&format!("</{tag}>"))?;
    Some(xml_unescape(&xml[start..end]))
}

/// The program a service definition starts: the plist's first ProgramArguments string or the unit's ExecStart word.
pub fn file_program(file: &ServiceFile, home: &Path) -> Option<String> {
    let text = std::fs::read_to_string(&file.path).ok()?;
    match file.manager {
        Manager::Launchd => {
            let key = text.find("<key>ProgramArguments</key>")?;
            let array = key + text[key..].find("<array>")?;
            element(&text, array, "string")
        }
        Manager::Systemd => {
            parse_exec_start(&text, home).map(|(p, _)| p.to_string_lossy().into_owned())
        }
    }
}

/// Normalizes `schtasks /Query /XML` output (drops UTF-16 NUL bytes and leading BOM).
fn normalize_task_xml(xml: &str) -> String {
    let clean = xml.replace('\0', "");
    clean.strip_prefix('\u{feff}').unwrap_or(&clean).to_owned()
}

/// The program a Windows task definition starts (`schtasks /Query /XML`; NULs dropped, in case it printed UTF-16).
pub fn task_program(xml: &str) -> Option<String> {
    let clean = normalize_task_xml(xml);
    let command = element(&clean, 0, "Command")?;
    let command = command.trim();
    let command = command
        .strip_prefix('"')
        .and_then(|c| c.strip_suffix('"'))
        .unwrap_or(command);
    Some(command.to_owned())
}

/// Extracts `(program, arguments)` from `<Exec><Command>...</Command><Arguments>...</Arguments></Exec>` in task XML.
pub fn parse_task_exec(xml: &str) -> Option<(PathBuf, String)> {
    let clean = normalize_task_xml(xml);
    let exec = clean.find("<Exec>")?;
    let command = element(&clean, exec, "Command")?;
    let command = command.trim();
    let command = command
        .strip_prefix('"')
        .and_then(|c| c.strip_suffix('"'))
        .unwrap_or(command);
    if command.is_empty() {
        return None;
    }
    let args = element(&clean, exec, "Arguments")
        .unwrap_or_default()
        .trim()
        .to_owned();
    Some((PathBuf::from(command), args))
}

/// Rewrites `<Command>…</Command>` inside `<Exec>` in Windows task XML to `program` (preserving triggers, principal,
/// settings, and `<Arguments>`). Refuses paths with `%`, control characters, or non-UTF-8 bytes (Task Scheduler expands
/// `%VAR%` with no escape).
pub fn with_task_command(xml: &str, program: &Path) -> Option<String> {
    let program = program.to_str()?;
    if program.is_empty()
        || program.contains('%')
        || program
            .chars()
            .any(|c| (c as u32) < 0x20 || c as u32 == 0x7f)
    {
        return None;
    }
    let clean = normalize_task_xml(xml);
    let exec = clean.find("<Exec>")?;
    let open = "<Command>";
    let close = "</Command>";
    let start = exec + clean[exec..].find(open)? + open.len();
    let end = start + clean[start..].find(close)?;
    let mut out = String::with_capacity(clean.len() + program.len());
    out.push_str(&clean[..start]);
    out.push_str(&xml_escape(program));
    out.push_str(&clean[end..]);
    Some(out)
}

/// UTF-16LE with BOM (`schtasks /Create /XML` requires UTF-16LE).
pub fn utf16_le_bom(s: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(2 + s.len() * 2);
    bytes.extend_from_slice(&[0xff, 0xfe]);
    for unit in s.encode_utf16() {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

/// A Windows Task Scheduler logon task registered for this node.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowsTask {
    /// Task name (`goat2-pen-<short>-<hash>` or `goat2-dev-pen-<short>-<hash>`).
    pub name: String,
    /// User home directory associated with the node.
    pub home: PathBuf,
    /// Raw XML definition read from `schtasks /Query /TN <name> /XML`.
    pub xml: String,
}

/// Concrete handle to an installed Pen background service so the host can reconcile it across implementations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceKind {
    /// macOS LaunchAgent plist or Linux systemd `--user` unit, with the user home folder it lives under.
    File(ServiceFile, PathBuf),
    /// Windows Task Scheduler logon task.
    WindowsTask(WindowsTask),
    /// Opaque external service manager declared via `external_service_managed = true` with no definition to rewrite.
    External,
}

/// Whose Pen service this node has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstalledService {
    None,
    /// Go's (or a program this build cannot read, or an external service manager the host was told about).
    Go(ServiceKind),
    /// This channel's `goat2-pen-rust` service.
    Rust(ServiceKind),
}

impl InstalledService {
    pub fn owner(&self) -> Option<PenImpl> {
        match self {
            InstalledService::None => None,
            InstalledService::Go(_) => Some(PenImpl::Go),
            InstalledService::Rust(_) => Some(PenImpl::Rust),
        }
    }

    pub fn kind(&self) -> Option<&ServiceKind> {
        match self {
            InstalledService::None => None,
            InstalledService::Go(k) | InstalledService::Rust(k) => Some(k),
        }
    }

    pub fn is_go(&self) -> bool {
        matches!(self, InstalledService::Go(_))
    }

    pub fn is_rust(&self) -> bool {
        matches!(self, InstalledService::Rust(_))
    }

    /// Whether the definition names a program by its full path and no executable is there.
    pub fn program_missing(&self) -> bool {
        let program = match self.kind() {
            Some(ServiceKind::File(file, home)) => file_program(file, home),
            Some(ServiceKind::WindowsTask(task)) => task_program(&task.xml),
            Some(ServiceKind::External) | None => None,
        };
        program
            .map(PathBuf::from)
            .is_some_and(|p| p.is_absolute() && !crate::pen_links::is_executable_file(&p))
    }
}

/// home when the node lives in this channel's default folder under it (~/.goat2/pen, ~/.goat2-dev/pen), the only one
/// Pen gives a service.
pub fn default_home(
    channel: PenChannel,
    pen_home: &Path,
    home: Option<PathBuf>,
) -> Option<PathBuf> {
    let home = home?;
    let product = match channel {
        PenChannel::Release => ".goat2",
        PenChannel::Dev => ".goat2-dev",
    };
    (pen_home == home.join(product).join("pen")).then_some(home)
}

/// Classifies a launchd plist or systemd unit into [InstalledService] by the program it runs.
pub fn installed_file_service(
    channel: PenChannel,
    file: ServiceFile,
    home: PathBuf,
) -> InstalledService {
    let rust = file_program(&file, &home).is_some_and(|p| starts_rust(channel, &p));
    let kind = ServiceKind::File(file, home);
    if rust {
        InstalledService::Rust(kind)
    } else {
        InstalledService::Go(kind)
    }
}

/// Queries Windows Task Scheduler for this channel's logon task and classifies it into [InstalledService].
pub async fn installed_windows_service(
    channel: PenChannel,
    home: PathBuf,
    commands: &dyn ServiceCommands,
) -> InstalledService {
    let Some(account) = windows_account(commands).await else {
        return InstalledService::None;
    };
    let name = task_name(channel, &account);
    match commands
        .run("schtasks", os(&["/Query", "/TN", &name, "/XML"], None))
        .await
    {
        Err(_) => InstalledService::None,
        Ok(xml) => {
            let rust = task_program(&xml).is_some_and(|p| starts_rust(channel, &p));
            let kind = ServiceKind::WindowsTask(WindowsTask { name, home, xml });
            if rust {
                InstalledService::Rust(kind)
            } else {
                InstalledService::Go(kind)
            }
        }
    }
}

/// The node's installed service and whose it is: none for a folder other than the channel's default, Go for a service
/// manager the host was told about (`managed`) or a definition whose program cannot be read.
pub async fn installed_service(
    channel: PenChannel,
    pen_home: &Path,
    managed: bool,
    user_home: Option<PathBuf>,
    commands: &dyn ServiceCommands,
) -> InstalledService {
    if managed {
        return InstalledService::Go(ServiceKind::External);
    }
    let Some(home) = default_home(channel, pen_home, user_home) else {
        return InstalledService::None;
    };
    if cfg!(windows) {
        return installed_windows_service(channel, home, commands).await;
    }
    let Some(file) = service_file(channel, &home) else {
        return InstalledService::None;
    };
    installed_file_service(channel, file, home)
}

/// Points a Windows Task Scheduler logon task at `bundled` and restarts it cleanly, preserving the node data dir and
/// rolling back the original task XML if updating, starting, or readiness probing fails.
pub async fn refresh_windows_task(
    task: &WindowsTask,
    bundled: &Path,
    pen_home: &Path,
    commands: &dyn ServiceCommands,
    ready: &dyn NodeReady,
) -> Result<Refreshed, String> {
    let temporary = Temporary::of_this_process();
    refresh_windows_task_with(task, bundled, pen_home, &temporary, commands, ready).await
}

/// [refresh_windows_task] with explicit [Temporary] folders (for cross-platform unit tests).
pub async fn refresh_windows_task_with(
    task: &WindowsTask,
    bundled: &Path,
    pen_home: &Path,
    temporary: &Temporary,
    commands: &dyn ServiceCommands,
    ready: &dyn NodeReady,
) -> Result<Refreshed, String> {
    let (current, args) = parse_task_exec(&task.xml)
        .ok_or_else(|| "the Pen Windows task has no Command this host can read".to_owned())?;
    if args != WINDOWS_TASK_ARGS {
        return Err(
            "the Pen Windows task runs other arguments than goat2-pen up writes; left as it is"
                .into(),
        );
    }
    let target = service_target(&current, bundled, &task.home);
    if let Some(why) = temporary.reason(&target) {
        return Err(format!(
            "{} is in {why}; the Pen Windows task was left as it is",
            target.display()
        ));
    }
    let repoint = target != current;
    if repoint && !crate::pen_links::is_executable_file(&target) {
        return Err(format!(
            "{} is not there or not executable; left as it is",
            target.display()
        ));
    }
    let updated_xml = if repoint {
        Some(with_task_command(&task.xml, &target).ok_or_else(|| {
            format!(
                "cannot write a Windows task that starts {}",
                target.display()
            )
        })?)
    } else {
        None
    };

    let xml_dir = if pen_home.is_dir() {
        pen_home
    } else {
        task.home.as_path()
    };
    static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_xml = xml_dir.join(format!(".pen-task-swap-{}-{seq}.xml", std::process::id()));

    // End any currently running task instance cleanly (stops `up --supervise` and its job-object child without
    // writing a `down` marker), then wait (bounded) for `daemon.lock` / `control.sock` to clear before `/Run`.
    let _ = commands
        .run("schtasks", os(&["/End", "/TN", &task.name], None))
        .await;
    ready.wait_stopped().await;

    if let Some(ref next_xml) = updated_xml {
        apply_task_xml(commands, &task.name, &tmp_xml, next_xml).await?;
    }

    let started = match run_windows_task(commands, &task.name).await {
        Ok(()) if ready.wait_ready().await => Ok(()),
        Ok(()) => Err("the restarted node did not answer on its control socket".to_owned()),
        Err(e) => Err(e),
    };

    if let Err(e) = started {
        if repoint {
            let original_xml = normalize_task_xml(&task.xml);
            // The task ignores /Run while an instance is running, and the one just started restarts its daemon after a
            // crash: without /End the restored program would never start and the failed one could keep daemon.lock.
            let _ = commands
                .run("schtasks", os(&["/End", "/TN", &task.name], None))
                .await;
            ready.wait_gone().await;
            let restored = match apply_task_xml(commands, &task.name, &tmp_xml, &original_xml).await
            {
                Ok(()) => run_windows_task(commands, &task.name).await,
                Err(r) => Err(r),
            };
            return Err(match restored {
                Ok(()) => format!("{e}; the task runs its earlier program again"),
                Err(r) => format!("{e}; restoring the earlier program failed too: {r}"),
            });
        }
        return Err(e);
    }

    Ok(if repoint {
        Refreshed::Repointed {
            was: current,
            target,
        }
    } else {
        Refreshed::Restarted
    })
}

async fn apply_task_xml(
    commands: &dyn ServiceCommands,
    task_name: &str,
    tmp_xml: &Path,
    xml: &str,
) -> Result<(), String> {
    std::fs::write(tmp_xml, utf16_le_bom(xml)).map_err(|e| e.to_string())?;
    let tmp_str = tmp_xml.to_string_lossy().into_owned();
    let res = commands
        .run(
            "schtasks",
            os(&["/Create", "/TN", task_name, "/XML", &tmp_str, "/F"], None),
        )
        .await;
    let _ = std::fs::remove_file(tmp_xml);
    res.map(|_| ())
}

async fn run_windows_task(commands: &dyn ServiceCommands, task_name: &str) -> Result<(), String> {
    let mut last = Ok(String::new());
    for attempt in 0..3 {
        if attempt > 0 {
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        last = commands
            .run("schtasks", os(&["/Run", "/TN", task_name], None))
            .await;
        if last.is_ok() {
            break;
        }
    }
    last.map(|_| ())
}

/// Waits for the restarted node to answer with the **exact** requested [PenImpl] within a bounded deadline, capturing
/// its [NodeStatus] so the supervisor can attach immediately without spawning a competing child.
pub struct ImplProbeReady<'a> {
    pub probe: &'a dyn SwitchProbe,
    pub timeout: Duration,
    pub expected: PenImpl,
    pub old_pid: Option<u32>,
    pub wait_budget: Duration,
    matched: Mutex<Option<NodeStatus>>,
}

impl<'a> ImplProbeReady<'a> {
    pub fn new(
        probe: &'a dyn SwitchProbe,
        timeout: Duration,
        expected: PenImpl,
        old_pid: Option<u32>,
    ) -> Self {
        Self {
            probe,
            timeout,
            expected,
            old_pid,
            wait_budget: Duration::from_secs(20),
            matched: Mutex::new(None),
        }
    }

    pub fn take_status(&self) -> Option<NodeStatus> {
        self.matched
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .take()
    }
}

impl NodeReady for ImplProbeReady<'_> {
    fn wait_ready<'b>(&'b self) -> ProbeFuture<'b, bool> {
        Box::pin(async move {
            let deadline = tokio::time::Instant::now() + self.wait_budget;
            loop {
                let answer = tokio::time::timeout(
                    self.timeout.max(Duration::from_millis(5)),
                    self.probe.identify(),
                )
                .await;
                let matched = match (self.expected, answer) {
                    (PenImpl::Rust, Ok(NodeAnswer::Rust(s))) => Some(s),
                    (PenImpl::Go, Ok(NodeAnswer::Go(s))) => Some(s),
                    _ => None,
                };
                if let Some(status) = matched
                    && (status.pid.is_none() || status.pid != self.old_pid)
                {
                    *self.matched.lock().unwrap_or_else(|p| p.into_inner()) = Some(status);
                    return true;
                }
                if tokio::time::Instant::now() >= deadline {
                    return false;
                }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
        })
    }

    fn wait_gone<'b>(&'b self) -> ProbeFuture<'b, ()> {
        Box::pin(async move {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            loop {
                let answer = tokio::time::timeout(
                    self.timeout.max(Duration::from_millis(5)),
                    self.probe.identify(),
                )
                .await;
                // a socket that hangs is still held by it
                let gone = matches!(
                    (self.expected, answer),
                    (_, Ok(NodeAnswer::Absent(_)))
                        | (PenImpl::Rust, Ok(NodeAnswer::Go(_)))
                        | (PenImpl::Go, Ok(NodeAnswer::Rust(_)))
                );
                if gone || tokio::time::Instant::now() >= deadline {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
    }

    fn wait_stopped<'b>(&'b self) -> ProbeFuture<'b, ()> {
        Box::pin(async move {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
            loop {
                let answer = tokio::time::timeout(
                    self.timeout.max(Duration::from_millis(5)),
                    self.probe.identify(),
                )
                .await;
                let old_still_running = match (self.expected, answer) {
                    (PenImpl::Rust, Ok(NodeAnswer::Go(_))) => true,
                    (PenImpl::Go, Ok(NodeAnswer::Rust(_))) => true,
                    (PenImpl::Rust, Ok(NodeAnswer::Rust(s)))
                    | (PenImpl::Go, Ok(NodeAnswer::Go(s))) => {
                        self.old_pid.is_some() && s.pid == self.old_pid
                    }
                    _ => false,
                };
                if !old_still_running || tokio::time::Instant::now() >= deadline {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct ReconcileKey {
    target: PathBuf,
    wanted: &'static str,
}

#[derive(Debug, Clone, Default)]
struct ReconcileEntry {
    attempts: u32,
    last_error: Option<String>,
}

/// Anti-loop reconciliation tracker per process, keyed by `(service target / node home, wanted PenImpl)`.
fn reconcile_attempts()
-> std::sync::MutexGuard<'static, std::collections::BTreeMap<ReconcileKey, ReconcileEntry>> {
    static TRIED: std::sync::OnceLock<
        std::sync::Mutex<std::collections::BTreeMap<ReconcileKey, ReconcileEntry>>,
    > = std::sync::OnceLock::new();
    TRIED
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|p| p.into_inner())
}

/// Claims one reconciliation attempt for `(target, wanted)` up to [MAX_RECONCILE_ATTEMPTS]. Returns `Ok(())` when
/// allowed, or `Err(last_error)` when this process has already exhausted attempts for this target and direction.
pub(super) fn claim_reconcile_attempt(
    target: &Path,
    wanted: PenImpl,
) -> Result<(), Option<String>> {
    let mut map = reconcile_attempts();
    let key = ReconcileKey {
        target: target.to_path_buf(),
        wanted: wanted.as_str(),
    };
    let entry = map.entry(key).or_default();
    if entry.attempts >= MAX_RECONCILE_ATTEMPTS {
        return Err(entry.last_error.clone());
    }
    entry.attempts = entry.attempts.saturating_add(1);
    Ok(())
}

/// Records the failure diagnostic for a previously claimed reconciliation attempt so later probes re-report it without
/// repeating service manager commands.
pub(super) fn record_reconcile_error(target: &Path, wanted: PenImpl, error: String) {
    let mut map = reconcile_attempts();
    let key = ReconcileKey {
        target: target.to_path_buf(),
        wanted: wanted.as_str(),
    };
    map.entry(key).or_default().last_error = Some(error);
}

/// Row 6 with a Rust service: nothing answers, and the goat2-pen-rust service installed for this node starts it.
pub const RUST_SERVICE_WAIT: &str = "pen impl rust: nothing answers yet; the goat2-pen-rust service installed for this node starts it (the host waits for it)";

/// Result of attempting to reconcile an installed OS background service to `cx.implementation`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReconcileOutcome {
    /// No installed OS service to reconcile.
    NotNeeded,
    /// The OS service was updated/restarted and the requested implementation answered on the control socket.
    Switched(NodeStatus),
    /// Reconciliation was refused (fail-closed, opaque external service, anti-loop bound) or failed; diagnostics have
    /// already been reported via `cx.report`.
    Failed(String),
}

/// Reconciles an installed OS Pen background service (macOS LaunchAgent, Linux systemd `--user`, or Windows Task
/// Scheduler logon task) to `cx.binary` for `cx.implementation` (`go -> rust` OR `rust -> go`), restarting the
/// service cleanly and waiting until the requested implementation answers.
///
/// Safety invariants:
/// - Fail-closed: if `cx.binary` is missing or not executable, touches NOTHING and reports the exact reason.
/// - Zero state loss: preserves `~/.goat2/pen/` (identity keys, paired machines) and writes no `down` marker.
/// - Anti-loop: bounded by [MAX_RECONCILE_ATTEMPTS] per `(service target, wanted PenImpl)` per process.
pub async fn reconcile_service(
    cx: &SwitchContext<'_>,
    probe: &dyn SwitchProbe,
    installed: InstalledService,
    old_pid: Option<u32>,
) -> ReconcileOutcome {
    let (from_impl, kind) = match installed {
        InstalledService::None => return ReconcileOutcome::NotNeeded,
        InstalledService::Go(kind) => (PenImpl::Go, kind),
        InstalledService::Rust(kind) => (PenImpl::Rust, kind),
    };
    let (key, label) = match &kind {
        ServiceKind::File(file, _) => (file.path.clone(), file.name.to_owned()),
        ServiceKind::WindowsTask(task) => (
            PathBuf::from(format!("windows-task:{}", task.name)),
            task.name.clone(),
        ),
        ServiceKind::External => {
            let why = match cx.implementation {
                PenImpl::Rust => "pen impl mismatch: rust requested, a Go goat2-pen service is installed for this node; run the opt-in on a scratch data home or remove the Go service first".to_owned(),
                PenImpl::Go => "an externally managed service of this node starts goat2-pen-rust; point it back at goat2-pen".to_owned(),
            };
            (cx.report)(Some(why.clone()));
            return ReconcileOutcome::Failed(why);
        }
    };

    // Fail-closed BEFORE claiming an attempt or running any OS command: never tear down or corrupt an existing service
    // when the requested target binary is absent or not executable.
    if !crate::pen_links::is_executable_file(cx.binary) {
        let why = format!(
            "pen impl mismatch: {} requested, {} is missing or not executable; left {} service {} untouched",
            cx.implementation.as_str(),
            cx.binary.display(),
            from_impl.as_str(),
            label,
        );
        tracing::warn!(
            target: "goat2_host::pen_supervisor",
            wanted = cx.implementation.as_str(),
            service = %label,
            binary = %cx.binary.display(),
            "refusing Pen service swap: requested binary is missing or not executable"
        );
        (cx.report)(Some(why.clone()));
        return ReconcileOutcome::Failed(why);
    }

    // Anti-loop guard: a crashing binary or failing service manager never loops launchctl/systemctl/schtasks.
    if let Err(cached) = claim_reconcile_attempt(&key, cx.implementation) {
        if let Some(ref why) = cached {
            (cx.report)(Some(why.clone()));
            return ReconcileOutcome::Failed(why.clone());
        }
        return ReconcileOutcome::Failed(format!(
            "this host already moved the {label} service to {} once and something pointed it back; it moves it again only after a restart",
            cx.implementation.as_str()
        ));
    }

    let ready = ImplProbeReady::new(probe, cx.probe_timeout, cx.implementation, old_pid);
    let result = match &kind {
        ServiceKind::File(file, home) => {
            refresh_service(file, cx.binary, home, cx.commands, &ready).await
        }
        ServiceKind::WindowsTask(task) => {
            refresh_windows_task(task, cx.binary, cx.pen_home, cx.commands, &ready).await
        }
        ServiceKind::External => unreachable!("handled above"),
    };

    match result {
        Ok(done) => {
            tracing::info!(
                target: "goat2_host::pen_supervisor",
                from = from_impl.as_str(),
                to = cx.implementation.as_str(),
                service = %label,
                ?done,
                "reconciled Pen service implementation"
            );
            ReconcileOutcome::Switched(ready.take_status().unwrap_or_default())
        }
        Err(e) => {
            let target_name = match cx.implementation {
                PenImpl::Rust => "goat2-pen-rust",
                PenImpl::Go => "goat2-pen",
            };
            let current_name = match from_impl {
                PenImpl::Rust => "goat2-pen-rust",
                PenImpl::Go => "goat2-pen",
            };
            let why = format!(
                "the {label} service of this node starts {current_name}; pointing it at {target_name} failed: {e}"
            );
            tracing::warn!(
                target: "goat2_host::pen_supervisor",
                from = from_impl.as_str(),
                to = cx.implementation.as_str(),
                service = %label,
                error = %e,
                "Pen service implementation reconciliation failed"
            );
            record_reconcile_error(&key, cx.implementation, why.clone());
            (cx.report)(Some(why.clone()));
            ReconcileOutcome::Failed(why)
        }
    }
}

/// Stops the node's service without changing its definition: it starts again at the next login, or when a host points it
/// somewhere. One the host was only told about is left alone.
pub(super) async fn stop_service(
    service: &InstalledService,
    commands: &dyn ServiceCommands,
) -> Result<(), String> {
    let (program, args) = match service.kind() {
        Some(ServiceKind::File(file, _)) => match file.manager {
            Manager::Launchd => {
                let job = format!("gui/{}/{}", uid(), file.name);
                ("launchctl", os(&["bootout", &job], None))
            }
            Manager::Systemd => ("systemctl", os(&["--user", "stop", file.name], None)),
        },
        Some(ServiceKind::WindowsTask(task)) => {
            ("schtasks", os(&["/End", "/TN", &task.name], None))
        }
        Some(ServiceKind::External) | None => return Ok(()),
    };
    commands.run(program, args).await.map(|_| ())
}

/// Points a `goat2-pen-rust` service (launchd, systemd, or Windows logon task) back at the bundled `goat2-pen` and
/// restarts it. Tried at most once per service definition and process; errors go to diagnostics.
pub async fn back_to_go(
    cx: &SwitchContext<'_>,
    probe: &dyn SwitchProbe,
    installed: InstalledService,
) -> ReconcileOutcome {
    if !installed.is_rust() {
        return ReconcileOutcome::NotNeeded;
    }
    reconcile_service(cx, probe, installed, None).await
}
