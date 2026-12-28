//! The Windows logon task (pen/internal/cli/service_task.go): a Task Scheduler task that runs `up --supervise` at the
//! user's logon with the user's own token (no admin rights; it runs only while the user is signed in), the task turn
//! (`start.lock`) that orders `up`, `down` and `leave`, the start request a supervisor reads, its refusal record, and
//! the supervisor, which restarts a daemon that crashed (the task's own restart covers launch failures only).
//!
//! The file names and formats are Go's, so a Go and a Rust command on the same home take turns and read each other's
//! records.

use std::io::Write;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use goat2_pen_store::dirs::{DAEMON_LOCK, DOWN_MARKER};
use goat2_pen_store::lock::{LockGuard, try_lock};
use goat2_pen_store::{Home, StoreError};
use serde_json::json;

use super::templates::{render_task, task_name, utf16_file};
use super::{Answer, DOWN_WAIT, Os, PROBE_TIMEOUT, READY_TIMEOUT, Sys};

/// `startLock`.
const START_LOCK: &str = "start.lock";
/// `turnHolder`.
const TURN_HOLDER: &str = "start.holder";
/// `startRequest`.
const START_REQUEST: &str = "start-request";
/// `refusedRecord`.
pub(super) const REFUSED_RECORD: &str = "start-refused";
/// `supervisorLock`.
pub(super) const SUPERVISOR_LOCK: &str = "supervisor.lock";
/// `turnWait`: longer than any holder keeps the turn.
const TURN_WAIT: Duration = Duration::from_secs(3 * 60 + 10);
/// `runRetry`: how long up waits for the daemon before it repeats schtasks /Run.
const RUN_RETRY: Duration = Duration::from_secs(2);
/// `restartFirst`, `restartMax`.
pub(super) const RESTART_FIRST: Duration = Duration::from_secs(2);
pub(super) const RESTART_MAX: Duration = Duration::from_secs(60);

/// `taskTurnApplies`: only the default state folder can install a service.
/// The folder itself decides, as for [super::installed] (Go looks at `GOAT2_PEN_HOME` being set): a variable that names
/// the default folder still takes the turn its service's up, down and leave share (review r2 finding 1).
pub(in crate::verbs) fn task_turn_applies(sys: &dyn Sys, home: &Home) -> bool {
    let default = sys
        .user_home()
        .map(|u| goat2_pen_store::dirs::default_dir_in(home.channel(), &u));
    matches!(sys.os(), Os::Windows | Os::Linux | Os::Darwin)
        && default.is_some_and(|d| goat2_pen_store::dirs::same_path(home.dir(), &d))
}

/// The task turn while held; the holder record goes when it is released.
pub(in crate::verbs) struct TurnGuard {
    _lock: LockGuard,
    holder: PathBuf,
}

impl Drop for TurnGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.holder);
    }
}

/// `turnHolderName`.
fn holder_name(home: &Home) -> String {
    let text = std::fs::read_to_string(home.path(TURN_HOLDER)).unwrap_or_default();
    match text.trim() {
        "" => "another pen command".into(),
        h => h.into(),
    }
}

/// `taskTurn`: takes start.lock, waiting up to [TURN_WAIT] for another up, down or leave (Go's or Rust's) that holds it.
pub(in crate::verbs) fn task_turn(
    sys: &dyn Sys,
    home: &Home,
    who: &str,
    w: &mut dyn Write,
) -> Result<TurnGuard, String> {
    let path = home.path(START_LOCK);
    let mut res = try_lock(&path);
    if matches!(res, Err(StoreError::Locked)) {
        let _ = writeln!(
            w,
            "pen: waiting for {}, which holds {}",
            holder_name(home),
            path.display()
        );
        let deadline = sys.now() + TURN_WAIT;
        while matches!(res, Err(StoreError::Locked)) && sys.now() < deadline {
            sys.pause(Duration::from_millis(100));
            res = try_lock(&path);
        }
        if matches!(res, Err(StoreError::Locked)) {
            return Err(format!(
                "{who} waited 3m10s for {}, which holds {}; try again once it has finished",
                holder_name(home),
                path.display()
            ));
        }
    }
    let lock = res.map_err(|e| e.to_string())?;
    // names the holder in the message above only; a failed write names nobody
    let _ = home.write_atomic(
        TURN_HOLDER,
        format!("{who} (pid {})\n", std::process::id()).as_bytes(),
        0o600,
    );
    Ok(TurnGuard {
        _lock: lock,
        holder: home.path(TURN_HOLDER),
    })
}

