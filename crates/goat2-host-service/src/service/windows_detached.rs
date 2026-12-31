//! Processes that must outlive this host on Windows: the server updater and the decommission finalizer.
//!
//! Task Scheduler runs each task (the host's own service task included) inside a Job Object that does not
//! allow breakaway, so `CreateProcessW` with `CREATE_BREAKAWAY_FROM_JOB` fails there with
//! `ERROR_ACCESS_DENIED` (os error 5). Dropping the flag is not enough under the service task: the child
//! would stay in the task's job, so Task Scheduler would still count the service task as running (the stop
//! the updater makes waits for it to leave the running tasks, and `/Run` under `IgnoreNew` does nothing)
//! and the child would end with the task's job. So a host that runs as a scheduled task starts these
//! processes as a one-shot task of their own ([start_transient_task]), which Task Scheduler runs in a new
//! job: the Windows counterpart of the transient systemd unit on Linux. Any other host spawns them directly
//! ([spawn_detached]), asking for breakaway and dropping that request only when the job refuses it.
use super::task::{self, Runner};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// `CREATE_NEW_PROCESS_GROUP`: Ctrl+C sent to this host's group does not reach the child.
pub const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
/// `CREATE_BREAKAWAY_FROM_JOB`: the child leaves this process's Job Object (when the job allows it).
pub const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
/// `ERROR_ACCESS_DENIED`: what `CreateProcessW` answers when the job does not allow breakaway.
const ERROR_ACCESS_DENIED: i32 = 5;

/// The leading `goat2-host` flag that sends its stdout and stderr to a file: a Task Scheduler action
/// inherits no handles from the process that registered it, so the one-shot task's command names its log.
pub const DETACHED_LOG_FLAG: &str = "--detached-log";

/// Runs `spawn` with `CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB`, and once more with
/// `CREATE_NEW_PROCESS_GROUP` alone only when that failed with `ERROR_ACCESS_DENIED` (a job without
/// `JOB_OBJECT_LIMIT_BREAKAWAY_OK`). Every other error is returned as it is.
pub fn spawn_with_breakaway_fallback<T>(
    mut spawn: impl FnMut(u32) -> std::io::Result<T>,
) -> std::io::Result<T> {
    match spawn(CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB) {
        Err(e) if e.raw_os_error() == Some(ERROR_ACCESS_DENIED) => spawn(CREATE_NEW_PROCESS_GROUP),
        other => other,
    }
}

/// Spawns `cmd` detached from this host (no console window, its own process group, out of this host's
/// job when the job allows it; see [spawn_with_breakaway_fallback]) under the host's spawn lock.
pub fn spawn_detached(cmd: &mut std::process::Command) -> std::io::Result<std::process::Child> {
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    spawn_with_breakaway_fallback(|flags| {
        cmd.no_console_window_with(flags);
        goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
    })
}

/// `JOB_OBJECT_LIMIT_BREAKAWAY_OK`: a child may ask to leave the job.
pub const JOB_LIMIT_BREAKAWAY_OK: u32 = 0x0000_0800;
/// `JOB_OBJECT_LIMIT_SILENT_BREAKAWAY_OK`: every child leaves the job.
pub const JOB_LIMIT_SILENT_BREAKAWAY_OK: u32 = 0x0000_1000;
/// `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`: every process in the job ends when its last handle closes.
pub const JOB_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;

/// Whether a process this one starts outlives it, from this process's job limit flags (None: no
/// job). Fine without a job, in a job that allows breakaway, or in a job that does not kill its
/// processes on close (a child left in it runs on). A job that kills on close and allows no
/// breakaway would end the child with this process (#4763). Pure, tested on every OS.
pub fn breakaway_verdict(job_limits: Option<u32>) -> Result<(), String> {
    match job_limits {
        None => Ok(()),
        Some(flags) if flags & (JOB_LIMIT_BREAKAWAY_OK | JOB_LIMIT_SILENT_BREAKAWAY_OK) != 0 => Ok(()),
        Some(flags) if flags & JOB_LIMIT_KILL_ON_JOB_CLOSE == 0 => Ok(()),
        Some(_) => Err(
            "this process runs in a Windows job that ends its processes with it and allows no breakaway, so a server it started would stop with it"
                .into(),
        ),
    }
}

