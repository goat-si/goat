//! `goat2-host service install | status | uninstall | restart`: this machine's GOAT 2 server as a
//! per-user service (PRD /lifecycle "화면 없는 기기에 깔기"): launchd on macOS, a systemd user unit
//! on Linux, a Task Scheduler logon task on Windows. Uninstalling removes only the service; threads
//! and settings stay in the data dir.
//!
//! Ported from GOAT v1 Pen @ 916b5ccc1b2 (`apps/pen/internal/cli/service.go:19-290`,
//! `service_task.go:27-130`, `apps/pen/install/{si.goat.pen.plist,pen.service,pen-task.xml}`): same
//! managers, same commands (bootout / enable / bootstrap, daemon-reload / enable --now, schtasks
//! /Create /XML), same escaping rules and refusals. Differences: the unit runs `serve --wait` so a
//! service waits for an app-owned host to leave instead of restart-looping on exit 75; every data
//! dir may have a service (Pen allows only its default home), named with a hash suffix unless it is
//! the default `~/.goat2`; the installing shell's PATH is written into the unit so the agent CLIs
//! are found.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Which service manager this OS uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Manager {
    Launchd,
    Systemd,
    Task,
}

impl Manager {
    pub fn for_this_os() -> Option<Self> {
        match std::env::consts::OS {
            "macos" => Some(Self::Launchd),
            "linux" => Some(Self::Systemd),
            "windows" => Some(Self::Task),
            _ => None,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Launchd => "launchd",
            Self::Systemd => "systemd",
            Self::Task => "task",
        }
    }
}

/// What a service starts.
#[derive(Debug, Clone)]
pub struct Spec {
    pub exe: PathBuf,
    pub data_dir: PathBuf,
    pub port: u16,
    /// PATH for the server and the agent CLIs it starts.
    pub path_env: String,
}

fn home() -> Option<PathBuf> {
    crate::config::home_dir()
}

/// Every definition file this module writes carries this text; a file at our path without it is
/// someone else's and is never overwritten or removed.
const MARKER: &str = "GOAT 2 server (goat2-host service)";

/// `None` for the default data dir (`~/.goat2`), else 8 hex of its path's SHA-256.
pub fn suffix(data_dir: &Path) -> Option<String> {
    if home().is_some_and(|h| h.join(".goat2") == data_dir) {
        return None;
    }
    let digest = Sha256::digest(data_dir.to_string_lossy().as_bytes());
    Some(digest[..4].iter().map(|b| format!("{b:02x}")).collect())
}

/// launchd label: `si.goat.goat2` or `si.goat.goat2.<hash>`.
pub fn label(data_dir: &Path) -> String {
    match suffix(data_dir) {
        None => "si.goat.goat2".to_owned(),
        Some(s) => format!("si.goat.goat2.{s}"),
    }
}

/// systemd unit and Windows task base name: `goat2` or `goat2-<hash>`.
pub fn unit_base(data_dir: &Path) -> String {
    match suffix(data_dir) {
        None => "goat2".to_owned(),
        Some(s) => format!("goat2-{s}"),
    }
}

fn plist_path(data_dir: &Path) -> Option<PathBuf> {
    Some(
        home()?
            .join("Library/LaunchAgents")
            .join(format!("{}.plist", label(data_dir))),
    )
}

fn unit_path(data_dir: &Path) -> Option<PathBuf> {
    let config = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| Some(home()?.join(".config")))?;
    Some(
        config
            .join("systemd/user")
            .join(format!("{}.service", unit_base(data_dir))),
    )
}

fn bad_text(s: &str) -> bool {
    s.chars().any(|c| (c as u32) < 0x20 || c == '\u{7f}')
}

