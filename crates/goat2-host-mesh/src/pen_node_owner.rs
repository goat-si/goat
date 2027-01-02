//! This machine's Pen service (macOS launchd, Linux systemd, Windows Task Scheduler) and moving it to the host's goat2-pen-rust:
//!
//! - Whose service is installed ([installed_service]), with the concrete definition to change.
//! - [reconcile_service] points it at goat2-pen-rust and restarts it, without touching the node's state, and puts the earlier
//!   program back when the new one does not come up.
//! - It touches nothing while goat2-pen-rust is missing or not executable, and tries each service at most
//!   [MAX_RECONCILE_ATTEMPTS] times per host process, so a crashing binary cannot loop launchctl, systemctl or schtasks.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::*;

/// The arguments every Pen Windows logon task runs its executable with (crates/goat2-pen-cli/install/pen-task.xml).
pub const WINDOWS_TASK_ARGS: &str = "up --supervise";

/// How often one service, or the unmanaged daemon of one node, may be moved per host process.
pub const MAX_RECONCILE_ATTEMPTS: u32 = 1;

/// Whether `program` (a path as a service names it, Windows separators too) is this channel's goat2-pen-rust. A bundle also
/// carries it as goat2-pen, the name of the Go program before it, so a file of that name counts when it is a copy of the
/// goat2-pen-rust beside it.
pub fn starts_rust(channel: PenChannel, program: &str) -> bool {
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    let rust = goat2_mesh::pen::binary_name(channel);
    let stem = |n: &str| {
        let n = n.to_ascii_lowercase();
        n.strip_suffix(".exe").map_or(n.clone(), str::to_owned)
    };
    stem(name) == stem(&rust)
        || std::fs::canonicalize(program)
            .is_ok_and(|file| same_bytes(&file, &file.with_file_name(&rust)))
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

/// Concrete handle to an installed Pen background service, so the host can change it.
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
    pub fn kind(&self) -> Option<&ServiceKind> {
        match self {
            InstalledService::None => None,
            InstalledService::Go(k) | InstalledService::Rust(k) => Some(k),
        }
    }

    pub fn is_go(&self) -> bool {
        matches!(self, InstalledService::Go(_))
    }

    /// Whether this host can change the definition.
    pub fn can_move(&self) -> bool {
        matches!(
            self.kind(),
            Some(ServiceKind::File(..) | ServiceKind::WindowsTask(..))
        )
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

/// The program `task` starts; Err for one the host cannot read or whose arguments someone changed.
fn windows_task_program(task: &WindowsTask) -> Result<PathBuf, String> {
    let (current, args) = parse_task_exec(&task.xml)
        .ok_or_else(|| "the Pen Windows task has no Command this host can read".to_owned())?;
    if args != WINDOWS_TASK_ARGS {
        return Err(
            "the Pen Windows task runs other arguments than goat2-pen up writes; left as it is"
                .into(),
        );
    }
    Ok(current)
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
    let current = windows_task_program(task)?;
    let target = allowed_target(&current, bundled, &task.home, temporary, "Pen Windows task")?;
    let repoint = target != current;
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

/// Waits for the restarted node to answer as goat2-pen-rust within a bounded deadline, and keeps its [NodeStatus] so the
/// supervisor can attach at once.
pub struct RustReady<'a> {
    pub probe: &'a dyn SwitchProbe,
    pub timeout: Duration,
    pub old_pid: Option<u32>,
    pub wait_budget: Duration,
    matched: Mutex<Option<NodeStatus>>,
}

impl<'a> RustReady<'a> {
    pub fn new(probe: &'a dyn SwitchProbe, timeout: Duration, old_pid: Option<u32>) -> Self {
        Self {
            probe,
            timeout,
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

    /// Asks until `done` accepts an answer (None: no answer in time) or `budget` ends; whether it did.
    async fn poll(
        &self,
        budget: Duration,
        every: Duration,
        done: impl Fn(Option<NodeAnswer>) -> bool,
    ) -> bool {
        let deadline = tokio::time::Instant::now() + budget;
        loop {
            let timeout = self.timeout.max(Duration::from_millis(5));
            let answer = tokio::time::timeout(timeout, self.probe.identify()).await;
            if done(answer.ok()) {
                return true;
            }
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::time::sleep(every).await;
        }
    }
}

impl NodeReady for RustReady<'_> {
    fn wait_ready<'b>(&'b self) -> ProbeFuture<'b, bool> {
        Box::pin(self.poll(
            self.wait_budget,
            Duration::from_millis(250),
            |answer| match answer {
                Some(NodeAnswer::Rust(s)) if s.pid.is_none() || s.pid != self.old_pid => {
                    *self.matched.lock().unwrap_or_else(|p| p.into_inner()) = Some(s);
                    true
                }
                _ => false,
            },
        ))
    }

    fn wait_gone<'b>(&'b self) -> ProbeFuture<'b, ()> {
        Box::pin(async move {
            // a socket that hangs is still held by it
            self.poll(
                Duration::from_secs(10),
                Duration::from_millis(100),
                |answer| matches!(answer, Some(NodeAnswer::Absent(_) | NodeAnswer::Go(_))),
            )
            .await;
        })
    }

    fn wait_stopped<'b>(&'b self) -> ProbeFuture<'b, ()> {
        Box::pin(async move {
            self.poll(
                Duration::from_secs(5),
                Duration::from_millis(100),
                |answer| match answer {
                    Some(NodeAnswer::Go(_)) => false,
                    Some(NodeAnswer::Rust(s)) => self.old_pid.is_none() || s.pid != self.old_pid,
                    _ => true,
                },
            )
            .await;
        })
    }
}