/// Whether a server started from here outlives this process, before anything is stopped (#4763).
/// Outside any job it does. Inside one, [breakaway_verdict] refuses an immediate job that kills on
/// close without breakaway, and since an enclosing job is invisible to this process (its limits
/// cannot be read), a probe (`goat2-host version`) is started with breakaway and must be in no job
/// at all ([probe_verdict]). A job or probe that cannot be read refuses.
pub fn breakaway_preflight() -> Result<(), String> {
    #[cfg(windows)]
    {
        let limits = job::current_limits()
            .map_err(|e| format!("cannot read this process's Windows job ({e})"))?;
        if limits.is_none() {
            return Ok(());
        }
        breakaway_verdict(limits)?;
        probe_verdict(job::probe_in_job_after_breakaway())
    }
    #[cfg(not(windows))]
    {
        Ok(())
    }
}

/// The answer of the breakaway probe: Ok(false) (it left every job) proves the placement; a probe
/// still in a job, or one that could not be started or read, refuses. Pure, tested on every OS.
pub fn probe_verdict(probe_in_job: Result<bool, String>) -> Result<(), String> {
    match probe_in_job {
        Ok(false) => Ok(()),
        Ok(true) => Err(
            "a process started from here stays inside a Windows job even when it asks to leave, so a server it started could stop with this process"
                .into(),
        ),
        Err(e) => Err(format!(
            "cannot prove a server started from here would outlive this process ({e})"
        )),
    }
}

/// Whether a start without breakaway is safe once breakaway was actually refused: only outside any
/// job. Inside one the child would stay in it and in every enclosing job, whose limits this process
/// cannot read, so any of them may end it on close (#4763). Pure, tested on every OS.
pub fn fallback_verdict(job_limits: Option<u32>) -> Result<(), String> {
    match job_limits {
        Some(_) => Err(
            "this process runs in a Windows job that refused to let the server leave, so it could stop with this process"
                .into(),
        ),
        None => Ok(()),
    }
}

/// [fallback_verdict] for this process. A job that cannot be read refuses.
fn fallback_preflight() -> Result<(), String> {
    #[cfg(windows)]
    {
        let limits = job::current_limits()
            .map_err(|e| format!("cannot read this process's Windows job ({e})"))?;
        fallback_verdict(limits)
    }
    #[cfg(not(windows))]
    {
        Ok(())
    }
}

/// [spawn_with_breakaway_fallback], except that the retry without breakaway runs only when
/// `check` (normally [breakaway_preflight]) accepts: a server must never be started inside a job
/// that would end it with this process, even when an earlier check passed (#4763).
pub fn spawn_with_checked_fallback<T>(
    mut spawn: impl FnMut(u32) -> std::io::Result<T>,
    check: impl FnOnce() -> Result<(), String>,
) -> std::io::Result<T> {
    match spawn(CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB) {
        Err(e) if e.raw_os_error() == Some(ERROR_ACCESS_DENIED) => match check() {
            Ok(()) => spawn(CREATE_NEW_PROCESS_GROUP),
            Err(why) => Err(std::io::Error::new(
                e.kind(),
                format!("{e}; leaving this process's job was refused and {why}"),
            )),
        },
        other => other,
    }
}

/// [spawn_detached] with [spawn_with_checked_fallback] and [fallback_verdict]: for a server that
/// must outlive this process.
pub fn spawn_detached_checked(
    cmd: &mut std::process::Command,
) -> std::io::Result<std::process::Child> {
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    spawn_with_checked_fallback(
        |flags| {
            cmd.no_console_window_with(flags);
            goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
        },
        fallback_preflight,
    )
}

#[cfg(windows)]
mod job {
    use windows_sys::Win32::System::JobObjects::{
        IsProcessInJob, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        QueryInformationJobObject,
    };
    use windows_sys::Win32::System::Threading::GetCurrentProcess;

