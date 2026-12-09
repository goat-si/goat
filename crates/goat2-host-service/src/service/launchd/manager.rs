use super::{Job, agents_dir, parse_job, verify_loaded};
use crate::service::{
    self, Spec, stable_install,
    systemd::{self, ManagerRunner, ProcessRunner, RunError, ServiceCommand},
};
use serde_json::{Value, json};
use std::{
    io::{Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

struct Snapshot {
    file: std::fs::File,
    bytes: Vec<u8>,
    dev: u64,
    ino: u64,
    spec: Spec,
}
trait LaunchdRunner: ManagerRunner {
    fn service_stopping(&self, dir: &Path, pid: u32, timeout: Duration) -> Result<bool, String> {
        crate::host_process::service_stopping(dir, pid, timeout)
    }
    fn wait_for_exit(&self, pid: u32, timeout: Duration) -> Result<(), String> {
        let pid = i32::try_from(pid).map_err(|_| "invalid old service pid")?;
        let deadline = Instant::now() + timeout;
        loop {
            // SAFETY: signal 0 only checks process existence and never signals the process.
            if unsafe { libc::kill(pid, 0) } != 0 {
                let error = std::io::Error::last_os_error();
                if error.raw_os_error() == Some(libc::ESRCH) {
                    return Ok(());
                }
                return Err(format!("cannot verify old service pid exit: {error}"));
            }
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return Err("old service pid has not exited; stop remains uncertain".into());
            };
            std::thread::sleep(remaining.min(Duration::from_millis(100)));
        }
    }
}
impl LaunchdRunner for ProcessRunner {}
struct Context<'a> {
    runner: &'a dyn LaunchdRunner,
    dir: &'a Path,
    plist: PathBuf,
    label: String,
    domain: String,
    deadline: Instant,
    /// The macOS major version, read once (`sw_vers -productVersion`); None when unreadable.
    macos_major: std::cell::OnceCell<Option<u32>>,
}

/// Whether a plist's JSON (from plutil) is a service definition this host wrote, in any shipped
/// generation: the exact key sets and fixed values of the render, the argv and markers of
/// `spec`, any PATH, the allocator settings all or none, and a working directory that is the
/// account home (compared canonically, so a differently spelled HOME is the same folder).
fn owned_plist(value: &Value, spec: &Spec, label: &str) -> Result<(), String> {
    const KEYS: [&str; 11] = [
        "Label",
        "ProgramArguments",
        "EnvironmentVariables",
        "WorkingDirectory",
        "ProcessType",
        "RunAtLoad",
        "KeepAlive",
        "ThrottleInterval",
        "ExitTimeOut",
        "StandardOutPath",
        "StandardErrorPath",
    ];
    let foreign = || "foreign or changed plist; refusing change".to_owned();
    let plist = value.as_object().ok_or_else(foreign)?;
    if plist.len() != KEYS.len() || KEYS.iter().any(|key| !plist.contains_key(*key)) {
        return Err(foreign());
    }
    let mut argv = vec![spec.exe.to_str().ok_or_else(foreign)?.to_owned()];
    argv.extend(service::args(spec));
    let log = spec.data_dir.join("service.log");
    let log = log.to_str().ok_or_else(foreign)?;
    let fixed = [
        ("Label", json!(label)),
        ("ProgramArguments", json!(argv)),
        ("ProcessType", json!("Interactive")),
        ("RunAtLoad", json!(true)),
        ("KeepAlive", json!(true)),
        ("ThrottleInterval", json!(5)),
        ("ExitTimeOut", json!(90)),
        ("StandardOutPath", json!(log)),
        ("StandardErrorPath", json!(log)),
    ];
    if fixed.iter().any(|(key, expected)| plist[*key] != *expected) {
        return Err(foreign());
    }
    let env = plist["EnvironmentVariables"]
        .as_object()
        .ok_or_else(foreign)?;
    let malloc: Vec<&str> = service::env::HOST_MALLOC_ENV
        .iter()
        .map(|(key, _)| *key)
        .collect();
    let with_malloc = env.contains_key(service::env::HOST_MALLOC_MARKER);
    let mut expected = serde_json::Map::new();
    expected.insert("PATH".into(), json!(spec.path_env));
    expected.insert("GOAT2_HOST_OWNER".into(), json!("service"));
    expected.insert("GOAT2_SERVICE_UNIT".into(), json!(format!("{label}.plist")));
    if with_malloc {
        for (key, value) in service::env::HOST_MALLOC_ENV {
            expected.insert((*key).into(), json!(value));
        }
        expected.insert(
            service::env::HOST_MALLOC_MARKER.into(),
            json!(malloc.join(",")),
        );
    }
    if *env != expected {
        return Err(foreign());
    }
    let working = plist["WorkingDirectory"].as_str().ok_or_else(foreign)?;
    let home = service::home().ok_or("no HOME for launchd working directory")?;
    let same_home = Path::new(working) == home
        || std::fs::canonicalize(working)
            .ok()
            .is_some_and(|w| std::fs::canonicalize(&home).is_ok_and(|h| h == w));
    if !Path::new(working).is_absolute() || !same_home {
        return Err(foreign());
    }
    Ok(())
}
fn rename(from: &Path, to: &Path, flags: u32) -> Result<(), String> {
    let from = std::ffi::CString::new(from.as_os_str().as_bytes()).map_err(|_| "NUL in path")?;
    let to = std::ffi::CString::new(to.as_os_str().as_bytes()).map_err(|_| "NUL in path")?;
    // SAFETY: both C strings remain alive for the duration of renamex_np.
    if unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), flags) } == 0 {
        Ok(())
    } else {
        Err(format!(
            "safe plist rename: {}",
            std::io::Error::last_os_error()
        ))
    }
}
pub fn dispatch(command: ServiceCommand, dir: &Path) -> Result<Value, (i32, String)> {
    let exe = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map_err(|e| (1, e.to_string()))?;
    let home = service::home().ok_or((1, "no HOME".to_owned()))?;
    // SAFETY: geteuid has no arguments or memory effects.
    let uid = unsafe { libc::geteuid() };
    execute(
        &ProcessRunner,
        command,
        dir,
        &agents_dir(&home),
        &exe,
        &std::env::var("PATH").unwrap_or_default(),
        uid,
    )
    .map_err(|e| (1, e))
}
/// Update an already installed and running service within the managed prefix.
pub fn update(
    dir: &Path,
    prefix: &Path,
    exe: &Path,
    version: &str,
) -> Result<Value, (i32, String)> {
    update_planned(dir, prefix, exe, version, None)
}

