//! `goat2 host restart` (#7237): stop the host of one data folder and see another start of it answer.
//!
//! Nothing here signals a process. The host is asked to stop over its authenticated lifecycle routes, on the
//! connection that has just proven it is the one `host.json` records. Without `force` the host itself decides that
//! no thread works, with admission of new runs closed ([crate::app_host_lifecycle::Lifecycle::stop_if_idle]).
//!
//! Who starts the next host is known before the old one stops: the app that owns it, the service manager that runs
//! it, or this process. In the last case nothing is stopped unless this process can finish the job.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::config::HostOwner;
use crate::host_process::{HostJson, LocalConn, read_host_json, record_gone};

/// One proof and the request it authorizes.
const EXCHANGE: Duration = Duration::from_secs(10);
/// A host closing down ends its engines, Pen, speech and computer use one after the other; launchd allows 90 s.
const STOP_WAIT: Duration = Duration::from_secs(180);
/// How long the next host may take, counted from the end of the old one.
const COME_BACK: Duration = Duration::from_secs(90);
const POLL: Duration = Duration::from_millis(250);
/// Between two tries to start a host.
const RETRY: Duration = Duration::from_secs(5);
/// What a host that was started late still gets to answer.
const FIRST_ANSWER: Duration = Duration::from_secs(30);

/// What to restart, and what only the caller knows.
pub struct Request<'a> {
    pub data_dir: &'a Path,
    /// Stop it also while threads work.
    pub force: bool,
    /// The `goat2-host` installed beside the caller.
    pub sibling: Option<PathBuf>,
    /// Whether the caller runs inside the process with this pid, and so ends with it. None: the system does not say.
    pub inside: &'a dyn Fn(u32) -> Option<bool>,
}

/// Why there is no fresh host, with a code a script can read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub code: &'static str,
    pub message: String,
}

fn refuse<T>(code: &'static str, message: impl Into<String>) -> Result<T, Refusal> {
    Err(Refusal {
        code,
        message: message.into(),
    })
}

/// Who starts the next host.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Starter {
    /// The desktop app that owns the host starts it again when it ends.
    App,
    /// launchd or systemd runs this very process and keeps it alive.
    Manager,
    /// This process: through the installed service when there is one, else `program` itself.
    Caller { installed: bool, program: PathBuf },
}

/// An accepted stop.
struct Stopping {
    /// Threads whose work it ends.
    interrupted: u64,
    /// `host`: the host found itself idle under its fence. `read`: an older host, whose count was read just before.
    /// `skipped`: forced.
    idle_check: &'static str,
}

/// Restarts the host of `request.data_dir` and reports the old and the new one.
pub fn restart(request: &Request<'_>) -> Result<Value, Refusal> {
    let old = recorded(request.data_dir)?;
    // Proven before anything else is asked or refused, and again on the connection that carries the stop.
    drop(prove(&old, request.data_dir)?);
    // From here the spelling the host was started with: a service is named after that text.
    let dir = Path::new(&old.data_dir);
    let program = program(&old, request.sibling.as_deref());
    let status = service_status(&old, dir, program.as_deref())?;
    let starter = starter(request, &old, &status, program.clone())?;
    let exit = Exit::watch(&old)?;
    if matches!(starter, Starter::Caller { .. }) {
        outlive_the_terminal();
    }
    let stopping = stop(&old, dir, request.force)?;
    let started = match &starter {
        Starter::App | Starter::Manager => match wait_for_next(dir, &old, &exit) {
            Some(next) => Started {
                next,
                pid: None,
                service_error: None,
            },
            None if !exit.happened(&old) => {
                return refuse("host_still_closing", still_closing(&old));
            }
            // Its app or service did not start one in time, so this process does.
            None => {
                let installed = status["installed"] == true;
                start_next(dir, &old, installed, program.as_deref())?
            }
        },
        Starter::Caller { installed, program } => {
            wait_for_exit(dir, &old, &exit)?;
            start_next(dir, &old, *installed, Some(program))?
        }
    };
    let next = settled(dir, &old, started.next)?;
    if next.startup == "failed" {
        return refuse(
            "host_startup_failed",
            format!(
                "The new host (pid {}) answers, but its recovery failed, so it runs no work. Its log is in {}.",
                next.record.pid,
                dir.join("logs").display()
            ),
        );
    }
    let new = &next.record;
    Ok(json!({
        "restarted": true,
        "previous": { "pid": old.pid, "version": old.version },
        "pid": new.pid,
        "port": new.port,
        "version": new.version,
        "owner": new.owner,
        "startup": next.startup,
        "startedBy": if started.pid == Some(new.pid) {
            "goat2"
        } else if new.owner == HostOwner::App {
            "app"
        } else {
            "service"
        },
        "interruptedThreads": stopping.interrupted,
        "idleCheck": stopping.idle_check,
        "serviceError": started.service_error,
    }))
}