fn xml_text(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// systemd quoted word (Pen `systemdWord`): \\ and \" inside double quotes, %% for a literal %.
fn systemd_word(s: &str) -> String {
    format!(
        "\"{}\"",
        s.replace('\\', "\\\\")
            .replace('"', "\\\"")
            .replace('%', "%%")
    )
}

fn args(spec: &Spec) -> Vec<String> {
    let mut out = vec![
        "serve".to_owned(),
        "--wait".to_owned(),
        "--data-dir".to_owned(),
        spec.data_dir.to_string_lossy().into_owned(),
    ];
    if spec.port != 0 {
        out.extend(["--port".to_owned(), spec.port.to_string()]);
    }
    out
}

fn check(spec: &Spec, forbidden: &[char], what: &str) -> Result<(), String> {
    if bad_text(&spec.path_env) {
        return Err(format!(
            "cannot write a {what} with this PATH: it has control characters (a newline would split the {what})"
        ));
    }
    for path in [&spec.exe, &spec.data_dir] {
        let Some(value) = path.to_str() else {
            return Err(format!(
                "cannot write a {what} that starts {path:?} exactly (not UTF-8); use a path without such bytes"
            ));
        };
        if bad_text(value) || value.contains(forbidden) {
            return Err(format!(
                "cannot write a {what} that starts {value:?} exactly (control characters or {forbidden:?}); use a path without them"
            ));
        }
    }
    Ok(())
}

/// launchd property list (v1 `si.goat.pen.plist`).
pub fn render_plist(spec: &Spec) -> Result<String, String> {
    check(spec, &[], "launchd job")?;
    let label = label(&spec.data_dir);
    let mut program = vec![spec.exe.to_string_lossy().into_owned()];
    program.extend(args(spec));
    let program: String = program
        .iter()
        .map(|a| format!("\t\t<string>{}</string>\n", xml_text(a)))
        .collect();
    let log = spec.data_dir.join("logs").join("service.log");
    let log = xml_text(&log.to_string_lossy());
    let path_env = xml_text(&spec.path_env);
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<!-- {MARKER} -->
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>{label}</string>
	<key>ProgramArguments</key>
	<array>
{program}	</array>
	<key>EnvironmentVariables</key>
	<dict>
		<key>PATH</key>
		<string>{path_env}</string>
	</dict>
	<key>RunAtLoad</key>
	<true/>
	<key>KeepAlive</key>
	<dict>
		<key>SuccessfulExit</key>
		<false/>
	</dict>
	<key>StandardOutPath</key>
	<string>{log}</string>
	<key>StandardErrorPath</key>
	<string>{log}</string>
</dict>
</plist>
"#
    ))
}

/// systemd user unit (v1 `pen.service`). systemd expands `$` in ExecStart arguments, so a path
/// with `$` is refused (as Pen does).
pub fn render_unit(spec: &Spec) -> Result<String, String> {
    check(spec, &['$'], "systemd unit")?;
    let mut words = vec![systemd_word(&spec.exe.to_string_lossy())];
    words.extend(args(spec).iter().map(|a| systemd_word(a)));
    let exec = words.join(" ");
    let path_env = systemd_word(&format!("PATH={}", spec.path_env));
    Ok(format!(
        "[Unit]\nDescription={MARKER}\nAfter=network-online.target\nWants=network-online.target\n\n[Service]\nExecStart={exec}\nEnvironment={path_env}\nRestart=on-failure\nRestartSec=2\n\n[Install]\nWantedBy=default.target\n"
    ))
}

/// Task Scheduler definition (v1 `pen-task.xml`). Task Scheduler expands %VAR% without an escape,
/// so a path with % is refused (as Pen does).
pub fn render_task(spec: &Spec, account: &str) -> Result<String, String> {
    check(spec, &['%', '"'], "task")?;
    let arguments: Vec<String> = args(spec).iter().map(|a| win_quote(a)).collect();
    let (exe, user, arguments) = (
        xml_text(&spec.exe.to_string_lossy()),
        xml_text(account),
        xml_text(&arguments.join(" ")),
    );
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>{MARKER}</Description>
  </RegistrationInfo>
  <Triggers>
    <LogonTrigger>
      <Enabled>true</Enabled>
      <UserId>{user}</UserId>
    </LogonTrigger>
  </Triggers>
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
    <AllowHardTerminate>true</AllowHardTerminate>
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
    <RestartOnFailure>
      <Interval>PT1M</Interval>
      <Count>999</Count>
    </RestartOnFailure>
  </Settings>
  <Actions Context="Author">
    <Exec>
      <Command>{exe}</Command>
      <Arguments>{arguments}</Arguments>
    </Exec>
  </Actions>
</Task>
"#
    ))
}

