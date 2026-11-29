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
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
}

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
    for value in [spec.exe.to_string_lossy(), spec.data_dir.to_string_lossy()] {
        if bad_text(&value) || value.contains(forbidden) {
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
        "[Unit]\nDescription=GOAT 2 server (goat2-host serve)\nAfter=network-online.target\nWants=network-online.target\n\n[Service]\nExecStart={exec}\nEnvironment={path_env}\nRestart=on-failure\nRestartSec=2\n\n[Install]\nWantedBy=default.target\n"
    ))
}

/// Task Scheduler definition (v1 `pen-task.xml`). Task Scheduler expands %VAR% without an escape,
/// so a path with % is refused (as Pen does).
pub fn render_task(spec: &Spec, account: &str) -> Result<String, String> {
    check(spec, &['%', '"'], "task")?;
    let arguments: Vec<String> = args(spec).iter().map(|a| format!("\"{a}\"")).collect();
    let (exe, user, arguments) = (
        xml_text(&spec.exe.to_string_lossy()),
        xml_text(account),
        xml_text(&arguments.join(" ")),
    );
    Ok(format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo>
    <Description>GOAT 2 server (goat2-host service install registers it, service uninstall removes it)</Description>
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

fn write_file(path: &Path, body: &[u8]) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::write(path, body).map_err(|e| format!("{}: {e}", path.display()))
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
            write_file(&path, render_plist(spec)?.as_bytes())?;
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
            write_file(&path, render_unit(spec)?.as_bytes())?;
            run("systemctl", &["--user", "daemon-reload"])?;
            let unit = format!("{}.service", unit_base(data_dir));
            run("systemctl", &["--user", "enable", &unit])?;
            // restart, not start: installing again must move a running service to this binary.
            run("systemctl", &["--user", "restart", &unit])?;
        }
        Manager::Task => {
            let account = account()?;
            let name = task_name(data_dir, &account);
            let xml = data_dir.join(".goat2-task.xml");
            write_file(&xml, &utf16_file(&render_task(spec, &account)?))?;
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

fn stop_and_remove(manager: Manager, data_dir: &Path) -> Result<(), String> {
    match manager {
        Manager::Launchd => {
            let target = format!("{}/{}", gui_domain(), label(data_dir));
            let _ = run("launchctl", &["bootout", &target]); // may already be gone
            if let Some(path) = plist_path(data_dir)
                && path.exists()
            {
                std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            }
        }
        Manager::Systemd => {
            let unit = format!("{}.service", unit_base(data_dir));
            let _ = run("systemctl", &["--user", "disable", "--now", &unit]);
            if let Some(path) = unit_path(data_dir)
                && path.exists()
            {
                std::fs::remove_file(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            }
            run("systemctl", &["--user", "daemon-reload"])?;
        }
        Manager::Task => {
            let name = task_name(data_dir, &account()?);
            let _ = run("schtasks", &["/End", "/TN", &name]);
            let _ = run("schtasks", &["/Delete", "/TN", &name, "/F"]);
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

/// Wait until the data dir's server answers as itself.
fn wait_running(data_dir: &Path, timeout: std::time::Duration) -> bool {
    let deadline = std::time::Instant::now() + timeout;
    loop {
        if crate::server::status(data_dir)["running"] == true {
            return true;
        }
        if std::time::Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

/// `service install`: write the service for this executable and start it (unless `start` is
/// false). Installing again repairs or moves the service to this executable.
pub fn install(spec: &Spec, start_now: bool) -> Result<Value, String> {
    let manager = Manager::for_this_os().ok_or("no supported service manager on this OS")?;
    std::fs::create_dir_all(spec.data_dir.join("logs"))
        .map_err(|e| format!("{}: {e}", spec.data_dir.display()))?;
    if start_now {
        start(manager, spec)?;
        if !wait_running(&spec.data_dir, std::time::Duration::from_secs(20)) {
            let mut report = status(&spec.data_dir);
            report["warning"] = json!(
                "the service was started but its server did not answer within 20 s (an app-owned host may hold the data dir; the service waits for it)"
            );
            return Ok(report);
        }
    } else {
        match manager {
            Manager::Launchd => write_file(
                &plist_path(&spec.data_dir).ok_or("no HOME")?,
                render_plist(spec)?.as_bytes(),
            )?,
            Manager::Systemd => write_file(
                &unit_path(&spec.data_dir).ok_or("no HOME")?,
                render_unit(spec)?.as_bytes(),
            )?,
            Manager::Task => return Err("--no-start is not supported for a Windows task".into()),
        }
    }
    Ok(status(&spec.data_dir))
}

/// `service uninstall`: stop and remove the service; the data dir is kept.
pub fn uninstall(data_dir: &Path) -> Result<Value, String> {
    let manager = Manager::for_this_os().ok_or("no supported service manager on this OS")?;
    stop_and_remove(manager, data_dir)?;
    Ok(status(data_dir))
}

/// `service restart`: stop the running server (ending this machine's work) and start it again.
pub fn restart(data_dir: &Path) -> Result<Value, String> {
    let manager = Manager::for_this_os().ok_or("no supported service manager on this OS")?;
    if !installed(manager, data_dir) {
        return Err(format!(
            "no GOAT 2 service for {}; run goat2-host service install",
            data_dir.display()
        ));
    }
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
    wait_running(data_dir, std::time::Duration::from_secs(20));
    Ok(status(data_dir))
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
}
