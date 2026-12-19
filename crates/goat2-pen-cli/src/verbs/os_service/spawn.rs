//! The detached daemon (pen/internal/cli/up.go startDetached and spawnDetached, proc_unix.go and proc_windows.go
//! startDetachedCmd). `up` starts `up --spawn-daemon`, which starts `up --foreground` in a process group of its own (on
//! Windows without a console, in a new process group and out of the caller's job when the job allows it), prints its pid
//! and exits, so the daemon is nobody's child and a kill of `up`'s process tree does not reach it.
//!
//! The ready pipe goes down as the children's stdin with `<PREFIX>READY_FD=0` (Go passes it as fd 3 or an inherited
//! handle): std hands a stdin to a child on every OS without an unsafe hook, and the daemon takes its own copy of
//! stdin to write `ready` (crate::verbs::up::ready_file). A detached Unix child gets a new process group rather than
//! Go's new session (std has no safe setsid; the group keeps a terminal's Ctrl-C and hangup away from it).

use std::fs::File;
use std::io::{BufRead as _, BufReader, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc;

use goat2_engine_api::spawn_guard::{NoConsoleWindow as _, create_locked, spawn_locked};
use goat2_pen_store::Home;

use super::READY_TIMEOUT;

fn env_name(home: &Home, name: &str) -> String {
    goat2_pen_store::dirs::env_name(home.channel(), name)
}

/// `daemon.log` for appending, owner-only when it is created (Go's 0600).
pub(super) fn open_log(home: &Home) -> Result<File, String> {
    let mut o = std::fs::OpenOptions::new();
    o.create(true).append(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    o.open(home.path("daemon.log")).map_err(|e| e.to_string())
}

/// A detached child: its own process group, and on Windows no console, a new process group and out of the job.
fn detach(cmd: &mut Command) {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(cmd, 0);
    #[cfg(windows)]
    cmd.no_console_window_with(super::win::DETACHED | super::win::BREAKAWAY);
    #[cfg(not(any(unix, windows)))]
    cmd.no_console_window();
}

/// Starts `cmd` detached; on Windows a job that forbids breakaway (an sshd session) gets the start without it, and the
/// daemon then ends with the session (Go's retry on ERROR_ACCESS_DENIED).
fn spawn_detached_child(cmd: &mut Command) -> std::io::Result<std::process::Child> {
    detach(cmd);
    let first = spawn_locked(|| cmd.spawn());
    #[cfg(windows)]
    if let Err(e) = &first
        && e.raw_os_error() == Some(5)
    {
        cmd.no_console_window_with(super::win::DETACHED);
        return spawn_locked(|| cmd.spawn());
    }
    first
}

/// `startDetached`: starts the daemon through `up --spawn-daemon` and waits up to [READY_TIMEOUT] for its `ready` line.
pub(in crate::verbs) fn start_detached(
    home: &Home,
    zero_relay: bool,
    pq_require: bool,
) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let log = home.path("daemon.log");
    let logf = open_log(home)?;
    let (reader, writer) = create_locked(std::io::pipe).map_err(|e| e.to_string())?;
    let mut cmd = Command::new(&exe);
    goat2_engine_api::process::scrub_host_runtime_env(&mut cmd);
    cmd.args(["up", "--spawn-daemon"])
        .env(env_name(home, "HOME"), home.dir())
        .env(
            env_name(home, "ZERO_RELAY_ANONYMOUS"),
            zero_relay.to_string(),
        )
        .env(env_name(home, "READY_FD"), "0")
        .stdin(Stdio::from(writer))
        .stdout(Stdio::piped())
        .stderr(Stdio::from(logf))
        .no_console_window();
    if pq_require {
        cmd.env(env_name(home, "PQ"), "require");
    }
    let spawned = spawn_locked(|| cmd.spawn());
    // the write end now lives only in the children, so the read ends when the daemon closes it or exits
    drop(cmd);
    let out = spawned
        .and_then(std::process::Child::wait_with_output)
        .map_err(|e| format!("could not start the daemon ({e}); see {}", log.display()))?;
    if !out.status.success() {
        let why = out.status.code().map_or_else(
            || "signal: killed".to_owned(),
            |c| format!("exit status {c}"),
        );
        return Err(format!(
            "could not start the daemon ({why}); see {}",
            log.display()
        ));
    }
    let pid = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut line = String::new();
        let _ = BufReader::new(reader).read_line(&mut line);
        let _ = tx.send(line);
    });
    match rx.recv_timeout(READY_TIMEOUT) {
        Ok(line) if line == "ready\n" => Ok(()),
        Ok(_) => Err(format!(
            "the daemon (pid {pid}) exited during start; see {}",
            log.display()
        )),
        Err(_) => Err(format!(
            "the daemon (pid {pid}) did not report ready within 20s; see {}",
            log.display()
        )),
    }
}

/// `spawnDetached`: `up --spawn-daemon`. Starts `up --foreground` detached with the inherited ready pipe, prints the
/// daemon's pid and returns without waiting for it.
pub(in crate::verbs) fn spawn_detached(
    home: &Home,
    ready: Option<File>,
    stdout: &mut dyn Write,
) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let logf = open_log(home)?;
    let ready = ready.ok_or("--spawn-daemon needs the ready pipe goat2-pen up passes")?;
    let err = logf.try_clone().map_err(|e| e.to_string())?;
    let mut cmd = Command::new(&exe);
    cmd.args(["up", "--foreground"]);
    if let Ok(setting) = std::env::var(env_name(home, "ZERO_RELAY_ANONYMOUS"))
        && !setting.is_empty()
    {
        cmd.arg(format!("--zero-relay-anonymous={setting}"));
    }
    cmd.env(env_name(home, "HOME"), home.dir())
        .env(env_name(home, "READY_FD"), "0")
        .stdin(Stdio::from(ready))
        .stdout(Stdio::from(logf))
        .stderr(Stdio::from(err))
        // detach below sets Windows' flags in full (CREATE_NO_WINDOW included)
        .no_console_window();
    let child = spawn_detached_child(&mut cmd).map_err(|e| e.to_string())?;
    let _ = writeln!(stdout, "{}", child.id());
    // never waited for: this process exits now and the daemon goes on without a parent
    drop(child);
    Ok(())
}