/// One Windows command-line argument (CommandLineToArgvW rules): quoted, backslashes doubled only
/// where they precede a quote, including the closing one (`D:\` becomes `"D:\\"`).
pub fn win_quote(arg: &str) -> String {
    let mut out = String::from("\"");
    let mut backslashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            _ => {
                out.push_str(&"\\".repeat(backslashes));
                out.push(c);
                backslashes = 0;
            }
        }
    }
    out.push_str(&"\\".repeat(backslashes * 2));
    out.push('"');
    out
}

/// Windows task name: `<base>-<short account>-<hash>` (v1 `taskName`: task names are machine-wide).
pub fn task_name(data_dir: &Path, account: &str) -> String {
    let short = account
        .rsplit('\\')
        .next()
        .unwrap_or(account)
        .to_lowercase();
    let mut name = String::new();
    let mut dash = false;
    for c in short.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
            name.push(c);
            dash = false;
        } else if !dash {
            name.push('-');
            dash = true;
        }
    }
    let digest = Sha256::digest(account.to_lowercase().as_bytes());
    let hash: String = digest[..4].iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{name}-{hash}", unit_base(data_dir))
}

fn account() -> Result<String, String> {
    let user = std::env::var("USERNAME").map_err(|_| "no USERNAME".to_owned())?;
    Ok(match std::env::var("USERDOMAIN") {
        Ok(domain) if !domain.is_empty() => format!("{domain}\\{user}"),
        _ => user,
    })
}

fn run(program: &str, args: &[&str]) -> Result<String, String> {
    let out = Command::new(program)
        .args(args)
        .output()
        .map_err(|e| format!("{program} {}: {e}", args.join(" ")))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        Err(format!(
            "{program} {}: {}: {}",
            args.join(" "),
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

#[cfg(unix)]
fn gui_domain() -> String {
    // SAFETY: getuid has no preconditions.
    format!("gui/{}", unsafe { libc::getuid() })
}

#[cfg(not(unix))]
fn gui_domain() -> String {
    String::new()
}

/// systemd stops a user's services at logout unless lingering is on (Pen `startNote`).
fn linger_note() -> Option<String> {
    #[cfg(unix)]
    {
        // SAFETY: getuid has no preconditions.
        let uid = unsafe { libc::getuid() }.to_string();
        let linger = run(
            "loginctl",
            &["show-user", &uid, "--property=Linger", "--value"],
        )
        .ok()?;
        (linger.trim() == "no").then(|| format!("lingering is off, so systemd stops the GOAT 2 server when your last session ends. Keep it running with: sudo loginctl enable-linger {uid}"))
    }
    #[cfg(not(unix))]
    None
}

/// Refuses a path that holds something other than our own definition. A symlink is never
/// followed (replacing or removing it touches only the link).
fn ours_or_absent(path: &Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("{}: {e}", path.display())),
        Ok(meta) if meta.file_type().is_symlink() => Err(format!(
            "{} is a symlink, not a GOAT 2 service definition; remove it first",
            path.display()
        )),
        Ok(_) => {
            let body = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
            if String::from_utf8_lossy(&body).contains(MARKER) {
                Ok(true)
            } else {
                Err(format!(
                    "{} exists and is not a GOAT 2 service definition; leaving it alone",
                    path.display()
                ))
            }
        }
    }
}

/// A unique, exclusively created file beside `path` (or in `dir`), written, then renamed over
/// `path`: the old file or link is replaced, never written through.
fn write_definition(path: &Path, body: &[u8]) -> Result<(), String> {
    ours_or_absent(path)?;
    let dir = path.parent().ok_or("no parent folder")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let tmp = unique_file(
        dir,
        path.file_name().and_then(|n| n.to_str()).unwrap_or("goat2"),
        body,
    )?;
    std::fs::rename(&tmp, path).map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("{}: {e}", path.display())
    })
}