fn account_task_name(sys: &dyn Sys, home: &Home) -> Result<String, String> {
    Ok(task_name(home.channel(), &sys.account()?))
}

fn remove(home: &Home, name: &str) -> Result<(), String> {
    home.remove(name).map_err(|e| e.to_string())
}

/// `startTaskInTurn`: registers (or replaces) the logon task for this executable and starts it, repeating
/// `schtasks /Run` until the daemon answers, the supervisor records that it refused this start, or [READY_TIMEOUT].
pub(super) fn start_task_in_turn(sys: &dyn Sys, home: &Home) -> Result<(), String> {
    let account = sys.account()?;
    let exe = sys.exe()?;
    let name = task_name(home.channel(), &account);
    let def = render_task(&exe, &account)?;
    let file = ".pen-task.xml";
    home.write_atomic(file, &utf16_file(&def), 0o600)
        .map_err(|e| e.to_string())?;
    let xml = home.path(file).to_string_lossy().into_owned();
    let created = sys.run("schtasks", &["/Create", "/TN", &name, "/XML", &xml, "/F"]);
    let _ = home.remove(file);
    created?;
    remove(home, DOWN_MARKER)?;
    remove(home, REFUSED_RECORD)?;
    // the supervisor this start runs reads the id before it checks anything, and a refusal counts only with it
    let req = sys.random_id()?;
    home.write_atomic(START_REQUEST, req.as_bytes(), 0o600)
        .map_err(|e| e.to_string())?;
    // a supervisor goat2-pen down just ended can still count as running, so Task Scheduler drops this /Run
    // (IgnoreNew); another /Run is harmless, as a second supervisor finds its lock held and exits
    let deadline = sys.now() + READY_TIMEOUT;
    loop {
        sys.run("schtasks", &["/Run", "/TN", &name])?;
        let (up, refusal) = started(sys, home, RUN_RETRY, &req);
        if up {
            return Ok(());
        }
        if !refusal.is_empty() {
            return Err(format!(
                "the pen task {name} refused to start: {}",
                refusal.strip_prefix("pen: ").unwrap_or(&refusal)
            ));
        }
        if sys.now() > deadline {
            return Err(format!(
                "the pen task {name} did not start the daemon within 20s"
            ));
        }
    }
}

/// `started`: waits up to `d` for the daemon to answer (up) or for the task to record that it refused start `req`. A Go
/// daemon answering ends the wait with its text as the reason.
fn started(sys: &dyn Sys, home: &Home, d: Duration, req: &str) -> (bool, String) {
    let deadline = sys.now() + d;
    loop {
        match sys.probe(home) {
            Answer::Rust(_) => return (true, String::new()),
            Answer::Go(e) => return (false, e),
            Answer::None | Answer::Unverified(_) => {}
        }
        if let Ok(b) = std::fs::read_to_string(home.path(REFUSED_RECORD))
            && let Some((id, reason)) = b.split_once('\n')
            && id == req
            && !reason.is_empty()
        {
            return (false, reason.trim().to_owned());
        }
        if sys.now() >= deadline {
            return (false, String::new());
        }
        sys.pause(Duration::from_millis(100));
    }
}