fn recorded(dir: &Path) -> Result<HostJson, Refusal> {
    let path = dir.join("host.json");
    if let Some(record) = read_host_json(&path) {
        return Ok(record);
    }
    match std::fs::symlink_metadata(&path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            refuse("host_not_running", not_running(dir))
        }
        _ => refuse(
            "host_not_proven",
            format!(
                "{} cannot be read as a host record. Nothing was stopped.",
                path.display()
            ),
        ),
    }
}

fn not_running(dir: &Path) -> String {
    format!(
        "No host runs for {}. Open GOAT to start one, or run: goat2-host serve --data-dir '{}'",
        dir.display(),
        dir.display()
    )
}

fn still_closing(old: &HostJson) -> String {
    format!(
        "The host (pid {}) accepted the stop but has not exited after {} s. No new host was started. Start one once it has exited.",
        old.pid,
        STOP_WAIT.as_secs()
    )
}

/// Whether two spellings name one folder.
fn same_folder(recorded: &str, dir: &Path) -> bool {
    crate::windows_system::same_data_dir(Some(recorded), dir)
        || matches!(
            (std::fs::canonicalize(recorded), std::fs::canonicalize(dir)),
            (Ok(a), Ok(b)) if a == b
        )
}

/// A connection whose peer has just answered as the host `record` names, and what it answered.
fn answering(record: &HostJson, dir: &Path) -> Option<(LocalConn, Value)> {
    let mut conn = LocalConn::open(record.port, EXCHANGE)?;
    let (200, health) = conn.request("GET", "/health", None)? else {
        return None;
    };
    let owner = match record.owner {
        HostOwner::App => "app",
        HostOwner::Service => "service",
    };
    (!record.instance.is_empty()
        && health["instance"].as_str() == Some(record.instance.as_str())
        && health["pid"].as_u64() == Some(u64::from(record.pid))
        && health["owner"].as_str() == Some(owner)
        && same_folder(&record.data_dir, dir)
        && health["dataDir"]
            .as_str()
            .is_some_and(|d| same_folder(d, dir)))
    .then_some((conn, health))
}

fn prove(record: &HostJson, dir: &Path) -> Result<LocalConn, Refusal> {
    if let Some((conn, _)) = answering(record, dir) {
        return Ok(conn);
    }
    if record_gone(record) {
        return refuse("host_not_running", not_running(dir));
    }
    refuse(
        "host_not_proven",
        format!(
            "The process host.json names (pid {}) does not answer as this folder's host. Nothing was stopped.",
            record.pid
        ),
    )
}

/// What the service manager says about this folder's service; null for a host an app owns.
fn service_status(old: &HostJson, dir: &Path, program: Option<&Path>) -> Result<Value, Refusal> {
    if old.owner != HostOwner::Service {
        return Ok(Value::Null);
    }
    let Some(program) = program else {
        return missing_program();
    };
    let unknown = |why: &str| {
        refuse(
            "service_unknown",
            format!("Cannot tell whether a service runs this host ({why}). Nothing was stopped."),
        )
    };
    match service_command(program, "status", dir) {
        // No manager answers here. A host it had started would still be in its unit.
        Ok(status) if status["installed"].is_null() && in_service_unit(old.pid, dir) => {
            unknown("its service manager does not answer")
        }
        Ok(status) => Ok(status),
        Err(why) => unknown(&why),
    }
}