    /// The limit flags of the job this process is in; None outside any job.
    pub fn current_limits() -> std::io::Result<Option<u32>> {
        let mut in_job = 0;
        // SAFETY: the pseudo handle of this process; `in_job` is writable.
        if unsafe { IsProcessInJob(GetCurrentProcess(), std::ptr::null_mut(), &mut in_job) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        if in_job == 0 {
            return Ok(None);
        }
        // SAFETY: zeroed plain data, filled by the call below.
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: a null job handle names this process's job; the buffer is the struct's size.
        let ok = unsafe {
            QueryInformationJobObject(
                std::ptr::null_mut(),
                JobObjectExtendedLimitInformation,
                (&mut info as *mut JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(Some(info.BasicLimitInformation.LimitFlags))
    }

    /// Starts `goat2-host version` (this executable) the way a server is started, with breakaway,
    /// and answers whether it is still in any job (IsProcessInJob with no job handle checks every
    /// job, the enclosing ones included). An error 5 on the start is an error: breakaway refused.
    pub fn probe_in_job_after_breakaway() -> Result<bool, String> {
        use goat2_engine_api::spawn_guard::NoConsoleWindow;
        use std::os::windows::io::AsRawHandle;
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let mut probe = std::process::Command::new(exe);
        probe
            .arg("version")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        probe.no_console_window_with(
            super::CREATE_NEW_PROCESS_GROUP | super::CREATE_BREAKAWAY_FROM_JOB,
        );
        let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| probe.spawn())
            .map_err(|e| e.to_string())?;
        let mut in_job = 0;
        // SAFETY: the child's process handle is open until `child` drops; `in_job` is writable.
        let ok =
            unsafe { IsProcessInJob(child.as_raw_handle(), std::ptr::null_mut(), &mut in_job) };
        let answer = if ok == 0 {
            Err(std::io::Error::last_os_error().to_string())
        } else {
            Ok(in_job != 0)
        };
        let _ = child.wait();
        answer
    }
}

/// Takes a leading `--detached-log <file>` off `args` (the arguments after the program).
pub fn take_detached_log(args: &mut Vec<String>) -> Result<Option<PathBuf>, String> {
    if args.first().map(String::as_str) != Some(DETACHED_LOG_FLAG) {
        return Ok(None);
    }
    match args.get(1) {
        Some(path) if !path.is_empty() && !path.starts_with("--") => {
            let path = PathBuf::from(path);
            args.drain(..2);
            Ok(Some(path))
        }
        _ => Err(format!("{DETACHED_LOG_FLAG} needs a file")),
    }
}

/// `goat2-host` startup: takes a leading [DETACHED_LOG_FLAG] off `args` and, on Windows, sends this
/// process's stdout and stderr to that file (`windows_console::redirect_to_log`). Call before any other
/// thread or runtime starts.
pub fn apply_detached_log(args: &mut Vec<String>) -> Result<(), String> {
    let Some(log) = take_detached_log(args)? else {
        return Ok(());
    };
    #[cfg(windows)]
    let redirected = super::windows_console::redirect_to_log(&log)
        .map_err(|e| format!("cannot write to {}: {e}", log.display()));
    #[cfg(not(windows))]
    let redirected = Err(format!(
        "{DETACHED_LOG_FLAG} is used on Windows only ({})",
        log.display()
    ));
    redirected
}

/// The task path of a one-shot task: `\<prefix>-<pid>-<unix ms>`, new per start, so a task from an
/// earlier start is never mistaken for this one. It lives in the root folder, which every user may create
/// tasks in; a `\GOAT 2` folder an administrator session created may refuse a standard token.
#[must_use]
pub fn transient_task_name(prefix: &str, pid: u32, unix_ms: u128) -> String {
    format!("\\{prefix}-{pid}-{unix_ms}")
}

/// The command a one-shot task runs: `argv` (`goat2-host` and its arguments) with
/// [DETACHED_LOG_FLAG] `log` in front of the arguments.
pub fn task_argv(argv: &[String], log: &Path) -> Result<Vec<String>, String> {
    let (exe, rest) = argv.split_first().ok_or("nothing to start")?;
    let mut out = vec![
        exe.clone(),
        DETACHED_LOG_FLAG.to_owned(),
        log.to_string_lossy().into_owned(),
    ];
    out.extend(rest.iter().cloned());
    Ok(out)
}

/// The one-shot task definition: no trigger (it is started once, on demand), the person's interactive
/// token at least privilege (the principal of the host's service task), never stopped by Task Scheduler
/// (no time limit, no hard terminate, no battery or idle stop), one instance. Task Scheduler expands
/// `%VAR%` in a command without an escape, so an argument with `%` is refused.
pub fn render_transient_task(argv: &[String], account: &str) -> Result<String, String> {
    let (exe, args) = argv.split_first().ok_or("nothing to start")?;
    if account.is_empty() || super::bad_text(account) {
        return Err("task requires an account without control characters".into());
    }
    if !Path::new(exe).is_absolute() {
        return Err(format!("task requires an absolute program path: {exe}"));
    }
    for arg in argv {
        if super::bad_text(arg) {
            return Err("cannot start a task with control characters in its command".into());
        }
        if arg.contains('%') {
            return Err(format!(
                "cannot start a task whose command holds '%' (Task Scheduler would expand it): {arg}"
            ));
        }
    }
    let arguments: Vec<String> = args.iter().map(|a| super::win_quote(a)).collect();
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>GOAT 2 one-shot task: runs once outside the server's own task, removed after it ends.</Description>
  </RegistrationInfo>
  <Principals>
    <Principal id="Author">
      <UserId>{user}</UserId>
      <LogonType>InteractiveToken</LogonType>
      <RunLevel>LeastPrivilege</RunLevel>
    </Principal>
  </Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries>
    <AllowHardTerminate>false</AllowHardTerminate>
    <StartWhenAvailable>false</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings>
      <StopOnIdleEnd>false</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>false</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT0S</ExecutionTimeLimit>
    <Priority>5</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{exe}</Command>
      <Arguments>{arguments}</Arguments>
    </Exec>
  </Actions>
</Task>
"#,
        user = super::xml_text(account),
        exe = super::xml_text(exe),
        arguments = super::xml_text(&arguments.join(" ")),
    ))
}

/// A one-shot task this host started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransientTask {
    /// Its task path ([transient_task_name]).
    pub name: String,
    /// `schtasks /Run` exited 0: Task Scheduler started it. False: the start is uncertain (a refusal
    /// or an answer that was lost), so the caller treats it as possibly running.
    pub confirmed: bool,
}