/// `startRequestOf`: the start the supervisor was run for ("" for none).
pub(in crate::verbs) fn start_request_of(home: &Home) -> String {
    std::fs::read_to_string(home.path(START_REQUEST))
        .unwrap_or_default()
        .trim()
        .to_owned()
}

/// `lockFree`: whether nobody holds the lock at `name`, waiting up to `d`.
fn lock_free(sys: &dyn Sys, home: &Home, name: &str, d: Duration) -> bool {
    let deadline = sys.now() + d;
    loop {
        match try_lock(&home.path(name)) {
            Ok(_) => return true,
            Err(StoreError::Locked) if sys.now() < deadline => {
                sys.pause(Duration::from_millis(50));
            }
            Err(_) => return false,
        }
    }
}

/// `stopDaemon`: asks a running daemon to stop and reports whether none runs afterwards (daemon.lock comes free).
fn stop_daemon(sys: &dyn Sys, home: &Home) -> bool {
    let pid = match sys.probe(home) {
        Answer::Rust(pid) => Some(pid),
        // a Go daemon of an earlier GOAT version: the lock below says when it ended
        Answer::Go(_) => Some(0),
        Answer::None | Answer::Unverified(_) => None,
    };
    if let Some(pid) = pid {
        // a daemon already shutting down (leave) may close the socket before it answers
        let _ = sys.call(home, &json!({"op": "stop"}), PROBE_TIMEOUT);
        sys.wait_exit(pid, DOWN_WAIT);
    }
    lock_free(sys, home, DAEMON_LOCK, DOWN_WAIT)
}

/// `stopTaskInTurn`: records goat2-pen down, stops the daemon and waits until the supervisor ended; `schtasks /End`
/// ends one that does not. The task stays registered.
pub(super) fn stop_task_in_turn(sys: &dyn Sys, home: &Home) -> Result<(), String> {
    home.write_atomic(DOWN_MARKER, b"", 0o600)
        .map_err(|e| e.to_string())?;
    stop_daemon(sys, home);
    if !lock_free(sys, home, SUPERVISOR_LOCK, DOWN_WAIT) {
        let name = account_task_name(sys, home)?;
        let ended = sys.run("schtasks", &["/End", "/TN", &name]);
        if !lock_free(sys, home, SUPERVISOR_LOCK, Duration::ZERO) {
            return Err(match ended {
                Err(e) => format!("the pen task {name} did not stop: {e}"),
                Ok(()) => format!("the pen task {name} did not stop"),
            });
        }
    }
    if !stop_daemon(sys, home) {
        return Err("the pen daemon did not stop".into());
    }
    Ok(())
}

/// `removeTaskInTurn`.
pub(super) fn remove_task_in_turn(sys: &dyn Sys, home: &Home) -> Result<(), String> {
    stop_task_in_turn(sys, home)?;
    let name = account_task_name(sys, home)?;
    sys.run("schtasks", &["/Delete", "/TN", &name, "/F"])
}

/// One line in Go's `log.LstdFlags` form.
pub(super) fn log_line(msg: &str) -> String {
    format!(
        "{} {}\n",
        chrono::Local::now().format("%Y/%m/%d %H:%M:%S"),
        msg.trim_end_matches('\n')
    )
}

fn append_log(home: &Home, msg: &str) {
    if let Ok(mut f) = super::spawn::open_log(home) {
        let _ = f.write_all(log_line(msg).as_bytes());
    }
}

/// `noteRefused`: the reason for a refused service start, on stderr (daemon.log for a supervised daemon), in daemon.log
/// for the supervisor itself, and for the Windows task in the refusal record `up` reports.
pub(in crate::verbs) fn note_refused(
    sys: &dyn Sys,
    home: &Home,
    req: &str,
    supervise: bool,
    err: &str,
    stderr: &mut dyn Write,
) {
    let msg = format!("pen: {err}\n");
    let _ = stderr.write_all(msg.as_bytes());
    if supervise {
        append_log(home, &format!("pen supervisor: {msg}"));
    }
    if supervise || sys.os() == Os::Windows {
        // best effort: the reason is in daemon.log too
        let _ = home.write_atomic(REFUSED_RECORD, format!("{req}\n{msg}").as_bytes(), 0o600);
    }
}