/// Whether systemd started `pid` as this folder's service, from its control group.
fn in_service_unit(pid: u32, dir: &Path) -> bool {
    let unit = format!("/{}.service", crate::service::unit_base(dir));
    cfg!(target_os = "linux")
        && std::fs::read_to_string(format!("/proc/{pid}/cgroup"))
            .is_ok_and(|groups| groups.lines().any(|group| group.contains(&unit)))
}

fn missing_program<T>() -> Result<T, Refusal> {
    refuse(
        "missing_host_bin",
        "Cannot find the goat2-host program to start again. Nothing was stopped.",
    )
}

fn starter(
    request: &Request<'_>,
    old: &HostJson,
    status: &Value,
    program: Option<PathBuf>,
) -> Result<Starter, Refusal> {
    if old.owner == HostOwner::App && old.owner_id.is_some() {
        return Ok(Starter::App);
    }
    // A Windows task is not started again after a clean exit.
    let pid = u64::from(old.pid);
    if !cfg!(windows) && status["running"] == true && status["mainPid"].as_u64() == Some(pid) {
        return Ok(Starter::Manager);
    }
    if (request.inside)(old.pid) != Some(false) {
        return refuse(
            "inside_host",
            "This command runs inside the host it would stop (a GOAT thread or terminal), or this machine does not say. It would end with the host, so nobody would start the next one. Run it from another terminal or over SSH. Nothing was stopped.",
        );
    }
    let Some(program) = program else {
        return missing_program();
    };
    if let Err(why) = crate::service::windows_detached::server_start_preflight(&program) {
        return refuse(
            "cannot_outlive",
            format!(
                "A host started here would end with this session ({why}). Nothing was stopped. To restart it, run 'goat2-host stop' and then start the host again."
            ),
        );
    }
    Ok(Starter::Caller {
        installed: status["installed"] == true,
        program,
    })
}

/// The program to start: the one the old host runs (or what an update put in its place), else the one beside
/// the caller. Only an existing `goat2-host`. When both are versions of one install, the caller's: its launchers
/// name the version an update has switched to.
fn program(old: &HostJson, sibling: Option<&Path>) -> Option<PathBuf> {
    choose_program(running_program(old.pid), sibling)
}

/// `<prefix>/versions` of a managed `<prefix>/versions/<version>/goat2-host`.
fn versions_folder(program: &Path) -> Option<PathBuf> {
    let program = std::fs::canonicalize(program).ok()?;
    let versions = program.parent()?.parent()?;
    (versions.file_name()? == "versions").then(|| versions.to_path_buf())
}

fn choose_program(running: Option<PathBuf>, sibling: Option<&Path>) -> Option<PathBuf> {
    let usable =
        |path: &Path| path.file_stem().is_some_and(|name| name == "goat2-host") && path.is_file();
    let sibling = sibling.filter(|path| usable(path)).map(Path::to_path_buf);
    let Some(running) = running.filter(|path| usable(path)) else {
        return sibling;
    };
    let install = versions_folder(&running);
    match sibling {
        Some(sibling) if install.is_some() && versions_folder(&sibling) == install => Some(sibling),
        _ => Some(running),
    }
}

#[cfg(target_os = "linux")]
fn running_program(pid: u32) -> Option<PathBuf> {
    let path = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    // The kernel marks a file an update has replaced; the new one has its path.
    match path.to_str().and_then(|p| p.strip_suffix(" (deleted)")) {
        Some(replaced) => Some(PathBuf::from(replaced)),
        None => Some(path),
    }
}