/// Registers `argv` (`goat2-host` and its arguments) as the one-shot task `name` with its output
/// in `log`, and starts it. Leftover one-shot tasks of `prefix` that ran and ended are removed first
/// (best effort). A registration that fails starts nothing: the task is removed again and the error
/// returned. Exit codes only: schtasks prints its messages in the console language.
pub fn start_transient_task(
    runner: &dyn Runner,
    argv: &[String],
    log: &Path,
    prefix: &str,
    name: &str,
) -> Result<TransientTask, String> {
    let argv = task_argv(argv, log)?;
    let (account, _sid) = super::windows::identity(runner)?;
    let xml = render_transient_task(&argv, &account)?;
    sweep_ended_tasks(runner, prefix);
    let dir = log.parent().ok_or("the log has no folder")?;
    let temp = super::windows::TempXml::create(dir, &super::task_xml_utf16(&xml))?;
    let temp_path = temp.path.to_string_lossy().into_owned();
    let created = runner.run(
        "schtasks.exe",
        &["/Create", "/TN", name, "/XML", &temp_path, "/F"],
        Duration::from_secs(30),
    );
    drop(temp);
    match created {
        Ok(out) if out.code == Some(0) => {}
        Ok(out) => {
            delete_task(runner, name);
            return Err(format!(
                "Task Scheduler refused to register the task {name} (schtasks exit {:?})",
                out.code
            ));
        }
        Err(e) => {
            delete_task(runner, name);
            return Err(format!("could not register the task {name}: {e}"));
        }
    }
    let confirmed = matches!(
        runner.run("schtasks.exe", &["/Run", "/TN", name], Duration::from_secs(30)),
        Ok(out) if out.code == Some(0)
    );
    Ok(TransientTask {
        name: name.to_owned(),
        confirmed,
    })
}