fn managed_exe(
    prefix: &Path,
    exe: &Path,
    required_version: Option<&str>,
) -> Result<PathBuf, String> {
    let root = std::fs::canonicalize(prefix).map_err(|e| format!("canonicalize prefix: {e}"))?;
    let canonical =
        std::fs::canonicalize(exe).map_err(|e| format!("canonicalize executable: {e}"))?;
    let relative = canonical
        .strip_prefix(root.join("versions"))
        .map_err(|_| "executable is outside managed versions".to_owned())?;
    let parts: Vec<_> = relative.components().collect();
    let [
        std::path::Component::Normal(installed_version),
        std::path::Component::Normal(name),
    ] = parts.as_slice()
    else {
        return Err("executable is not in a managed version directory".into());
    };
    if *name != std::ffi::OsStr::new("goat2-host")
        || required_version.is_some_and(|v| *installed_version != std::ffi::OsStr::new(v))
    {
        return Err("executable name or version does not match managed installation".into());
    }
    if !std::fs::metadata(&canonical)
        .map_err(|e| e.to_string())?
        .is_file()
    {
        return Err("managed executable is not a file".into());
    }
    Ok(canonical)
}

#[cfg(test)]
fn update_with(
    runner: &dyn LaunchdRunner,
    dir: &Path,
    agent_dir: &Path,
    prefix: &Path,
    exe: &Path,
    version: &str,
    uid: u32,
) -> Result<Value, String> {
    update_checked(runner, dir, agent_dir, prefix, exe, version, uid, None)
}
/// [update], refused before any change unless the registration (read under the service lock)
/// still runs version `expected_old` (#4765: a remote activation planned against it).
pub fn update_expecting(
    dir: &Path,
    prefix: &Path,
    exe: &Path,
    version: &str,
    expected_old: &str,
) -> Result<Value, (i32, String)> {
    update_planned(dir, prefix, exe, version, Some(expected_old))
}
fn update_planned(
    dir: &Path,
    prefix: &Path,
    exe: &Path,
    version: &str,
    expected_old: Option<&str>,
) -> Result<Value, (i32, String)> {
    let home = service::home().ok_or((1, "no HOME".to_owned()))?;
    // SAFETY: geteuid has no arguments or memory effects.
    let uid = unsafe { libc::geteuid() };
    update_checked(
        &ProcessRunner,
        dir,
        &agents_dir(&home),
        prefix,
        exe,
        version,
        uid,
        expected_old,
    )
    .map_err(|e| (1, e))
}
mod context;
mod update;
use update::*;

#[cfg(test)]
mod tests;