#[cfg(target_os = "macos")]
fn running_program(pid: u32) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let pid = libc::c_int::try_from(pid).ok()?;
    let mut buf = vec![0u8; 4096];
    let size = u32::try_from(buf.len()).ok()?;
    // SAFETY: proc_pidpath writes at most `size` bytes into `buf` and returns how many it wrote.
    let written = unsafe { libc::proc_pidpath(pid, buf.as_mut_ptr().cast(), size) };
    buf.truncate(usize::try_from(written).ok().filter(|n| *n > 0)?);
    Some(PathBuf::from(std::ffi::OsString::from_vec(buf)))
}

#[cfg(windows)]
fn running_program(pid: u32) -> Option<PathBuf> {
    crate::service::windows_process::executable(pid).ok()
}

#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
fn running_program(_: u32) -> Option<PathBuf> {
    None
}

/// Tells when the old host has exited, held from before its stop.
struct Exit {
    /// Windows has no pid probe that survives reuse.
    #[cfg(windows)]
    handle: crate::host_process::ProcessHandle,
}

impl Exit {
    #[cfg(windows)]
    fn watch(old: &HostJson) -> Result<Self, Refusal> {
        match crate::host_process::ProcessHandle::open(old.pid) {
            Some(handle) => Ok(Self { handle }),
            None => refuse(
                "host_not_proven",
                format!(
                    "Cannot open pid {} to see it end (it may run as an administrator). Nothing was stopped.",
                    old.pid
                ),
            ),
        }
    }

    #[cfg(not(windows))]
    #[allow(clippy::unnecessary_wraps)] // reason: one signature for both systems
    fn watch(_: &HostJson) -> Result<Self, Refusal> {
        Ok(Self {})
    }

    #[cfg(windows)]
    fn happened(&self, _: &HostJson) -> bool {
        self.handle.wait(Duration::ZERO)
    }

    #[cfg(not(windows))]
    fn happened(&self, old: &HostJson) -> bool {
        record_gone(old)
    }
}

/// Between the stop and the start this process is the only one that brings a host back, so a closed terminal, a
/// dropped SSH session or Ctrl+C does not end it (SIGTERM does). A handler and not `SIG_IGN`, which the new host and
/// everything it starts would inherit.
fn outlive_the_terminal() {
    #[cfg(unix)]
    {
        extern "C" fn go_on(_: libc::c_int) {}
        let handler = go_on as extern "C" fn(libc::c_int) as libc::sighandler_t;
        for signal in [libc::SIGHUP, libc::SIGINT] {
            // SAFETY: the handler does nothing, so it is safe at any moment.
            unsafe { libc::signal(signal, handler) };
        }
    }
}

/// Asks the proven host to stop.
fn stop(old: &HostJson, dir: &Path, force: bool) -> Result<Stopping, Refusal> {
    let mut conn = prove(old, dir)?;
    let Some(token) = old.token.as_deref() else {
        return refuse(
            "host_not_proven",
            "host.json gives no token. Nothing was stopped.",
        );
    };
    let busy_now = |conn: &mut LocalConn| match conn.request("GET", "/lifecycle", Some(token)) {
        Some((200, answer)) => answer["busyThreads"].as_u64(),
        _ => None,
    };
    let (interrupted, idle_check) = if force {
        (busy_now(&mut conn).unwrap_or(0), "skipped")
    } else {
        let headers = format!(
            "x-goat-host-instance: {}\r\nx-goat-explicit-stop: 1\r\nx-goat-replacement-version: {}\r\n",
            old.instance,
            goat2_host_kit::build_info::version()
        );
        let answer = conn.request_with("POST", "/lifecycle/stop-if-idle", Some(token), &headers);
        match answer {
            Some((200, _)) => return Ok(idle("host")),
            Some((409, answer)) => match answer["refused"].as_str() {
                Some("busy") => return busy(answer["busyThreads"].as_u64()),
                Some("stopping") => return Ok(idle("host")),
                // A host from before the explicit stop: it refuses every caller but its own app.
                Some("detached" | "incompatible_replacement") => match busy_now(&mut conn) {
                    Some(0) => (0, "read"),
                    count => return busy(count),
                },
                _ => return refused_stop(409),
            },
            Some((code, _)) => return refused_stop(code),
            None if accepted_anyway(old, dir, token) => return Ok(idle("host")),
            None => return unanswered(),
        }
    };
    match conn.request("POST", "/lifecycle/stop", Some(token)) {
        Some((200, _)) => {}
        Some((code, _)) => return refused_stop(code),
        None if accepted_anyway(old, dir, token) => {}
        None => return unanswered(),
    }
    Ok(Stopping {
        interrupted,
        idle_check,
    })
}