/// The one-shot task that runs a server ([start_server_task]).
pub(crate) const SERVER_TASK: &str = "goat2-server";
/// The one-shot task that runs a server updater.
pub(crate) const UPDATER_TASK: &str = "goat2-auto-update";
/// The one-shot task that proves Task Scheduler can start one ([prove_task_start]).
const START_CHECK_TASK: &str = "goat2-start-check";
/// How long the start check has to run and end.
const START_CHECK_WAIT: Duration = Duration::from_secs(30);

/// Whether a server started from here outlives this process, before anything is stopped: started
/// directly ([breakaway_preflight]) or, where a Windows job keeps every process started from here
/// (explorer.exe's own job allows no breakaway on some PCs, #5892, and a terminal is in it too), as a
/// one-shot task ([start_server_task]). `program` is the `goat2-host` that will be started.
pub fn server_start_preflight(program: &Path) -> Result<(), String> {
    start_preflight_with(breakaway_preflight(), || task_start_preflight(program))
}

/// Whether `program` can run as a one-shot task as it would run from here: with the settings this process has
/// ([settings_lost_in_a_task]), and started by Task Scheduler at all ([prove_task_start]).
fn task_start_preflight(program: &Path) -> Result<(), String> {
    let runner = task::ProcessRunner;
    let here = std::env::vars_os().filter_map(|(name, _)| name.into_string().ok());
    let lost = settings_lost_in_a_task(&runner, here)?;
    if !lost.is_empty() {
        return Err(format!(
            "a task gets your Windows account's settings, and {} differs here. Set it for your account and try again",
            lost.join(", ")
        ));
    }
    prove_task_start(
        &runner,
        program,
        &std::env::temp_dir(),
        START_CHECK_WAIT,
        |log| std::fs::read_to_string(log).is_ok_and(|text| text.contains("\"version\"")),
    )
}

/// Whether a process that must outlive this one runs as a one-shot task: always from the service's own task, else where
/// it cannot leave this process's job and Task Scheduler is proven to start one. Err: neither works, so a process
/// started from here could end with this one.
pub fn needs_own_task(in_service_task: bool) -> Result<bool, String> {
    needs_own_task_with(in_service_task, breakaway_preflight, || {
        let program = std::env::current_exe().map_err(|e| e.to_string())?;
        task_start_preflight(&program)
    })
}

pub(crate) fn needs_own_task_with(
    in_service_task: bool,
    direct: impl FnOnce() -> Result<(), String>,
    by_task: impl FnOnce() -> Result<(), String>,
) -> Result<bool, String> {
    if in_service_task {
        return Ok(true);
    }
    let direct = direct();
    let cannot_leave = direct.is_err();
    start_preflight_with(direct, by_task).map(|()| cannot_leave)
}

/// Settings a server reads from its environment, besides the proxies, certificates and release source an updater needs
/// too ([super::updater_fence::FORWARDED_ENV]) and the engine paths (`GOAT2_*_BIN`).
const SERVER_SETTINGS: &[&str] = &[
    "NODE_EXTRA_CA_CERTS",
    "GOAT2_ARTIFACTS_PUBLISH_ENDPOINT",
    "GOAT2_ARTIFACT_SHARE_LISTEN_ADDR",
    "GOAT2_AUTO_SETTLE_AFTER_SECS",
    "GOAT2_BROWSER_PACE_MS",
    "GOAT2_DISABLE_PROVIDER_AUTO_REFRESH",
    "GOAT2_EMULATOR_IDLE_TIMEOUT_SECS",
    "GOAT2_ENABLE_BOT_CHANNELS",
    "GOAT2_ENGINE_IDLE_RECLAIM_FOCUSED_SECS",
    "GOAT2_ENGINE_IDLE_RECLAIM_UNFOCUSED_SECS",
    "GOAT2_LOG",
    "GOAT2_MANAGED_PEN",
    "GOAT2_MAX_RUNS",
    "GOAT2_OFFLINE",
    "GOAT2_OTLP_ENDPOINT",
    "GOAT2_OTLP_HEADERS",
    "GOAT2_PEN_DIRECT",
    "GOAT2_PEN_HOME",
    "GOAT2_PEN_RELAY",
    "GOAT2_PEN_RELAYS",
    "GOAT2_POOL",
    "GOAT2_PROVIDER_PROBE_SECS",
    "GOAT2_SLACK_NATIVE",
    "GOAT2_WEBHOOK_LISTEN_ADDR",
];