/// `superviseLoop`: runs the daemon until it exits 0 (down, leave, the left marker, a refused start, impl.yield) or
/// goat2-pen down is recorded (checked before every start). After any other exit it waits 2 s, doubling up to 1 min
/// while the daemon keeps failing fast, as systemd's Restart=on-failure and launchd's KeepAlive do.
pub(super) fn supervise_loop(
    mut run: impl FnMut() -> i32,
    stop_requested: impl Fn() -> bool,
    mut wait: impl FnMut(Duration),
    now: impl Fn() -> Instant,
    mut log: impl FnMut(String),
) -> i32 {
    let mut backoff = RESTART_FIRST;
    loop {
        if stop_requested() {
            return 0;
        }
        let began = now();
        let code = run();
        if code == 0 {
            return 0;
        }
        if now().saturating_duration_since(began) >= RESTART_MAX {
            backoff = RESTART_FIRST;
        }
        log(format!(
            "pen daemon exited with status {code}; starting it again in {}",
            go_duration(backoff)
        ));
        wait(backoff);
        backoff = (backoff * 2).min(RESTART_MAX);
    }
}

/// A whole-second duration as Go prints it (2s, 32s, 1m0s).
pub(super) fn go_duration(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 {
        format!("{s}s")
    } else {
        format!("{}m{}s", s / 60, s % 60)
    }
}

/// `runSupervised`: `up --supervise`, the task's action. It drops the console window the task gave it, runs the daemon
/// as a windowless child that logs to daemon.log, and starts it again after a crash. The daemon dies with it.
pub(in crate::verbs) fn run_supervised(
    home: &Home,
    stderr: &mut dyn Write,
    req: &str,
    pq_require: bool,
) -> i32 {
    let logf = match super::spawn::open_log(home) {
        Ok(f) => f,
        Err(e) => {
            let _ = writeln!(stderr, "pen: {e}");
            return 1;
        }
    };
    super::win::detach_console();
    let log = |m: String| append_log(home, &m);
    let _lock = match try_lock(&home.path(SUPERVISOR_LOCK)) {
        Ok(l) => l,
        Err(StoreError::Locked) => {
            log("pen supervisor: another one is running".into());
            return 0;
        }
        Err(e) => {
            log(format!("pen supervisor: {e}"));
            return 1;
        }
    };
    if let Err(e) = super::win::kill_children_with_me() {
        log(format!("pen supervisor: {e}"));
        return 1;
    }
    let exe = match super::system::exe_path() {
        Ok(p) => p,
        Err(e) => {
            log(e);
            return 1;
        }
    };
    let prefix = goat2_pen_store::dirs::env_name(home.channel(), "");
    let run = || {
        use goat2_engine_api::spawn_guard::NoConsoleWindow as _;
        let (Ok(out), Ok(err)) = (logf.try_clone(), logf.try_clone()) else {
            return -1;
        };
        let mut cmd = std::process::Command::new(&exe);
        // --service: a daemon that refuses its start exits 0 and ends this loop instead of restarting
        cmd.args(["up", "--foreground", "--service"])
            .env(format!("{prefix}START_REQUEST"), req)
            .stdin(std::process::Stdio::null())
            .stdout(out)
            .stderr(err)
            .no_console_window();
        if pq_require {
            cmd.env(format!("{prefix}PQ"), "require");
        }
        let spawned = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn());
        match spawned.and_then(|mut c| c.wait()) {
            Ok(status) => status.code().unwrap_or(-1),
            Err(e) => {
                log(format!("pen supervisor: {e}"));
                -1
            }
        }
    };
    let down = home.path(DOWN_MARKER);
    supervise_loop(run, || down.exists(), std::thread::sleep, Instant::now, log)
}