fn idle(idle_check: &'static str) -> Stopping {
    Stopping {
        interrupted: 0,
        idle_check,
    }
}

fn busy(count: Option<u64>) -> Result<Stopping, Refusal> {
    let Some(count) = count else {
        return refuse(
            "host_not_proven",
            "The host did not say whether threads are working. Nothing was stopped.",
        );
    };
    refuse(
        "host_busy",
        format!(
            "{count} thread{} working on this host. Nothing was stopped. Wait until the work ends, or use --force to interrupt it.",
            if count == 1 { " is" } else { "s are" }
        ),
    )
}

fn refused_stop(code: u16) -> Result<Stopping, Refusal> {
    refuse(
        "host_stop_refused",
        format!("The host refused to stop (HTTP {code})."),
    )
}

fn unanswered() -> Result<Stopping, Refusal> {
    refuse(
        "host_stop_unanswered",
        "The host did not answer the stop and still runs. Try again.",
    )
}

/// The answer to a stop can be lost to the stop itself: whether the host is ending all the same.
fn accepted_anyway(old: &HostJson, dir: &Path, token: &str) -> bool {
    let until = Instant::now() + Duration::from_secs(5);
    while Instant::now() < until {
        if record_gone(old) {
            return true;
        }
        if let Some((mut conn, _)) = answering(old, dir)
            && let Some((200, answer)) = conn.request("GET", "/lifecycle", Some(token))
            && answer["stopping"] == true
        {
            return true;
        }
        std::thread::sleep(POLL);
    }
    false
}

/// Another start of this folder's host that answers.
struct Next {
    record: HostJson,
    /// `recovering`, `operational` or `failed`.
    startup: String,
}

/// Whether the new host's recovery ended: it answers from its first moment, and runs work only after that. One that
/// is still at it after the wait is reported as such.
fn settled(dir: &Path, old: &HostJson, first: Next) -> Result<Next, Refusal> {
    let until = Instant::now() + COME_BACK;
    let mut next = Some(first);
    loop {
        let late = Instant::now() >= until;
        match next {
            Some(next) if late || next.startup != "recovering" => return Ok(next),
            None if late => {
                return refuse(
                    "host_not_back",
                    format!(
                        "A new host answered, then stopped answering. {}",
                        not_running(dir)
                    ),
                );
            }
            _ => std::thread::sleep(POLL),
        }
        next = next_host(dir, old);
    }
}

fn next_host(dir: &Path, old: &HostJson) -> Option<Next> {
    let record = read_host_json(&dir.join("host.json"))?;
    if record.instance == old.instance {
        return None;
    }
    let (_, health) = answering(&record, dir)?;
    let startup = health["startup"]["phase"].as_str().unwrap_or("unknown");
    Some(Next {
        startup: startup.to_owned(),
        record,
    })
}

/// Waits for the host its app or service manager starts.
fn wait_for_next(dir: &Path, old: &HostJson, exit: &Exit) -> Option<Next> {
    let mut until = Instant::now() + STOP_WAIT;
    let mut exited = false;
    loop {
        if let Some(next) = next_host(dir, old) {
            return Some(next);
        }
        if !exited && exit.happened(old) {
            exited = true;
            until = Instant::now() + COME_BACK;
        }
        if Instant::now() >= until {
            return None;
        }
        std::thread::sleep(POLL);
    }
}

