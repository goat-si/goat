//! Windows Task Scheduler lifecycle. Ownership is checked before every mutation.
//!
//! A managed install (`<prefix>\versions\<v>\goat2-host.exe`) registers the stable path
//! `<prefix>\current\<unit>\goat2-host.exe`, a junction to the active version folder
//! (windows_stable.rs), so an update repoints the junction and leaves the task alone (#4263). Every
//! build of one install recognizes the same task: its stable path, or a versioned path of that
//! install registered before it, which the next install or update moves to the stable path once.
use super::{
    Spec,
    systemd::ServiceCommand,
    task::{self, Runner},
    windows_stable::{self, Stable},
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
    /// Through Win32 (service/windows_process.rs, #4763): no PowerShell per poll.
    fn process_exited(&self, pid: u32, _timeout: Duration) -> Result<bool, String> {
        super::windows_process::exited(pid)
    }
    fn wait_for_stop_poll(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
    /// Through Win32 QueryFullProcessImageNameW (service/windows_process.rs, #4763): readable across
    /// an elevation boundary and in any console code page.
    fn process_executable(&self, pid: u32, _timeout: Duration) -> Result<PathBuf, String> {
        super::windows_process::executable(pid)
    }
    fn stop_timeout(&self) -> Duration {
        Duration::from_secs(120)
    }
    /// The folder the stable path's junction points at; None when there is none.
    fn junction_target(&self, link: &Path) -> Result<Option<PathBuf>, String> {
        windows_stable::read(link).map_err(|e| format!("stable path {}: {e}", link.display()))
    }
    /// Point the stable path's junction at a version folder (created when absent).
    fn point_junction(&self, link: &Path, target: &Path) -> Result<(), String> {
        if let Some(parent) = link.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        windows_stable::point(link, target).map_err(|e| {
            format!(
                "point the stable path {} at {}: {e}",
                link.display(),
                target.display()
            )
        })
    }
    /// Remove the stable path's junction (never the version folder it points at).
    fn remove_junction(&self, link: &Path) -> Result<(), String> {
        windows_stable::remove(link)
            .map_err(|e| format!("remove the stable path {}: {e}", link.display()))
    }
}
impl Manager for task::ProcessRunner {}

const FOREIGN: &str = "foreign or changed scheduled task; refusing change";

/// Whether a host status answer names `dir`: Windows paths ignore case, so a host started with
/// another spelling of the same folder is this service (#4763). Windows rules on every OS, so the
/// scripted tests exercise them.
fn same_dir(host: &Value, dir: &Path) -> bool {
    match (host["dataDir"].as_str(), dir.to_str()) {
        (Some(recorded), Some(dir)) => crate::windows_system::same_path_text(recorded, dir, true),
        _ => false,
    }
}

struct Context<'a> {
    runner: &'a dyn Manager,
    dir: &'a Path,
    /// What a task registered now starts: the stable path for a managed install, else `binary`.
    spec: Spec,
    /// The executable running this command.
    binary: PathBuf,
    /// The stable path of the managed install this command belongs to.
    stable: Option<Stable>,
    /// The version folder `binary` lives in, which install points the stable path at.
    source: Option<PathBuf>,
    name: String,
    account: String,
    sid: String,
    deadline: Instant,
}

/// What a failed install changed, for [Context::undo_install].
struct InstallChanges<'a> {
    /// The task definition before the install (None: there was no task).
    original: &'a Option<String>,
    /// Some when the install registered a new definition: that definition read back at once
    /// (None when it could not be read).
    created: &'a Option<Option<String>>,
    /// Where the stable path pointed before the install.
    link_before: &'a Option<PathBuf>,
    /// Where the install pointed the stable path, when it did.
    pointed_to: Option<&'a Path>,
    /// Whether the restart had begun (the original service was stopped).
    restarted: bool,
    /// Whether the original service ran and is to be started again.
    restart: bool,
}