fn unique_file(dir: &Path, stem: &str, body: &[u8]) -> Result<PathBuf, String> {
    use std::io::Write;
    let tmp = dir.join(format!(".{stem}.{}.tmp", uuid::Uuid::new_v4().simple()));
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|e| format!("{}: {e}", tmp.display()))?;
    f.write_all(body)
        .map_err(|e| format!("{}: {e}", tmp.display()))?;
    Ok(tmp)
}

fn remove_definition(path: &Path) -> Result<(), String> {
    if ours_or_absent(path)? {
        std::fs::remove_file(path).map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

fn utf16_file(s: &str) -> Vec<u8> {
    let mut out = vec![0xff, 0xfe];
    for unit in s.encode_utf16() {
        out.extend(unit.to_le_bytes());
    }
    out
}

/// This executable with symlinks resolved (v1 `exePath`).
pub fn this_exe() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    Ok(std::fs::canonicalize(&exe).unwrap_or(exe))
}

/// Whether a service file or task exists for this data dir.
pub fn installed(manager: Manager, data_dir: &Path) -> bool {
    match manager {
        Manager::Launchd => plist_path(data_dir).is_some_and(|p| p.exists()),
        Manager::Systemd => unit_path(data_dir).is_some_and(|p| p.exists()),
        Manager::Task => account()
            .is_ok_and(|a| run("schtasks", &["/Query", "/TN", &task_name(data_dir, &a)]).is_ok()),
    }
}

fn start(manager: Manager, spec: &Spec) -> Result<(), String> {
    let data_dir = &spec.data_dir;
    match manager {
        Manager::Launchd => {
            let path = plist_path(data_dir).ok_or("no HOME")?;
            write_definition(&path, render_plist(spec)?.as_bytes())?;
            let target = format!("{}/{}", gui_domain(), label(data_dir));
            let _ = run("launchctl", &["bootout", &target]);
            // bootout returns before launchd has removed the job; a bootstrap right after it fails
            // with "Input/output error". Wait for the job to be gone (10 s at most), then retry.
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while run("launchctl", &["print", &target]).is_ok()
                && std::time::Instant::now() < deadline
            {
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            run("launchctl", &["enable", &target])?;
            let mut tries = 0;
            loop {
                match run(
                    "launchctl",
                    &["bootstrap", &gui_domain(), &path.to_string_lossy()],
                ) {
                    Ok(_) => break,
                    Err(_) if tries < 10 => {
                        tries += 1;
                        std::thread::sleep(std::time::Duration::from_millis(300));
                    }
                    Err(e) => return Err(e),
                }
            }
        }
        Manager::Systemd => {
            let path = unit_path(data_dir).ok_or("no HOME")?;
            write_definition(&path, render_unit(spec)?.as_bytes())?;
            run("systemctl", &["--user", "daemon-reload"])?;
            let unit = format!("{}.service", unit_base(data_dir));
            run("systemctl", &["--user", "enable", &unit])?;
            // restart, not start: installing again must move a running service to this binary.
            run("systemctl", &["--user", "restart", &unit])?;
        }
        Manager::Task => {
            let account = account()?;
            let name = task_name(data_dir, &account);
            let xml = unique_file(
                &std::env::temp_dir(),
                "goat2-task",
                &utf16_file(&render_task(spec, &account)?),
            )?;
            let created = run(
                "schtasks",
                &[
                    "/Create",
                    "/TN",
                    &name,
                    "/XML",
                    &xml.to_string_lossy(),
                    "/F",
                ],
            );
            let _ = std::fs::remove_file(&xml);
            created?;
            run("schtasks", &["/Run", "/TN", &name])?;
        }
    }
    Ok(())
}

fn wait_until(timeout: std::time::Duration, done: impl Fn() -> bool) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if done() {
            return true;
        }
        if std::time::Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

/// Stops and removes the registration, then checks it is really gone (a manager error with the
/// job still present is an error; an absent job is fine).
fn stop_and_remove(manager: Manager, data_dir: &Path) -> Result<(), String> {
    let ten = std::time::Duration::from_secs(10);
    match manager {
        Manager::Launchd => {
            let target = format!("{}/{}", gui_domain(), label(data_dir));
            let loaded = || run("launchctl", &["print", &target]).is_ok();
            if loaded() {
                let answer = run("launchctl", &["bootout", &target]);
                if !wait_until(ten, || !loaded()) {
                    return Err(format!(
                        "launchd still has {target} after bootout ({})",
                        answer.err().unwrap_or_default()
                    ));
                }
            }
            if let Some(path) = plist_path(data_dir) {
                remove_definition(&path)?;
            }
        }
        Manager::Systemd => {
            let unit = format!("{}.service", unit_base(data_dir));
            let active = || {
                run("systemctl", &["--user", "is-active", &unit])
                    .is_ok_and(|s| s.trim() == "active")
            };
            let answer = run("systemctl", &["--user", "disable", "--now", &unit]);
            if !wait_until(ten, || !active()) {
                return Err(format!(
                    "{unit} is still active after disable --now ({})",
                    answer.err().unwrap_or_default()
                ));
            }
            if let Some(path) = unit_path(data_dir) {
                remove_definition(&path)?;
            }
            run("systemctl", &["--user", "daemon-reload"])?;
        }
        Manager::Task => {
            let name = task_name(data_dir, &account()?);
            if run("schtasks", &["/Query", "/TN", &name]).is_ok() {
                let _ = run("schtasks", &["/End", "/TN", &name]);
                run("schtasks", &["/Delete", "/TN", &name, "/F"])?;
                if run("schtasks", &["/Query", "/TN", &name]).is_ok() {
                    return Err(format!("task {name} is still registered after /Delete"));
                }
            }
        }
    }
    Ok(())
}

/// Report for `service status` (also printed after install / uninstall / restart).
pub fn status(data_dir: &Path) -> Value {
    let Some(manager) = Manager::for_this_os() else {
        return json!({ "installed": false, "reason": "no supported service manager on this OS" });
    };
    let mut report = json!({
        "manager": manager.name(),
        "installed": installed(manager, data_dir),
        "name": match manager {
            Manager::Launchd => label(data_dir),
            Manager::Systemd => format!("{}.service", unit_base(data_dir)),
            Manager::Task => account().map(|a| task_name(data_dir, &a)).unwrap_or_default(),
        },
        "server": crate::server::status(data_dir),
    });
    if manager == Manager::Systemd
        && let Some(note) = linger_note()
    {
        report["note"] = json!(note);
    }
    report
}

fn server_generation(data_dir: &Path) -> Option<u64> {
    let st = crate::server::status(data_dir);
    (st["running"] == true)
        .then(|| st["generation"].as_u64())
        .flatten()
}

/// `service install`: write the service for this executable and start it (unless `start` is
/// false). Installing again repairs or moves the service to this executable. The report's
/// `state` is `running` (the service's server answers), `waiting` (an app-owned host holds the
/// data dir; the service takes over when it stops) or `installed` (--no-start).
pub fn install(spec: &Spec, start_now: bool) -> Result<Value, String> {
    let manager = Manager::for_this_os().ok_or("no supported service manager on this OS")?;
    std::fs::create_dir_all(spec.data_dir.join("logs"))
        .map_err(|e| format!("{}: {e}", spec.data_dir.display()))?;
    if !start_now {
        match manager {
            Manager::Launchd => write_definition(
                &plist_path(&spec.data_dir).ok_or("no HOME")?,
                render_plist(spec)?.as_bytes(),
            )?,
            Manager::Systemd => write_definition(
                &unit_path(&spec.data_dir).ok_or("no HOME")?,
                render_unit(spec)?.as_bytes(),
            )?,
            Manager::Task => return Err("--no-start is not supported for a Windows task".into()),
        }
        let mut report = status(&spec.data_dir);
        report["state"] = json!("installed");
        return Ok(report);
    }
    let before = server_generation(&spec.data_dir);
    start(manager, spec)?;
    let data_dir = &spec.data_dir;
    // Ours: a service-owned server of a new start. An app-owned host that answers means waiting.
    let settled = wait_until(std::time::Duration::from_secs(20), || {
        let st = crate::server::status(data_dir);
        st["running"] == true && (st["owner"] == "app" || st["generation"].as_u64() != before)
    });
    let mut report = status(data_dir);
    let server = &report["server"];
    if !settled {
        return Err(format!(
            "the service is registered but its server did not answer within 20 s: {report}"
        ));
    }
    report["state"] = json!(if server["owner"] == "app" {
        "waiting"
    } else {
        "running"
    });
    if report["state"] == "waiting" {
        report["note"] = json!(
            "the GOAT 2 app's own host serves this data dir; the service takes over when it stops"
        );
    }
    Ok(report)
}

/// `service uninstall`: stop and remove the service; the data dir is kept.
pub fn uninstall(data_dir: &Path) -> Result<Value, String> {
    let manager = Manager::for_this_os().ok_or("no supported service manager on this OS")?;
    stop_and_remove(manager, data_dir)?;
    Ok(status(data_dir))
}

/// `service restart`: stop the running server (ending this machine's work) and start it again.
/// Succeeds only when a new server start answers.
pub fn restart(data_dir: &Path) -> Result<Value, String> {
    let manager = Manager::for_this_os().ok_or("no supported service manager on this OS")?;
    if !installed(manager, data_dir) {
        return Err(format!(
            "no GOAT 2 service for {}; run goat2-host service install",
            data_dir.display()
        ));
    }
    let before = server_generation(data_dir);
    match manager {
        Manager::Launchd => {
            let target = format!("{}/{}", gui_domain(), label(data_dir));
            run("launchctl", &["kickstart", "-k", &target])?;
        }
        Manager::Systemd => {
            let unit = format!("{}.service", unit_base(data_dir));
            run("systemctl", &["--user", "restart", &unit])?;
        }
        Manager::Task => {
            let name = task_name(data_dir, &account()?);
            let _ = run("schtasks", &["/End", "/TN", &name]);
            run("schtasks", &["/Run", "/TN", &name])?;
        }
    }
    let renewed = wait_until(std::time::Duration::from_secs(20), || {
        server_generation(data_dir).is_some_and(|g| Some(g) != before)
    });
    let report = status(data_dir);
    if !renewed {
        return Err(format!(
            "restart was requested but no new server start answered within 20 s: {report}"
        ));
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(exe: &str, data_dir: &str) -> Spec {
        Spec {
            exe: exe.into(),
            data_dir: data_dir.into(),
            port: 0,
            path_env: "/usr/bin:/bin".into(),
        }
    }

    #[test]
    fn names_get_a_data_dir_hash_except_for_the_default_data_dir() {
        let home = home().unwrap();
        assert_eq!(label(&home.join(".goat2")), "si.goat.goat2");
        assert_eq!(unit_base(&home.join(".goat2")), "goat2");
        let dev = home.join(".goat2-dev");
        let s = suffix(&dev).unwrap();
        assert_eq!(s.len(), 8);
        assert_eq!(label(&dev), format!("si.goat.goat2.{s}"));
        assert_eq!(unit_base(&dev), format!("goat2-{s}"));
        assert_ne!(suffix(&home.join("a")), suffix(&home.join("b")));
    }

    #[test]
    fn the_plist_runs_serve_wait_with_xml_escaped_paths_and_path() {
        let plist = render_plist(&spec("/opt/a&b/goat2-host", "/data/<x>")).unwrap();
        assert!(plist.contains("<string>/opt/a&amp;b/goat2-host</string>"));
        assert!(plist.contains(
            "<string>serve</string>\n\t\t<string>--wait</string>\n\t\t<string>--data-dir</string>\n\t\t<string>/data/&lt;x&gt;</string>"
        ));
        assert!(plist.contains("<string>/usr/bin:/bin</string>"));
        assert!(plist.contains("/data/&lt;x&gt;/logs/service.log"));
        assert!(!plist.contains("--port"), "port 0 is left to the host");
    }

    #[test]
    fn the_unit_quotes_words_and_refuses_dollar_like_pen() {
        let mut s = spec("/home/u/my bin/goat2-host", "/home/u/100%\"data");
        s.port = 3873;
        let unit = render_unit(&s).unwrap();
        assert!(unit.contains(
            r#"ExecStart="/home/u/my bin/goat2-host" "serve" "--wait" "--data-dir" "/home/u/100%%\"data" "--port" "3873""#
        ), "{unit}");
        assert!(unit.contains(r#"Environment="PATH=/usr/bin:/bin""#));
        assert!(unit.contains("Restart=on-failure"));
        assert!(render_unit(&spec("/home/$u/goat2-host", "/d")).is_err());
        assert!(render_unit(&spec("/home/u/goat2-host", "/d\n")).is_err());
    }

    #[test]
    fn the_task_refuses_percent_and_names_the_account() {
        let xml = render_task(
            &spec(r"C:\goat2\goat2-host.exe", r"C:\Users\u\.goat2"),
            r"PC\u",
        )
        .unwrap();
        assert!(xml.contains(r"<Command>C:\goat2\goat2-host.exe</Command>"));
        assert!(xml.contains(r"<Arguments>&quot;serve&quot; &quot;--wait&quot; &quot;--data-dir&quot; &quot;C:\Users\u\.goat2&quot;</Arguments>"), "{xml}");
        assert!(xml.contains(r"<UserId>PC\u</UserId>"));
        assert!(render_task(&spec(r"C:\%TEMP%\goat2-host.exe", r"C:\d"), "u").is_err());
        let name = task_name(Path::new(r"C:\d"), r"PC\Jun Kim");
        assert!(name.contains("-jun-kim-"), "{name}");
        assert_eq!(utf16_file("A")[..4], [0xff, 0xfe, b'A', 0]);
    }
    #[test]
    fn windows_quoting_doubles_backslashes_before_a_quote() {
        assert_eq!(win_quote(r"D:\"), r#""D:\\""#);
        assert_eq!(win_quote(r"C:\a b\c"), r#""C:\a b\c""#);
        assert_eq!(win_quote(r#"a\"b"#), r#""a\\\"b""#);
        assert_eq!(win_quote("serve"), r#""serve""#);
    }

    #[test]
    fn a_path_or_path_env_the_format_cannot_carry_is_refused() {
        let mut s = spec("/opt/goat2-host", "/d");
        s.path_env = "/usr/bin\nExecStartPre=/bin/evil".into();
        assert!(render_unit(&s).is_err());
        assert!(render_plist(&s).is_err());
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            let mut s = spec("/opt/goat2-host", "/d");
            s.data_dir = PathBuf::from(std::ffi::OsStr::from_bytes(b"/d\xff"));
            assert!(render_unit(&s).is_err());
            assert!(render_plist(&s).is_err());
        }
    }

    // Review r2 finding 4: a definition path holding a foreign file or a symlink is never written
    // through or replaced.
    #[test]
    fn definitions_never_overwrite_a_foreign_file_or_follow_a_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("precious.json");
        std::fs::write(&data, b"threads").unwrap();
        let foreign = dir.path().join("foreign.plist");
        std::fs::write(&foreign, b"someone else's job").unwrap();
        assert!(write_definition(&foreign, MARKER.as_bytes()).is_err());
        assert!(remove_definition(&foreign).is_err());
        assert_eq!(std::fs::read(&foreign).unwrap(), b"someone else's job");
        #[cfg(unix)]
        {
            let link = dir.path().join("link.plist");
            std::os::unix::fs::symlink(&data, &link).unwrap();
            assert!(write_definition(&link, MARKER.as_bytes()).is_err());
            assert_eq!(std::fs::read(&data).unwrap(), b"threads");
        }
        let ours = dir.path().join("ours.plist");
        write_definition(&ours, format!("v1 {MARKER}").as_bytes()).unwrap();
        write_definition(&ours, format!("v2 {MARKER}").as_bytes()).unwrap();
        assert!(std::fs::read_to_string(&ours).unwrap().starts_with("v2"));
        remove_definition(&ours).unwrap();
        assert!(!ours.exists());
        let leftovers: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
    }
}