#[derive(Debug, Clone, Default)]
struct ReconcileEntry {
    attempts: u32,
    last_error: Option<String>,
}

/// What this process already moved, keyed by the service's definition or, for a daemon no service runs, the node's folder.
fn reconcile_attempts()
-> std::sync::MutexGuard<'static, std::collections::BTreeMap<PathBuf, ReconcileEntry>> {
    static TRIED: Mutex<std::collections::BTreeMap<PathBuf, ReconcileEntry>> =
        Mutex::new(std::collections::BTreeMap::new());
    TRIED.lock().unwrap_or_else(|p| p.into_inner())
}

/// Claims one of [MAX_RECONCILE_ATTEMPTS] for `target`; Err carries the last failure once they are used up.
pub(super) fn claim_reconcile_attempt(target: &Path) -> Result<(), Option<String>> {
    let mut map = reconcile_attempts();
    let entry = map.entry(target.to_path_buf()).or_default();
    if entry.attempts >= MAX_RECONCILE_ATTEMPTS {
        return Err(entry.last_error.clone());
    }
    entry.attempts += 1;
    Ok(())
}

/// Keeps the failure of a claimed attempt, so later probes report it again without repeating service manager commands.
pub(super) fn record_reconcile_error(target: &Path, error: String) {
    reconcile_attempts()
        .entry(target.to_path_buf())
        .or_default()
        .last_error = Some(error);
}

/// The key of `service` in [reconcile_attempts] and its name; None when the host cannot change it.
fn service_key(service: &InstalledService) -> Option<(PathBuf, String)> {
    match service.kind()? {
        ServiceKind::File(file, _) => Some((file.path.clone(), file.name.to_owned())),
        ServiceKind::WindowsTask(task) => Some((
            PathBuf::from(format!("windows-task:{}", task.name)),
            task.name.clone(),
        )),
        ServiceKind::External => None,
    }
}

/// Whether [reconcile_service] would act on `service` now.
pub(super) fn may_reconcile(cx: &SwitchContext<'_>, service: &InstalledService) -> bool {
    crate::pen_links::is_executable_file(cx.binary)
        && service_key(service).is_some_and(|(key, _)| {
            reconcile_attempts()
                .get(&key)
                .is_none_or(|entry| entry.attempts < MAX_RECONCILE_ATTEMPTS)
        })
}

/// Whether [reconcile_service] may move `service`, found out without changing anything: the caller stops a running daemon
/// for it only then.
pub(super) async fn check_movable(
    cx: &SwitchContext<'_>,
    service: &InstalledService,
) -> Result<(), String> {
    let temporary = Temporary::of_this_process();
    let target = match service.kind() {
        Some(ServiceKind::File(file, home)) => {
            let (current, _) = service_program(file, home, cx.commands).await?;
            allowed_target(&current, cx.binary, home, &temporary, "Pen service")
        }
        Some(ServiceKind::WindowsTask(task)) => {
            let current = windows_task_program(task)?;
            allowed_target(
                &current,
                cx.binary,
                &task.home,
                &temporary,
                "Pen Windows task",
            )
        }
        Some(ServiceKind::External) | None => {
            Err("a service manager this host does not change runs it".into())
        }
    };
    target.map(|_| ())
}