pub(crate) struct TempXml {
    pub(crate) path: PathBuf,
}
impl TempXml {
    pub(crate) fn create(dir: &Path, bytes: &[u8]) -> Result<Self, String> {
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
pub(crate) fn encode_script(script: &str) -> String {
    let bytes: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// The task definition through the Task Scheduler COM API (#4763). schtasks /Query /XML writes the
/// definition through the console, in its OEM code page (949, 932, 936, 850 ...), so a non-ASCII
/// path in it could not be decoded; and schtasks prints "not found" in the console language. This
/// prints `absent` for file (0x80070002) or path (0x80070003) not found, else `xml:` and the
/// definition's UTF-16LE bytes in base64, which is ASCII in every code page. Any other failure throws
/// (a non-zero exit) and refuses.
pub(crate) fn task_xml_script(name: &str) -> String {
    format!(
        "$ErrorActionPreference='Stop'; $s=New-Object -ComObject Schedule.Service; $s.Connect(); try {{ $t=$s.GetFolder('\\').GetTask('{}') }} catch {{ $e=$_.Exception; while ($e.InnerException) {{ $e=$e.InnerException }}; if ($e.HResult -eq -2147024894 -or $e.HResult -eq -2147024893) {{ 'absent'; exit 0 }} else {{ throw }} }}; 'xml:' + [Convert]::ToBase64String([Text.Encoding]::Unicode.GetBytes($t.Xml))",
        name.replace('\'', "''")
    )
}

/// Dispatch a Windows user task request.
pub fn dispatch(command: ServiceCommand, dir: &Path) -> Result<Value, (i32, String)> {
    let runner = task::ProcessRunner;
    // The spelling the existing task was registered with, when `dir` is the same folder in
    // another case: its task name and junction come from that text (#4763).
    let adopted = super::windows_data_dir::adopt(&runner, dir).map_err(|e| (1, e))?;
    let dir = adopted.dir.as_path();
    // A new task gets the plain path a person reads in Task Scheduler; ownership checks accept a
    // task written either way (task::verify_xml_owned).
    let binary = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map(|exe| task::plain_windows_path(&exe))
        .map_err(|e| (1, e.to_string()))?;
    // A managed build registers its install's stable path; any other build (a dev build, the
    // desktop app's copy) registers itself.
    let (stable, source) = match windows_stable::managed_parts(&binary) {
        Some((prefix, version)) => (
            Some(Stable::for_unit(&prefix, &adopted.unit)),
            Some(version),
        ),
        None => (None, None),
    };
    let exe = stable
        .as_ref()
        .map_or_else(|| binary.clone(), |stable| stable.exe.clone());
    let (account, sid) = identity(&runner).map_err(|e| (1, e))?;
    let ctx = Context {
        runner: &runner,
        dir,
        name: adopted.name(),
        spec: Spec {
            exe,
            data_dir: dir.into(),
            port: 0,
            path_env: std::env::var("PATH").unwrap_or_default(),
        },
        binary,
        stable,
        source,
        account,
        sid,
        deadline: Instant::now() + Duration::from_secs(160),
    };
    ctx.execute(command).map_err(|e| (1, e))
}

/// What to do when Task Scheduler refuses to change a task this account may only read: a task an
/// administrator session registered gives the user read access only (DESKTOP-7ITA50E, 0x120089).
fn elevation_hint(binary: &Path, dir: &Path) -> String {
    format!(
        "if Task Scheduler refused because an administrator session registered the task, run & '{}' service install --data-dir '{}' once in an elevated PowerShell of this same account: it moves the task to the stable path, and later updates never change the task",
        binary.to_string_lossy().replace('\'', "''"),
        dir.to_string_lossy().replace('\'', "''")
    )
}

pub(crate) fn identity(runner: &dyn Runner) -> Result<(String, String), String> {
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

mod context;
mod update;
pub use update::status_for_update;
pub use update::update;
use update::*;

#[cfg(test)]
mod tests;