/// Waits until the old host has let go of the folder, or another one already serves it.
fn wait_for_exit(dir: &Path, old: &HostJson, exit: &Exit) -> Result<(), Refusal> {
    let until = Instant::now() + STOP_WAIT;
    loop {
        if next_host(dir, old).is_some()
            || (exit.happened(old) && crate::host_process::ensure_host_absent(dir).is_ok())
        {
            return Ok(());
        }
        if Instant::now() >= until {
            return refuse("host_still_closing", still_closing(old));
        }
        std::thread::sleep(POLL);
    }
}

/// The next host as this process started it.
struct Started {
    next: Next,
    /// The process this started when it is that host itself; None through the service.
    pid: Option<u32>,
    /// Why the installed service did not start it.
    service_error: Option<String>,
}

fn start_next(
    dir: &Path,
    old: &HostJson,
    installed: bool,
    program: Option<&Path>,
) -> Result<Started, Refusal> {
    let mut service_error = None;
    let mut why = "goat2-host was not found".to_owned();
    if let Some(program) = program {
        if installed {
            match start_service(dir, old, program, COME_BACK) {
                Ok(next) => {
                    return Ok(Started {
                        next,
                        pid: None,
                        service_error,
                    });
                }
                Err(error) => service_error = Some(error),
            }
        }
        match start_directly(dir, old, program) {
            Ok((next, pid)) => {
                return Ok(Started {
                    next,
                    pid: Some(pid),
                    service_error,
                });
            }
            Err(error) => why = error,
        }
    }
    if let Some(error) = service_error {
        why = format!("its service failed ({error}), and started directly {why}");
    }
    refuse(
        "host_not_back",
        format!(
            "The old host stopped, but no new one answers: {why}. {}",
            not_running(dir)
        ),
    )
}

/// Starts the installed service, unless its manager already runs a process that is on its way (a slow start, or a
/// `serve --wait` taking over): restarting that one could interrupt it.
fn start_service(
    dir: &Path,
    old: &HostJson,
    program: &Path,
    wait: Duration,
) -> Result<Next, String> {
    let until = Instant::now() + wait;
    let mut tried: Option<Instant> = None;
    let mut why = "its service did not start it".to_owned();
    loop {
        if let Some(next) = next_host(dir, old) {
            return Ok(next);
        }
        if Instant::now() >= until {
            return Err(why);
        }
        if tried.is_none_or(|at| at.elapsed() >= RETRY) {
            tried = Some(Instant::now());
            let live = service_command(program, "status", dir)
                .is_ok_and(|status| status["mainPid"].as_u64().is_some_and(|pid| pid != 0));
            if !live && let Err(error) = service_command(program, "restart", dir) {
                why = error;
            }
        }
        std::thread::sleep(POLL);
    }
}

/// `goat2-host service <verb>` and its report. Run by the host program, never in this process: a Windows task belongs to
/// the program that asks, and `goat2` would read its own host's task as another program's. The verb bounds itself.
fn service_command(program: &Path, verb: &str, dir: &Path) -> Result<Value, String> {
    use goat2_engine_api::spawn_guard::{NoConsoleWindow, spawn_locked};
    use std::process::{Command, Stdio};
    let mut cmd = Command::new(program);
    cmd.args(["service", verb, "--data-dir"])
        .arg(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // A terminal that closes ends its foreground group only.
        cmd.process_group(0);
    }
    cmd.no_console_window();
    goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
    let output = spawn_locked(|| cmd.spawn())
        .and_then(std::process::Child::wait_with_output)
        .map_err(|e| format!("{} could not run: {e}", program.display()))?;
    if output.status.success() {
        return serde_json::from_slice(&output.stdout)
            .map_err(|_| format!("service {verb} gave no readable report"));
    }
    Err(crate::ssh::host_prepare::command_output_detail(
        &String::from_utf8_lossy(&output.stderr),
        None,
    ))
}

