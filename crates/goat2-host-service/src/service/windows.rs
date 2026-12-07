//! Windows Task Scheduler lifecycle. Ownership is checked before every mutation.
use super::{
    Spec,
    systemd::ServiceCommand,
    task::{self, Runner},
};
use base64::Engine as _;
use serde_json::{Value, json};
use std::{
    io::Write,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

trait Manager: Runner {
    fn ensure_host_absent(&self, dir: &Path) -> Result<(), String> {
        crate::host_process::ensure_host_absent(dir)
    }
    fn host_status(&self, dir: &Path, timeout: Duration) -> Value {
        crate::host_process::service_host(dir, timeout)
    }
    fn stop_host(&self, dir: &Path, pid: u32, timeout: Duration) -> Result<Value, String> {
        crate::host_process::request_stop_expecting(dir, pid, timeout)
    }
    fn host_stopping(&self, dir: &Path, pid: u32, timeout: Duration) -> Result<bool, String> {
        crate::host_process::service_stopping(dir, pid, timeout)
    }
    fn process_exited(&self, pid: u32, timeout: Duration) -> Result<bool, String> {
        let script = format!(
            "$ErrorActionPreference='Stop'; if (Get-CimInstance Win32_Process -Filter 'ProcessId = {pid}') {{ 'running' }} else {{ 'exited' }}"
        );
        let encoded = encode_script(&script);
        let output = self.run(
            "powershell.exe",
            &["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded],
            timeout,
        )?;
        if output.code != Some(0) {
            return Err("cannot inspect old process existence".into());
        }
        match task::decode_output(&output.stdout)?.trim() {
            "running" => Ok(false),
            "exited" => Ok(true),
            _ => Err("ambiguous old process existence".into()),
        }
    }
    fn wait_for_stop_poll(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
    fn process_executable(&self, pid: u32, timeout: Duration) -> Result<PathBuf, String> {
        let script = format!("$ErrorActionPreference='Stop'; (Get-Process -Id {pid}).Path");
        let encoded = encode_script(&script);
        let output = self.run(
            "powershell.exe",
            &["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded],
            timeout,
        )?;
        if output.code != Some(0) {
            return Err("cannot inspect running task executable".into());
        }
        let text = task::decode_output(&output.stdout)?;
        let path = text.trim();
        if path.is_empty() || path.lines().count() != 1 {
            return Err("ambiguous running task executable".into());
        }
        Ok(PathBuf::from(path))
    }
    fn stop_timeout(&self) -> Duration {
        Duration::from_secs(120)
    }
}
impl Manager for task::ProcessRunner {}

struct Context<'a> {
    runner: &'a dyn Manager,
    dir: &'a Path,
    spec: Spec,
    name: String,
    account: String,
    sid: String,
    deadline: Instant,
}

impl Context<'_> {
    fn remaining(&self) -> Result<Duration, String> {
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| "service command timed out".into())
    }
    fn raw(&self, program: &str, args: &[&str]) -> Result<task::CommandOutput, String> {
        self.runner.run(
            program,
            args,
            self.remaining()?.min(Duration::from_secs(10)),
        )
    }
    fn checked_output(&self, program: &str, args: &[&str]) -> Result<Vec<u8>, String> {
        let out = self.raw(program, args)?;
        if out.code != Some(0) {
            return Err(format!("{program} failed with exit {:?}", out.code));
        }
        Ok(out.stdout)
    }
    fn verify_owned(&self) -> Result<bool, String> {
        let Some(xml) = self.xml()? else {
            return Ok(false);
        };
        task::verify_xml_owned(&xml, &self.spec, &self.account, &self.sid)?;
        Ok(true)
    }
    fn xml(&self) -> Result<Option<String>, String> {
        let out = self.raw("schtasks.exe", &["/Query", "/TN", &self.name, "/XML"])?;
        let result = task::query_xml_result(&out);
        // Any other schtasks failure is "absent" only when the COM API says so.
        if result.is_err() && !self.task_exists()? {
            return Ok(None);
        }
        result
    }
    /// Whether the task exists, read through the Task Scheduler COM API by HRESULT alone: schtasks
    /// prints its not-found error in the console language, and DESKTOP-7ITA50E printed it in Korean
    /// (code page 949) in one session and in English in another, so the exact English text
    /// query_xml_result accepts is not enough. File (0x80070002) or path (0x80070003) not found is
    /// absent. Any other failure refuses.
    fn task_exists(&self) -> Result<bool, String> {
        let script = format!(
            "$ErrorActionPreference='Stop'; $s=New-Object -ComObject Schedule.Service; $s.Connect(); try {{ $null=$s.GetFolder('\\').GetTask('{}'); 'present' }} catch {{ $e=$_.Exception; while ($e.InnerException) {{ $e=$e.InnerException }}; if ($e.HResult -eq -2147024894 -or $e.HResult -eq -2147024893) {{ 'absent' }} else {{ throw }} }}",
            self.name.replace('\'', "''")
        );
        let encoded = encode_script(&script);
        let out = self.raw(
            "powershell.exe",
            &["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded],
        )?;
        match (out.code, task::decode_output(&out.stdout)?.trim()) {
            (Some(0), "present") => Ok(true),
            (Some(0), "absent") => Ok(false),
            _ => Err("cannot inspect scheduled task; refusing change".into()),
        }
    }
    fn pid(&self) -> Result<Option<u32>, String> {
        self.pid_before(self.deadline)
    }
    fn pid_before(&self, deadline: Instant) -> Result<Option<u32>, String> {
        let script = format!(
            "$ErrorActionPreference='Stop'; $s=New-Object -ComObject Schedule.Service; $s.Connect(); $s.GetRunningTasks(0) | Where-Object {{ $_.Path -ieq '{}' }} | ForEach-Object {{ $_.EnginePID }}",
            self.name.replace('\'', "''")
        );
        let encoded = encode_script(&script);
        let timeout = deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or("service stop timed out; refusing /End")?
            .min(self.remaining()?)
            .min(Duration::from_secs(10));
        let out = self.runner.run(
            "powershell.exe",
            &["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded],
            timeout,
        )?;
        if out.code != Some(0) {
            return Err("cannot query task EnginePID".into());
        }
        let out = task::decode_output(&out.stdout)?;
        task::parse_engine_pid(&out)
    }
    /// Scheduler state and enabled flag through the Task Scheduler COM API, as pid_before does. Not
    /// `schtasks /Query /FO CSV /V`: its headers and values follow the console language (Korean on
    /// desktop-c795oh4 under code page 949), and its "Task To Run" field holds this task's own quoted
    /// arguments without CSV escaping, so no row of ours parses.
    fn scheduler_state(&self) -> Result<(bool, bool), String> {
        let script = format!(
            "$ErrorActionPreference='Stop'; $s=New-Object -ComObject Schedule.Service; $s.Connect(); $t=$s.GetFolder('\\').GetTask('{}'); '{{0}} {{1}}' -f [int]$t.State, $t.Enabled",
            self.name.replace('\'', "''")
        );
        let encoded = encode_script(&script);
        let out = self.checked_output(
            "powershell.exe",
            &["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded],
        )?;
        task::parse_task_state(&task::decode_output(&out)?)
    }
    fn report(&self) -> Result<Value, String> {
        let installed = self.verify_owned()?;
        let (manager_running, enabled, pid) = if installed {
            let (running, enabled) = self.scheduler_state()?;
            (running, enabled, self.pid()?.unwrap_or(0))
        } else {
            (false, false, 0)
        };
        let host = self
            .runner
            .host_status(self.dir, self.remaining()?.min(Duration::from_secs(2)));
        let running = manager_running
            && pid != 0
            && host["running"] == true
            && host["owner"] == "service"
            && host["pid"].as_u64() == Some(pid.into())
            && host["dataDir"].as_str() == self.dir.to_str();
        let mut problems = Vec::new();
        if installed && !enabled {
            problems.push("service-disabled");
        }
        if installed && !running {
            problems.push("service-stopped");
        }
        Ok(
            json!({"installed":installed,"running":running,"state":if running {"running"} else if !installed {"not installed"} else if host["running"] == true {"held by another host"} else {"inactive"},"manager":"task","name":self.name,"mainPid":pid,"enabled":enabled,"problems":problems,"server":host}),
        )
    }
    fn verify_running(&self, previous: Option<u32>) -> Result<Value, String> {
        let until = Instant::now() + Duration::from_secs(20);
        loop {
            let report = self.report()?;
            if report["running"] == true && report["mainPid"].as_u64() != previous.map(u64::from) {
                return Ok(report);
            }
            if Instant::now() >= until {
                return Err(format!("service did not verify as running: {report}"));
            }
            std::thread::sleep(Duration::from_millis(200).min(self.remaining()?));
        }
    }
    fn ensure_idle(&self) -> Result<(), String> {
        if !self.verify_owned()? {
            return Err("service is not installed".into());
        }
        if self.pid()?.is_some() {
            return Err("task has a running instance; refusing change".into());
        }
        Ok(())
    }
    fn ensure_stopped(&self) -> Result<(), String> {
        self.ensure_idle()?;
        if self.scheduler_state()?.0 || self.pid()?.is_some() {
            return Err("task is running or changed; refusing update".into());
        }
        Ok(())
    }
    fn start(&self) -> Result<(), String> {
        self.ensure_idle()?;
        self.checked_output("schtasks.exe", &["/Run", "/TN", &self.name])?;
        Ok(())
    }
    fn stop(&self) -> Result<Option<u32>, String> {
        self.stop_expected(None)
    }
    fn stop_expected(&self, expected: Option<u32>) -> Result<Option<u32>, String> {
        if !self.verify_owned()? {
            return Err("service is not installed".into());
        }
        let old = self.pid()?;
        if expected.is_some() && old != expected {
            return Err("task process changed before stop".into());
        }
        if old.is_none() && self.scheduler_state()?.0 {
            return Err("task is running without a verifiable EnginePID".into());
        }
        if let Some(old) = old {
            let timeout = self.runner.stop_timeout().min(self.remaining()?);
            let until = Instant::now() + timeout;
            let host = self
                .runner
                .host_status(self.dir, timeout.min(Duration::from_secs(2)));
            if host["running"] != true
                || host["owner"] != "service"
                || host["pid"].as_u64() != Some(old.into())
                || host["dataDir"].as_str() != self.dir.to_str()
            {
                return Err("running task does not match the service host; refusing stop".into());
            }
            let remaining = until
                .saturating_duration_since(Instant::now())
                .min(self.remaining()?);
            let stopped = self.runner.stop_host(self.dir, old, remaining)?;
            if stopped["stopped"] != true || stopped["pid"].as_u64() != Some(old.into()) {
                return Err("service stop did not confirm the expected pid exited".into());
            }
            loop {
                match self.pid_before(until)? {
                    None => break,
                    Some(pid) if pid != old => {
                        return Err("task process changed during stop".into());
                    }
                    _ => {}
                }
                if Instant::now() >= until {
                    return Err(
                        "task still reports the old pid after the stop deadline; refusing change"
                            .into(),
                    );
                }
                std::thread::sleep(
                    Duration::from_millis(200)
                        .min(self.remaining()?)
                        .min(until.saturating_duration_since(Instant::now())),
                );
            }
        }
        Ok(old)
    }
    fn execute(&self, command: ServiceCommand) -> Result<Value, String> {
        std::fs::create_dir_all(self.dir).map_err(|e| format!("service data directory: {e}"))?;
        let _lock = super::lock_unit(&self.dir.join(".goat2-service.lock"), self.deadline)?;
        match command {
            ServiceCommand::Status => self.report(),
            ServiceCommand::Install {
                no_start,
                allow_dev_binary,
            } => {
                if !allow_dev_binary && super::systemd::bad_binary(&self.spec.exe) {
                    return Err("refusing binary under a temporary or cargo target directory; use --allow-dev-binary".into());
                }
                if self.spec.exe.file_name().and_then(|s| s.to_str()) != Some("goat2-host.exe") {
                    return Err("executable must be named goat2-host.exe".into());
                }
                let exists = self.verify_owned()?;
                if exists && !no_start {
                    self.stop()?;
                }
                let xml = super::render_task(&self.spec, &self.account)?;
                let temp = TempXml::create(self.dir, &super::task_xml_utf16(&xml))?;
                if exists != self.verify_owned()? {
                    return Err("task changed before creation".into());
                }
                self.checked_output(
                    "schtasks.exe",
                    &[
                        "/Create",
                        "/TN",
                        &self.name,
                        "/XML",
                        temp.path.to_str().ok_or("non-UTF-8 XML path")?,
                        "/F",
                    ],
                )?;
                drop(temp);
                if !self.verify_owned()? {
                    return Err("created task disappeared".into());
                }
                if no_start {
                    return self.report();
                }
                self.start()?;
                self.verify_running(None)
            }
            ServiceCommand::Restart => {
                let old = self.stop()?;
                self.start()?;
                self.verify_running(old)
            }
            ServiceCommand::Uninstall => {
                if !self.verify_owned()? {
                    return Ok(json!({"installed":false,"running":false}));
                }
                self.stop()?;
                self.ensure_idle()?;
                self.checked_output("schtasks.exe", &["/Delete", "/TN", &self.name, "/F"])?;
                Ok(json!({"installed":false,"running":false}))
            }
        }
    }
}

struct TempXml {
    path: PathBuf,
}
impl TempXml {
    fn create(dir: &Path, bytes: &[u8]) -> Result<Self, String> {
        let path = dir.join(format!(".goat2-task-{}.xml", uuid::Uuid::new_v4().simple()));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .map_err(|e| format!("create task XML: {e}"))?;
        let tmp = Self { path };
        file.write_all(bytes)
            .map_err(|e| format!("write task XML: {e}"))?;
        Ok(tmp)
    }
}
impl Drop for TempXml {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}
fn encode_script(script: &str) -> String {
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Dispatch a Windows user task request.
pub fn dispatch(command: ServiceCommand, dir: &Path) -> Result<Value, (i32, String)> {
    // A new task gets the plain path a person reads in Task Scheduler; ownership checks accept a
    // task written either way (task::verify_xml_owned).
    let exe = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map(|exe| task::plain_windows_path(&exe))
        .map_err(|e| (1, e.to_string()))?;
    let runner = task::ProcessRunner;
    let (account, sid) = identity(&runner).map_err(|e| (1, e))?;
    let ctx = Context {
        runner: &runner,
        dir,
        name: super::windows_task_name(dir),
        spec: Spec {
            exe,
            data_dir: dir.into(),
            port: 0,
            path_env: std::env::var("PATH").unwrap_or_default(),
        },
        account,
        sid,
        deadline: Instant::now() + Duration::from_secs(160),
    };
    ctx.execute(command).map_err(|e| (1, e))
}

fn identity(runner: &dyn Runner) -> Result<(String, String), String> {
    let script = encode_script(
        "$ErrorActionPreference='Stop'; [Console]::OutputEncoding=New-Object System.Text.UTF8Encoding($false); $i=[System.Security.Principal.WindowsIdentity]::GetCurrent(); $i.Name; $i.User.Value",
    );
    let output = runner.run(
        "powershell.exe",
        &["-NoProfile", "-NonInteractive", "-EncodedCommand", &script],
        Duration::from_secs(10),
    )?;
    if output.code != Some(0) {
        return Err("cannot determine Windows identity".into());
    }
    let identity = task::decode_output(&output.stdout)?;
    let mut lines = identity.lines().map(str::trim).filter(|s| !s.is_empty());
    let account = lines.next().ok_or("missing Windows account")?.to_owned();
    let sid = lines.next().ok_or("missing Windows SID")?.to_owned();
    if lines.next().is_some() {
        return Err("ambiguous Windows identity".into());
    }
    Ok((account, sid))
}

/// The managed executable `exe` names, canonical and in its plain Win32 form
/// ([task::plain_windows_path]): `std::fs::canonicalize` answers `\\?\C:\...` while a task's
/// command (written by this host, the installer or a person) is plain, so callers compare against
/// the plain form of the path they hold. DESKTOP-7ITA50E refused every update with "installed
/// executable path is not canonical" because the verbatim answer never equalled the task's command.
fn managed_exe(prefix: &Path, exe: &Path, version: Option<&str>) -> Result<PathBuf, String> {
    let root = std::fs::canonicalize(prefix).map_err(|e| format!("canonicalize prefix: {e}"))?;
    let path = std::fs::canonicalize(exe).map_err(|e| format!("canonicalize executable: {e}"))?;
    let relative = path
        .strip_prefix(root.join("versions"))
        .map_err(|_| "executable is outside managed versions")?;
    let parts: Vec<_> = relative.components().collect();
    let [
        std::path::Component::Normal(installed),
        std::path::Component::Normal(name),
    ] = parts.as_slice()
    else {
        return Err("executable is not in a managed version directory".into());
    };
    if *name != std::ffi::OsStr::new("goat2-host.exe")
        || version.is_some_and(|v| *installed != std::ffi::OsStr::new(v))
        || !std::fs::metadata(&path)
            .map_err(|e| e.to_string())?
            .is_file()
    {
        return Err("executable name or version does not match managed installation".into());
    }
    Ok(task::plain_windows_path(&path))
}

/// Update an existing service to a staged executable within its managed prefix.
pub fn update(
    dir: &Path,
    prefix: &Path,
    exe: &Path,
    version: &str,
) -> Result<Value, (i32, String)> {
    let runner = task::ProcessRunner;
    let (account, sid) = identity(&runner).map_err(|e| (1, e))?;
    update_with(&runner, dir, prefix, exe, version, &account, &sid).map_err(|e| (1, e))
}

/// Inspect an installed task from any version under this managed prefix.
pub fn status_for_update(dir: &Path, prefix: &Path) -> Result<Value, (i32, String)> {
    let runner = task::ProcessRunner;
    let (account, sid) = identity(&runner).map_err(|e| (1, e))?;
    status_for_update_with(&runner, dir, prefix, &account, &sid).map_err(|e| (1, e))
}

fn status_for_update_with(
    runner: &dyn Manager,
    dir: &Path,
    prefix: &Path,
    account: &str,
    sid: &str,
) -> Result<Value, String> {
    let mut ctx = Context {
        runner,
        dir,
        spec: Spec {
            exe: PathBuf::new(),
            data_dir: dir.into(),
            port: 0,
            path_env: String::new(),
        },
        name: super::windows_task_name(dir),
        account: account.into(),
        sid: sid.into(),
        deadline: Instant::now() + Duration::from_secs(60),
    };
    let Some(xml) = ctx.xml()? else {
        return Ok(json!({"installed": false, "running": false}));
    };
    let exe = task::task_executable(&xml)?;
    if managed_exe(prefix, &exe, None)? != task::plain_windows_path(&exe) {
        return Err("installed executable path is not canonical".into());
    }
    ctx.spec.exe = exe.clone();
    let mut report = ctx.report()?;
    if report["running"] == true {
        let pid = report["mainPid"]
            .as_u64()
            .and_then(|p| u32::try_from(p).ok())
            .ok_or("invalid task pid")?;
        let loaded =
            runner.process_executable(pid, ctx.remaining()?.min(Duration::from_secs(10)))?;
        if managed_exe(prefix, &loaded, None)? != task::plain_windows_path(&exe)
            || ctx.pid()? != Some(pid)
        {
            return Err("running task executable or pid does not match registration".into());
        }
    }
    if ctx.xml()?.as_deref() != Some(xml.as_str()) {
        return Err("task definition changed during status inspection".into());
    }
    report["registeredExe"] = json!(exe);
    Ok(report)
}

fn recovery_commands(dir: &Path, name: &str, old_xml: &str, start: bool) -> String {
    let encoded = base64::engine::general_purpose::STANDARD.encode(super::task_xml_utf16(old_xml));
    let path = dir
        .join("goat2-recovery-task.xml")
        .to_string_lossy()
        .replace('\'', "''");
    let data_dir = dir.to_string_lossy().replace('\'', "''");
    let name = name.replace('\'', "''");
    let start_command = if start {
        format!("\nschtasks.exe /Run /TN '{name}'")
    } else {
        String::new()
    };
    format!(
        "Inspect in PowerShell:\ngoat2-host service status --data-dir '{data_dir}'\nschtasks.exe /Query /TN '{name}' /V\nAfter independently confirming the task is owned and no host or task instance is running, recover in PowerShell:\n[IO.File]::WriteAllBytes('{path}', [Convert]::FromBase64String('{encoded}'))\nschtasks.exe /Create /TN '{name}' /XML '{path}' /F{start_command}"
    )
}

fn update_with(
    runner: &dyn Manager,
    dir: &Path,
    prefix: &Path,
    exe: &Path,
    version: &str,
    account: &str,
    sid: &str,
) -> Result<Value, String> {
    let new_exe = managed_exe(prefix, exe, Some(version))?;
    let deadline = Instant::now() + Duration::from_secs(180);
    let _lock = super::lock_unit(&dir.join(".goat2-service.lock"), deadline)?;
    let mut ctx = Context {
        runner,
        dir,
        name: super::windows_task_name(dir),
        spec: Spec {
            exe: new_exe,
            data_dir: dir.into(),
            port: 0,
            path_env: String::new(),
        },
        account: account.into(),
        sid: sid.into(),
        deadline,
    };
    let old_xml = ctx
        .xml()?
        .ok_or("service is not installed; update will not install it")?;
    let old_exe = task::task_executable(&old_xml)?;
    if managed_exe(prefix, &old_exe, None)? != task::plain_windows_path(&old_exe) {
        return Err("installed executable path is not canonical; refusing update".into());
    }
    let old_installed_version = old_exe
        .parent()
        .and_then(Path::file_name)
        .and_then(|v| v.to_str())
        .filter(|v| !v.is_empty())
        .ok_or("installed version is not UTF-8")?
        .to_owned();
    let new_spec = ctx.spec.clone();
    ctx.spec.exe = old_exe;
    let old_spec = ctx.spec.clone();
    task::verify_xml_owned(&old_xml, &ctx.spec, account, sid)?;
    let report = ctx.report()?;
    let old_version = report["server"]["version"]
        .as_str()
        .filter(|v| !v.is_empty())
        .map(str::to_owned);
    let pid = if report["running"] == true {
        if old_version.is_none() {
            return Err("running service has no verifiable version; refusing update".into());
        }
        let pid = report["mainPid"]
            .as_u64()
            .and_then(|p| u32::try_from(p).ok())
            .filter(|p| *p != 0)
            .ok_or("invalid task pid")?;
        if ctx.xml()?.as_deref() != Some(&old_xml) || ctx.pid()? != Some(pid) {
            return Err("service changed before update; refusing stop".into());
        }
        if let Err(error) = ctx.stop_expected(Some(pid)) {
            // A failed request may have stopped the host despite losing its response.
            // Keep the lock and inspect with a fresh budget before taking any action.
            ctx.deadline = Instant::now() + Duration::from_secs(180);
            let inspection = (|| -> Result<bool, String> {
                let until = Instant::now() + runner.stop_timeout().min(ctx.remaining()?);
                // Only an authenticated response from the original instance can prove
                // that it is not already committed to stopping.
                let not_stopping = matches!(
                    runner.host_stopping(
                        dir,
                        pid,
                        until
                            .saturating_duration_since(Instant::now())
                            .min(Duration::from_secs(2))
                    ),
                    Ok(false)
                );
                loop {
                    if ctx.xml()?.as_deref() != Some(old_xml.as_str()) {
                        return Err("original task definition changed or disappeared".into());
                    }
                    let current_pid = ctx.pid_before(until)?;
                    if not_stopping && current_pid == Some(pid) {
                        let report = ctx.report()?;
                        if report["running"] == true
                            && current_pid == Some(pid)
                            && report["mainPid"].as_u64() == Some(pid.into())
                            && report["server"]["version"].as_str() == old_version.as_deref()
                        {
                            let loaded = runner.process_executable(
                                pid,
                                ctx.remaining()?.min(Duration::from_secs(10)),
                            )?;
                            if managed_exe(prefix, &loaded, None)?
                                != task::plain_windows_path(&old_spec.exe)
                                || ctx.pid()? != Some(pid)
                                || ctx.xml()?.as_deref() != Some(old_xml.as_str())
                            {
                                return Err("old service changed during inspection".into());
                            }
                            return Ok(false);
                        }
                    }
                    if current_pid.is_some() && current_pid != Some(pid) {
                        return Err("task process changed during stop inspection".into());
                    }
                    if current_pid.is_none()
                        && runner.process_exited(
                            pid,
                            until
                                .saturating_duration_since(Instant::now())
                                .min(Duration::from_secs(10)),
                        )?
                    {
                        ctx.ensure_stopped()?;
                        runner.ensure_host_absent(dir)?;
                        if ctx.xml()?.as_deref() != Some(old_xml.as_str()) {
                            return Err("original task definition changed during inspection".into());
                        }
                        return Ok(true);
                    }
                    let remaining = until.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err("old process or task has not verifiably exited before the inspection deadline".into());
                    }
                    runner.wait_for_stop_poll(Duration::from_millis(200).min(remaining));
                }
            })();
            match inspection {
                Ok(true) => {}
                Ok(false) => {
                    // A stop that may have been delivered can still be processed after this probe
                    // (S9c final review P1): nothing was replaced, but never call it a clean abort.
                    return Err(format!(
                        "service stop failed: {error}; original service still answered and nothing was replaced, but the stop may still be pending; if 'goat2-host service status' then shows it stopped: {}",
                        recovery_commands(dir, &ctx.name, &old_xml, true)
                    ));
                }
                Err(inspect_error) => {
                    return Err(format!(
                        "service stop failed: {error}; stop outcome is uncertain: {inspect_error}. {}",
                        recovery_commands(dir, &ctx.name, &old_xml, true)
                    ));
                }
            }
        }
        Some(pid)
    } else {
        if report["server"]["running"] != false {
            return Err(
                "running host does not match the scheduled service; refusing update".into(),
            );
        }
        ctx.ensure_stopped()?;
        runner.ensure_host_absent(dir)?;
        None
    };
    let mut registered_xml: Option<String> = None;
    let result = (|| -> Result<Value, String> {
        if ctx.xml()?.as_deref() != Some(&old_xml) {
            return Err("service changed after stop; refusing replacement".into());
        }
        ctx.ensure_stopped()?;
        if runner.host_status(dir, ctx.remaining()?.min(Duration::from_secs(2)))["running"] != false
        {
            return Err("a host is running after service stop; refusing replacement".into());
        }
        runner.ensure_host_absent(dir)?;
        let xml = super::render_task(&new_spec, account)?;
        let temp = TempXml::create(dir, &super::task_xml_utf16(&xml))?;
        if ctx.xml()?.as_deref() != Some(&old_xml) {
            return Err("service changed before replacement".into());
        }
        ctx.ensure_stopped()?;
        runner.ensure_host_absent(dir)?;
        ctx.checked_output(
            "schtasks.exe",
            &[
                "/Create",
                "/TN",
                &ctx.name,
                "/XML",
                temp.path.to_str().ok_or("non-UTF-8 XML path")?,
                "/F",
            ],
        )?;
        ctx.spec = new_spec.clone();
        let registered = ctx.xml()?.ok_or("updated task disappeared")?;
        task::verify_xml_owned(&registered, &ctx.spec, account, sid)?;
        registered_xml = Some(registered);
        ctx.ensure_stopped()?;
        if runner.host_status(dir, ctx.remaining()?.min(Duration::from_secs(2)))["running"] != false
        {
            return Err("a host appeared before service start; refusing start".into());
        }
        runner.ensure_host_absent(dir)?;
        ctx.start()?;
        let report = ctx.verify_running(pid)?;
        if report["server"]["version"].as_str() != Some(version) {
            return Err(format!(
                "updated service reports unexpected version: {report}"
            ));
        }
        Ok(report)
    })();
    if let Err(ref error) = result {
        // The update lock remains held throughout recovery. An unknown task or host is
        // never stopped or overwritten, even if the new registration returned an error.
        ctx.deadline = Instant::now() + Duration::from_secs(180);
        let rollback = (|| -> Result<(), String> {
            let current = ctx.xml()?.ok_or("task disappeared; refusing rollback")?;
            if current == old_xml {
                ctx.spec = old_spec.clone();
            } else {
                ctx.spec = new_spec.clone();
                if registered_xml.as_deref() != Some(current.as_str()) {
                    return Err("task definition changed or registration outcome is unknown; refusing rollback".into());
                }
                task::verify_xml_owned(&current, &ctx.spec, account, sid)?;
            }
            if let Some(replacement_pid) = ctx.pid()? {
                if current == old_xml {
                    return Err("old task has a running instance; refusing rollback".into());
                }
                if ctx.xml()?.as_deref() != Some(current.as_str()) {
                    return Err("task changed before rollback stop".into());
                }
                ctx.stop_expected(Some(replacement_pid))?;
            }
            ctx.ensure_stopped()?;
            if runner.host_status(dir, ctx.remaining()?.min(Duration::from_secs(2)))["running"]
                != false
            {
                return Err("a host is running; refusing rollback".into());
            }
            runner.ensure_host_absent(dir)?;
            if current != old_xml {
                let old_temp = TempXml::create(dir, &super::task_xml_utf16(&old_xml))?;
                if ctx.xml()?.as_deref() != Some(current.as_str()) {
                    return Err("task changed before rollback registration".into());
                }
                ctx.ensure_stopped()?;
                runner.ensure_host_absent(dir)?;
                ctx.checked_output(
                    "schtasks.exe",
                    &[
                        "/Create",
                        "/TN",
                        &ctx.name,
                        "/XML",
                        old_temp.path.to_str().ok_or("non-UTF-8 XML path")?,
                        "/F",
                    ],
                )?;
            }
            ctx.spec = old_spec.clone();
            if ctx.xml()?.as_deref() != Some(old_xml.as_str()) {
                return Err("restored task definition differs from the original".into());
            }
            ctx.ensure_stopped()?;
            runner.ensure_host_absent(dir)?;
            if pid.is_some() {
                ctx.start()?;
                let restored = ctx.verify_running(pid)?;
                if restored["server"]["version"].as_str() != old_version.as_deref() {
                    return Err(format!(
                        "restored service reports unexpected version: {restored}"
                    ));
                }
            }
            Ok(())
        })();
        return Err(match rollback {
            Ok(()) if pid.is_some() => format!(
                "update failed: {error}; rolled back to {}",
                old_version.as_deref().unwrap()
            ),
            Ok(()) => format!(
                "update failed: {error}; rolled back to {old_installed_version}; service remains stopped"
            ),
            Err(e) => {
                format!(
                    "update failed: {error}; rollback refused or failed: {e}. {}",
                    recovery_commands(dir, &ctx.name, &old_xml, pid.is_some())
                )
            }
        });
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::RefCell, collections::VecDeque};

    #[derive(Default)]
    struct State {
        xml: Option<String>,
        pid: Option<u32>,
        pid_responses: VecDeque<Option<u32>>,
        calls: Vec<String>,
        host_pid: u32,
        last_pid: u32,
        version: String,
        fail_run: bool,
        run_failures: VecDeque<bool>,
        create_failures: VecDeque<bool>,
        new_version_override: Option<String>,
        refuse_stop: bool,
        stop_response_lost: bool,
        stopping_response: Option<Result<bool, String>>,
        exit_on_poll: bool,
        fail_inspection_after_stop: bool,
        stopped_once: bool,
        linger_pid_after_stop: bool,
        keep_pid: bool,
        scheduler_running: bool,
        loaded_exe: Option<PathBuf>,
        absence_results: VecDeque<Result<(), String>>,
        /// Replaces the scheduler state query's answer (exit code, stdout) when set.
        state_reply: Option<(Option<i32>, String)>,
        /// schtasks answers a missing task in Korean (code page 949), as DESKTOP-7ITA50E did.
        localized_not_found: bool,
        /// schtasks /Query fails for a task that exists (access denied).
        query_denied: bool,
    }
    #[derive(Default)]
    struct Fake(RefCell<State>);
    impl Runner for Fake {
        fn run(
            &self,
            program: &str,
            args: &[&str],
            _: Duration,
        ) -> Result<task::CommandOutput, String> {
            let mut state = self.0.borrow_mut();
            let verb = if program == "powershell.exe" {
                let script = base64::engine::general_purpose::STANDARD
                    .decode(args[3])
                    .unwrap();
                let units: Vec<u16> = script
                    .chunks_exact(2)
                    .map(|b| u16::from_le_bytes([b[0], b[1]]))
                    .collect();
                let script = String::from_utf16(&units).unwrap();
                if script.contains("'absent'") {
                    "exists"
                } else if script.contains(".GetTask(") {
                    "state"
                } else {
                    "pid"
                }
            } else {
                args[0]
            };
            // The state query replaced a schtasks /Query; keep its call name for the sequence checks.
            let call = match verb {
                "state" => "/Query",
                "exists" => "exists",
                other => other,
            };
            state.calls.push(call.to_owned());
            if verb == "exists" {
                let answer = if state.xml.is_some() {
                    "present"
                } else {
                    "absent"
                };
                return Ok(task::CommandOutput {
                    code: Some(0),
                    stdout: format!("{answer}\r\n").into_bytes(),
                    stderr: Vec::new(),
                });
            }
            if verb == "/Query" && args.contains(&"/XML") && state.query_denied {
                return Ok(task::CommandOutput {
                    code: Some(1),
                    stdout: Vec::new(),
                    stderr: b"ERROR: Access is denied.\r\r\n".to_vec(),
                });
            }
            if verb == "/Query"
                && args.contains(&"/XML")
                && state.xml.is_none()
                && state.localized_not_found
            {
                // "오류: 지정된 파일을 찾을 수 없습니다." in code page 949.
                return Ok(task::CommandOutput {
                    code: Some(1),
                    stdout: Vec::new(),
                    stderr: vec![
                        0xBF, 0xC0, 0xB7, 0xF9, 0x3A, 0x20, 0xC1, 0xF6, 0xC1, 0xA4, 0xB5, 0xC8,
                        0x20, 0xC6, 0xC4, 0xC0, 0xCF, 0xC0, 0xBB, 0x20, 0xC3, 0xA3, 0xC0, 0xBB,
                        0x20, 0xBC, 0xF6, 0x20, 0xBE, 0xF8, 0xBD, 0xC0, 0xB4, 0xCF, 0xB4, 0xD9,
                        0x2E, 0x0D, 0x0D, 0x0A,
                    ],
                });
            }
            if verb == "pid" && state.stopped_once && state.fail_inspection_after_stop {
                return Err("scripted inspection failure".into());
            }
            if verb == "state"
                && let Some((code, stdout)) = state.state_reply.clone()
            {
                return Ok(task::CommandOutput {
                    code,
                    stdout: stdout.into_bytes(),
                    stderr: Vec::new(),
                });
            }
            let text = match verb {
                "/Query" if args.contains(&"/XML") => match &state.xml {
                    Some(xml) => xml.clone(),
                    None => {
                        return Ok(task::CommandOutput {
                            code: Some(1),
                            stdout: Vec::new(),
                            stderr: b"ERROR: The system cannot find the file specified.\r\r\n"
                                .to_vec(),
                        });
                    }
                },
                "state" => format!(
                    "{} True\r\n",
                    if state.pid.is_some() || state.scheduler_running {
                        4
                    } else {
                        3
                    }
                ),
                "pid" => {
                    let pid = state.pid_responses.pop_front().unwrap_or(state.pid);
                    pid.map(|p| p.to_string()).unwrap_or_default()
                }
                "/Create" => {
                    if state.create_failures.pop_front().unwrap_or(false) {
                        return Err("scripted registration failure".into());
                    }
                    let index = args.iter().position(|a| *a == "/XML").unwrap();
                    let bytes = std::fs::read(args[index + 1]).unwrap();
                    state.xml = Some(task::decode_output(&bytes).unwrap());
                    String::new()
                }
                "/Run" => {
                    if state.fail_run || state.run_failures.pop_front().unwrap_or(false) {
                        return Err("scripted run failure".into());
                    }
                    let pid = if state.last_pid == 0 {
                        42
                    } else {
                        state.last_pid + 1
                    };
                    state.pid = Some(pid);
                    state.host_pid = pid;
                    state.last_pid = pid;
                    if let Some(xml) = &state.xml {
                        let exe = task::task_executable(xml).unwrap();
                        if let Some(version) = exe
                            .parent()
                            .and_then(Path::file_name)
                            .and_then(|v| v.to_str())
                        {
                            if version == "old" {
                                state.version = "old".into();
                            } else if version == "new" {
                                state.version = state
                                    .new_version_override
                                    .clone()
                                    .unwrap_or_else(|| "new".into());
                            }
                        }
                    }
                    String::new()
                }
                "/End" => {
                    state.pid = None;
                    String::new()
                }
                "/Delete" => {
                    state.xml = None;
                    String::new()
                }
                _ => return Err(format!("unexpected {program} {args:?}")),
            };
            Ok(task::CommandOutput {
                code: Some(0),
                // Successful schtasks mutations can print a localized OEM-code-page message.
                stdout: if matches!(verb, "/Create" | "/Run" | "/Delete") {
                    vec![0xbc, 0xba, 0xb0, 0xf8] // "success" in CP949
                } else {
                    text.into_bytes()
                },
                stderr: Vec::new(),
            })
        }
    }
    impl Manager for Fake {
        fn ensure_host_absent(&self, _: &Path) -> Result<(), String> {
            let mut state = self.0.borrow_mut();
            state.calls.push("probe-host".into());
            if let Some(result) = state.absence_results.pop_front() {
                return result;
            }
            if state.host_pid != 0 {
                return Err("host may be running".into());
            }
            Ok(())
        }
        fn host_status(&self, dir: &Path, _: Duration) -> Value {
            let state = self.0.borrow();
            json!({"running":state.host_pid != 0,"owner":"service","pid":state.host_pid,"dataDir":dir,"version":state.version})
        }
        fn stop_host(&self, _: &Path, pid: u32, _: Duration) -> Result<Value, String> {
            let mut state = self.0.borrow_mut();
            state.calls.push("graceful-stop".into());
            state.stopped_once = true;
            if state.refuse_stop {
                return Err("pid accepted the stop but has not exited before timeout".into());
            }
            if state.stop_response_lost {
                if !state.linger_pid_after_stop {
                    state.pid = None;
                }
                state.host_pid = 0;
                return Err("scripted lost stop response".into());
            }
            if !state.keep_pid {
                state.pid = None;
                state.host_pid = 0;
            }
            Ok(json!({"stopped": true, "pid": pid}))
        }
        fn host_stopping(&self, _: &Path, _: u32, _: Duration) -> Result<bool, String> {
            let mut state = self.0.borrow_mut();
            state.calls.push("stopping".into());
            state.stopping_response.clone().unwrap_or_else(|| {
                if state.stop_response_lost {
                    Err("scripted no response".into())
                } else {
                    Ok(false)
                }
            })
        }
        fn process_exited(&self, pid: u32, _: Duration) -> Result<bool, String> {
            let state = self.0.borrow();
            Ok(state.pid != Some(pid) && state.host_pid != pid)
        }
        fn wait_for_stop_poll(&self, _: Duration) {
            let mut state = self.0.borrow_mut();
            state.calls.push("wait".into());
            if state.exit_on_poll {
                state.pid = None;
                state.host_pid = 0;
            }
        }
        fn process_executable(&self, _: u32, _: Duration) -> Result<PathBuf, String> {
            let state = self.0.borrow();
            match &state.loaded_exe {
                Some(path) => Ok(path.clone()),
                None => task::task_executable(state.xml.as_ref().unwrap()),
            }
        }
        fn stop_timeout(&self) -> Duration {
            if self.0.borrow().keep_pid || self.0.borrow().linger_pid_after_stop {
                Duration::from_millis(20)
            } else {
                Duration::from_secs(5)
            }
        }
    }
    fn context<'a>(fake: &'a Fake, dir: &'a Path) -> Context<'a> {
        Context {
            runner: fake,
            dir,
            spec: Spec {
                exe: dir.join("goat2-host.exe"),
                data_dir: dir.into(),
                port: 0,
                path_env: "test".into(),
            },
            name: super::super::windows_task_name(dir),
            account: "S-1-5-21-123".into(),
            sid: "S-1-5-21-123".into(),
            deadline: Instant::now() + Duration::from_secs(20),
        }
    }
    fn temp() -> tempfile::TempDir {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/service-test-fixtures");
        std::fs::create_dir_all(&root).unwrap();
        tempfile::tempdir_in(root).unwrap()
    }
    fn install() -> ServiceCommand {
        ServiceCommand::Install {
            no_start: false,
            allow_dev_binary: true,
        }
    }
    fn mutations(fake: &Fake) -> Vec<String> {
        fake.0
            .borrow()
            .calls
            .iter()
            .filter(|v| matches!(v.as_str(), "/Create" | "/Run" | "/End" | "/Delete"))
            .cloned()
            .collect()
    }
    #[test]
    fn foreign_tasks_never_mutate() {
        let tmp = temp();
        let fake = Fake::default();
        let ctx = context(&fake, tmp.path());
        let xml = super::super::render_task(&ctx.spec, &ctx.account).unwrap();
        for bad in [
            xml.replace("goat2-host.exe", "foreign.exe"),
            xml.replace("--wait", "--bad"),
        ] {
            fake.0.borrow_mut().xml = Some(bad);
            for command in [
                install(),
                ServiceCommand::Restart,
                ServiceCommand::Uninstall,
            ] {
                assert!(ctx.execute(command).is_err());
            }
            assert!(mutations(&fake).is_empty());
        }
    }
    #[test]
    fn missing_and_install_fresh_and_existing() {
        let tmp = temp();
        let fake = Fake::default();
        let ctx = context(&fake, tmp.path());
        assert_eq!(
            ctx.execute(ServiceCommand::Status).unwrap()["installed"],
            false
        );
        assert_eq!(ctx.execute(install()).unwrap()["running"], true);
        assert_eq!(ctx.execute(install()).unwrap()["running"], true);
        assert_eq!(mutations(&fake), ["/Create", "/Run", "/Create", "/Run"]);
    }
    #[test]
    fn a_failed_or_unknown_state_query_fails_closed_without_mutating() {
        let tmp = temp();
        let fake = Fake::default();
        let ctx = context(&fake, tmp.path());
        fake.0.borrow_mut().xml = Some(super::super::render_task(&ctx.spec, &ctx.account).unwrap());
        for (code, stdout) in [
            (Some(1), ""),
            (Some(0), "2 True\r\n"),
            (Some(0), ""),
            (Some(0), "4 True\r\n3 True\r\n"),
        ] {
            fake.0.borrow_mut().state_reply = Some((code, stdout.to_owned()));
            for command in [
                ServiceCommand::Status,
                ServiceCommand::Restart,
                ServiceCommand::Uninstall,
                install(),
            ] {
                assert!(
                    ctx.execute(command).is_err(),
                    "a state answer {code:?} {stdout:?} must fail the command"
                );
            }
            assert!(mutations(&fake).is_empty(), "{stdout:?}");
        }
    }
    #[test]
    fn install_no_start_does_not_run_task() {
        let tmp = temp();
        let fake = Fake::default();
        let ctx = context(&fake, tmp.path());
        let report = ctx
            .execute(ServiceCommand::Install {
                no_start: true,
                allow_dev_binary: true,
            })
            .unwrap();
        assert_eq!(report["installed"], true);
        assert_eq!(report["running"], false);
        assert_eq!(mutations(&fake), ["/Create"]);
    }
    /// DESKTOP-7ITA50E: with its hand-made task deleted, every install refused "cannot inspect
    /// scheduled task" because schtasks said "not found" in Korean. The COM API decides instead:
    /// absent installs, and a task that exists but cannot be read still refuses.
    #[test]
    fn a_localized_not_found_is_read_through_the_com_api() {
        let tmp = temp();
        let fake = Fake::default();
        fake.0.borrow_mut().localized_not_found = true;
        let ctx = context(&fake, tmp.path());
        let report = ctx
            .execute(ServiceCommand::Install {
                no_start: true,
                allow_dev_binary: true,
            })
            .unwrap();
        assert_eq!(report["installed"], true);
        assert_eq!(mutations(&fake), ["/Create"]);
        assert!(fake.0.borrow().calls.contains(&"exists".to_owned()));

        fake.0.borrow_mut().query_denied = true;
        let refused = ctx.execute(ServiceCommand::Uninstall).unwrap_err();
        assert!(
            refused.contains("cannot inspect scheduled task"),
            "{refused}"
        );
        assert_eq!(mutations(&fake), ["/Create"]);
    }
    #[test]
    fn mismatched_pid_is_not_running() {
        let tmp = temp();
        let fake = Fake::default();
        let ctx = context(&fake, tmp.path());
        fake.0.borrow_mut().xml = Some(super::super::render_task(&ctx.spec, &ctx.account).unwrap());
        {
            let mut state = fake.0.borrow_mut();
            state.pid = Some(42);
            state.host_pid = 99;
        }
        assert_eq!(
            ctx.execute(ServiceCommand::Status).unwrap()["running"],
            false
        );
    }
    #[test]
    fn restart_waits_for_old_pid_and_uninstall_keeps_data() {
        let tmp = temp();
        let fake = Fake::default();
        let ctx = context(&fake, tmp.path());
        ctx.execute(install()).unwrap();
        std::fs::write(tmp.path().join("keep"), "data").unwrap();
        fake.0
            .borrow_mut()
            .pid_responses
            .extend([Some(42), Some(42), None]);
        {
            let mut state = fake.0.borrow_mut();
            state.pid = Some(42);
        }
        assert_eq!(
            ctx.execute(ServiceCommand::Restart).unwrap()["running"],
            true
        );
        let calls = fake.0.borrow().calls.clone();
        let run = calls.iter().rposition(|v| v == "/Run").unwrap();
        let stop = calls.iter().position(|v| v == "graceful-stop").unwrap();
        assert!(stop < run);
        assert!(calls[stop + 1..run].iter().filter(|v| *v == "pid").count() >= 2);
        assert!(!calls.iter().any(|v| v == "/End"));
        ctx.execute(ServiceCommand::Uninstall).unwrap();
        assert!(!fake.0.borrow().calls.iter().any(|v| v == "/End"));
        assert_eq!(
            std::fs::read_to_string(tmp.path().join("keep")).unwrap(),
            "data"
        );
    }
    #[test]
    fn new_instance_before_restart_or_uninstall_is_not_mutated() {
        for command in [ServiceCommand::Restart, ServiceCommand::Uninstall] {
            let tmp = temp();
            let fake = Fake::default();
            let ctx = context(&fake, tmp.path());
            ctx.execute(install()).unwrap();
            let previous_calls = fake.0.borrow().calls.len();
            fake.0
                .borrow_mut()
                .pid_responses
                .extend([Some(42), None, Some(99)]);
            let err = ctx.execute(command).unwrap_err();
            assert!(err.contains("running instance"), "{err}");
            let state = fake.0.borrow();
            let subsequent = &state.calls[previous_calls..];
            assert!(subsequent.iter().any(|v| v == "graceful-stop"));
            assert!(
                !subsequent
                    .iter()
                    .any(|v| matches!(v.as_str(), "/End" | "/Run" | "/Delete"))
            );
        }
    }
    #[test]
    fn timeout_or_foreign_host_never_ends_task() {
        let tmp = temp();
        let fake = Fake::default();
        let ctx = context(&fake, tmp.path());
        ctx.execute(install()).unwrap();
        fake.0.borrow_mut().refuse_stop = true;
        assert!(ctx.execute(ServiceCommand::Restart).is_err());
        assert!(!mutations(&fake).contains(&"/End".to_owned()));
        fake.0.borrow_mut().host_pid = 99;
        assert!(ctx.execute(ServiceCommand::Uninstall).is_err());
        assert!(!mutations(&fake).contains(&"/End".to_owned()));
        assert!(!mutations(&fake).contains(&"/Delete".to_owned()));
    }
    #[test]
    fn lingering_scheduler_pid_refuses_end() {
        let tmp = temp();
        let fake = Fake::default();
        let ctx = context(&fake, tmp.path());
        ctx.execute(install()).unwrap();
        fake.0.borrow_mut().keep_pid = true;
        assert!(ctx.execute(ServiceCommand::Uninstall).is_err());
        assert!(!mutations(&fake).contains(&"/End".to_owned()));
        assert!(!mutations(&fake).contains(&"/Delete".to_owned()));
    }

    fn update_fixture(tmp: &Path, fake: &Fake) -> (PathBuf, PathBuf, PathBuf) {
        let prefix = tmp.join("prefix");
        let old = prefix.join("versions/old/goat2-host.exe");
        let new = prefix.join("versions/new/goat2-host.exe");
        for path in [&old, &new] {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"binary").unwrap();
        }
        let old = std::fs::canonicalize(old).unwrap();
        let new = std::fs::canonicalize(new).unwrap();
        let mut ctx = context(fake, tmp);
        ctx.spec.exe = old.clone();
        let mut state = fake.0.borrow_mut();
        state.xml = Some(super::super::render_task(&ctx.spec, &ctx.account).unwrap());
        state.pid = Some(42);
        state.host_pid = 42;
        state.last_pid = 42;
        state.version = "old".into();
        (prefix, old, new)
    }

    /// The old task's command may be the verbatim canonical path (written by older builds) or the
    /// plain one (written by this build, the installer or a person, as on DESKTOP-7ITA50E, whose
    /// every update failed "installed executable path is not canonical"): both update, and the new
    /// task gets the plain path.
    #[test]
    fn update_replaces_only_owned_task_and_verifies_new_pid_and_version() {
        for plain_old_command in [false, true] {
            update_replaces_owned_task(plain_old_command);
        }
    }

    fn update_replaces_owned_task(plain_old_command: bool) {
        let tmp = temp();
        let fake = Fake::default();
        let (prefix, old, new) = update_fixture(tmp.path(), &fake);
        if plain_old_command {
            let mut ctx = context(&fake, tmp.path());
            ctx.spec.exe = task::plain_windows_path(&old);
            let xml = super::super::render_task(&ctx.spec, &ctx.account).unwrap();
            fake.0.borrow_mut().xml = Some(xml);
        }
        let report = update_with(
            &fake,
            tmp.path(),
            &prefix,
            &new,
            "new",
            "S-1-5-21-123",
            "S-1-5-21-123",
        )
        .unwrap();
        assert_eq!(report["mainPid"], 43);
        assert_eq!(report["server"]["version"], "new");
        let state = fake.0.borrow();
        assert_eq!(
            task::task_executable(state.xml.as_ref().unwrap()).unwrap(),
            task::plain_windows_path(&new)
        );
        let stop = state
            .calls
            .iter()
            .position(|v| v == "graceful-stop")
            .unwrap();
        let create = state.calls.iter().position(|v| v == "/Create").unwrap();
        let run = state.calls.iter().position(|v| v == "/Run").unwrap();
        assert!(stop < create && create < run);
        assert!(!state.calls.iter().any(|v| v == "/End"));
    }

    #[test]
    fn update_inspects_a_lost_stop_response_before_replacing() {
        let tmp = temp();
        let fake = Fake::default();
        let (prefix, _, new) = update_fixture(tmp.path(), &fake);
        fake.0.borrow_mut().stop_response_lost = true;
        let report = update_with(
            &fake,
            tmp.path(),
            &prefix,
            &new,
            "new",
            "S-1-5-21-123",
            "S-1-5-21-123",
        )
        .unwrap();
        assert_eq!(report["server"]["version"], "new");
        assert_eq!(report["mainPid"], 43);
        assert_eq!(mutations(&fake), ["/Create", "/Run"]);
    }

    #[test]
    fn update_reports_uncertain_stop_when_inspection_fails_or_pid_lingers() {
        for inspection_failure in [true, false] {
            let tmp = temp();
            let fake = Fake::default();
            let (prefix, _, new) = update_fixture(tmp.path(), &fake);
            let original = fake.0.borrow().xml.clone();
            {
                let mut state = fake.0.borrow_mut();
                state.stop_response_lost = true;
                state.fail_inspection_after_stop = inspection_failure;
                state.linger_pid_after_stop = !inspection_failure;
            }
            let err = update_with(
                &fake,
                tmp.path(),
                &prefix,
                &new,
                "new",
                "S-1-5-21-123",
                "S-1-5-21-123",
            )
            .unwrap_err();
            assert!(
                err.contains("stop outcome is uncertain")
                    && err.contains("goat2-host service status --data-dir '")
                    && err.contains("schtasks.exe /Query /TN '")
                    && err.contains("FromBase64String")
                    && err.contains("schtasks.exe /Create")
                    && err.contains("schtasks.exe /Run"),
                "{err}"
            );
            assert_eq!(fake.0.borrow().xml, original);
            assert!(mutations(&fake).is_empty());
        }
    }

    #[test]
    fn recovery_commands_quote_powershell_arguments() {
        let commands = recovery_commands(
            Path::new("C:\\Users\\O'Brien\\goat data"),
            "task's name",
            "xml",
            true,
        );
        assert!(
            commands
                .contains("goat2-host service status --data-dir 'C:\\Users\\O''Brien\\goat data'")
        );
        assert!(commands.contains("schtasks.exe /Query /TN 'task''s name' /V"));
        assert!(commands.contains("schtasks.exe /Run /TN 'task''s name'"));
    }

    #[test]
    fn update_aborts_when_old_service_remains_running_after_stop_error() {
        let tmp = temp();
        let fake = Fake::default();
        let (prefix, _, new) = update_fixture(tmp.path(), &fake);
        fake.0.borrow_mut().refuse_stop = true;
        let err = update_with(
            &fake,
            tmp.path(),
            &prefix,
            &new,
            "new",
            "S-1-5-21-123",
            "S-1-5-21-123",
        )
        .unwrap_err();
        assert!(
            err.contains("nothing was replaced, but the stop may still be pending")
                && err.contains("schtasks"),
            "{err}"
        );
        assert!(fake.0.borrow().calls.iter().any(|v| v == "stopping"));
        assert!(mutations(&fake).is_empty());
    }

    #[test]
    fn update_waits_for_a_stopping_host_even_while_health_answers() {
        let tmp = temp();
        let fake = Fake::default();
        let (prefix, _, new) = update_fixture(tmp.path(), &fake);
        {
            let mut state = fake.0.borrow_mut();
            state.refuse_stop = true;
            state.stopping_response = Some(Ok(true));
            state.exit_on_poll = true;
        }
        let report = update_with(
            &fake,
            tmp.path(),
            &prefix,
            &new,
            "new",
            "S-1-5-21-123",
            "S-1-5-21-123",
        )
        .unwrap();
        assert_eq!(report["server"]["version"], "new");
        assert!(fake.0.borrow().calls.iter().any(|v| v == "wait"));
        assert_eq!(mutations(&fake), ["/Create", "/Run"]);
    }

    #[test]
    fn update_waits_for_exit_when_stopping_probe_has_no_response() {
        let tmp = temp();
        let fake = Fake::default();
        let (prefix, _, new) = update_fixture(tmp.path(), &fake);
        {
            let mut state = fake.0.borrow_mut();
            state.refuse_stop = true;
            state.stopping_response = Some(Err("no response".into()));
            state.exit_on_poll = true;
        }
        let report = update_with(
            &fake,
            tmp.path(),
            &prefix,
            &new,
            "new",
            "S-1-5-21-123",
            "S-1-5-21-123",
        )
        .unwrap();
        assert_eq!(report["server"]["version"], "new");
        assert!(fake.0.borrow().calls.iter().any(|v| v == "wait"));
        assert_eq!(mutations(&fake), ["/Create", "/Run"]);
    }

    #[test]
    fn update_stopped_task_probes_and_starts_without_stopping_any_host() {
        let tmp = temp();
        let fake = Fake::default();
        let (prefix, _, new) = update_fixture(tmp.path(), &fake);
        {
            let mut state = fake.0.borrow_mut();
            state.pid = None;
            state.host_pid = 0;
        }
        let report = update_with(
            &fake,
            tmp.path(),
            &prefix,
            &new,
            "new",
            "S-1-5-21-123",
            "S-1-5-21-123",
        )
        .unwrap();
        assert_eq!(report["mainPid"], 43);
        assert_eq!(report["server"]["version"], "new");
        let state = fake.0.borrow();
        let create = state.calls.iter().position(|v| v == "/Create").unwrap();
        let run = state.calls.iter().position(|v| v == "/Run").unwrap();
        assert!(state.calls[..create].iter().any(|v| v == "probe-host"));
        assert!(
            state.calls[create + 1..run]
                .iter()
                .any(|v| v == "probe-host")
        );
        assert!(
            !state
                .calls
                .iter()
                .any(|v| v == "graceful-stop" || v == "/End")
        );
    }

    #[test]
    fn status_for_update_reports_only_verified_registered_executable() {
        let tmp = temp();
        let fake = Fake::default();
        let (prefix, old, new) = update_fixture(tmp.path(), &fake);
        let status = |fake: &Fake| {
            status_for_update_with(fake, tmp.path(), &prefix, "S-1-5-21-123", "S-1-5-21-123")
        };
        assert_eq!(status(&fake).unwrap()["registeredExe"], json!(old));
        fake.0.borrow_mut().loaded_exe = Some(new);
        assert!(
            status(&fake)
                .unwrap_err()
                .contains("does not match registration")
        );
        {
            let mut state = fake.0.borrow_mut();
            state.pid = None;
            state.host_pid = 0;
        }
        assert_eq!(status(&fake).unwrap()["registeredExe"], json!(old));
        fake.0.borrow_mut().xml = Some("<Task/>".into());
        assert!(status(&fake).is_err());
    }

    #[test]
    fn update_stopped_task_restores_exact_definition_after_start_failure() {
        let tmp = temp();
        let fake = Fake::default();
        let (prefix, _, new) = update_fixture(tmp.path(), &fake);
        let original = fake.0.borrow().xml.clone();
        {
            let mut state = fake.0.borrow_mut();
            state.pid = None;
            state.host_pid = 0;
            state.run_failures.push_back(true);
        }
        let err = update_with(
            &fake,
            tmp.path(),
            &prefix,
            &new,
            "new",
            "S-1-5-21-123",
            "S-1-5-21-123",
        )
        .unwrap_err();
        assert!(
            err.contains(
                "update failed: scripted run failure; rolled back to old; service remains stopped"
            ),
            "{err}"
        );
        let state = fake.0.borrow();
        assert_eq!(state.xml, original);
        assert_eq!(state.pid, None);
        assert_eq!(state.host_pid, 0);
        assert_eq!(state.calls.iter().filter(|v| *v == "/Run").count(), 1);
        assert_eq!(state.calls.iter().filter(|v| *v == "/Create").count(), 2);
    }

    #[test]
    fn update_stopped_task_reports_restore_failure_and_exact_recovery() {
        let tmp = temp();
        let fake = Fake::default();
        let (prefix, _, new) = update_fixture(tmp.path(), &fake);
        let original = fake.0.borrow().xml.clone().unwrap();
        {
            let mut state = fake.0.borrow_mut();
            state.pid = None;
            state.host_pid = 0;
            state.run_failures.push_back(true);
            state.create_failures.extend([false, true]);
        }
        let err = update_with(
            &fake,
            tmp.path(),
            &prefix,
            &new,
            "new",
            "S-1-5-21-123",
            "S-1-5-21-123",
        )
        .unwrap_err();
        let encoded = base64::engine::general_purpose::STANDARD
            .encode(super::super::task_xml_utf16(&original));
        let path = tmp
            .path()
            .join("goat2-recovery-task.xml")
            .to_string_lossy()
            .replace('\'', "''");
        let name = super::super::windows_task_name(tmp.path()).replace('\'', "''");
        assert!(err.contains("update failed: scripted run failure; rollback refused or failed: scripted registration failure"), "{err}");
        assert!(err.contains(&format!("[IO.File]::WriteAllBytes('{path}', [Convert]::FromBase64String('{encoded}'))\nschtasks.exe /Create /TN '{name}' /XML '{path}' /F")), "{err}");
        assert!(!err.contains("schtasks.exe /Run"));
    }

    #[test]
    fn update_stopped_task_refuses_ambiguous_or_foreign_state() {
        for scenario in 0..4 {
            let tmp = temp();
            let fake = Fake::default();
            let (prefix, _, new) = update_fixture(tmp.path(), &fake);
            {
                let mut state = fake.0.borrow_mut();
                state.pid = None;
                state.host_pid = 0;
                match scenario {
                    0 => state.host_pid = 99,
                    1 => state.scheduler_running = true,
                    2 => state
                        .absence_results
                        .push_back(Err("store lock held or host record unreadable".into())),
                    _ => state.pid_responses.extend([None, Some(99)]),
                }
            }
            assert!(
                update_with(
                    &fake,
                    tmp.path(),
                    &prefix,
                    &new,
                    "new",
                    "S-1-5-21-123",
                    "S-1-5-21-123"
                )
                .is_err()
            );
            let state = fake.0.borrow();
            assert!(
                !state
                    .calls
                    .iter()
                    .any(|v| matches!(v.as_str(), "graceful-stop" | "/Create" | "/Run" | "/End"))
            );
        }
    }

    #[test]
    fn update_stopped_task_refuses_start_and_rollback_if_host_appears() {
        let tmp = temp();
        let fake = Fake::default();
        let (prefix, _, new) = update_fixture(tmp.path(), &fake);
        {
            let mut state = fake.0.borrow_mut();
            state.pid = None;
            state.host_pid = 0;
            state.absence_results.extend([
                Ok(()),
                Ok(()),
                Ok(()),
                Err("store lock held".into()),
                Err("store lock held".into()),
            ]);
        }
        let err = update_with(
            &fake,
            tmp.path(),
            &prefix,
            &new,
            "new",
            "S-1-5-21-123",
            "S-1-5-21-123",
        )
        .unwrap_err();
        assert!(err.contains("rollback refused"), "{err}");
        let state = fake.0.borrow();
        assert_eq!(state.calls.iter().filter(|v| *v == "/Create").count(), 1);
        assert!(
            !state
                .calls
                .iter()
                .any(|v| matches!(v.as_str(), "graceful-stop" | "/Run" | "/End"))
        );
    }

    #[test]
    fn update_refuses_foreign_task_host_and_changed_pid_before_stop() {
        for scenario in 0..4 {
            let tmp = temp();
            let fake = Fake::default();
            let (prefix, _, new) = update_fixture(tmp.path(), &fake);
            {
                let mut state = fake.0.borrow_mut();
                match scenario {
                    0 => state.xml = Some(state.xml.as_ref().unwrap().replace("--wait", "--evil")),
                    1 => state.host_pid = 99,
                    2 => state.pid_responses.extend([Some(42), Some(99)]),
                    _ => {
                        state.xml = Some(
                            state
                                .xml
                                .as_ref()
                                .unwrap()
                                .replace("goat2-host.exe", "foreign.exe"),
                        )
                    }
                }
            }
            assert!(
                update_with(
                    &fake,
                    tmp.path(),
                    &prefix,
                    &new,
                    "new",
                    "S-1-5-21-123",
                    "S-1-5-21-123"
                )
                .is_err()
            );
            let state = fake.0.borrow();
            assert!(
                !state
                    .calls
                    .iter()
                    .any(|v| matches!(v.as_str(), "graceful-stop" | "/Create" | "/Run" | "/End"))
            );
        }
    }

    #[test]
    fn update_restores_old_definition_after_failed_start_if_idle() {
        let tmp = temp();
        let fake = Fake::default();
        let (prefix, old, new) = update_fixture(tmp.path(), &fake);
        fake.0.borrow_mut().run_failures.extend([true, false]);
        let err = update_with(
            &fake,
            tmp.path(),
            &prefix,
            &new,
            "new",
            "S-1-5-21-123",
            "S-1-5-21-123",
        )
        .unwrap_err();
        assert!(err.contains("rolled back to old"), "{err}");
        let state = fake.0.borrow();
        assert_eq!(
            task::task_executable(state.xml.as_ref().unwrap()).unwrap(),
            old
        );
        assert_eq!(state.calls.iter().filter(|v| *v == "/Create").count(), 2);
    }

    #[test]
    fn update_wrong_version_stops_verified_replacement_and_restores_old() {
        let tmp = temp();
        let fake = Fake::default();
        let (prefix, _, new) = update_fixture(tmp.path(), &fake);
        fake.0.borrow_mut().new_version_override = Some("other".into());
        let err = update_with(
            &fake,
            tmp.path(),
            &prefix,
            &new,
            "new",
            "S-1-5-21-123",
            "S-1-5-21-123",
        )
        .unwrap_err();
        assert!(
            err.contains("unexpected version") && err.contains("rolled back to old"),
            "{err}"
        );
        let state = fake.0.borrow();
        assert_eq!(
            state.calls.iter().filter(|v| *v == "graceful-stop").count(),
            2
        );
        assert_eq!(
            task::task_executable(state.xml.as_ref().unwrap())
                .unwrap()
                .parent()
                .unwrap()
                .file_name()
                .unwrap(),
            "old"
        );
    }
    #[test]
    fn update_registration_failure_restarts_original_service() {
        let tmp = temp();
        let fake = Fake::default();
        let (prefix, _, new) = update_fixture(tmp.path(), &fake);
        let original = fake.0.borrow().xml.clone();
        fake.0.borrow_mut().create_failures.push_back(true);
        let err = update_with(
            &fake,
            tmp.path(),
            &prefix,
            &new,
            "new",
            "S-1-5-21-123",
            "S-1-5-21-123",
        )
        .unwrap_err();
        assert!(
            err.contains("scripted registration failure") && err.contains("rolled back to old"),
            "{err}"
        );
        let state = fake.0.borrow();
        assert_eq!(state.xml, original);
        assert_eq!(state.pid, Some(43));
        assert_eq!(state.version, "old");
    }

    #[test]
    fn update_reports_both_failures_and_recovery_commands() {
        let tmp = temp();
        let fake = Fake::default();
        let (prefix, _, new) = update_fixture(tmp.path(), &fake);
        fake.0.borrow_mut().run_failures.extend([true, true]);
        let err = update_with(
            &fake,
            tmp.path(),
            &prefix,
            &new,
            "new",
            "S-1-5-21-123",
            "S-1-5-21-123",
        )
        .unwrap_err();
        assert!(
            err.contains("update failed: scripted run failure")
                && err.contains("rollback refused or failed: scripted run failure"),
            "{err}"
        );
        assert!(
            err.contains("FromBase64String")
                && err.contains("schtasks.exe /Create")
                && err.contains("schtasks.exe /Run"),
            "{err}"
        );
        assert_eq!(
            fake.0
                .borrow()
                .calls
                .iter()
                .filter(|v| *v == "/Run")
                .count(),
            2
        );
    }
}
