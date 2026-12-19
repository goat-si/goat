//! systemd and launchd: install, start, stop and remove the node's service (pen/internal/cli/service.go
//! startService, startLaunchdService, stopService, removeService, waitControl, launchdStartError, startNote).

use std::path::Path;
use std::time::Duration;

use goat2_pen_store::Home;

use super::templates::{LAUNCHD_PLIST, SERVICE_UNIT, fill, launchd_label, systemd_unit};
use super::{Answer, Mode, Os, READY_TIMEOUT, Sys, plist_path, task, unit_path};

fn user_home(sys: &dyn Sys) -> Result<std::path::PathBuf, String> {
    sys.user_home()
        .ok_or_else(|| "cannot find this user's home folder".to_owned())
}

/// Writes a service definition (0644 in a 0755 folder, as Go's writeFile).
fn write_file(path: &Path, content: &str) -> Result<(), String> {
    let dir = path.parent().ok_or("a service file has no folder")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    std::fs::write(path, content).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644))
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn remove_file(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

fn gui_domain(sys: &dyn Sys) -> Result<String, String> {
    Ok(format!("gui/{}", sys.uid()?))
}

/// `startService`: installs (or rewrites) the definition for this executable, starts it and waits for the daemon.
pub(in crate::verbs) fn start_service(
    sys: &dyn Sys,
    home: &Home,
    mode: Mode,
) -> Result<(), String> {
    let ch = home.channel();
    match mode {
        Mode::Systemd => {
            let user = user_home(sys)?;
            let unit = fill(SERVICE_UNIT, false, &sys.exe()?, &user, ch)?;
            write_file(&unit_path(&user, ch), &unit)?;
            sys.run("systemctl", &["--user", "daemon-reload"])?;
            sys.run(
                "systemctl",
                &["--user", "enable", "--now", systemd_unit(ch)],
            )?;
        }
        Mode::Launchd => return start_launchd(sys, home),
        // goat2-pen up holds the task turn
        Mode::Task => task::start_task_in_turn(sys, home)?,
        Mode::None => return Ok(()),
    }
    wait_control(sys, home)
}

fn start_launchd(sys: &dyn Sys, home: &Home) -> Result<(), String> {
    let ch = home.channel();
    let user = user_home(sys)?;
    let plist = fill(LAUNCHD_PLIST, true, &sys.exe()?, &user, ch)?;
    let path = plist_path(&user, ch);
    write_file(&path, &plist)?;
    let domain = gui_domain(sys)?;
    let target = format!("{domain}/{}", launchd_label(ch));
    // an earlier job (Go's or this one's) goes first; none loaded is fine
    let _ = sys.run("launchctl", &["bootout", &target]);
    // goat2-pen leave disables the job; starting again enables it
    sys.run("launchctl", &["enable", &target])?;
    let path_s = path.to_string_lossy();
    sys.run("launchctl", &["bootstrap", &domain, &path_s])?;
    // bootstrap with RunAtLoad sometimes registers the job without starting it (over SSH especially); a plain
    // kickstart starts it if it is not running and does nothing if it is
    if let Err(e) = sys.run("launchctl", &["kickstart", &target]) {
        return Err(format!(
            "launchd service {target} failed to kickstart ({e}); check launchctl print {target} and {}",
            home.path("daemon.log").display()
        ));
    }
    wait_control(sys, home).map_err(|e| launchd_start_error(sys, home, &target, &e))
}

/// `launchdStartError`: the wait's failure with launchd's own view of the job.
fn launchd_start_error(sys: &dyn Sys, home: &Home, target: &str, wait: &str) -> String {
    let log = home.path("daemon.log");
    let log = log.display();
    let tail =
        format!("check launchctl print {target}, try launchctl kickstart {target}, and see {log}");
    match sys.output("launchctl", &["print", target]) {
        Err(e) => format!(
            "launchd service {target} failed to start ({wait}; launchctl print failed: {}); {tail}",
            collapse_lines(&e)
        ),
        Ok(out) => match launchd_print_summary(&out) {
            s if s.is_empty() => {
                format!("launchd service {target} failed to start ({wait}); {tail}")
            }
            s => format!(
                "launchd service {target} failed to start ({wait}; launchctl print: {s}); {tail}"
            ),
        },
    }
}

/// `collapseLines`.
pub(super) fn collapse_lines(s: &str) -> String {
    s.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("; ")
}

/// `launchdPrintSummary`: the job's top-level state, pid, runs and last exit code, never a nested block (its
/// environment).
pub(super) fn launchd_print_summary(out: &str) -> String {
    let mut parts: Vec<String> = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    let mut depth = 0usize;
    for raw in out.split('\n') {
        let line = raw.trim_end_matches('\r');
        let trimmed = line.trim();
        if depth == 1
            && line.starts_with('\t')
            && !line.starts_with("\t\t")
            && let Some((k, v)) = trimmed.split_once(" = ")
            && matches!(k, "state" | "pid" | "runs" | "last exit code")
            && !seen.contains(&k)
            && !v.is_empty()
        {
            seen.push(k);
            parts.push(format!("{k} = {v}"));
        }
        if trimmed.ends_with('{') {
            depth += 1;
        } else if trimmed == "}" && depth > 0 {
            depth -= 1;
        }
    }
    parts.join(", ")
}

/// `waitControl`: waits for a service-started daemon to pass the implementation check; a Go daemon answering is
/// not the one this start made.
pub(in crate::verbs) fn wait_control(sys: &dyn Sys, home: &Home) -> Result<(), String> {
    let deadline = sys.now() + READY_TIMEOUT;
    loop {
        match sys.probe(home) {
            Answer::Rust(_) => return Ok(()),
            Answer::Go(e) => return Err(e),
            // a daemon still starting may not pass the check yet
            Answer::None | Answer::Unverified(_) => {}
        }
        if sys.now() >= deadline {
            return Err("the goat2-pen service did not answer within 20s".into());
        }
        sys.pause(Duration::from_millis(100));
    }
}

/// `stopService`: stops the node's service (it stays installed).
pub(in crate::verbs) fn stop_service(sys: &dyn Sys, home: &Home, mode: Mode) -> Result<(), String> {
    let ch = home.channel();
    match mode {
        Mode::Systemd => sys.run("systemctl", &["--user", "stop", systemd_unit(ch)]),
        Mode::Launchd => sys.run(
            "launchctl",
            &[
                "bootout",
                &format!("{}/{}", gui_domain(sys)?, launchd_label(ch)),
            ],
        ),
        Mode::Task => task::stop_task_in_turn(sys, home),
        Mode::None => Ok(()),
    }
}

/// `removeService`: stops and disables the service, then deletes its file (disable --now also stops a unit an
/// older install loaded with Restart=always, so it cannot loop on the left marker).
pub(in crate::verbs) fn remove_service(
    sys: &dyn Sys,
    home: &Home,
    mode: Mode,
) -> Result<(), String> {
    let ch = home.channel();
    match mode {
        Mode::Systemd => {
            // absent or already stopped is fine
            let _ = sys.run(
                "systemctl",
                &["--user", "disable", "--now", systemd_unit(ch)],
            );
            remove_file(&unit_path(&user_home(sys)?, ch))?;
            sys.run("systemctl", &["--user", "daemon-reload"])
        }
        Mode::Launchd => {
            // the job may already be gone
            let _ = sys.run(
                "launchctl",
                &[
                    "bootout",
                    &format!("{}/{}", gui_domain(sys)?, launchd_label(ch)),
                ],
            );
            remove_file(&plist_path(&user_home(sys)?, ch))
        }
        Mode::Task => task::remove_task_in_turn(sys, home),
        Mode::None => Ok(()),
    }
}

/// Go's `shellQuote`.
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// `startNote`: what `up` adds after a start that will not survive on its own: no service manager answered, or
/// systemd stops the user's services at logout because lingering is off.
pub(in crate::verbs) fn start_note(sys: &dyn Sys, mode: Mode, opted_out: bool) -> Option<String> {
    match mode {
        Mode::None if !opted_out && sys.os() != Os::Windows => {
            let exe = sys
                .exe()
                .map_or_else(|_| "pen".to_owned(), |p| p.to_string_lossy().into_owned());
            let manager = match sys.os() {
                Os::Linux => "systemctl --user".to_owned(),
                Os::Darwin => "launchctl".to_owned(),
                _ => format!("none supported on {}", std::env::consts::OS),
            };
            let uid = sys.uid().unwrap_or_else(|_| "?".into());
            let q = shell_quote(&exe);
            // cron reads an unescaped % as a newline
            Some(format!(
                "pen: no service manager answered ({manager}), so nothing starts Pen again if it stops or this machine restarts. Run {q} up at startup as this account (uid {uid}), with its HOME, for example with the line @reboot {} up in its crontab -e",
                q.replace('%', r"\%")
            ))
        }
        Mode::Systemd => {
            let uid = sys.uid().ok()?;
            let linger = sys
                .output(
                    "loginctl",
                    &["show-user", &uid, "--property=Linger", "--value"],
                )
                .ok()?;
            (linger.trim() == "no").then(|| format!(
                "pen: lingering is off, so systemd stops Pen when your last session on this machine ends. Keep it running with: sudo loginctl enable-linger {uid}"
            ))
        }
        _ => None,
    }
}