/// Starts `program serve` for the folder at the old port, detached from this process, again when it ends before any
/// host answers (the folder can still be held for a moment).
fn start_directly(dir: &Path, old: &HostJson, program: &Path) -> Result<(Next, u32), String> {
    let log = dir.join("service.log");
    let start = || crate::update::spawn_server(program, dir, Some(old.port), true);
    // On Windows a start can fail for a moment (Task Scheduler, a scanner that holds the file).
    let retry = cfg!(windows).then_some(RETRY);
    let until = Instant::now() + COME_BACK;
    let (next, server) = start_until(until, retry, || next_host(dir, old), start, &log)?;
    // A task gives no pid: the host that answers after its start is the one it runs.
    let pid = server.map_or(0, |s| s.pid().unwrap_or(next.record.pid));
    Ok((next, pid))
}

/// Starts a host with `start` until `next` sees one answer, and again when it ends at once. The old host is already
/// stopped, so a start that fails is tried again after `retry` until `until`; without `retry` it is the answer.
fn start_until<N>(
    mut until: Instant,
    retry: Option<Duration>,
    mut next: impl FnMut() -> Option<N>,
    mut start: impl FnMut() -> Result<crate::update::SpawnedServer, String>,
    log: &Path,
) -> Result<(N, Option<crate::update::SpawnedServer>), String> {
    let mut server: Option<crate::update::SpawnedServer> = None;
    let mut started_once = false;
    let mut next_try = Instant::now();
    let mut why = "it did not answer in time".to_owned();
    loop {
        if let Some(next) = next() {
            return Ok((next, server));
        }
        let now = Instant::now();
        if now >= until {
            return Err(why);
        }
        if let Some(running) = &mut server {
            if let Some(status) = running.ended() {
                why = format!(
                    "the new host ended at once ({status}), see {}",
                    log.display()
                );
                server = None;
                next_try = now + RETRY;
            }
        } else if now >= next_try {
            match (start(), retry) {
                (Ok(started), _) => {
                    server = Some(started);
                    if retry.is_some() && !std::mem::replace(&mut started_once, true) {
                        until = until.max(Instant::now() + FIRST_ANSWER);
                    }
                }
                (Err(e), None) => return Err(e),
                (Err(e), Some(pause)) => {
                    why = e;
                    next_try = Instant::now() + pause;
                }
            }
        }
        std::thread::sleep(POLL);
    }
}

#[cfg(all(test, unix))]
#[path = "host_restart_tests.rs"]
mod tests;

#[cfg(test)]
mod start_tests {
    use super::*;

    /// The old host is stopped by now: one failed start must not end the restart.
    #[test]
    fn a_start_that_fails_is_tried_again_until_the_host_answers() {
        let tries = std::cell::Cell::new(0);
        let start = || {
            tries.set(tries.get() + 1);
            match tries.get() {
                1 => Err("Task Scheduler did not start it".to_owned()),
                _ => Ok(crate::update::SpawnedServer::Task(
                    "\\goat2-server-1-2".into(),
                )),
            }
        };
        let next = || (tries.get() > 1).then_some("answers");
        let soon = Instant::now() + Duration::from_secs(20);
        let log = Path::new("service.log");
        let done = start_until(soon, Some(Duration::ZERO), next, start, log);
        assert_eq!(done.map(|(next, _)| next), Ok("answers"));
        assert_eq!(tries.get(), 2);
        // Still failing at the end: the reason is the start's own.
        for retry in [None, Some(Duration::ZERO)] {
            let start = || Err("access denied".to_owned());
            let until = Instant::now() + POLL;
            let end = start_until(until, retry, || None::<()>, start, log);
            assert_eq!(end.map(|_| ()), Err("access denied".to_owned()));
        }
    }
}