/// Points an installed Pen service at `cx.binary`, restarts it and waits until goat2-pen-rust answers. The node's folder
/// (identity, mesh, paired machines) is not touched and no `down` marker is written. Err, reported to diagnostics already:
/// it was refused before anything changed, or it failed and the earlier program was put back.
pub async fn reconcile_service(
    cx: &SwitchContext<'_>,
    probe: &dyn SwitchProbe,
    installed: InstalledService,
    old_pid: Option<u32>,
) -> Result<NodeStatus, String> {
    let refuse = |why: String| {
        (cx.report)(Some(why.clone()));
        Err(why)
    };
    let Some((key, label)) = service_key(&installed) else {
        return refuse("a service manager this host does not change runs this Pen node".into());
    };
    // Before claiming an attempt or running any command: an existing service is never touched for a missing program.
    if !crate::pen_links::is_executable_file(cx.binary) {
        return refuse(format!(
            "{} is missing or not executable; left the {label} service as it is",
            cx.binary.display()
        ));
    }
    if let Err(earlier) = claim_reconcile_attempt(&key) {
        return refuse(earlier.unwrap_or_else(|| {
            format!("this host already restarted the {label} service on goat2-pen-rust once; it does so again only after a restart")
        }));
    }
    let systemd_unit = match installed.kind() {
        Some(ServiceKind::File(file, _)) if file.manager == Manager::Systemd => Some(file.name),
        _ => None,
    };
    let ready = RustReady::new(probe, cx.probe_timeout, old_pid);
    let result = match installed.kind() {
        Some(ServiceKind::File(file, home)) => {
            refresh_service(file, cx.binary, home, cx.commands, &ready).await
        }
        Some(ServiceKind::WindowsTask(task)) => {
            refresh_windows_task(task, cx.binary, cx.pen_home, cx.commands, &ready).await
        }
        Some(ServiceKind::External) | None => unreachable!("service_key has none"),
    };
    match result {
        Ok(done) => {
            if let Some(unit) = systemd_unit {
                let report = cleanup_linux_systemd_units(
                    cx.commands,
                    &[unit],
                    SystemdLifecyclePhase::Upgrade,
                )
                .await;
                if !report.errors.is_empty() {
                    tracing::warn!(target: "goat2_host::pen_supervisor", service = %label, errors = ?report.errors, "systemd upgrade cleanup reported errors");
                }
            }
            tracing::info!(target: "goat2_host::pen_supervisor", service = %label, ?done, "the Pen service runs this host's goat2-pen-rust");
            Ok(ready.take_status().unwrap_or_default())
        }
        Err(e) => {
            let why = format!("moving the {label} service to goat2-pen-rust failed: {e}");
            tracing::warn!(target: "goat2_host::pen_supervisor", service = %label, error = %e, "moving the Pen service failed");
            record_reconcile_error(&key, why.clone());
            refuse(why)
        }
    }
}

/// Stops the node's service without changing its definition: it starts again at the next login, or when a host points it
/// somewhere. Err, with nothing run, for one the host was only told about or whose arguments someone changed.
pub(super) async fn stop_service(
    service: &InstalledService,
    commands: &dyn ServiceCommands,
) -> Result<(), String> {
    match service.kind() {
        Some(ServiceKind::File(file, home)) => {
            service_program(file, home, commands).await?;
        }
        Some(ServiceKind::WindowsTask(task)) => {
            windows_task_program(task)?;
        }
        Some(ServiceKind::External) | None => {
            return Err("this host does not change the service manager of this Pen node".into());
        }
    }
    let systemd_unit = match service.kind() {
        Some(ServiceKind::File(file, _)) if file.manager == Manager::Systemd => Some(file.name),
        _ => None,
    };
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
        Some(ServiceKind::External) | None => unreachable!("refused above"),
    };
    commands.run(program, args).await.map(|_| ())?;
    if let Some(unit) = systemd_unit {
        let report =
            cleanup_linux_systemd_units(commands, &[unit], SystemdLifecyclePhase::Shutdown).await;
        if !report.errors.is_empty() {
            tracing::warn!(target: "goat2_host::pen_supervisor", unit = %unit, errors = ?report.errors, "systemd shutdown cleanup reported errors");
        }
    }
    Ok(())
}