/// The variables among `here` a server or updater depends on that a one-shot task would start without: a task gets the
/// account's environment, so one set only for this session is lost. Names only, no value leaves the script.
pub(crate) fn settings_lost_in_a_task(
    runner: &dyn Runner,
    here: impl Iterator<Item = String>,
) -> Result<Vec<String>, String> {
    let needed = |name: &str| {
        let upper = name.to_ascii_uppercase();
        let plain = upper
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_');
        plain
            && (super::updater_fence::FORWARDED_ENV.contains(&upper.as_str())
                || SERVER_SETTINGS.contains(&upper.as_str())
                // GOAT2_HOST_BIN only tells the CLI which server to start.
                || (upper.starts_with("GOAT2_")
                    && upper.ends_with("_BIN")
                    && upper != "GOAT2_HOST_BIN"))
    };
    let names: Vec<String> = here.filter(|name| needed(name)).collect();
    if names.is_empty() {
        return Ok(names);
    }
    let script = format!(
        "$ErrorActionPreference='Stop'; foreach ($n in '{}') {{ $a=[Environment]::GetEnvironmentVariable($n,'User'); if ($null -eq $a) {{ $a=[Environment]::GetEnvironmentVariable($n,'Machine') }}; if ([Environment]::GetEnvironmentVariable($n) -cne $a) {{ $n }} }}",
        names.join("','")
    );
    let encoded = super::windows::encode_script(&script);
    let out = runner.run(
        "powershell.exe",
        &["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded],
        Duration::from_secs(30),
    )?;
    if out.code != Some(0) {
        return Err("cannot read your Windows account's settings".into());
    }
    let lost = task::decode_output(&out.stdout)?;
    Ok(names
        .into_iter()
        .filter(|name| lost.lines().any(|line| line.trim() == name))
        .collect())
}

/// [server_start_preflight] from both answers; Task Scheduler is asked only when a direct start is refused.
pub(crate) fn start_preflight_with(
    direct: Result<(), String>,
    by_task: impl FnOnce() -> Result<(), String>,
) -> Result<(), String> {
    direct.or_else(|why| {
        by_task().map_err(|e| format!("{why}, and Task Scheduler could not start it: {e}"))
    })
}

/// Runs `program version` as a one-shot task and waits until it ended with its answer in the log
/// (`answered`), so a server is never stopped where Task Scheduler cannot start the next one.
pub(crate) fn prove_task_start(
    runner: &dyn Runner,
    program: &Path,
    dir: &Path,
    wait: Duration,
    answered: impl Fn(&Path) -> bool,
) -> Result<(), String> {
    let name = transient_task_name(START_CHECK_TASK, std::process::id(), unix_ms());
    let log = dir.join(format!("{}.log", name.trim_start_matches('\\')));
    let argv = [program.to_string_lossy().into_owned(), "version".to_owned()];
    start_transient_task(runner, &argv, &log, START_CHECK_TASK, &name)?;
    let deadline = std::time::Instant::now() + wait;
    let result = loop {
        // Absent: another start check swept it after it ended.
        if matches!(
            task_end(runner, &name),
            Ok(TaskEnd::Ended | TaskEnd::Absent)
        ) {
            break if answered(&log) {
                Ok(())
            } else {
                Err("the start check ended without an answer".to_owned())
            };
        }
        if std::time::Instant::now() >= deadline {
            break Err("the start check did not end in time".to_owned());
        }
        std::thread::sleep(Duration::from_millis(200).min(wait));
    };
    delete_task(runner, &name);
    let _ = std::fs::remove_file(&log);
    result
}

/// How often [start_server_task] tries. The old server is already stopped then, so one slow answer of Task Scheduler
/// must not leave the machine without a server.
const SERVER_TASK_TRIES: u32 = 3;

/// Starts `exe serve` for `data_dir` as a one-shot task, with its output in `log`: outside every job of this
/// process. It gets the account's environment, not this process's. A start that failed, or that Task Scheduler neither
/// confirmed nor shows as run, is tried again after `pause`. Two starts at once are harmless: one server holds a data
/// folder and the other ends.
pub fn start_server_task(
    runner: &dyn Runner,
    exe: &Path,
    data_dir: &Path,
    port: Option<u16>,
    log: &Path,
    pause: Duration,
) -> Result<TransientTask, String> {
    let mut argv = vec![
        exe.to_string_lossy().into_owned(),
        "serve".to_owned(),
        "--data-dir".to_owned(),
        data_dir.to_string_lossy().into_owned(),
    ];
    if let Some(port) = port {
        argv.extend(["--port".to_owned(), port.to_string()]);
    }
    let mut why = String::new();
    for attempt in 0..SERVER_TASK_TRIES {
        if attempt > 0 {
            std::thread::sleep(pause);
        }
        let name = transient_task_name(SERVER_TASK, std::process::id(), unix_ms());
        match start_transient_task(runner, &argv, log, SERVER_TASK, &name) {
            Ok(task) if task.confirmed => return Ok(task),
            Ok(task) => match task_end(runner, &name) {
                Ok(TaskEnd::Running | TaskEnd::Ended) => return Ok(task),
                _ => {
                    delete_task(runner, &name);
                    why = "Task Scheduler did not start it".to_owned();
                }
            },
            Err(e) => why = e,
        }
    }
    Err(why)
}

fn unix_ms() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

/// Removes a one-shot task's registration (best effort; this never stops a running instance).
pub fn delete_task(runner: &dyn Runner, name: &str) {
    let _ = runner.run(
        "schtasks.exe",
        &["/Delete", "/TN", name, "/F"],
        Duration::from_secs(30),
    );
}

/// `LastTaskResult` values of a task that ran but has not ended: `SCHED_S_TASK_RUNNING` (0x41301),
/// `SCHED_S_TASK_QUEUED` (0x41325). Whether a task ran at all is read from `LastRunTime` (the OLE zero
/// date, year 1899, until its first run), never from `LastTaskResult`: a task without a trigger can hold
/// other status codes (`SCHED_S_TASK_NO_VALID_TRIGGERS` 0x41307 and more) before it ever started.
const RESULT_RUNNING: i64 = 0x41301;
const RESULT_QUEUED: i64 = 0x41325;

/// PowerShell: 1 when task `$t` has started at least once, else 0.
const RAN: &str = "[int]($t.LastRunTime.Year -ge 2000)";

/// Removes this account's one-shot tasks of `prefix` in the root folder that ran and ended (best
/// effort): a host that restarted itself never saw its updater task end. A task that is queued, running
/// or has never started is kept: it may belong to a start in progress.
fn sweep_ended_tasks(runner: &dyn Runner, prefix: &str) {
    let script = format!(
        "$ErrorActionPreference='Stop'; $s=New-Object -ComObject Schedule.Service; $s.Connect(); $f=$s.GetFolder('\\'); foreach ($t in @($f.GetTasks(1))) {{ $r=[int64]$t.LastTaskResult; if ($t.Name.StartsWith('{}-', [StringComparison]::OrdinalIgnoreCase) -and ($t.State -eq 1 -or $t.State -eq 3) -and {RAN} -eq 1 -and $r -ne {RESULT_RUNNING} -and $r -ne {RESULT_QUEUED}) {{ try {{ $f.DeleteTask($t.Name, 0) }} catch {{}} }} }}",
        prefix.replace('\'', "''"),
    );
    let encoded = super::windows::encode_script(&script);
    let _ = runner.run(
        "powershell.exe",
        &["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded],
        Duration::from_secs(30),
    );
}

/// Where a one-shot task is, read through the Task Scheduler COM API.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskEnd {
    /// Queued or running.
    Running,
    /// Registered but never started.
    NotStarted,
    /// It ran and its process ended.
    Ended,
    /// No such task (it ended and was removed).
    Absent,
}

/// Reads the COM query's `absent` or `"<[int]State> <ran 0|1> <LastTaskResult>"` line (TASK_STATE 1
/// disabled, 2 queued, 3 ready, 4 running; ran from `LastRunTime`); anything else is an error, never an
/// end. Ended needs proof the task ran: a ready task that never started is [TaskEnd::NotStarted], whatever
/// its `LastTaskResult` says.
pub fn parse_task_end(output: &str) -> Result<TaskEnd, String> {
    let mut lines = output.lines().map(str::trim).filter(|s| !s.is_empty());
    let line = lines.next().ok_or("missing task state")?;
    if lines.next().is_some() {
        return Err("ambiguous task state".into());
    }
    if line == "absent" {
        return Ok(TaskEnd::Absent);
    }
    let [state, ran, result] = line.split(' ').collect::<Vec<_>>()[..] else {
        return Err("invalid task state".into());
    };
    let result: i64 = result.parse().map_err(|_| "invalid task result")?;
    match (state, ran) {
        ("2" | "4", "0" | "1") => Ok(TaskEnd::Running),
        ("1" | "3", "0") => Ok(TaskEnd::NotStarted),
        ("1" | "3", "1") => Ok(match result {
            RESULT_RUNNING | RESULT_QUEUED => TaskEnd::Running,
            _ => TaskEnd::Ended,
        }),
        _ => Err("unknown task state".into()),
    }
}

/// [TaskEnd] of the one-shot task `name`; a failed read is an error, never an end. Not found is read by
/// HRESULT (0x80070002 / 0x80070003), as `windows.rs` `task_xml_script` does.
pub fn task_end(runner: &dyn Runner, name: &str) -> Result<TaskEnd, String> {
    let script = format!(
        "$ErrorActionPreference='Stop'; $s=New-Object -ComObject Schedule.Service; $s.Connect(); try {{ $t=$s.GetFolder('\\').GetTask('{}') }} catch {{ $e=$_.Exception; while ($e.InnerException) {{ $e=$e.InnerException }}; if ($e.HResult -eq -2147024894 -or $e.HResult -eq -2147024893) {{ 'absent'; exit 0 }} else {{ throw }} }}; '{{0}} {{1}} {{2}}' -f [int]$t.State, {RAN}, [int64]$t.LastTaskResult",
        name.replace('\'', "''")
    );
    let encoded = super::windows::encode_script(&script);
    let out = runner.run(
        "powershell.exe",
        &["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded],
        Duration::from_secs(30),
    )?;
    if out.code != Some(0) {
        return Err("cannot read the task state".into());
    }
    parse_task_end(&task::decode_output(&out.stdout)?)
}

/// Whether a one-shot task read as `end` is over. A `confirmed` start is over once it ended or is gone.
/// An unconfirmed one (like an unconfirmed systemd unit) also waits until `now_ms` is past
/// `not_after_ms`, and so does a task that never started: the updater refuses to act after its
/// deadline, so a late start can no longer stop or restart this host.
#[must_use]
pub fn task_is_over(end: TaskEnd, confirmed: bool, now_ms: u64, not_after_ms: u64) -> bool {
    let past_deadline = now_ms > not_after_ms;
    match end {
        TaskEnd::Ended | TaskEnd::Absent => confirmed || past_deadline,
        TaskEnd::NotStarted => past_deadline,
        TaskEnd::Running => false,
    }
}

#[cfg(test)]
#[path = "windows_detached_tests.rs"]
mod tests;
