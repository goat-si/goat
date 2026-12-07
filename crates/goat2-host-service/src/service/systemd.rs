//! Linux per-user service management. All manager invocations pass through `ManagerRunner`.
use super::{Spec, render_unit, render_unit_s4b, unit_base};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

// D-Bus arrays cannot be verified from `systemctl show`: systemd omits some empty
// arrays and prints others as `[unprintable]`. Check both type and value directly.
const EMPTY_ARRAY_PROPERTIES: &[(&str, &str)] = &[
    ("ExecStartPre", "a(sasbttttuii)"),
    ("ExecStartPost", "a(sasbttttuii)"),
    ("ExecCondition", "a(sasbttttuii)"),
    ("ExecReload", "a(sasbttttuii)"),
    ("ExecStop", "a(sasbttttuii)"),
    ("ExecStopPost", "a(sasbttttuii)"),
    ("ExecStartPreEx", "a(sasasttttuii)"),
    ("ExecStartPostEx", "a(sasasttttuii)"),
    ("ExecConditionEx", "a(sasasttttuii)"),
    ("ExecReloadEx", "a(sasasttttuii)"),
    ("ExecStopEx", "a(sasasttttuii)"),
    ("ExecStopPostEx", "a(sasasttttuii)"),
    ("SupplementaryGroups", "as"),
    ("RootImageOptions", "a(ss)"),
    ("EnvironmentFiles", "a(sb)"),
    ("PassEnvironment", "as"),
    ("UnsetEnvironment", "as"),
    ("ExecSearchPath", "as"),
    ("RootHash", "ay"),
    ("RootHashSignature", "ay"),
    ("ExtensionDirectories", "as"),
    ("ExtensionImages", "a(sba(ss))"),
    ("MountImages", "a(ssba(ss))"),
    ("BindPaths", "a(ssbt)"),
    ("BindReadOnlyPaths", "a(ssbt)"),
    ("TemporaryFileSystem", "a(ss)"),
    ("ReadWritePaths", "as"),
    ("InaccessiblePaths", "as"),
    ("ExecPaths", "as"),
    ("NoExecPaths", "as"),
];
const EMPTY_SCALAR_PROPERTIES: &[&str] = &[
    "User",
    "Group",
    "RootDirectory",
    "RootImage",
    "PIDFile",
    "RootHashPath",
    "RootHashSignaturePath",
    "RootVerity",
];
const FIXED_PROCESS_PROPERTIES: &[(&str, &str)] = &[
    ("Type", "simple"),
    ("KillMode", "mixed"),
    ("DynamicUser", "no"),
    ("RemainAfterExit", "no"),
    ("RootDirectoryStartOnly", "no"),
    ("OOMPolicy", "continue"),
    ("Restart", "always"),
    ("RestartUSec", "5s"),
    ("CPUWeight", "1000"),
    ("IOWeight", "1000"),
    ("MemoryLow", "1610612736"),
    ("ManagedOOMPreference", "avoid"),
    ("StandardOutput", "append"),
    ("StandardError", "append"),
    ("KillSignal", "15"),
    ("RestartKillSignal", "15"),
    ("FinalKillSignal", "9"),
    ("SendSIGKILL", "yes"),
    ("SendSIGHUP", "no"),
    ("PrivateMounts", "no"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceCommand {
    Install {
        no_start: bool,
        allow_dev_binary: bool,
    },
    Status,
    Restart,
    Uninstall,
}

pub fn parse_args(mut args: Vec<String>) -> Result<(ServiceCommand, PathBuf), String> {
    if args.is_empty() {
        return Err("service needs install, status, restart or uninstall".into());
    }
    let verb = args.remove(0);
    let mut dir = std::env::var_os("GOAT2_DATA_DIR").map(PathBuf::from);
    let (mut no_start, mut allow_dev) = (false, false);
    let mut it = args.into_iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--data-dir" => dir = Some(it.next().ok_or("--data-dir needs a value")?.into()),
            "--no-start" if verb == "install" => no_start = true,
            "--allow-dev-binary" if verb == "install" => allow_dev = true,
            _ => return Err(format!("unknown service argument {arg}")),
        }
    }
    let command = match verb.as_str() {
        "install" => ServiceCommand::Install {
            no_start,
            allow_dev_binary: allow_dev,
        },
        "status" => ServiceCommand::Status,
        "restart" => ServiceCommand::Restart,
        "uninstall" => ServiceCommand::Uninstall,
        _ => return Err(format!("unknown service command {verb}")),
    };
    let dir = dir
        .or_else(|| super::home().map(|h| h.join(".goat2")))
        .ok_or("no HOME for data directory")?;
    let dir = std::path::absolute(&dir).map_err(|e| format!("data dir: {e}"))?;
    Ok((command, dir))
}

#[derive(Debug)]
pub enum RunError {
    Timeout,
    Spawn(String),
    Failed(String),
}
#[derive(Debug)]
pub struct Output {
    pub stdout: String,
}
pub trait ManagerRunner {
    fn run(&self, program: &str, args: &[&str], timeout: Duration) -> Result<Output, RunError>;
    fn before_boundary(&self, _operation: &str, _unit: &Path) {}
    fn host_status(&self, dir: &Path, timeout: Duration) -> Value {
        crate::host_process::service_host(dir, timeout)
    }
    fn ensure_host_absent(&self, dir: &Path) -> Result<(), String> {
        crate::host_process::ensure_host_absent(dir)
    }
    fn stop_host(&self, dir: &Path, pid: u32, timeout: Duration) -> Result<Value, String> {
        crate::host_process::request_stop_expecting(dir, pid, timeout)
    }
    fn host_stopping(&self, dir: &Path, pid: u32, timeout: Duration) -> Result<bool, String> {
        crate::host_process::service_stopping(dir, pid, timeout)
    }
    /// Start time and executable of `pid`, read before it is stopped so a reused pid is told apart.
    fn pid_identity(&self, pid: u32) -> Option<String> {
        crate::host_process::process_identity(pid)
    }
    fn pid_gone(&self, pid: u32, identity: Option<&str>) -> bool {
        crate::host_process::process_gone_since(pid, identity) == Some(true)
    }
    fn wait_for_stop_poll(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
    fn verification_timeout(&self) -> Duration {
        Duration::from_secs(15)
    }
}

pub struct ProcessRunner;
impl ManagerRunner for ProcessRunner {
    fn run(&self, program: &str, args: &[&str], timeout: Duration) -> Result<Output, RunError> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| RunError::Spawn(e.to_string()))?;
        rt.block_on(async {
            let mut cmd = tokio::process::Command::new(program);
            use goat2_engine_api::spawn_guard::NoConsoleWindow;
            cmd.no_console_window();
            if MANAGER_PROGRAMS.contains(&program) {
                for (key, value) in user_manager_env() {
                    match value {
                        Some(value) => cmd.env(key, value),
                        None => cmd.env_remove(key),
                    };
                }
            }
            cmd.args(args)
                .kill_on_drop(true)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
            let child = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn())
                .map_err(|e| RunError::Spawn(e.to_string()))?;
            let output = tokio::time::timeout(timeout, child.wait_with_output())
                .await
                .map_err(|_| RunError::Timeout)?
                .map_err(|e| RunError::Spawn(e.to_string()))?;
            if !output.status.success() {
                // Redacted and bounded where the error is built (GOAT 1 #3262, P0-01.5).
                return Err(RunError::Failed(format!(
                    "{program} {}: {}",
                    args.join(" "),
                    crate::ssh::host_prepare::command_output_detail(
                        &String::from_utf8_lossy(&output.stderr),
                        None
                    )
                )));
            }
            Ok(Output {
                stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            })
        })
    }
}

struct Context<'a> {
    runner: &'a dyn ManagerRunner,
    deadline: Instant,
    dir: &'a Path,
    unit_path: PathBuf,
    unit: String,
    user: String,
}
impl Context<'_> {
    fn remaining(&self) -> Result<Duration, String> {
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| "service command timed out after 60 seconds".into())
    }
    fn run(&self, program: &str, args: &[&str]) -> Result<String, String> {
        let timeout = self.remaining()?.min(Duration::from_secs(10));
        self.runner
            .run(program, args, timeout)
            .map(|o| o.stdout)
            .map_err(|e| format!("{program} {}: {e:?}", args.join(" ")))
    }
    fn prerequisites(&self) -> Result<(), String> {
        self.run("systemctl", &["--user", "show-environment"])?;
        let linger = || self.linger();
        if linger().is_ok_and(|s| s.trim() == "yes") {
            return Ok(());
        }
        self.run(
            "loginctl",
            &["enable-linger", "--no-ask-password", &self.user],
        )
        .map_err(|e| {
            format!(
                "lingering is not enabled; run sudo loginctl enable-linger {}: {e}",
                self.user
            )
        })?;
        if !linger().is_ok_and(|s| s.trim() == "yes") {
            return Err(format!(
                "lingering is not enabled; run sudo loginctl enable-linger {}",
                self.user
            ));
        }
        Ok(())
    }
    /// One unit property, read without `--value` (see [property_value]).
    fn show(&self, key: &str) -> Result<String, String> {
        let raw = self.run("systemctl", &["--user", "show", "-p", key, &self.unit])?;
        property_value(&raw, key)
    }
    fn linger(&self) -> Result<String, String> {
        let raw = self.run("loginctl", &["show-user", &self.user, "-p", "Linger"])?;
        property_value(&raw, "Linger")
    }
    /// Refuse a systemd older than [MIN_SYSTEMD] before changing anything: the typed checks of the
    /// loaded job need `busctl --json` (systemd 240), and an older manager would fail midway.
    fn require_systemd(&self) -> Result<(), String> {
        let raw = self.run("systemctl", &["--version"])?;
        supported_systemd(&raw)
    }
    fn definition(&self) -> Result<bool, String> {
        let metadata = match std::fs::symlink_metadata(&self.unit_path) {
            Ok(m) => m,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(format!("{}: {e}", self.unit_path.display())),
        };
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err("service unit is not a regular file; refusing to change it".into());
        }
        let body = std::fs::read_to_string(&self.unit_path).map_err(|e| e.to_string())?;
        if !validate_definition(&body, self.dir) {
            return Err(format!(
                "{} is a foreign or unparsable service definition; refusing to change it",
                self.unit_path.display()
            ));
        }
        Ok(true)
    }
    fn no_dropins(&self) -> Result<(), String> {
        let drops = self.show("DropInPaths")?;
        if !drops.trim().is_empty() {
            return Err("service has systemd drop-ins; refusing to change it".into());
        }
        Ok(())
    }
    fn verify_fragment(&self) -> Result<(), String> {
        let fragment = self.show("FragmentPath")?;
        if Path::new(fragment.trim()) != self.unit_path {
            return Err(format!(
                "systemd has a different or missing loaded definition for {}; refusing change",
                self.unit
            ));
        }
        self.no_dropins()?;
        Ok(())
    }
    fn disk_body(&self) -> Result<String, String> {
        if !self.definition()? {
            return Err("service definition is missing".into());
        }
        std::fs::read_to_string(&self.unit_path).map_err(|e| e.to_string())
    }
    fn unchanged(&self, expected: &str) -> Result<(), String> {
        if self.disk_body()? != expected {
            return Err("service definition changed during command; refusing change".into());
        }
        Ok(())
    }
    fn verify_loaded(&self) -> Result<(), String> {
        let snapshot = snapshot_unit(&self.unit_path, self.dir)?;
        let body = &snapshot.body;
        // Prove the currently loaded job before a reload can replace its definition.
        let load = self.show("LoadState")?;
        let active = self.show("ActiveState")?;
        let fragment = self.show("FragmentPath")?;
        let absent = load.trim() == "not-found"
            && matches!(active.trim(), "inactive" | "dead")
            && fragment.trim().is_empty();
        if !absent {
            self.verify_fragment()?;
            self.verify_loaded_values(body)?;
        }
        self.unchanged(body)?;
        let reload = self.show("NeedDaemonReload")?;
        match reload.trim() {
            "yes" => {
                self.run("systemctl", &["--user", "daemon-reload"])?;
            }
            "no" => {}
            _ => return Err("cannot determine whether systemd needs a reload".into()),
        }
        self.unchanged(body)?;
        self.verify_fragment()?;
        self.verify_loaded_values(body)?;
        self.unchanged(body)
    }
    /// Compare the loaded job with the verified or rendered unit, including typed argv.
    fn verify_loaded_values(&self, body: &str) -> Result<(), String> {
        let data = self.dir.to_str().ok_or("data directory is not UTF-8")?;
        let loaded = self.show("ExecStart")?;
        if loaded.trim().is_empty() {
            return Err("systemd has no loaded ExecStart; refusing change".into());
        }
        // `systemctl show` flattens argv, so it cannot prove argument boundaries for paths
        // containing spaces. The typed D-Bus property is authoritative for the exact argv.
        let object = format!(
            "/org/freedesktop/systemd1/unit/{}",
            bus_unit_path(&self.unit)
        );
        let structured = self.run(
            "busctl",
            &[
                "--user",
                "--json=short",
                "get-property",
                "org.freedesktop.systemd1",
                &object,
                "org.freedesktop.systemd1.Service",
                "ExecStart",
            ],
        )?;
        let property: Value = serde_json::from_str(&structured)
            .map_err(|_| "cannot parse systemd ExecStart property")?;
        let entries = property["data"]
            .as_array()
            .ok_or("invalid systemd ExecStart property")?;
        let entry = entries
            .first()
            .and_then(Value::as_array)
            .filter(|_| entries.len() == 1)
            .ok_or("multiple or invalid systemd ExecStart entries")?;
        let exe = entry
            .first()
            .and_then(Value::as_str)
            .ok_or("systemd has no executable")?;
        if !Path::new(exe).is_absolute()
            || Path::new(exe).file_name().and_then(|s| s.to_str()) != Some("goat2-host")
        {
            return Err("systemd loaded a foreign ExecStart executable; refusing change".into());
        }
        let exec = body
            .lines()
            .find_map(|s| s.strip_prefix("ExecStart="))
            .ok_or("unit has no ExecStart")?;
        let (disk_exe, _) = unquote_first(exec).ok_or("invalid unit executable")?;
        if disk_exe != exe {
            return Err("systemd loaded a foreign ExecStart executable; refusing change".into());
        }
        let expected = json!([exe, "serve", "--wait", "--data-dir", data]);
        if property["type"] != "a(sasbttttuii)"
            || entry.get(1) != Some(&expected)
            || entry.get(2) != Some(&json!(false))
        {
            return Err(
                "systemd loaded a foreign ExecStart argument vector; refusing change".into(),
            );
        }
        // ExecStartEx exposes execution flags that the legacy ExecStart tuple omits.
        let start_ex = self.run(
            "busctl",
            &[
                "--user",
                "--json=short",
                "get-property",
                "org.freedesktop.systemd1",
                &object,
                "org.freedesktop.systemd1.Service",
                "ExecStartEx",
            ],
        )?;
        let start_ex: Value =
            serde_json::from_str(&start_ex).map_err(|_| "cannot parse systemd ExecStartEx")?;
        let extended = start_ex["data"]
            .as_array()
            .filter(|entries| entries.len() == 1)
            .and_then(|entries| entries[0].as_array())
            .ok_or("invalid systemd ExecStartEx")?;
        if start_ex["type"] != "a(sasasttttuii)"
            || extended.first().and_then(Value::as_str) != Some(exe)
            || extended.get(1) != Some(&expected)
            || extended.get(2) != Some(&json!([]))
        {
            return Err("systemd loaded foreign ExecStart execution flags; refusing change".into());
        }
        self.verify_process_properties()?;
        let env = self.run(
            "busctl",
            &[
                "--user",
                "--json=short",
                "get-property",
                "org.freedesktop.systemd1",
                &object,
                "org.freedesktop.systemd1.Service",
                "Environment",
            ],
        )?;
        let env: Value =
            serde_json::from_str(&env).map_err(|_| "cannot parse loaded systemd Environment")?;
        let words = env["data"]
            .as_array()
            .filter(|v| env["type"] == "as" && v.len() == 3)
            .ok_or("invalid loaded systemd Environment")?;
        let env_words: Vec<&str> = words
            .iter()
            .map(Value::as_str)
            .collect::<Option<_>>()
            .ok_or("invalid loaded systemd Environment")?;
        let expected_env: Vec<String> = body
            .lines()
            .filter_map(|line| line.strip_prefix("Environment="))
            .map(|value| {
                if value.starts_with('"') {
                    let (word, rest) = unquote_first(value).ok_or("invalid unit environment")?;
                    if !rest.is_empty() {
                        return Err("invalid unit environment");
                    }
                    Ok(word)
                } else {
                    Ok(value.to_owned())
                }
            })
            .collect::<Result<_, _>>()?;
        let mut expected_words: Vec<&str> = expected_env.iter().map(String::as_str).collect();
        let mut actual_words = env_words;
        expected_words.sort_unstable();
        actual_words.sort_unstable();
        if expected_words.len() != 3 || expected_words != actual_words {
            return Err("systemd loaded a foreign Environment; refusing change".into());
        }
        Ok(())
    }
    #[cfg(unix)]
    fn account_home(&self) -> Result<PathBuf, String> {
        // SAFETY: getuid has no preconditions.
        let uid = unsafe { libc::getuid() }.to_string();
        let entry = self.run("getent", &["passwd", &uid])?;
        let mut lines = entry.lines();
        let fields: Vec<_> = lines
            .next()
            .ok_or("cannot determine account home")?
            .split(':')
            .collect();
        if lines.next().is_some()
            || fields.len() != 7
            || fields[2] != uid
            || !Path::new(fields[5]).is_absolute()
        {
            return Err("cannot determine account home for loaded unit".into());
        }
        Ok(PathBuf::from(fields[5]))
    }
    #[cfg(not(unix))]
    fn account_home(&self) -> Result<PathBuf, String> {
        Err("account home unavailable".into())
    }
    /// Compares every entry in EMPTY_ARRAY_PROPERTIES, EMPTY_SCALAR_PROPERTIES and
    /// FIXED_PROCESS_PROPERTIES, plus WorkingDirectory against the account home. Loaded
    /// output modes must be append. Systemd 255 does not expose loaded append paths;
    /// configured paths are checked only through the exact locked on-disk unit body.
    fn verify_process_properties(&self) -> Result<(), String> {
        let home = self.account_home()?;
        let object = format!(
            "/org/freedesktop/systemd1/unit/{}",
            bus_unit_path(&self.unit)
        );
        for (key, expected_type) in EMPTY_ARRAY_PROPERTIES {
            let raw = self.run(
                "busctl",
                &[
                    "--user",
                    "--json=short",
                    "get-property",
                    "org.freedesktop.systemd1",
                    &object,
                    "org.freedesktop.systemd1.Service",
                    key,
                ],
            )?;
            let property: Value =
                serde_json::from_str(&raw).map_err(|_| format!("cannot parse loaded {key}"))?;
            if property["type"] != *expected_type || property["data"] != json!([]) {
                return Err(format!(
                    "systemd loaded unexpected or unavailable {key}; refusing change"
                ));
            }
        }
        let mut args = vec!["--user", "show", "--all"];
        for key in EMPTY_SCALAR_PROPERTIES {
            args.push("-p");
            args.push(key);
        }
        for (key, _) in FIXED_PROCESS_PROPERTIES {
            args.push("-p");
            args.push(key);
        }
        args.extend(["-p", "WorkingDirectory", &self.unit]);
        let raw = self.run("systemctl", &args)?;
        let mut props = std::collections::HashMap::new();
        for line in raw.lines() {
            let (key, value) = line
                .split_once('=')
                .ok_or("invalid loaded service property")?;
            if props.insert(key, value).is_some() {
                return Err("duplicate loaded service property".into());
            }
        }
        for key in EMPTY_SCALAR_PROPERTIES {
            if props.get(key).copied() != Some("") {
                return Err(format!(
                    "systemd loaded unexpected or unavailable {key}; refusing change"
                ));
            }
        }
        for (key, expected) in FIXED_PROCESS_PROPERTIES {
            if props.get(key).copied() != Some(*expected) {
                return Err(format!(
                    "systemd loaded unexpected or unavailable {key}; refusing change"
                ));
            }
        }
        if props.get("WorkingDirectory").copied() != home.to_str() {
            return Err("systemd loaded a foreign WorkingDirectory; refusing change".into());
        }
        Ok(())
    }
    fn mutate(&self, verb: &str) -> Result<(), String> {
        if !self.definition()? {
            return Err("service definition is missing; refusing manager change".into());
        }
        // An unrecognised owner cannot be assumed to belong to this job.
        let path = self.dir.join("host.json");
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if !meta.is_file() || meta.file_type().is_symlink() => {
                return Err("host.json is not a regular file; refusing manager change".into());
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(_) => return Err("host.json cannot be inspected; refusing manager change".into()),
        }
        match std::fs::read(&path) {
            Ok(bytes) => {
                let owner = serde_json::from_slice::<Value>(&bytes)
                    .ok()
                    .and_then(|v| v["owner"].as_str().map(str::to_owned));
                if !matches!(owner.as_deref(), Some("app" | "service"))
                    || crate::host_process::read_host_json(&path).is_none()
                {
                    return Err(
                        "host.json has an unknown owner or invalid record; refusing manager change"
                            .into(),
                    );
                }
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::NotFound
                    && std::fs::symlink_metadata(&path)
                        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound) => {}
            Err(_) => return Err("host.json cannot be read; refusing manager change".into()),
        }
        self.verify_loaded()?;
        self.run("systemctl", &["--user", verb, &self.unit])?;
        Ok(())
    }
    fn status_advisories(
        &self,
        installed: bool,
    ) -> Result<(bool, bool, &'static str, Vec<&'static str>), String> {
        let manager = self
            .run("systemctl", &["--user", "show-environment"])
            .is_ok();
        self.remaining()?;
        let enabled = installed
            && manager
            && self
                .run("systemctl", &["--user", "is-enabled", &self.unit])
                .is_ok_and(|v| v.trim() == "enabled");
        self.remaining()?;
        let linger = match self.linger() {
            Ok(v) if v.trim() == "yes" => "yes",
            Ok(v) if v.trim() == "no" => "no",
            _ => "unknown",
        };
        self.remaining()?;
        let mut problems = Vec::new();
        if !manager {
            problems.push("user-manager-unavailable");
        }
        if installed && manager && !enabled {
            problems.push("service-disabled");
        }
        match linger {
            "no" => problems.push("linger-disabled"),
            "unknown" => problems.push("linger-unavailable"),
            _ => {}
        }
        Ok((manager, enabled, linger, problems))
    }
    fn report_with(&self, host: Value) -> Result<Value, String> {
        let installed = self.definition()?;
        let (manager, enabled, linger, mut problems) = self.status_advisories(installed)?;
        if !installed {
            return Ok(
                json!({"installed":false,"running":false,"state":"not installed","enabled":enabled,"linger":linger,"problems":problems,"server":host}),
            );
        }
        if !manager {
            return Ok(
                json!({"installed":true,"running":false,"state":"manager unavailable","manager":"systemd","name":self.unit,"enabled":enabled,"linger":linger,"problems":problems,"server":host}),
            );
        }
        let output = self.run(
            "systemctl",
            &[
                "--user",
                "show",
                "-p",
                "ActiveState",
                "-p",
                "MainPID",
                &self.unit,
            ],
        )?;
        let active = output.lines().any(|l| l == "ActiveState=active");
        if !active {
            problems.push("service-stopped");
        }
        let pid = output
            .lines()
            .find_map(|l| l.strip_prefix("MainPID=")?.parse::<u64>().ok())
            .unwrap_or(0);
        let running = active
            && pid != 0
            && host["running"] == true
            && host["owner"] == "service"
            && host["pid"].as_u64() == Some(pid)
            && host["dataDir"].as_str() == self.dir.to_str();
        // Only expose a path from a complete owned definition, and for a running
        // job also prove that the manager loaded that exact definition.
        let registered_exe = snapshot_unit(&self.unit_path, self.dir)
            .ok()
            .and_then(|snapshot| {
                if (active || pid != 0)
                    && (self.verify_fragment().is_err()
                        || self.verify_loaded_values(&snapshot.body).is_err())
                {
                    return None;
                }
                if !displaced_matches(&self.unit_path, &snapshot, self.dir) {
                    return None;
                }
                let exec = snapshot
                    .body
                    .lines()
                    .find_map(|line| line.strip_prefix("ExecStart="))?;
                let (exe, _) = unquote_first(exec)?;
                Some(exe)
            });
        let state = if running {
            "running"
        } else if host["running"] == true {
            "held by another host"
        } else {
            "inactive"
        };
        Ok(
            json!({"installed":true,"running":running,"state":state,"manager":"systemd","name":self.unit,"mainPid":pid,"registeredExe":registered_exe,"enabled":enabled,"linger":linger,"problems":problems,"server":host}),
        )
    }
    fn report(&self) -> Result<Value, String> {
        let timeout = self.remaining()?.min(Duration::from_secs(2));
        self.report_with(self.runner.host_status(self.dir, timeout))
    }
    fn require_idle(&self, allow_activating: bool) -> Result<(), String> {
        let output = self.run(
            "systemctl",
            &[
                "--user",
                "show",
                "-p",
                "ActiveState",
                "-p",
                "MainPID",
                &self.unit,
            ],
        )?;
        let state = output
            .lines()
            .find_map(|line| line.strip_prefix("ActiveState="));
        let pid = output.lines().find_map(|line| {
            line.strip_prefix("MainPID=")
                .and_then(|v| v.parse::<u32>().ok())
        });
        let host = self
            .runner
            .host_status(self.dir, self.remaining()?.min(Duration::from_secs(2)));
        if !(matches!(state, Some("inactive" | "failed"))
            || (allow_activating && state == Some("activating")))
            || pid != Some(0)
            || host["running"] != false
        {
            return Err("service or host changed after stop; refusing change".into());
        }
        Ok(())
    }
}

// The only accepted grammar is our own complete rendered unit. This rejects overrides,
// multiple ExecStart directives, foreign commands and malformed quoted words.
fn unquote_first(s: &str) -> Option<(String, &str)> {
    let s = s.strip_prefix('"')?;
    let mut result = String::new();
    let mut chars = s.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some((result, &s[i + 1..])),
            '\\' => {
                let (_, next) = chars.next()?;
                if next != '\\' && next != '"' {
                    return None;
                }
                result.push(next);
            }
            '%' => {
                if chars.next()?.1 != '%' {
                    return None;
                }
                result.push('%');
            }
            _ => result.push(c),
        }
    }
    None
}
fn bus_unit_path(unit: &str) -> String {
    let mut out = String::new();
    for byte in unit.bytes() {
        if byte.is_ascii_alphanumeric() {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("_{byte:02x}"));
        }
    }
    out
}
fn validate_definition(body: &str, dir: &Path) -> bool {
    let Some(exec) = body.lines().find_map(|s| s.strip_prefix("ExecStart=")) else {
        return false;
    };
    let Some((exe, _)) = unquote_first(exec) else {
        return false;
    };
    let exe = PathBuf::from(exe);
    if !exe.is_absolute() || exe.file_name().and_then(|s| s.to_str()) != Some("goat2-host") {
        return false;
    }
    let Some(env) = body.lines().find_map(|s| s.strip_prefix("Environment=")) else {
        return false;
    };
    let Some((env, rest)) = unquote_first(env) else {
        return false;
    };
    if !rest.is_empty() {
        return false;
    }
    let Some(path_env) = env.strip_prefix("PATH=") else {
        return false;
    };
    let spec = Spec {
        exe,
        data_dir: dir.to_path_buf(),
        port: 0,
        path_env: path_env.to_owned(),
    };
    render_unit(&spec).is_ok_and(|expected| body == expected)
        || render_unit_s4b(&spec).is_ok_and(|expected| body == expected)
}
/// Oldest systemd the service supports: `busctl --json` arrived in 240 (Ubuntu 20.04 has 245,
/// Debian 10 has 241). Older managers (CentOS 7's 219, RHEL 8's 239) are refused up front.
const MIN_SYSTEMD: u32 = 240;

/// The programs that talk to the user's service manager; they get [user_manager_env].
const MANAGER_PROGRAMS: &[&str] = &["systemctl", "busctl", "loginctl", "systemd-run"];

/// `systemd 245 (245.4-4ubuntu3)` -> 245.
fn systemd_version(raw: &str) -> Option<u32> {
    raw.lines()
        .next()?
        .strip_prefix("systemd ")?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

/// `systemctl --version` output of a systemd this service supports (see [MIN_SYSTEMD]).
fn supported_systemd(raw: &str) -> Result<(), String> {
    match systemd_version(raw) {
        Some(version) if version >= MIN_SYSTEMD => Ok(()),
        Some(version) => Err(format!(
            "systemd {version} is too old: the goat2-host service needs systemd {MIN_SYSTEMD} or newer (Ubuntu 20.04, Debian 10 or later)"
        )),
        None => Err("cannot read the systemd version".into()),
    }
}

/// The value of `key` from `systemctl show -p KEY` or `loginctl show-user -p KEY` output.
/// `--value` is never passed: systemd before 230 (CentOS 7's 219) rejects it. Without it systemd
/// prints `KEY=value`, and like `--value` it prints nothing for an empty value it skips, so no
/// output is the empty value. Anything else (another key, two lines) is refused.
pub(crate) fn property_value(raw: &str, key: &str) -> Result<String, String> {
    let mut lines = raw.lines().filter(|line| !line.trim().is_empty());
    let Some(line) = lines.next() else {
        return Ok(String::new());
    };
    match (
        line.strip_prefix(key)
            .and_then(|rest| rest.strip_prefix('=')),
        lines.next(),
    ) {
        (Some(value), None) => Ok(value.to_owned()),
        _ => Err(format!("unexpected systemd output for {key}")),
    }
}

/// Changes to a manager command's environment: `Some` sets the variable, `None` removes it.
pub(crate) type ManagerEnv = Vec<(&'static str, Option<std::ffi::OsString>)>;

/// What a manager command needs to reach this user's systemd from an SSH, cron or headless shell
/// that has no login session variables. `XDG_RUNTIME_DIR` is `/run/user/<uid>` when unset or
/// not this user's (`su` keeps the caller's); `DBUS_SESSION_BUS_ADDRESS` is that folder's `bus`
/// socket when unset or when the folder was replaced. Only a folder this user owns that nobody
/// else can write to is used. An inherited value that is not this user's and has no safe
/// replacement is removed, so a command never reaches a stale or foreign bus.
pub(crate) fn user_manager_env() -> ManagerEnv {
    #[cfg(unix)]
    {
        // SAFETY: geteuid has no preconditions.
        let uid = unsafe { libc::geteuid() };
        user_manager_env_from(
            std::env::var_os("XDG_RUNTIME_DIR"),
            std::env::var_os("DBUS_SESSION_BUS_ADDRESS"),
            uid,
            &|dir| runtime_dir_owned(dir, uid),
            &|bus| {
                use std::os::unix::fs::FileTypeExt;
                std::fs::symlink_metadata(bus).is_ok_and(|m| m.file_type().is_socket())
            },
        )
    }
    #[cfg(not(unix))]
    Vec::new()
}

#[cfg(unix)]
fn runtime_dir_owned(dir: &Path, uid: u32) -> bool {
    use std::os::unix::fs::MetadataExt;
    std::fs::symlink_metadata(dir)
        .is_ok_and(|m| m.is_dir() && m.uid() == uid && m.mode() & 0o022 == 0)
}

#[cfg_attr(not(unix), allow(dead_code))]
fn user_manager_env_from(
    xdg: Option<std::ffi::OsString>,
    dbus: Option<std::ffi::OsString>,
    uid: u32,
    runtime_ok: &dyn Fn(&Path) -> bool,
    bus_ok: &dyn Fn(&Path) -> bool,
) -> ManagerEnv {
    let mut env = Vec::new();
    let had_xdg = xdg.as_ref().is_some_and(|v| !v.is_empty());
    let had_dbus = dbus.as_ref().is_some_and(|v| !v.is_empty());
    let given = xdg
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute() && runtime_ok(dir));
    let replaced = given.is_none();
    let runtime = match given {
        Some(dir) => Some(dir),
        None => {
            let dir = PathBuf::from(format!("/run/user/{uid}"));
            if runtime_ok(&dir) {
                env.push(("XDG_RUNTIME_DIR", Some(dir.clone().into_os_string())));
                Some(dir)
            } else {
                if had_xdg {
                    env.push(("XDG_RUNTIME_DIR", None));
                }
                None
            }
        }
    };
    if replaced || !had_dbus {
        match runtime.map(|dir| dir.join("bus")).filter(|bus| bus_ok(bus)) {
            Some(bus) => env.push((
                "DBUS_SESSION_BUS_ADDRESS",
                Some(format!("unix:path={}", bus.display()).into()),
            )),
            None if had_dbus => env.push(("DBUS_SESSION_BUS_ADDRESS", None)),
            None => {}
        }
    }
    env
}

/// The account this process runs as: its name and home from the password database. `USER` and
/// `HOME` are only a fallback (cron and `systemd-run` may not set them; `su` keeps the caller's).
struct Account {
    name: String,
    home: PathBuf,
}
fn service_account() -> Result<Account, String> {
    #[cfg(unix)]
    {
        // SAFETY: geteuid has no preconditions.
        if let Some(account) = account_of(unsafe { libc::geteuid() }) {
            return Ok(account);
        }
    }
    Ok(Account {
        name: std::env::var("USER")
            .map_err(|_| "cannot tell this account's name (USER is not set)")?,
        home: super::home().ok_or("no HOME")?,
    })
}
#[cfg(unix)]
fn account_of(uid: libc::uid_t) -> Option<Account> {
    let mut buf = vec![0 as libc::c_char; 16 * 1024];
    // SAFETY: a zeroed passwd is a valid out-parameter; getpwuid_r fills it with pointers into buf,
    // which outlives every read below.
    let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result = std::ptr::null_mut();
    let rc = unsafe { libc::getpwuid_r(uid, &mut pwd, buf.as_mut_ptr(), buf.len(), &mut result) };
    if rc != 0 || result.is_null() || pwd.pw_name.is_null() || pwd.pw_dir.is_null() {
        return None;
    }
    // SAFETY: both are NUL-terminated strings inside buf.
    let name = unsafe { std::ffi::CStr::from_ptr(pwd.pw_name) }
        .to_str()
        .ok()?
        .to_owned();
    let home = unsafe { std::ffi::CStr::from_ptr(pwd.pw_dir) };
    use std::os::unix::ffi::OsStrExt;
    let home = PathBuf::from(std::ffi::OsStr::from_bytes(home.to_bytes()));
    (!name.is_empty() && home.is_absolute()).then_some(Account { name, home })
}

/// The folder this user's systemd reads unit files from. The manager's search path is fixed by
/// its own environment when it started, which a shell's `XDG_CONFIG_HOME` need not match, so it
/// is asked (`UnitPath`, a typed array: paths may hold spaces). The shell's folder is used when
/// the manager searches it, else the manager's own config folder under the home. A manager that
/// does not answer at all leaves the folder unknown (`None`): the shell's environment does not
/// prove the one the manager started with. One that answers but cannot be asked for `UnitPath`
/// is an error, never "unavailable" (a running systemd 219 rejects `busctl --json`: it gets the
/// version refusal).
fn resolve_unit_dir(
    runner: &dyn ManagerRunner,
    shell_config: Option<std::ffi::OsString>,
    home: &Path,
) -> Result<Option<PathBuf>, String> {
    let default = home.join(".config/systemd/user");
    let candidate = shell_config
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .map_or_else(|| default.clone(), |dir| dir.join("systemd/user"));
    let timeout = Duration::from_secs(10);
    if runner
        .run("systemctl", &["--user", "show-environment"], timeout)
        .is_err()
    {
        return Ok(None);
    }
    let version = runner
        .run("systemctl", &["--version"], timeout)
        .map_err(|e| format!("systemctl --version: {e:?}"))?;
    supported_systemd(&version.stdout)?;
    let asked = runner.run(
        "busctl",
        &[
            "--user",
            "--json=short",
            "get-property",
            "org.freedesktop.systemd1",
            "/org/freedesktop/systemd1",
            "org.freedesktop.systemd1.Manager",
            "UnitPath",
        ],
        timeout,
    );
    match asked {
        Ok(out) => pick_unit_dir(&out.stdout, &candidate, home).map(Some),
        Err(e) => Err(format!(
            "the systemd user manager answers but its unit folder cannot be read: {e:?}"
        )),
    }
}

/// Status when the user manager cannot be reached: whether a unit is installed is unknown (its
/// folder is the manager's to say), and nothing it would run can be running.
fn manager_unavailable_report(dir: &Path) -> Value {
    json!({
        "installed": null,
        "running": false,
        "state": "manager unavailable",
        "manager": "systemd",
        "problems": ["user-manager-unavailable"],
        "server": ProcessRunner.host_status(dir, Duration::from_secs(2)),
    })
}
const MANAGER_UNREACHABLE: &str = "cannot reach the systemd user manager to find the folder it loads units from; log in once or run sudo loginctl enable-linger <user>, then try again";
fn pick_unit_dir(raw: &str, candidate: &Path, home: &Path) -> Result<PathBuf, String> {
    let property: Value =
        serde_json::from_str(raw).map_err(|_| "cannot parse the systemd UnitPath property")?;
    if property["type"] != "as" {
        return Err("invalid systemd UnitPath property".into());
    }
    let paths: Vec<PathBuf> = property["data"]
        .as_array()
        .ok_or("invalid systemd UnitPath property")?
        .iter()
        .map(|v| v.as_str().map(PathBuf::from))
        .collect::<Option<_>>()
        .ok_or("invalid systemd UnitPath property")?;
    if paths.iter().any(|p| p == candidate) {
        return Ok(candidate.to_path_buf());
    }
    paths
        .into_iter()
        .find(|p| p.starts_with(home) && p.ends_with("systemd/user"))
        .ok_or_else(|| {
            format!(
                "the systemd user manager does not read unit files from {}; refusing to install where it cannot load them",
                candidate.display()
            )
        })
}
pub(super) fn bad_binary(exe: &Path) -> bool {
    exe.starts_with("/tmp")
        || exe.starts_with("/var/tmp")
        || exe.starts_with(std::env::temp_dir())
        || exe.components().any(|c| c.as_os_str() == "target")
}
pub fn dispatch(command: ServiceCommand, dir: &Path, os: &str) -> Result<Value, (i32, String)> {
    if os != "linux" {
        return Err((2, "not supported on this OS yet".into()));
    }
    let exe = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map_err(|e| (1, e.to_string()))?;
    let account = service_account().map_err(|e| (1, e))?;
    let Some(unit_dir) = resolve_unit_dir(
        &ProcessRunner,
        std::env::var_os("XDG_CONFIG_HOME"),
        &account.home,
    )
    .map_err(|e| (1, e))?
    else {
        return match command {
            ServiceCommand::Status => Ok(manager_unavailable_report(dir)),
            _ => Err((1, MANAGER_UNREACHABLE.into())),
        };
    };
    execute(
        &ProcessRunner,
        command,
        dir,
        &unit_dir,
        &exe,
        &account.name,
        &std::env::var("PATH").unwrap_or_default(),
    )
    .map_err(|e| (1, e))
}

/// Update an installed systemd service whose old and new executables belong to this prefix.
pub fn update(
    dir: &Path,
    prefix: &Path,
    exe: &Path,
    version: &str,
) -> Result<Value, (i32, String)> {
    let account = service_account().map_err(|e| (1, e))?;
    let unit_dir = resolve_unit_dir(
        &ProcessRunner,
        std::env::var_os("XDG_CONFIG_HOME"),
        &account.home,
    )
    .map_err(|e| (1, e))?
    .ok_or((1, MANAGER_UNREACHABLE.to_owned()))?;
    update_with(
        &ProcessRunner,
        dir,
        &unit_dir,
        prefix,
        exe,
        version,
        &account.name,
    )
    .map_err(|e| (1, e))
}

fn managed_exe(prefix: &Path, exe: &Path, version: Option<&str>) -> Result<PathBuf, String> {
    let root = std::fs::canonicalize(prefix).map_err(|e| format!("canonicalize prefix: {e}"))?;
    let exe = std::fs::canonicalize(exe).map_err(|e| format!("canonicalize executable: {e}"))?;
    let relative = exe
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
    if *name != std::ffi::OsStr::new("goat2-host")
        || version.is_some_and(|v| *installed != std::ffi::OsStr::new(v))
        || !std::fs::metadata(&exe)
            .map_err(|e| e.to_string())?
            .is_file()
    {
        return Err("executable name or version does not match managed installation".into());
    }
    Ok(exe)
}

fn update_with(
    runner: &dyn ManagerRunner,
    dir: &Path,
    unit_dir: &Path,
    prefix: &Path,
    exe: &Path,
    version: &str,
    user: &str,
) -> Result<Value, String> {
    let new_exe = managed_exe(prefix, exe, Some(version))?;
    let mut ctx = Context {
        runner,
        deadline: Instant::now() + Duration::from_secs(180),
        dir,
        unit_path: unit_dir.join(format!("{}.service", unit_base(dir))),
        unit: format!("{}.service", unit_base(dir)),
        user: user.into(),
    };
    let _lock = lock_unit(
        &unit_dir.join(format!(".{}.goat2.lock", ctx.unit)),
        ctx.deadline,
    )?;
    let old = snapshot_unit(&ctx.unit_path, dir)?;
    ctx.require_systemd()?;
    let exec = old
        .body
        .lines()
        .find_map(|s| s.strip_prefix("ExecStart="))
        .ok_or("unit has no ExecStart")?;
    let (old_exe, _) = unquote_first(exec).ok_or("invalid unit executable")?;
    if managed_exe(prefix, Path::new(&old_exe), None)? != Path::new(&old_exe) {
        return Err("installed executable path is not canonical; refusing update".into());
    }
    let env = old
        .body
        .lines()
        .find_map(|s| s.strip_prefix("Environment="))
        .ok_or("unit has no PATH")?;
    let (env, _) = unquote_first(env).ok_or("invalid unit PATH")?;
    let path_env = env.strip_prefix("PATH=").ok_or("invalid unit PATH")?;
    let body = render_unit(&Spec {
        exe: new_exe,
        data_dir: dir.to_owned(),
        port: 0,
        path_env: path_env.into(),
    })?;

    // Do not reload a stale job before proving that it is ours.
    ctx.verify_fragment()?;
    ctx.verify_loaded_values(&old.body)?;
    ctx.unchanged(&old.body)?;
    let report = ctx.report()?;
    let pid = report["mainPid"]
        .as_u64()
        .and_then(|p| u32::try_from(p).ok())
        .filter(|p| *p != 0)
        .filter(|_| report["running"] == true);
    let old_version = report["server"]["version"]
        .as_str()
        .filter(|v| !v.is_empty())
        .unwrap_or("")
        .to_owned();
    if let Some(pid) = pid {
        if old_version.is_empty() {
            return Err("running service has no verifiable version; refusing update".into());
        }
        ctx.verify_fragment()?;
        ctx.verify_loaded_values(&old.body)?;
        ctx.unchanged(&old.body)?;
        let again = ctx.report()?;
        if again["running"] != true || again["mainPid"].as_u64() != Some(pid.into()) {
            return Err("service changed before update; refusing stop".into());
        }
        // Read before the stop: a pid the kernel hands to another process is not the old host.
        let identity = runner.pid_identity(pid);
        let stop = runner.stop_host(dir, pid, ctx.remaining()?);
        let confirmed = stop.as_ref().is_ok_and(|stopped| {
            stopped["stopped"] == true && stopped["pid"].as_u64() == Some(pid.into())
        });
        if !confirmed {
            // A stop may consume the update deadline. Reinspection still needs its own budget.
            ctx.deadline = Instant::now() + Duration::from_secs(180);
            let error = match stop {
                Err(error) => error,
                Ok(value) => {
                    format!("service stop did not confirm the expected pid exited: {value}")
                }
            };
            let inspection = (|| -> Result<bool, String> {
                ctx.verify_fragment()?;
                ctx.verify_loaded_values(&old.body)?;
                if !displaced_matches(&ctx.unit_path, &old, dir) {
                    return Err("unit identity changed".into());
                }
                if runner.host_stopping(dir, pid, ctx.remaining()?.min(Duration::from_secs(2)))
                    == Ok(false)
                    && ctx.report().is_ok_and(|report| {
                        report["running"] == true
                            && report["mainPid"].as_u64() == Some(pid.into())
                            && report["server"]["version"].as_str() == Some(&old_version)
                    })
                {
                    return Ok(true);
                }
                let until = Instant::now() + runner.verification_timeout().min(ctx.remaining()?);
                while !runner.pid_gone(pid, identity.as_deref()) {
                    let remaining = until.saturating_duration_since(Instant::now());
                    if remaining.is_zero() {
                        return Err(format!("old pid {pid} has not been proven to exit"));
                    }
                    runner.wait_for_stop_poll(remaining.min(Duration::from_millis(200)));
                }
                ctx.verify_fragment()?;
                ctx.verify_loaded_values(&old.body)?;
                if !displaced_matches(&ctx.unit_path, &old, dir) {
                    return Err("unit identity changed".into());
                }
                ctx.require_idle(true)?;
                runner.ensure_host_absent(dir)?;
                Ok(false)
            })();
            match inspection {
                Ok(true) => {
                    // A stop that may have been delivered can still be processed after this probe
                    // (S9c final review P1): nothing was replaced, but never call it a clean abort.
                    return Err(format!(
                        "stop failed: {error}; old service still answered unchanged and nothing was replaced, but the stop may still be pending; if 'goat2-host service status' then shows it stopped: {}",
                        recovery_commands(&ctx, &old.body, true)
                    ));
                }
                Ok(false) => {}
                Err(inspect_error) => {
                    return Err(format!(
                        "stop failed: {error}; service state uncertain: {inspect_error}; manual recovery after verifying no foreign host or unit is present: {}",
                        recovery_commands(&ctx, &old.body, true)
                    ));
                }
            }
        }
    }
    let old_label = if old_version.is_empty() {
        Path::new(&old_exe)
            .parent()
            .and_then(Path::file_name)
            .and_then(|v| v.to_str())
            .unwrap_or(&old_exe)
    } else {
        &old_version
    };
    let mut replace_attempted = false;
    let mut replacement: Option<UnitSnapshot> = None;
    let result = (|| -> Result<Value, String> {
        if pid.is_some() {
            ctx.verify_fragment()?;
            ctx.verify_loaded_values(&old.body)?;
            ctx.unchanged(&old.body)?;
            ctx.require_idle(true)?;
            runner.ensure_host_absent(dir)?;
            // Cancel systemd's automatic restart only after confirming no process is in the job.
            ctx.run("systemctl", &["--user", "stop", &ctx.unit])?;
        } else {
            // A failed health check is not evidence that the data directory has no live host.
            // Never stop the manager job on this path: it may have started in the meantime.
            ctx.require_idle(false)?;
            runner.ensure_host_absent(dir)?;
            ctx.verify_fragment()?;
            ctx.verify_loaded_values(&old.body)?;
        }
        ctx.unchanged(&old.body)?;
        ctx.require_idle(false)?;
        runner.ensure_host_absent(dir)?;
        let tmp = unit_dir.join(format!(
            ".{}.goat2-conflict-{}",
            ctx.unit,
            uuid::Uuid::new_v4().simple()
        ));
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o644);
        }
        let mut file = options.open(&tmp).map_err(|e| e.to_string())?;
        if let Err(e) = file.write_all(body.as_bytes()) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e.to_string());
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o644))
                .map_err(|e| e.to_string())?;
        }
        drop(file);
        let new_snapshot = snapshot_unit(&tmp, dir)?;
        replace_attempted = true;
        replace_unit(&ctx, &tmp, Some(&old))?;
        replacement = Some(new_snapshot);
        ctx.run("systemctl", &["--user", "daemon-reload"])?;
        ctx.require_idle(false)?;
        runner.ensure_host_absent(dir)?;
        ctx.mutate("start")?;
        let until = Instant::now() + runner.verification_timeout();
        loop {
            let report = ctx.report()?;
            if report["running"] == true
                && pid.is_none_or(|old_pid| report["mainPid"].as_u64() != Some(old_pid.into()))
            {
                if report["server"]["version"].as_str() != Some(version) {
                    return Err(format!(
                        "updated service reports unexpected version: {report}"
                    ));
                }
                return Ok(report);
            }
            if Instant::now() >= until {
                return Err(format!(
                    "updated service did not verify as running: {report}"
                ));
            }
            std::thread::sleep(Duration::from_millis(200).min(ctx.remaining()?));
        }
    })();
    match result {
        Err(update_error) if pid.is_some() || replacement.is_some() || replace_attempted => {
            // Retain the service lock while giving recovery a fresh deadline.
            ctx.deadline = Instant::now() + Duration::from_secs(180);
            let rollback = rollback_update(
                &ctx,
                &old,
                &body,
                replacement.as_ref(),
                replace_attempted,
                pid,
                &old_version,
            );
            match rollback {
                Ok(()) => Err(format!(
                    "update failed: {update_error}; rolled back to {}",
                    old_label
                )),
                Err(error) => Err(format!(
                    "update failed: {update_error}; rollback failed: {error}; manual recovery after verifying no foreign host or unit is present: {}",
                    recovery_commands(&ctx, &old.body, pid.is_some())
                )),
            }
        }
        result => result,
    }
}

fn shell_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

fn recovery_commands(ctx: &Context<'_>, old_body: &str, restart: bool) -> String {
    let unit = shell_quote(&ctx.unit);
    let path = shell_quote(&ctx.unit_path.to_string_lossy());
    let dir = shell_quote(&ctx.dir.to_string_lossy());
    let action = if restart {
        format!("goat2-host service restart --data-dir {dir}; ")
    } else {
        String::new()
    };
    format!(
        "systemctl --user status {unit}; goat2-host service status --data-dir {dir}; printf '%s' {} > {path}; systemctl --user daemon-reload; {action}goat2-host service status --data-dir {dir}",
        shell_quote(old_body)
    )
}

fn rollback_update(
    ctx: &Context<'_>,
    old: &UnitSnapshot,
    new_body: &str,
    replacement: Option<&UnitSnapshot>,
    replace_attempted: bool,
    old_pid: Option<u32>,
    old_version: &str,
) -> Result<(), String> {
    // An unsuccessful exchange can leave an uncertain entry; never replace it again.
    if replace_attempted && replacement.is_none() {
        return Err("unit replacement outcome is uncertain; refusing rollback".into());
    }
    let current = replacement.unwrap_or(old);
    if !displaced_matches(&ctx.unit_path, current, ctx.dir) {
        return Err("unit identity changed; refusing rollback".into());
    }
    ctx.verify_fragment()?;
    // A failed daemon-reload may leave either of our exact definitions loaded.
    if let Err(error) = ctx.verify_loaded_values(&old.body) {
        if replacement.is_none() {
            return Err(error);
        }
        ctx.verify_loaded_values(new_body)?;
    }
    let report = ctx.report()?;
    if report["running"] == true {
        let pid = report["mainPid"]
            .as_u64()
            .and_then(|p| u32::try_from(p).ok())
            .filter(|p| *p != 0)
            .ok_or("invalid running PID")?;
        ctx.verify_fragment()?;
        if let Err(error) = ctx.verify_loaded_values(&old.body) {
            if replacement.is_none() {
                return Err(error);
            }
            ctx.verify_loaded_values(new_body)?;
        }
        if !displaced_matches(&ctx.unit_path, current, ctx.dir) {
            return Err("unit identity changed; refusing stop".into());
        }
        let again = ctx.report()?;
        if again["running"] != true || again["mainPid"].as_u64() != Some(pid.into()) {
            return Err("host changed; refusing stop".into());
        }
        let stopped = ctx.runner.stop_host(ctx.dir, pid, ctx.remaining()?)?;
        if stopped["stopped"] != true || stopped["pid"].as_u64() != Some(pid.into()) {
            return Err("rollback stop did not confirm expected PID".into());
        }
        ctx.require_idle(true)?;
        ctx.runner.ensure_host_absent(ctx.dir)?;
        ctx.verify_fragment()?;
        if let Err(error) = ctx.verify_loaded_values(&old.body) {
            if replacement.is_none() {
                return Err(error);
            }
            ctx.verify_loaded_values(new_body)?;
        }
        if !displaced_matches(&ctx.unit_path, current, ctx.dir) {
            return Err("unit identity changed; refusing manager stop".into());
        }
        ctx.require_idle(true)?;
        ctx.runner.ensure_host_absent(ctx.dir)?;
        ctx.run("systemctl", &["--user", "stop", &ctx.unit])?;
    } else {
        ctx.require_idle(false)?;
        ctx.runner.ensure_host_absent(ctx.dir)?;
    }
    ctx.require_idle(false)?;
    ctx.runner.ensure_host_absent(ctx.dir)?;
    if !displaced_matches(&ctx.unit_path, current, ctx.dir) {
        return Err("unit identity changed; refusing restore".into());
    }
    if replacement.is_some() {
        let tmp = ctx
            .unit_path
            .parent()
            .ok_or("unit has no parent")?
            .join(format!(
                ".{}.goat2-conflict-{}",
                ctx.unit,
                uuid::Uuid::new_v4().simple()
            ));
        use std::io::Write;
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o644);
        }
        let mut file = options.open(&tmp).map_err(|e| e.to_string())?;
        file.write_all(old.body.as_bytes())
            .map_err(|e| e.to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(std::fs::Permissions::from_mode(0o644))
                .map_err(|e| e.to_string())?;
        }
        drop(file);
        replace_unit(ctx, &tmp, Some(current))?;
    }
    ctx.run("systemctl", &["--user", "daemon-reload"])?;
    ctx.require_idle(false)?;
    ctx.runner.ensure_host_absent(ctx.dir)?;
    if old_pid.is_none() {
        ctx.verify_fragment()?;
        ctx.verify_loaded_values(&old.body)?;
        ctx.unchanged(&old.body)?;
        ctx.require_idle(false)?;
        ctx.runner.ensure_host_absent(ctx.dir)?;
        return Ok(());
    }
    ctx.mutate("start")?;
    let until = Instant::now() + ctx.runner.verification_timeout();
    loop {
        let report = ctx.report()?;
        if report["running"] == true
            && report["mainPid"]
                .as_u64()
                .is_some_and(|pid| Some(pid) != old_pid.map(u64::from))
        {
            if report["server"]["version"].as_str() != Some(old_version) {
                return Err(format!(
                    "rollback service reports unexpected version: {report}"
                ));
            }
            return Ok(());
        }
        if Instant::now() >= until {
            return Err(format!(
                "rollback service did not verify as running: {report}"
            ));
        }
        std::thread::sleep(Duration::from_millis(200).min(ctx.remaining()?));
    }
}
use super::lock_unit;
#[cfg(target_os = "linux")]
fn atomic_rename(from: &Path, to: &Path, flags: u32) -> Result<(), String> {
    use std::os::unix::ffi::OsStrExt;
    let from =
        std::ffi::CString::new(from.as_os_str().as_bytes()).map_err(|_| "NUL in unit path")?;
    let to = std::ffi::CString::new(to.as_os_str().as_bytes()).map_err(|_| "NUL in unit path")?;
    // SAFETY: both pointers reference live NUL-terminated paths; renameat2 copies them.
    let rc = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            flags,
        )
    };
    if rc == 0 {
        return Ok(());
    }
    let e = std::io::Error::last_os_error();
    if matches!(
        e.raw_os_error(),
        Some(libc::ENOSYS | libc::EINVAL | libc::EOPNOTSUPP)
    ) {
        Err(format!(
            "filesystem does not support safe atomic service-unit rename: {e}"
        ))
    } else {
        Err(format!("atomic service-unit rename: {e}"))
    }
}

struct UnitSnapshot {
    body: String,
    #[cfg(unix)]
    _held: std::fs::File,
    // Identity is compared only by the Linux atomic replace/remove paths.
    #[cfg(target_os = "linux")]
    device: u64,
    #[cfg(target_os = "linux")]
    inode: u64,
}
#[cfg(unix)]
fn snapshot_unit(path: &Path, dir: &Path) -> Result<UnitSnapshot, String> {
    use std::io::Read;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|e| format!("open unit: {e}"))?;
    let meta = file.metadata().map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("unit is not a regular file".into());
    }
    let mut body = String::new();
    file.read_to_string(&mut body).map_err(|e| e.to_string())?;
    if !validate_definition(&body, dir) {
        return Err("foreign or unparsable unit".into());
    }
    Ok(UnitSnapshot {
        body,
        #[cfg(target_os = "linux")]
        device: std::os::unix::fs::MetadataExt::dev(&meta),
        #[cfg(target_os = "linux")]
        inode: std::os::unix::fs::MetadataExt::ino(&meta),
        _held: file,
    })
}
#[cfg(not(unix))]
fn snapshot_unit(_: &Path, _: &Path) -> Result<UnitSnapshot, String> {
    Err("safe unit verification is unsupported on this OS".into())
}

#[cfg(target_os = "linux")]
fn displaced_matches(path: &Path, original: &UnitSnapshot, dir: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.is_file() || meta.file_type().is_symlink() {
        return false;
    }
    snapshot_unit(path, dir).is_ok_and(|moved| {
        moved.device == original.device
            && moved.inode == original.inode
            && moved.body == original.body
    })
}

#[cfg(not(target_os = "linux"))]
fn displaced_matches(_: &Path, _: &UnitSnapshot, _: &Path) -> bool {
    false
}

#[cfg(target_os = "linux")]
fn replace_unit(
    ctx: &Context<'_>,
    tmp: &Path,
    original: Option<&UnitSnapshot>,
) -> Result<(), String> {
    ctx.runner.before_boundary(
        if original.is_some() {
            "replace"
        } else {
            "create"
        },
        &ctx.unit_path,
    );
    if let Some(original) = original {
        if let Err(e) = atomic_rename(tmp, &ctx.unit_path, libc::RENAME_EXCHANGE) {
            return Err(format!(
                "{e}; preserve {} and {}",
                ctx.unit_path.display(),
                tmp.display()
            ));
        }
        if !displaced_matches(tmp, original, ctx.dir) {
            // Simulate a competing editor at the former rollback boundary in tests.
            // Never exchange back: there is no atomic proof that the public entry is ours.
            ctx.runner
                .before_boundary("rollback_exchange", &ctx.unit_path);
            // Another editor may have replaced the public entry during rollback.
            // Retain both entries; never unlink an uncertain displaced file.
            return Err(format!(
                "service definition changed at replacement; refusing change; preserve {} and {}",
                ctx.unit_path.display(),
                tmp.display()
            ));
        }
        std::fs::remove_file(tmp).map_err(|e| format!("remove replaced unit: {e}"))?;
    } else {
        if let Err(e) = atomic_rename(tmp, &ctx.unit_path, libc::RENAME_NOREPLACE) {
            return Err(format!(
                "{e}; preserve {} and {}",
                ctx.unit_path.display(),
                tmp.display()
            ));
        }
    }
    Ok(())
}
#[cfg(not(target_os = "linux"))]
fn replace_unit(_: &Context<'_>, _: &Path, _: Option<&UnitSnapshot>) -> Result<(), String> {
    Err("safe atomic service-unit rename is unsupported on this OS".into())
}

#[cfg(target_os = "linux")]
fn remove_unit(ctx: &Context<'_>, original: &UnitSnapshot) -> Result<(), String> {
    let dir = ctx.unit_path.parent().ok_or("unit has no parent")?;
    let saved = dir.join(format!(
        ".goat2-remove-{}.tmp",
        uuid::Uuid::new_v4().simple()
    ));
    ctx.runner.before_boundary("remove", &ctx.unit_path);
    atomic_rename(&ctx.unit_path, &saved, libc::RENAME_NOREPLACE)?;
    if !displaced_matches(&saved, original, ctx.dir) {
        if let Err(e) = atomic_rename(&saved, &ctx.unit_path, libc::RENAME_NOREPLACE) {
            return Err(format!(
                "unit changed; rollback failed, preserve {}: {e}",
                saved.display()
            ));
        }
        return Err("service definition changed at removal; refusing change".into());
    }
    std::fs::remove_file(saved).map_err(|e| format!("remove unit: {e}"))
}
#[cfg(not(target_os = "linux"))]
fn remove_unit(_: &Context<'_>, _: &UnitSnapshot) -> Result<(), String> {
    Err("safe atomic service-unit rename is unsupported on this OS".into())
}

fn execute(
    runner: &dyn ManagerRunner,
    command: ServiceCommand,
    dir: &Path,
    unit_dir: &Path,
    exe: &Path,
    user: &str,
    path_env: &str,
) -> Result<Value, String> {
    let ctx = Context {
        runner,
        deadline: Instant::now() + Duration::from_secs(60),
        dir,
        unit_path: unit_dir.join(format!("{}.service", unit_base(dir))),
        unit: format!("{}.service", unit_base(dir)),
        user: user.into(),
    };
    std::fs::create_dir_all(unit_dir).map_err(|e| e.to_string())?;
    let _lock = lock_unit(
        &unit_dir.join(format!(".{}.goat2.lock", ctx.unit)),
        ctx.deadline,
    )?;
    if command != ServiceCommand::Status {
        // A foreign definition is refused before the manager is asked anything.
        ctx.definition()?;
        ctx.require_systemd()?;
    }
    match command {
        ServiceCommand::Status => ctx.report(),
        ServiceCommand::Install {
            no_start,
            allow_dev_binary,
        } => {
            if !allow_dev_binary && bad_binary(exe) {
                return Err("refusing binary under a temporary or cargo target directory; use --allow-dev-binary".into());
            }
            let spec = Spec {
                exe: exe.to_path_buf(),
                data_dir: dir.to_path_buf(),
                port: 0,
                path_env: path_env.into(),
            };
            let body = render_unit(&spec)?;
            if !validate_definition(&body, dir) {
                return Err("executable must be named goat2-host".into());
            }
            // Refuse foreign units before even enabling linger.
            let existing = ctx.definition()?;
            let original = if existing {
                Some(snapshot_unit(&ctx.unit_path, dir)?)
            } else {
                None
            };
            if existing {
                ctx.verify_loaded()?;
            } else {
                let load = ctx.show("LoadState")?;
                let active = ctx.show("ActiveState")?;
                let fragment = ctx.show("FragmentPath")?;
                let absent = load.trim() == "not-found"
                    && matches!(active.trim(), "inactive" | "dead")
                    && fragment.trim().is_empty();
                if !absent {
                    ctx.verify_fragment()?;
                    ctx.verify_loaded_values(&body)?;
                }
            }
            // Refuse an unexpectedly loaded unit from a different file.
            let fragment = ctx.show("FragmentPath")?;
            let fragment = fragment.trim();
            if !fragment.is_empty() && Path::new(fragment) != ctx.unit_path {
                return Err(format!(
                    "service name belongs to another definition {fragment}"
                ));
            }
            ctx.no_dropins()?;
            ctx.prerequisites()?;
            std::fs::create_dir_all(unit_dir).map_err(|e| e.to_string())?;
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
            if let Some(original) = &original {
                ctx.unchanged(&original.body)?;
            }
            let tmp = unit_dir.join(format!(
                ".{}.goat2-conflict-{}",
                ctx.unit,
                uuid::Uuid::new_v4().simple()
            ));
            use std::io::Write;
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o644);
            }
            let mut file = options.open(&tmp).map_err(|e| e.to_string())?;
            if let Err(e) = file.write_all(body.as_bytes()) {
                let _ = std::fs::remove_file(&tmp);
                return Err(e.to_string());
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if let Err(e) = file.set_permissions(std::fs::Permissions::from_mode(0o644)) {
                    drop(file);
                    let _ = std::fs::remove_file(&tmp);
                    return Err(e.to_string());
                }
            }
            drop(file);
            replace_unit(&ctx, &tmp, original.as_ref())?;
            ctx.run("systemctl", &["--user", "daemon-reload"])?;
            ctx.mutate("enable")?;
            if no_start {
                return ctx.report();
            }
            ctx.mutate("restart")?;
            verify_running(&ctx)
        }
        ServiceCommand::Restart => {
            ctx.definition()?
                .then_some(())
                .ok_or("service is not installed")?;
            ctx.verify_loaded()?;
            ctx.prerequisites()?;
            ctx.mutate("restart")?;
            verify_running(&ctx)
        }
        ServiceCommand::Uninstall => {
            if !ctx.definition()? {
                return Ok(json!({"installed": false, "running":false}));
            }
            let original = snapshot_unit(&ctx.unit_path, dir)?;
            ctx.verify_loaded()?;
            ctx.prerequisites()?;
            ctx.mutate("stop")?;
            ctx.mutate("disable")?;
            ctx.unchanged(&original.body)?;
            remove_unit(&ctx, &original)?;
            ctx.run("systemctl", &["--user", "daemon-reload"])?;
            Ok(json!({"installed":false,"running":false}))
        }
    }
}

fn verify_running(ctx: &Context<'_>) -> Result<Value, String> {
    let until = Instant::now() + ctx.runner.verification_timeout();
    loop {
        let report = ctx.report()?;
        if report["running"] == true {
            return Ok(report);
        }
        if Instant::now() >= until {
            return Err(format!("service did not verify as running: {report}"));
        }
        std::thread::sleep(Duration::from_millis(200).min(ctx.remaining()?));
    }
}

// The service is systemd-only and its unit replace/remove path uses Linux renameat2, so its tests run on
// Linux; other OSes refuse at dispatch (lane G: 8 of these failed on macOS at 7180351236c).
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// GOAT 1 #3262 (P0-01.5, review R1): a failed manager command's stderr is redacted and
    /// bounded where [RunError::Failed] is built.
    #[cfg(unix)]
    #[test]
    fn failed_command_error_is_redacted_and_bounded() {
        let token = "ghp_0123456789abcdefghijklmnopqrstuvwxyzAB";
        // The token is assembled by the child, so only its stderr holds it whole (the message
        // also names the command's arguments).
        let script = format!(
            "printf 'Authorization: Bearer %s%s\\n' ghp_ {} >&2; head -c 100000 /dev/zero | tr '\\0' x >&2; exit 3",
            &token[4..]
        );
        let err = ProcessRunner
            .run("sh", &["-c", &script], Duration::from_secs(30))
            .expect_err("command fails");
        let RunError::Failed(message) = err else {
            panic!("expected Failed, got {err:?}");
        };
        assert!(!message.contains(token), "stderr kept a token");
        assert!(
            message.len() <= 4096,
            "stderr kept unbounded: {} bytes",
            message.len()
        );
    }
    struct Fake {
        calls: Mutex<Vec<String>>,
        linger: bool,
        pid: u32,
        active: Mutex<bool>,
        fragment: Mutex<String>,
        dropins: Mutex<String>,
        loaded_exec: Mutex<Option<String>>,
        loaded_binary: Mutex<Option<String>>,
        manager_available: Mutex<bool>,
        loaded_argv: Mutex<Option<Value>>,
        host: Mutex<Option<Value>>,
        change_on_disable: Mutex<Option<String>>,
        loaded_without_file: Mutex<bool>,
        needs_reload: Mutex<bool>,
        enabled: Mutex<bool>,
        property_override: Mutex<Option<(String, String)>>,
        exec_flags: Mutex<Vec<String>>,
        rollback_action: Mutex<Option<String>>,
        boundary: Mutex<Option<(String, String)>>,
        systemd_version: Mutex<u32>,
    }
    impl ManagerRunner for Fake {
        fn run(&self, program: &str, args: &[&str], timeout: Duration) -> Result<Output, RunError> {
            assert!(timeout <= Duration::from_secs(10));
            self.calls
                .lock()
                .unwrap()
                .push(format!("{program} {}", args.join(" ")));
            // Like systemd before 230 (CentOS 7's 219): no --value.
            if args.contains(&"--value") {
                return Err(RunError::Failed(format!(
                    "{program}: unrecognized option '--value'"
                )));
            }
            if args == ["--version"] {
                let version = *self.systemd_version.lock().unwrap();
                return Ok(Output {
                    stdout: format!("systemd {version} ({version}.1-1)\n+PAM +AUDIT\n"),
                });
            }
            if args.contains(&"disable")
                && let Some(body) = self.change_on_disable.lock().unwrap().take()
            {
                std::fs::write(self.fragment.lock().unwrap().as_str(), body).unwrap();
            }
            if args.contains(&"show-environment") && !*self.manager_available.lock().unwrap() {
                return Err(RunError::Failed("manager unavailable".into()));
            }
            if args.contains(&"is-enabled") && !*self.enabled.lock().unwrap() {
                return Err(RunError::Failed("disabled".into()));
            }
            let stdout = if program == "systemd-analyze" {
                String::new()
            } else if program == "getent" {
                format!(
                    "user:x:{}:0::{}:/bin/sh",
                    args[1],
                    super::super::home().unwrap().display()
                )
            } else if args.contains(&"is-enabled") {
                "enabled".into()
            } else if args.contains(&"--all") {
                let mut props = std::collections::BTreeMap::new();
                for key in EMPTY_SCALAR_PROPERTIES {
                    props.insert((*key).to_owned(), String::new());
                }
                for (key, value) in FIXED_PROCESS_PROPERTIES {
                    props.insert((*key).to_owned(), (*value).to_owned());
                }
                props.insert(
                    "WorkingDirectory".into(),
                    super::super::home().unwrap().display().to_string(),
                );
                if let Some((key, value)) = self.property_override.lock().unwrap().clone()
                    && !EMPTY_ARRAY_PROPERTIES.iter().any(|(name, _)| *name == key)
                {
                    props.insert(key, value);
                }
                let requested: Vec<_> = args
                    .windows(2)
                    .filter_map(|pair| (pair[0] == "-p").then_some(pair[1]))
                    .collect();
                for (key, _) in EMPTY_ARRAY_PROPERTIES {
                    if requested.contains(key)
                        && !key.starts_with("Exec")
                        && *key != "EnvironmentFiles"
                    {
                        props.insert(
                            (*key).to_owned(),
                            if *key == "RootImageOptions" {
                                "[unprintable]".into()
                            } else {
                                String::new()
                            },
                        );
                    }
                }
                props
                    .into_iter()
                    .filter(|(k, _)| requested.contains(&k.as_str()))
                    .map(|(k, v)| format!("{k}={v}\n"))
                    .collect()
            } else if program == "busctl"
                && EMPTY_ARRAY_PROPERTIES
                    .iter()
                    .any(|(key, _)| Some(key) == args.last())
            {
                let property = *args.last().unwrap();
                let signature = EMPTY_ARRAY_PROPERTIES
                    .iter()
                    .find(|(key, _)| *key == property)
                    .unwrap()
                    .1;
                let override_value = self
                    .property_override
                    .lock()
                    .unwrap()
                    .clone()
                    .filter(|(key, _)| key == property)
                    .map(|(_, v)| v);
                match override_value.as_deref() {
                    Some("WRONG-TYPE") => json!({"type": "s", "data": ""}).to_string(),
                    Some(value) if !value.is_empty() => {
                        json!({"type":signature, "data":[value]}).to_string()
                    }
                    _ => json!({"type":signature, "data":[]}).to_string(),
                }
            } else if program == "busctl" && args.last() == Some(&"Environment") {
                let path = self.fragment.lock().unwrap().clone();
                let body = std::fs::read_to_string(&path).unwrap();
                let (env, _) = unquote_first(
                    body.lines()
                        .find_map(|l| l.strip_prefix("Environment="))
                        .unwrap(),
                )
                .unwrap();
                let unit = Path::new(&path).file_name().unwrap().to_string_lossy();
                match self.property_override.lock().unwrap().as_ref().filter(|(key, _)| key == "Environment").map(|(_, value)| value.as_str()) {
                    Some("WRONG-TYPE") => json!({"type":"s", "data":""}).to_string(),
                    Some(_) => json!({"type":"as", "data":[env, "GOAT2_HOST_OWNER=service", format!("GOAT2_SERVICE_UNIT={unit}"), "FOREIGN=1"]}).to_string(),
                    None => json!({"type":"as", "data":[env, "GOAT2_HOST_OWNER=service", format!("GOAT2_SERVICE_UNIT={unit}")]}).to_string(),
                }
            } else if program == "busctl" && *self.loaded_without_file.lock().unwrap() {
                let exe = self
                    .loaded_binary
                    .lock()
                    .unwrap()
                    .clone()
                    .unwrap_or_else(|| "/bin/foreign".into());
                let argv = self
                    .loaded_argv
                    .lock()
                    .unwrap()
                    .clone()
                    .unwrap_or_else(|| json!([exe]));
                json!({"type":"a(sasbttttuii)", "data": [[exe, argv, false, 0, 0, 0, 0, 0, 0, 0]]})
                    .to_string()
            } else if program == "busctl" {
                let body = std::fs::read_to_string(self.fragment.lock().unwrap().as_str()).unwrap();
                let (exe, _) = unquote_first(
                    body.lines()
                        .find_map(|l| l.strip_prefix("ExecStart="))
                        .unwrap(),
                )
                .unwrap();
                let dir = body
                    .lines()
                    .find_map(|l| l.strip_prefix("# goat2-host service: data-dir="))
                    .unwrap();
                let argv = self
                    .loaded_argv
                    .lock()
                    .unwrap()
                    .clone()
                    .unwrap_or_else(|| json!([exe, "serve", "--wait", "--data-dir", dir]));
                if let Some(other) = self.loaded_binary.lock().unwrap().clone() {
                    json!({"type":"a(sasbttttuii)", "data": [[other, [other, "serve", "--wait", "--data-dir", dir], false, 0, 0, 0, 0, 0, 0, 0]]}).to_string()
                } else if self.loaded_exec.lock().unwrap().is_some() {
                    json!({"type":"a(sasbttttuii)", "data": [["/bin/foreign", ["/bin/foreign"], false, 0, 0, 0, 0, 0, 0, 0]]}).to_string()
                } else if args.contains(&"ExecStartEx") {
                    json!({"type":"a(sasasttttuii)", "data": [[exe, argv, self.exec_flags.lock().unwrap().clone(), 0, 0, 0, 0, 0, 0, 0]]}).to_string()
                } else {
                    json!({"type":"a(sasbttttuii)", "data": [[exe, argv, false, 0, 0, 0, 0, 0, 0, 0]]}).to_string()
                }
            } else if args.contains(&"LoadState") {
                let path = self.fragment.lock().unwrap().clone();
                if *self.loaded_without_file.lock().unwrap()
                    || Path::new(&path).exists()
                    || path.starts_with("/elsewhere/")
                {
                    "loaded".into()
                } else {
                    "not-found".into()
                }
            } else if args.contains(&"ActiveState") && !args.contains(&"MainPID") {
                let path = self.fragment.lock().unwrap().clone();
                if *self.loaded_without_file.lock().unwrap() || Path::new(&path).exists() {
                    "active".into()
                } else {
                    "inactive".into()
                }
            } else if args.contains(&"NeedDaemonReload") {
                if *self.needs_reload.lock().unwrap() {
                    "yes".into()
                } else {
                    "no".into()
                }
            } else if args.contains(&"ExecStart") {
                if let Some(value) = self.loaded_exec.lock().unwrap().clone() {
                    value
                } else {
                    let body =
                        std::fs::read_to_string(self.fragment.lock().unwrap().as_str()).unwrap();
                    let (exe, _) = unquote_first(
                        body.lines()
                            .find_map(|l| l.strip_prefix("ExecStart="))
                            .unwrap(),
                    )
                    .unwrap();
                    let dir = body
                        .lines()
                        .find_map(|l| l.strip_prefix("# goat2-host service: data-dir="))
                        .unwrap();
                    format!(
                        "{{ path={exe} ; argv[]={exe} serve --wait --data-dir {dir} ; ignore_errors=no ; }}"
                    )
                }
            } else if args.contains(&"DropInPaths") {
                self.dropins.lock().unwrap().clone()
            } else if args.contains(&"FragmentPath") {
                let path = self.fragment.lock().unwrap().clone();
                if *self.loaded_without_file.lock().unwrap()
                    || Path::new(&path).exists()
                    || path.starts_with("/elsewhere/")
                {
                    path
                } else {
                    String::new()
                }
            } else if args.contains(&"Linger") {
                if self.linger {
                    "yes".into()
                } else {
                    "no".into()
                }
            } else if args.contains(&"ActiveState") {
                format!(
                    "ActiveState={}\nMainPID={}\n",
                    if *self.active.lock().unwrap() {
                        "active"
                    } else {
                        "inactive"
                    },
                    self.pid
                )
            } else {
                String::new()
            };
            // Without --value systemd prints KEY=value, and nothing for a value it skips as empty.
            let requested: Vec<_> = args
                .windows(2)
                .filter_map(|pair| (pair[0] == "-p").then_some(pair[1]))
                .collect();
            let stdout = if matches!(program, "systemctl" | "loginctl")
                && !args.contains(&"--all")
                && requested.len() == 1
                && !stdout.is_empty()
            {
                format!("{}={stdout}\n", requested[0])
            } else {
                stdout
            };
            Ok(Output { stdout })
        }
        fn before_boundary(&self, operation: &str, unit: &Path) {
            if operation == "rollback_exchange"
                && let Some(action) = self.rollback_action.lock().unwrap().take()
            {
                if action == "REMOVE" {
                    std::fs::remove_file(unit).unwrap();
                } else {
                    let replacement = unit.parent().unwrap().join("second-editor");
                    std::fs::write(&replacement, action).unwrap();
                    std::fs::rename(replacement, unit).unwrap();
                }
                return;
            }
            let mut hook = self.boundary.lock().unwrap();
            if hook.as_ref().is_some_and(|(op, _)| op == operation) {
                let (_, value) = hook.take().unwrap();
                if value == "IDENTICAL-SWAP" {
                    let body = std::fs::read(unit).unwrap();
                    let alternate = unit.parent().unwrap().join("identical-swap");
                    std::fs::write(&alternate, body).unwrap();
                    std::fs::rename(alternate, unit).unwrap();
                    return;
                }
                #[cfg(unix)]
                if value == "SYMLINK-SWAP" {
                    if std::fs::symlink_metadata(unit).is_ok() {
                        std::fs::remove_file(unit).unwrap();
                    }
                    std::os::unix::fs::symlink(unit.parent().unwrap().join("foreign-target"), unit)
                        .unwrap();
                    return;
                }
                std::fs::write(unit, value).unwrap();
            }
        }
        fn host_status(&self, dir: &Path, _: Duration) -> Value {
            self.host
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_else(|| json!({"running": false, "owner": "unknown", "dataDir": dir}))
        }
        fn verification_timeout(&self) -> Duration {
            Duration::ZERO
        }
    }
    fn fixture() -> tempfile::TempDir {
        let root =
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/service-test-fixtures");
        std::fs::create_dir_all(&root).unwrap();
        tempfile::tempdir_in(root).unwrap()
    }
    fn fake(pid: u32, linger: bool) -> Fake {
        Fake {
            calls: Mutex::new(Vec::new()),
            linger,
            pid,
            active: Mutex::new(true),
            fragment: Mutex::new(String::new()),
            dropins: Mutex::new(String::new()),
            loaded_exec: Mutex::new(None),
            loaded_binary: Mutex::new(None),
            manager_available: Mutex::new(true),
            loaded_argv: Mutex::new(None),
            host: Mutex::new(None),
            change_on_disable: Mutex::new(None),
            loaded_without_file: Mutex::new(false),
            needs_reload: Mutex::new(false),
            enabled: Mutex::new(true),
            property_override: Mutex::new(None),
            exec_flags: Mutex::new(Vec::new()),
            rollback_action: Mutex::new(None),
            boundary: Mutex::new(None),
            systemd_version: Mutex::new(255),
        }
    }
    fn spec(dir: &Path) -> Spec {
        Spec {
            exe: "/opt/goat2-host".into(),
            data_dir: dir.into(),
            port: 0,
            path_env: "/usr/bin:/bin".into(),
        }
    }
    fn ctx<'a>(runner: &'a Fake, root: &'a Path, dir: &'a Path) -> Context<'a> {
        *runner.fragment.lock().unwrap() = root
            .join(format!("{}.service", unit_base(dir)))
            .display()
            .to_string();
        Context {
            runner,
            deadline: Instant::now() + Duration::from_secs(60),
            dir,
            unit_path: root.join(format!("{}.service", unit_base(dir))),
            unit: format!("{}.service", unit_base(dir)),
            user: "test".into(),
        }
    }
    struct UpdateFake {
        base: Fake,
        pid: Mutex<u32>,
        owner: &'static str,
        version: &'static str,
        replacement_pid: u32,
        stop_calls: Mutex<Vec<u32>>,
        absence_error: Mutex<Option<String>>,
        host_override: Mutex<Option<Value>>,
        manager_pid_override: Mutex<Option<u32>>,
        starts: Mutex<Vec<(u32, &'static str)>>,
        current_version: Mutex<Option<&'static str>>,
        fail_first_start: Mutex<bool>,
        foreign_on_failure: Mutex<bool>,
        fail_first_reload: Mutex<bool>,
        stop_failure: Mutex<Option<&'static str>>,
        stopping_response: Mutex<Result<bool, String>>,
        exit_on_poll: Mutex<bool>,
        fail_manager_stop: Mutex<bool>,
    }
    impl ManagerRunner for UpdateFake {
        fn run(&self, program: &str, args: &[&str], timeout: Duration) -> Result<Output, RunError> {
            if args.contains(&"stop") && *self.fail_manager_stop.lock().unwrap() {
                *self.fail_manager_stop.lock().unwrap() = false;
                return Err(RunError::Timeout);
            }
            if args.contains(&"daemon-reload") && *self.fail_first_reload.lock().unwrap() {
                *self.fail_first_reload.lock().unwrap() = false;
                return Err(RunError::Failed("scripted reload failure".into()));
            }
            if args.contains(&"start") {
                if *self.fail_first_start.lock().unwrap() {
                    *self.fail_first_start.lock().unwrap() = false;
                    if *self.foreign_on_failure.lock().unwrap() {
                        *self.host_override.lock().unwrap() =
                            Some(json!({"running":true,"owner":"app","pid":99}));
                    }
                    return Err(RunError::Failed("scripted start failure".into()));
                }
                let mut starts = self.starts.lock().unwrap();
                if starts.is_empty() {
                    *self.pid.lock().unwrap() = self.replacement_pid;
                    *self.current_version.lock().unwrap() = Some(self.version);
                } else {
                    let (pid, version) = starts.remove(0);
                    *self.pid.lock().unwrap() = pid;
                    *self.current_version.lock().unwrap() = Some(version);
                }
            }
            let result = self.base.run(program, args, timeout)?;
            if args.contains(&"ActiveState") && args.contains(&"MainPID") {
                let pid = self
                    .manager_pid_override
                    .lock()
                    .unwrap()
                    .unwrap_or(*self.pid.lock().unwrap());
                return Ok(Output {
                    stdout: format!(
                        "ActiveState={}\nMainPID={pid}\n",
                        if pid == 0 { "inactive" } else { "active" }
                    ),
                });
            }
            Ok(result)
        }
        fn before_boundary(&self, operation: &str, unit: &Path) {
            self.base.before_boundary(operation, unit);
        }
        fn host_status(&self, dir: &Path, _: Duration) -> Value {
            if let Some(host) = self.host_override.lock().unwrap().clone() {
                return host;
            }
            let pid = *self.pid.lock().unwrap();
            json!({"running":pid != 0,"owner":self.owner,"pid":pid,"dataDir":dir,"version":self.current_version.lock().unwrap().unwrap_or("old")})
        }
        fn ensure_host_absent(&self, _: &Path) -> Result<(), String> {
            match self.absence_error.lock().unwrap().clone() {
                Some(error) => Err(error),
                None if *self.pid.lock().unwrap() == 0 => Ok(()),
                None => Err("host is live".into()),
            }
        }
        fn stop_host(&self, _: &Path, pid: u32, _: Duration) -> Result<Value, String> {
            self.stop_calls.lock().unwrap().push(pid);
            let failure = self.stop_failure.lock().unwrap().take();
            if failure != Some("still-running") {
                *self.pid.lock().unwrap() = 0;
            }
            if failure.is_some() {
                return Err("scripted lost response".into());
            }
            Ok(json!({"stopped":true,"pid":pid}))
        }
        fn host_stopping(&self, _: &Path, _: u32, _: Duration) -> Result<bool, String> {
            self.stopping_response.lock().unwrap().clone()
        }
        fn pid_identity(&self, _: u32) -> Option<String> {
            None
        }
        fn pid_gone(&self, pid: u32, _: Option<&str>) -> bool {
            *self.pid.lock().unwrap() != pid
        }
        fn wait_for_stop_poll(&self, _: Duration) {
            if *self.exit_on_poll.lock().unwrap() {
                *self.pid.lock().unwrap() = 0;
            }
        }
        fn verification_timeout(&self) -> Duration {
            Duration::from_millis(5)
        }
    }
    fn update_fixture(
        root: &Path,
        dir: &Path,
        owner: &'static str,
        version: &'static str,
        replacement_pid: u32,
    ) -> (UpdateFake, PathBuf, PathBuf) {
        let prefix = root.join("prefix");
        let old = prefix.join("versions/old/goat2-host");
        let new = prefix.join("versions/new/goat2-host");
        std::fs::create_dir_all(old.parent().unwrap()).unwrap();
        std::fs::create_dir_all(new.parent().unwrap()).unwrap();
        std::fs::write(&old, "old").unwrap();
        std::fs::write(&new, "new").unwrap();
        let prefix = std::fs::canonicalize(prefix).unwrap();
        let old = std::fs::canonicalize(old).unwrap();
        let new = std::fs::canonicalize(new).unwrap();
        let base = fake(41, true);
        let c = ctx(&base, root, dir);
        let mut old_spec = spec(dir);
        old_spec.exe = old;
        std::fs::write(&c.unit_path, render_unit(&old_spec).unwrap()).unwrap();
        (
            UpdateFake {
                base,
                pid: Mutex::new(41),
                owner,
                version,
                replacement_pid,
                stop_calls: Mutex::new(Vec::new()),
                absence_error: Mutex::new(None),
                host_override: Mutex::new(None),
                manager_pid_override: Mutex::new(None),
                starts: Mutex::new(Vec::new()),
                current_version: Mutex::new(None),
                fail_first_start: Mutex::new(false),
                foreign_on_failure: Mutex::new(false),
                fail_first_reload: Mutex::new(false),
                stop_failure: Mutex::new(None),
                stopping_response: Mutex::new(Ok(false)),
                exit_on_poll: Mutex::new(false),
                fail_manager_stop: Mutex::new(false),
            },
            prefix,
            new,
        )
    }
    #[test]
    fn stopped_update_failure_restores_definition_and_stays_stopped() {
        for failure in ["reload", "start", "version"] {
            let f = fixture();
            let dir = f.path().join("data");
            let (r, prefix, exe) = update_fixture(f.path(), &dir, "service", "old", 42);
            *r.pid.lock().unwrap() = 0;
            let path = ctx(&r.base, f.path(), &dir).unit_path;
            let old = std::fs::read(&path).unwrap();
            match failure {
                "reload" => *r.fail_first_reload.lock().unwrap() = true,
                "start" => *r.fail_first_start.lock().unwrap() = true,
                _ => *r.starts.lock().unwrap() = vec![(42, "wrong")],
            }
            let error = update_with(&r, &dir, f.path(), &prefix, &exe, "new", "test").unwrap_err();
            assert!(error.contains("rolled back to"), "{failure}: {error}");
            assert_eq!(std::fs::read(path).unwrap(), old);
            assert_eq!(*r.pid.lock().unwrap(), 0);
        }
    }
    #[test]
    fn stopped_restore_failure_reports_both_errors_and_recovery() {
        let f = fixture();
        let dir = f.path().join("data");
        let (r, prefix, exe) = update_fixture(f.path(), &dir, "service", "old", 42);
        *r.pid.lock().unwrap() = 0;
        *r.fail_first_start.lock().unwrap() = true;
        *r.foreign_on_failure.lock().unwrap() = true;
        let error = update_with(&r, &dir, f.path(), &prefix, &exe, "new", "test").unwrap_err();
        assert!(
            error.contains("scripted start failure") && error.contains("rollback failed"),
            "{error}"
        );
        assert!(
            error.contains("systemctl --user status")
                && error.contains("goat2-host service status")
                && error.contains("printf '%s'")
                && error.contains("daemon-reload")
        );
    }
    #[test]
    fn lost_stop_response_is_reinspected() {
        for failure in ["stopped", "still-running"] {
            let f = fixture();
            let dir = f.path().join("data");
            let (r, prefix, exe) = update_fixture(f.path(), &dir, "service", "new", 42);
            *r.stop_failure.lock().unwrap() = Some(failure);
            let result = update_with(&r, &dir, f.path(), &prefix, &exe, "new", "test");
            if failure == "stopped" {
                assert!(result.is_ok(), "{result:?}");
            } else {
                assert!(
                    result
                        .unwrap_err()
                        .contains("nothing was replaced, but the stop may still be pending")
                );
                assert_eq!(*r.pid.lock().unwrap(), 41);
            }
        }
    }
    #[test]
    fn uncertain_stop_waits_for_exit_or_reports_recovery() {
        for scenario in ["stopping", "no-response", "identity-mismatch"] {
            let f = fixture();
            let dir = f.path().join("data");
            let (r, prefix, exe) = update_fixture(f.path(), &dir, "service", "new", 42);
            *r.stop_failure.lock().unwrap() = Some("still-running");
            *r.stopping_response.lock().unwrap() = match scenario {
                "stopping" => Ok(true),
                "no-response" => Err("no response".into()),
                _ => Err("identity mismatch".into()),
            };
            *r.exit_on_poll.lock().unwrap() = scenario == "stopping";
            let result = update_with(&r, &dir, f.path(), &prefix, &exe, "new", "test");
            if scenario == "stopping" {
                assert!(result.is_ok(), "{result:?}");
            } else {
                let error = result.unwrap_err();
                assert!(error.contains("service state uncertain"), "{error}");
                assert!(
                    error.contains("systemctl --user status") && error.contains("daemon-reload"),
                    "{error}"
                );
                assert!(!error.contains("update aborted"), "{error}");
                assert_eq!(*r.pid.lock().unwrap(), 41);
            }
        }
    }
    #[test]
    fn manager_stop_timeout_recovers_old_service() {
        let f = fixture();
        let dir = f.path().join("data");
        let (r, prefix, exe) = update_fixture(f.path(), &dir, "service", "old", 42);
        *r.fail_manager_stop.lock().unwrap() = true;
        *r.starts.lock().unwrap() = vec![(43, "old")];
        let error = update_with(&r, &dir, f.path(), &prefix, &exe, "new", "test").unwrap_err();
        assert!(
            error.contains("Timeout") && error.contains("rolled back to old"),
            "{error}"
        );
    }
    #[test]
    fn report_registered_exe_requires_loaded_job_proof() {
        let f = fixture();
        let dir = f.path().join("data");
        let (r, prefix, _) = update_fixture(f.path(), &dir, "service", "old", 42);
        let c = Context {
            runner: &r,
            ..ctx(&r.base, f.path(), &dir)
        };
        assert_eq!(
            c.report().unwrap()["registeredExe"],
            prefix.join("versions/old/goat2-host").to_str().unwrap()
        );
        *r.base.loaded_binary.lock().unwrap() = Some("/bin/foreign".into());
        assert!(c.report().unwrap()["registeredExe"].is_null());
    }
    #[test]
    fn update_verifies_host_and_version_and_replaces_unit() {
        let f = fixture();
        let dir = f.path().join("data");
        let (r, prefix, exe) = update_fixture(f.path(), &dir, "service", "new", 42);
        let report = update_with(&r, &dir, f.path(), &prefix, &exe, "new", "test").unwrap();
        assert_eq!(report["mainPid"], 42);
        assert_eq!(*r.stop_calls.lock().unwrap(), vec![41]);
        assert!(
            std::fs::read_to_string(ctx(&r.base, f.path(), &dir).unit_path)
                .unwrap()
                .contains(exe.to_str().unwrap())
        );
    }
    #[test]
    fn update_failure_restores_and_verifies_old_service() {
        for failure in ["reload", "start", "version"] {
            let f = fixture();
            let dir = f.path().join("data");
            let (r, prefix, exe) = update_fixture(f.path(), &dir, "service", "old", 42);
            let path = ctx(&r.base, f.path(), &dir).unit_path;
            let old_body = std::fs::read(&path).unwrap();
            match failure {
                "reload" => *r.fail_first_reload.lock().unwrap() = true,
                "start" => *r.fail_first_start.lock().unwrap() = true,
                _ => *r.starts.lock().unwrap() = vec![(42, "wrong")],
            }
            r.starts.lock().unwrap().push((43, "old"));
            let error = update_with(&r, &dir, f.path(), &prefix, &exe, "new", "test").unwrap_err();
            assert!(
                error.contains("update failed") && error.contains("rolled back to old"),
                "{failure}: {error}"
            );
            assert_eq!(std::fs::read(path).unwrap(), old_body);
            assert_eq!(*r.pid.lock().unwrap(), 43);
            assert_eq!(
                *r.stop_calls.lock().unwrap(),
                if failure == "version" {
                    vec![41, 42]
                } else {
                    vec![41]
                }
            );
        }
    }
    #[test]
    fn update_rollback_refuses_foreign_host_and_reports_recovery() {
        let f = fixture();
        let dir = f.path().join("data");
        let (r, prefix, exe) = update_fixture(f.path(), &dir, "service", "old", 42);
        *r.fail_first_start.lock().unwrap() = true;
        *r.foreign_on_failure.lock().unwrap() = true;
        let error = update_with(&r, &dir, f.path(), &prefix, &exe, "new", "test").unwrap_err();
        assert!(error.contains("scripted start failure") && error.contains("rollback failed"));
        assert!(
            error.contains("systemctl --user status")
                && error.contains("printf '%s'")
                && error.contains("daemon-reload")
        );
        assert_eq!(*r.stop_calls.lock().unwrap(), vec![41]);
    }
    #[test]
    fn update_starts_an_installed_stopped_service() {
        let f = fixture();
        let dir = f.path().join("data");
        let (r, prefix, exe) = update_fixture(f.path(), &dir, "service", "new", 42);
        *r.pid.lock().unwrap() = 0;
        let report = update_with(&r, &dir, f.path(), &prefix, &exe, "new", "test").unwrap();
        assert_eq!(report["mainPid"], 42);
        assert_eq!(report["server"]["version"], "new");
        assert!(r.stop_calls.lock().unwrap().is_empty());
        let calls = r.base.calls.lock().unwrap();
        assert!(calls.iter().all(|call| !call.contains("--user stop")));
        assert!(calls.iter().any(|call| call.contains("--user start")));
        assert!(
            std::fs::read_to_string(ctx(&r.base, f.path(), &dir).unit_path)
                .unwrap()
                .contains(exe.to_str().unwrap())
        );
    }
    #[test]
    fn update_stopped_refuses_unknown_live_host_or_manager_pid() {
        for case in ["unknown", "manager"] {
            let f = fixture();
            let dir = f.path().join("data");
            let (r, prefix, exe) = update_fixture(f.path(), &dir, "service", "new", 42);
            *r.pid.lock().unwrap() = 0;
            if case == "unknown" {
                *r.host_override.lock().unwrap() =
                    Some(json!({"running": false, "owner": "unknown"}));
                *r.absence_error.lock().unwrap() = Some("host cannot be proven absent".into());
            } else {
                *r.manager_pid_override.lock().unwrap() = Some(99);
            }
            let path = ctx(&r.base, f.path(), &dir).unit_path;
            let old = std::fs::read(&path).unwrap();
            assert!(
                update_with(&r, &dir, f.path(), &prefix, &exe, "new", "test").is_err(),
                "{case}"
            );
            assert_eq!(std::fs::read(path).unwrap(), old);
            assert!(r.stop_calls.lock().unwrap().is_empty());
            assert!(
                r.base
                    .calls
                    .lock()
                    .unwrap()
                    .iter()
                    .all(|call| !call.contains("--user stop")
                        && !call.contains("daemon-reload")
                        && !call.contains("--user start"))
            );
        }
    }
    #[test]
    fn update_stopped_checks_new_host_version() {
        let f = fixture();
        let dir = f.path().join("data");
        let (r, prefix, exe) = update_fixture(f.path(), &dir, "service", "old", 42);
        *r.pid.lock().unwrap() = 0;
        assert!(
            update_with(&r, &dir, f.path(), &prefix, &exe, "new", "test")
                .unwrap_err()
                .contains("unexpected version")
        );
    }
    #[test]
    fn update_refuses_foreign_host_and_wrong_version_without_stopping() {
        for owner in ["app", "unknown"] {
            let f = fixture();
            let dir = f.path().join("data");
            let (r, prefix, exe) = update_fixture(f.path(), &dir, owner, "new", 42);
            assert!(update_with(&r, &dir, f.path(), &prefix, &exe, "new", "test").is_err());
            assert!(r.stop_calls.lock().unwrap().is_empty());
            assert!(
                r.base
                    .calls
                    .lock()
                    .unwrap()
                    .iter()
                    .all(|c| !c.contains("--user stop") && !c.contains("daemon-reload"))
            );
        }
        let f = fixture();
        let dir = f.path().join("data");
        let (r, prefix, exe) = update_fixture(f.path(), &dir, "service", "new", 42);
        assert!(update_with(&r, &dir, f.path(), &prefix, &exe, "wrong", "test").is_err());
        assert!(r.stop_calls.lock().unwrap().is_empty());
    }
    #[test]
    fn update_rejects_same_pid_or_wrong_health_version() {
        for (pid, version) in [(41, "new"), (42, "old")] {
            let f = fixture();
            let dir = f.path().join("data");
            let (r, prefix, exe) = update_fixture(f.path(), &dir, "service", version, pid);
            assert!(update_with(&r, &dir, f.path(), &prefix, &exe, "new", "test").is_err());
        }
    }
    #[test]
    fn update_refuses_foreign_loaded_job_before_stop() {
        let f = fixture();
        let dir = f.path().join("data");
        let (r, prefix, exe) = update_fixture(f.path(), &dir, "service", "new", 42);
        *r.base.loaded_binary.lock().unwrap() = Some("/bin/foreign".into());
        assert!(update_with(&r, &dir, f.path(), &prefix, &exe, "new", "test").is_err());
        assert!(r.stop_calls.lock().unwrap().is_empty());
        assert!(
            r.base
                .calls
                .lock()
                .unwrap()
                .iter()
                .all(|c| !c.contains("--user stop") && !c.contains("daemon-reload"))
        );
    }
    #[test]
    fn update_preserves_a_foreign_unit_at_exchange_boundary() {
        let f = fixture();
        let dir = f.path().join("data");
        let (r, prefix, exe) = update_fixture(f.path(), &dir, "service", "new", 42);
        *r.base.boundary.lock().unwrap() = Some(("replace".into(), "foreign unit".into()));
        assert!(update_with(&r, &dir, f.path(), &prefix, &exe, "new", "test").is_err());
        assert!(
            std::fs::read_dir(f.path())
                .unwrap()
                .map(|e| e.unwrap().path())
                .any(|p| p
                    .file_name()
                    .unwrap()
                    .to_string_lossy()
                    .contains("goat2-conflict-")
                    && std::fs::read_to_string(p).is_ok_and(|s| s == "foreign unit"))
        );
        assert!(
            r.base
                .calls
                .lock()
                .unwrap()
                .iter()
                .all(|c| !c.contains("daemon-reload") && !c.contains("--user start"))
        );
    }
    #[test]
    fn finding_3_foreign_unit_refuses_before_any_manager_change() {
        let f = fixture();
        let dir = f.path().join("data");
        let r = fake(0, true);
        let c = ctx(&r, f.path(), &dir);
        std::fs::write(&c.unit_path, "[Service]\nExecStart=/bin/foreign\n").unwrap();
        for cmd in [
            ServiceCommand::Uninstall,
            ServiceCommand::Restart,
            ServiceCommand::Install {
                no_start: false,
                allow_dev_binary: true,
            },
        ] {
            assert!(
                execute(
                    &r,
                    cmd,
                    &dir,
                    f.path(),
                    Path::new("/opt/goat2-host"),
                    "test",
                    "/bin"
                )
                .unwrap_err()
                .contains("foreign")
            );
        }
        assert!(r.calls.lock().unwrap().is_empty());
        assert_eq!(
            std::fs::read_to_string(&c.unit_path).unwrap(),
            "[Service]\nExecStart=/bin/foreign\n"
        );
    }
    #[test]
    fn finding_3_loaded_foreign_fragment_refuses_before_linger_or_writes() {
        let f = fixture();
        let dir = f.path().join("data");
        let units = f.path().join("units");
        let r = fake(0, false);
        *r.fragment.lock().unwrap() = "/elsewhere/foreign.service".into();
        let result = execute(
            &r,
            ServiceCommand::Install {
                no_start: true,
                allow_dev_binary: true,
            },
            &dir,
            &units,
            Path::new("/opt/goat2-host"),
            "test",
            "/bin",
        );
        assert!(result.unwrap_err().contains("different"));
        assert!(!units.join(format!("{}.service", unit_base(&dir))).exists());
        assert!(!dir.exists());
        assert!(
            r.calls
                .lock()
                .unwrap()
                .iter()
                .all(|c| !c.contains("enable-linger"))
        );
    }
    #[test]
    fn finding_3_restart_and_uninstall_refuse_foreign_loaded_fragment() {
        let f = fixture();
        let dir = f.path().join("data");
        let r = fake(0, false);
        let c = ctx(&r, f.path(), &dir);
        std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
        *r.fragment.lock().unwrap() = "/elsewhere/foreign.service".into();
        for command in [ServiceCommand::Restart, ServiceCommand::Uninstall] {
            assert!(
                execute(
                    &r,
                    command,
                    &dir,
                    f.path(),
                    Path::new("/opt/goat2-host"),
                    "test",
                    "/bin"
                )
                .unwrap_err()
                .contains("different")
            );
        }
        assert!(c.unit_path.exists());
        assert!(
            r.calls
                .lock()
                .unwrap()
                .iter()
                .all(|call| !call.contains("enable-linger")
                    && !call.contains("--user stop")
                    && !call.contains("--user restart"))
        );
    }
    #[test]
    fn finding_3_refuses_loaded_dropins_before_changing_the_job() {
        let f = fixture();
        let dir = f.path().join("data");
        let r = fake(0, false);
        let c = ctx(&r, f.path(), &dir);
        std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
        *r.dropins.lock().unwrap() = "/foreign/override.conf".into();
        assert!(
            execute(
                &r,
                ServiceCommand::Uninstall,
                &dir,
                f.path(),
                Path::new("/opt/goat2-host"),
                "test",
                "/bin"
            )
            .unwrap_err()
            .contains("drop-ins")
        );
        assert!(c.unit_path.exists());
        assert!(
            r.calls
                .lock()
                .unwrap()
                .iter()
                .all(|c| !c.contains("enable-linger") && !c.contains("--user stop"))
        );
    }
    #[test]
    fn finding_3_rejects_extra_directives_and_wrong_data_dir() {
        let f = fixture();
        let dir = f.path().join("data");
        let body = render_unit(&spec(&dir)).unwrap();
        assert!(validate_definition(&body, &dir));
        assert!(!validate_definition(
            &(body.clone() + "ExecStart=/bin/foreign\n"),
            &dir
        ));
        assert!(!validate_definition(&body, &f.path().join("other")));
    }
    #[test]
    fn finding_5_app_owner_and_zero_main_pid_are_not_service_running() {
        let f = fixture();
        let dir = f.path().join("data");
        let r = fake(41, true);
        let c = ctx(&r, f.path(), &dir);
        std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
        let host = json!({"running":true,"owner":"app","pid":41,"dataDir":dir});
        let report = c.report_with(host).unwrap();
        assert_eq!(report["running"], false);
        assert_eq!(report["state"], "held by another host");
        let zero = fake(0, true);
        let c = ctx(&zero, f.path(), &dir);
        let host = json!({"running":true,"owner":"service","pid":41,"dataDir":dir});
        assert_eq!(c.report_with(host).unwrap()["running"], false);
    }
    #[test]
    fn finding_9_timeout_is_propagated_and_command_deadline_is_enforced() {
        struct TimeoutRunner;
        impl ManagerRunner for TimeoutRunner {
            fn run(&self, _: &str, _: &[&str], timeout: Duration) -> Result<Output, RunError> {
                assert!(timeout <= Duration::from_secs(10));
                Err(RunError::Timeout)
            }
        }
        let f = fixture();
        let r = TimeoutRunner;
        let mut c = Context {
            runner: &r,
            deadline: Instant::now() + Duration::from_secs(60),
            dir: f.path(),
            unit_path: f.path().join("unit"),
            unit: "unit".into(),
            user: "test".into(),
        };
        assert!(
            c.run("systemctl", &["--user", "show-environment"])
                .unwrap_err()
                .contains("Timeout")
        );
        c.deadline = Instant::now();
        assert!(
            c.run("systemctl", &["--user", "show-environment"])
                .unwrap_err()
                .contains("timed out")
        );
    }
    #[test]
    fn linger_is_checked_before_file_changes_and_manager_mutations() {
        let f = fixture();
        let dir = f.path().join("data");
        let unitdir = f.path().join("units");
        let r = fake(0, false);
        let result = execute(
            &r,
            ServiceCommand::Install {
                no_start: true,
                allow_dev_binary: true,
            },
            &dir,
            &unitdir,
            Path::new("/opt/goat2-host"),
            "test",
            "/bin",
        );
        assert!(result.unwrap_err().contains("enable-linger"));
        assert!(
            !unitdir
                .join(format!("{}.service", unit_base(&dir)))
                .exists()
        );
        assert!(!dir.exists());
        let calls = r.calls.lock().unwrap();
        let manager = calls
            .iter()
            .position(|s| s.contains("show-environment"))
            .unwrap();
        let linger = calls.iter().position(|s| s.contains("show-user")).unwrap();
        let enable = calls
            .iter()
            .position(|s| s.contains("enable-linger"))
            .unwrap();
        assert!(manager < linger && linger < enable);
        assert!(!calls.iter().any(|c| c.contains("daemon-reload")));
    }
    #[test]
    fn uninstall_removes_only_the_verified_unit_and_keeps_data() {
        let f = fixture();
        let dir = f.path().join("data");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("keep"), "data").unwrap();
        let r = fake(0, true);
        let c = ctx(&r, f.path(), &dir);
        std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
        execute(
            &r,
            ServiceCommand::Uninstall,
            &dir,
            f.path(),
            Path::new("/opt/goat2-host"),
            "test",
            "/bin",
        )
        .unwrap();
        assert!(!c.unit_path.exists());
        assert_eq!(std::fs::read_to_string(dir.join("keep")).unwrap(), "data");
        let calls = r.calls.lock().unwrap();
        assert!(calls.iter().any(|s| s.contains("--user stop")));
        assert!(calls.iter().any(|s| s.contains("--user disable")));
    }
    #[test]
    fn install_no_start_registers_without_starting() {
        let f = fixture();
        let dir = f.path().join("data");
        let units = f.path().join("units");
        let r = fake(0, true);
        *r.fragment.lock().unwrap() = units
            .join(format!("{}.service", unit_base(&dir)))
            .display()
            .to_string();
        let report = execute(
            &r,
            ServiceCommand::Install {
                no_start: true,
                allow_dev_binary: false,
            },
            &dir,
            &units,
            Path::new("/opt/goat2-host"),
            "test",
            "/bin",
        )
        .unwrap();
        assert_eq!(report["installed"], true);
        assert_eq!(report["running"], false);
        let calls = r.calls.lock().unwrap();
        assert!(calls.iter().any(|c| c.contains("--user enable")));
        assert!(
            !calls
                .iter()
                .any(|c| c.contains("--user restart") || c.contains("--user start"))
        );
    }
    #[test]
    fn unknown_owner_refuses_mutating_the_job() {
        let f = fixture();
        let dir = f.path().join("data");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("host.json"), r#"{"owner":"future","pid":41}"#).unwrap();
        let r = fake(41, true);
        let c = ctx(&r, f.path(), &dir);
        std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
        assert!(c.mutate("restart").unwrap_err().contains("unknown owner"));
        assert!(r.calls.lock().unwrap().is_empty());
    }
    #[test]
    fn systemd255_omitted_empty_exec_and_unprintable_struct_array_are_verified_typed() {
        let f = fixture();
        let dir = f.path().join("data");
        let r = fake(0, true);
        let c = ctx(&r, f.path(), &dir);
        std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
        // The fake omits empty Exec*/EnvironmentFiles from systemctl text and prints
        // RootImageOptions as [unprintable], just like the observed systemd 255 manager.
        let text = r
            .run(
                "systemctl",
                &[
                    "--user",
                    "show",
                    "--all",
                    "-p",
                    "ExecStartPre",
                    "-p",
                    "EnvironmentFiles",
                    "-p",
                    "RootImageOptions",
                    &c.unit,
                ],
                Duration::from_secs(1),
            )
            .unwrap()
            .stdout;
        assert!(!text.contains("ExecStartPre="));
        assert!(!text.contains("EnvironmentFiles="));
        assert!(text.contains("RootImageOptions=[unprintable]"));
        c.verify_loaded().unwrap();
        let calls = r.calls.lock().unwrap();
        for name in ["ExecStartPre", "EnvironmentFiles", "RootImageOptions"] {
            assert!(
                calls
                    .iter()
                    .any(|call| call.starts_with("busctl ") && call.ends_with(name)),
                "{name}"
            );
        }
        assert!(
            calls
                .iter()
                .filter(|call| call.contains("--all") && !call.contains("ExecStartPre"))
                .all(|call| !call.contains("RootImageOptions"))
        );
    }
    #[test]
    fn typed_empty_array_check_refuses_wrong_type_and_nonempty_value() {
        for value in ["WRONG-TYPE", "foreign command"] {
            let f = fixture();
            let dir = f.path().join("data");
            let r = fake(0, true);
            let c = ctx(&r, f.path(), &dir);
            std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
            *r.property_override.lock().unwrap() = Some(("ExecStartPre".into(), value.into()));
            assert!(c.verify_loaded().unwrap_err().contains("ExecStartPre"));
        }
    }
    #[test]
    fn typed_environment_refuses_wrong_type_and_extra_entries() {
        for value in ["WRONG-TYPE", "foreign"] {
            let f = fixture();
            let dir = f.path().join("data");
            let r = fake(0, true);
            let c = ctx(&r, f.path(), &dir);
            std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
            *r.property_override.lock().unwrap() = Some(("Environment".into(), value.into()));
            assert!(c.verify_loaded().unwrap_err().contains("Environment"));
        }
    }
    #[test]
    fn review4_loaded_extra_exec_start_pre_refuses_without_mutation() {
        let f = fixture();
        let dir = f.path().join("data");
        let r = fake(0, true);
        let c = ctx(&r, f.path(), &dir);
        std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
        *r.property_override.lock().unwrap() =
            Some(("ExecStartPre".into(), "{ path=/bin/foreign ; }".into()));
        let err = execute(
            &r,
            ServiceCommand::Restart,
            &dir,
            f.path(),
            Path::new("/opt/goat2-host"),
            "test",
            "/usr/bin:/bin",
        )
        .unwrap_err();
        assert!(err.contains("ExecStartPre"));
        assert!(
            r.calls
                .lock()
                .unwrap()
                .iter()
                .all(|c| !c.contains("daemon-reload")
                    && !c.contains("--user restart")
                    && !c.contains("--user stop"))
        );
    }
    #[test]
    fn review4_foreign_process_properties_and_start_flags_are_refused() {
        for (key, value) in [
            ("Type", "notify"),
            ("KillMode", "control-group"),
            ("KillSignal", "9"),
            ("BindPaths", "/foreign:/opt/goat2-host"),
            ("User", "foreign"),
            ("WorkingDirectory", "/foreign"),
            ("ExecStop", "{ path=/bin/foreign ; }"),
        ] {
            let f = fixture();
            let dir = f.path().join("data");
            let r = fake(0, true);
            let c = ctx(&r, f.path(), &dir);
            std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
            *r.property_override.lock().unwrap() = Some((key.into(), value.into()));
            assert!(c.verify_loaded().is_err(), "{key}");
        }
        let f = fixture();
        let dir = f.path().join("data");
        let r = fake(0, true);
        let c = ctx(&r, f.path(), &dir);
        std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
        r.exec_flags.lock().unwrap().push("fully-privileged".into());
        assert!(c.verify_loaded().unwrap_err().contains("execution flags"));
    }
    #[test]
    fn review4_status_reports_disabled_and_linger_off() {
        let f = fixture();
        let dir = f.path().join("data");
        let r = fake(0, false);
        let c = ctx(&r, f.path(), &dir);
        std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
        *r.enabled.lock().unwrap() = false;
        let report = c
            .report_with(json!({"running":false,"owner":"unknown"}))
            .unwrap();
        assert_eq!(report["enabled"], false);
        assert_eq!(report["linger"], "no");
        assert_eq!(
            report["problems"],
            json!(["service-disabled", "linger-disabled"])
        );
    }
    #[test]
    fn review5_no_exchange_after_public_changes_at_rollback_boundary() {
        let f = fixture();
        let dir = f.path().join("data");
        let r = fake(0, true);
        let c = ctx(&r, f.path(), &dir);
        std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
        *r.boundary.lock().unwrap() = Some(("replace".into(), "first editor".into()));
        *r.rollback_action.lock().unwrap() = Some("second editor".into());
        let err = execute(
            &r,
            ServiceCommand::Install {
                no_start: true,
                allow_dev_binary: true,
            },
            &dir,
            f.path(),
            Path::new("/opt/goat2-host"),
            "test",
            "/usr/bin:/bin",
        )
        .unwrap_err();
        let conflict = std::fs::read_dir(f.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .contains("goat2-conflict-")
            })
            .unwrap();
        assert_eq!(
            std::fs::read_to_string(&c.unit_path).unwrap(),
            "second editor"
        );
        assert_eq!(std::fs::read_to_string(&conflict).unwrap(), "first editor");
        assert!(
            err.contains(&c.unit_path.display().to_string())
                && err.contains(&conflict.display().to_string())
        );
    }
    #[test]
    fn review3_no_exchange_when_public_removed_preserves_displaced_foreign_file() {
        let f = fixture();
        let dir = f.path().join("data");
        let r = fake(0, true);
        let c = ctx(&r, f.path(), &dir);
        std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
        *r.boundary.lock().unwrap() = Some(("replace".into(), "foreign entry".into()));
        *r.rollback_action.lock().unwrap() = Some("REMOVE".into());
        let err = execute(
            &r,
            ServiceCommand::Install {
                no_start: true,
                allow_dev_binary: true,
            },
            &dir,
            f.path(),
            Path::new("/opt/goat2-host"),
            "test",
            "/usr/bin:/bin",
        )
        .unwrap_err();
        let conflict = std::fs::read_dir(f.path())
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .contains("goat2-conflict-")
            })
            .unwrap();
        assert_eq!(std::fs::read_to_string(&conflict).unwrap(), "foreign entry");
        assert!(
            err.contains("changed at replacement")
                && err.contains(&c.unit_path.display().to_string())
                && err.contains(&conflict.display().to_string())
        );
    }
    #[test]
    fn systemd255_empty_unit_dump_does_not_block_valid_append_modes() {
        let f = fixture();
        let dir = f.path().join("data");
        let r = fake(0, true);
        let c = ctx(&r, f.path(), &dir);
        std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
        assert!(
            r.run(
                "systemd-analyze",
                &["--user", "dump", &c.unit],
                Duration::from_secs(1)
            )
            .unwrap()
            .stdout
            .is_empty()
        );
        r.calls.lock().unwrap().clear();
        c.verify_loaded().unwrap();
        assert!(
            r.calls
                .lock()
                .unwrap()
                .iter()
                .all(|call| !call.starts_with("systemd-analyze "))
        );
    }
    #[test]
    fn s4d_s4b_unit_is_accepted_migrated_and_uninstalled() {
        let f = fixture();
        let dir = f.path().join("data");
        let r = fake(41, true);
        let c = ctx(&r, f.path(), &dir);
        let legacy = render_unit_s4b(&spec(&dir)).unwrap();
        assert!(validate_definition(&legacy, &dir));
        assert!(!validate_definition(
            &legacy.replace("RestartSec=5", "RestartSec=6"),
            &dir
        ));
        std::fs::write(&c.unit_path, &legacy).unwrap();
        let status = execute(
            &r,
            ServiceCommand::Status,
            &dir,
            f.path(),
            Path::new("/opt/goat2-host"),
            "test",
            "/usr/bin:/bin",
        )
        .unwrap();
        assert_eq!(status["installed"], true);
        *r.host.lock().unwrap() =
            Some(json!({"running":true, "owner":"service", "pid":41, "dataDir":dir}));
        execute(
            &r,
            ServiceCommand::Restart,
            &dir,
            f.path(),
            Path::new("/opt/goat2-host"),
            "test",
            "/usr/bin:/bin",
        )
        .unwrap();
        execute(
            &r,
            ServiceCommand::Install {
                no_start: true,
                allow_dev_binary: true,
            },
            &dir,
            f.path(),
            Path::new("/opt/goat2-host"),
            "test",
            "/usr/bin:/bin",
        )
        .unwrap();
        assert_eq!(
            std::fs::read_to_string(&c.unit_path).unwrap(),
            render_unit(&spec(&dir)).unwrap()
        );
        execute(
            &r,
            ServiceCommand::Uninstall,
            &dir,
            f.path(),
            Path::new("/opt/goat2-host"),
            "test",
            "/usr/bin:/bin",
        )
        .unwrap();
        assert!(!c.unit_path.exists());
        // A service that was not migrated can also be uninstalled safely.
        std::fs::write(&c.unit_path, &legacy).unwrap();
        execute(
            &r,
            ServiceCommand::Uninstall,
            &dir,
            f.path(),
            Path::new("/opt/goat2-host"),
            "test",
            "/usr/bin:/bin",
        )
        .unwrap();
        assert!(!c.unit_path.exists());
        // A one-line near miss is refused by the public status command.
        std::fs::write(&c.unit_path, legacy.replace("RestartSec=5", "RestartSec=6")).unwrap();
        let calls = r.calls.lock().unwrap().len();
        let error = execute(
            &r,
            ServiceCommand::Status,
            &dir,
            f.path(),
            Path::new("/opt/goat2-host"),
            "test",
            "/usr/bin:/bin",
        )
        .unwrap_err();
        assert!(error.contains("foreign"));
        assert_eq!(r.calls.lock().unwrap().len(), calls);
    }
    #[test]
    fn s4d_generated_process_properties_and_loaded_output_modes_are_checked() {
        for (key, value) in [
            ("StandardOutput", "journal"),
            ("StandardError", "inherit"),
            ("Restart", "on-failure"),
            ("RestartUSec", "10s"),
            ("OOMPolicy", "stop"),
            ("CPUWeight", "999"),
            ("IOWeight", "999"),
            ("MemoryLow", "0"),
            ("ManagedOOMPreference", "none"),
            ("WorkingDirectory", "/foreign"),
        ] {
            let f = fixture();
            let dir = f.path().join("data");
            let r = fake(0, true);
            let c = ctx(&r, f.path(), &dir);
            std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
            *r.property_override.lock().unwrap() = Some((key.into(), value.into()));
            assert!(c.verify_loaded().is_err(), "{key}");
        }
    }
    #[test]
    fn review5_different_goat2_host_is_refused_before_reload() {
        let f = fixture();
        let dir = f.path().join("data");
        let r = fake(41, true);
        let c = ctx(&r, f.path(), &dir);
        std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
        *r.needs_reload.lock().unwrap() = true;
        *r.loaded_binary.lock().unwrap() = Some("/other-install/goat2-host".into());
        let err = execute(
            &r,
            ServiceCommand::Restart,
            &dir,
            f.path(),
            Path::new("/opt/goat2-host"),
            "test",
            "/bin",
        )
        .unwrap_err();
        assert!(err.contains("foreign ExecStart"));
        assert!(
            r.calls
                .lock()
                .unwrap()
                .iter()
                .all(|c| !c.contains("daemon-reload")
                    && !c.contains("--user restart")
                    && !c.contains("--user stop"))
        );
    }
    #[test]
    fn review5_missing_unit_compares_loaded_executable_with_rendered_unit() {
        let f = fixture();
        let dir = f.path().join("data");
        let r = fake(41, true);
        let c = ctx(&r, f.path(), &dir);
        *r.loaded_without_file.lock().unwrap() = true;
        *r.loaded_exec.lock().unwrap() = Some("loaded".into());
        *r.loaded_binary.lock().unwrap() = Some("/other-install/goat2-host".into());
        *r.loaded_argv.lock().unwrap() = Some(json!([
            "/other-install/goat2-host",
            "serve",
            "--wait",
            "--data-dir",
            dir
        ]));
        let err = execute(
            &r,
            ServiceCommand::Install {
                no_start: true,
                allow_dev_binary: true,
            },
            &dir,
            f.path(),
            Path::new("/opt/goat2-host"),
            "test",
            "/usr/bin:/bin",
        )
        .unwrap_err();
        assert!(err.contains("foreign ExecStart"));
        assert!(!c.unit_path.exists());
        assert!(
            r.calls
                .lock()
                .unwrap()
                .iter()
                .all(|call| !call.contains("daemon-reload") && !call.contains("--user restart"))
        );
    }
    #[test]
    fn review5_status_problems_match_install_manager_and_active_state() {
        let f = fixture();
        let dir = f.path().join("data");
        let r = fake(0, true);
        let c = ctx(&r, f.path(), &dir);
        *r.enabled.lock().unwrap() = false;
        let absent = c.report_with(json!({"running":false})).unwrap();
        assert_eq!(absent["installed"], false);
        assert!(
            !absent["problems"]
                .as_array()
                .unwrap()
                .contains(&json!("service-disabled"))
        );
        std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
        *r.active.lock().unwrap() = false;
        let stopped = c.report_with(json!({"running":false})).unwrap();
        assert!(
            stopped["problems"]
                .as_array()
                .unwrap()
                .contains(&json!("service-stopped"))
        );
        *r.manager_available.lock().unwrap() = false;
        let unavailable = c.report_with(json!({"running":false})).unwrap();
        assert_eq!(unavailable["state"], "manager unavailable");
        assert!(
            unavailable["problems"]
                .as_array()
                .unwrap()
                .contains(&json!("user-manager-unavailable"))
        );
        assert!(
            !unavailable["problems"]
                .as_array()
                .unwrap()
                .contains(&json!("service-disabled"))
        );
    }
    #[test]
    fn review3_foreign_loaded_job_is_refused_before_daemon_reload() {
        let f = fixture();
        let dir = f.path().join("data");
        let r = fake(41, true);
        let c = ctx(&r, f.path(), &dir);
        std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
        *r.needs_reload.lock().unwrap() = true;
        *r.loaded_exec.lock().unwrap() =
            Some("{ path=/bin/foreign ; argv[]=/bin/foreign ; }".into());
        let err = execute(
            &r,
            ServiceCommand::Restart,
            &dir,
            f.path(),
            Path::new("/opt/goat2-host"),
            "test",
            "/bin",
        )
        .unwrap_err();
        assert!(err.contains("foreign"));
        assert!(
            r.calls
                .lock()
                .unwrap()
                .iter()
                .all(|c| !c.contains("daemon-reload")
                    && !c.contains("--user restart")
                    && !c.contains("--user stop"))
        );
    }
    #[test]
    fn review2_loaded_foreign_job_without_file_is_refused() {
        let f = fixture();
        let dir = f.path().join("data");
        let r = fake(0, true);
        let c = ctx(&r, f.path(), &dir);
        *r.loaded_without_file.lock().unwrap() = true;
        *r.loaded_exec.lock().unwrap() =
            Some("{ path=/bin/foreign ; argv[]=/bin/foreign ; }".into());
        let err = execute(
            &r,
            ServiceCommand::Install {
                no_start: false,
                allow_dev_binary: true,
            },
            &dir,
            f.path(),
            Path::new("/opt/goat2-host"),
            "test",
            "/bin",
        )
        .unwrap_err();
        assert!(err.contains("foreign"));
        assert!(!c.unit_path.exists());
        assert!(
            r.calls
                .lock()
                .unwrap()
                .iter()
                .all(|c| !c.contains("--user enable")
                    && !c.contains("--user restart")
                    && !c.contains("daemon-reload"))
        );
    }
    #[test]
    fn review2_atomic_boundaries_preserve_racing_foreign_entries() {
        for op in ["replace", "remove", "create"] {
            let f = fixture();
            let dir = f.path().join("data");
            let r = fake(0, true);
            let c = ctx(&r, f.path(), &dir);
            if op != "create" {
                std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
            }
            *r.boundary.lock().unwrap() = Some((op.into(), "foreign at boundary".into()));
            let cmd = if op == "remove" {
                ServiceCommand::Uninstall
            } else {
                ServiceCommand::Install {
                    no_start: true,
                    allow_dev_binary: true,
                }
            };
            assert!(
                execute(
                    &r,
                    cmd,
                    &dir,
                    f.path(),
                    Path::new("/opt/goat2-host"),
                    "test",
                    "/usr/bin:/bin"
                )
                .is_err(),
                "{op}"
            );
            if op == "replace" {
                let conflict = std::fs::read_dir(f.path())
                    .unwrap()
                    .map(|e| e.unwrap().path())
                    .find(|p| {
                        p.file_name()
                            .unwrap()
                            .to_string_lossy()
                            .contains("goat2-conflict-")
                    })
                    .unwrap();
                assert_eq!(
                    std::fs::read_to_string(conflict).unwrap(),
                    "foreign at boundary"
                );
                assert!(validate_definition(
                    &std::fs::read_to_string(&c.unit_path).unwrap(),
                    &dir
                ));
            } else {
                assert_eq!(
                    std::fs::read_to_string(&c.unit_path).unwrap(),
                    "foreign at boundary",
                    "{op}"
                );
            }
        }
    }
    #[cfg(unix)]
    #[test]
    fn review2_atomic_boundaries_refuse_symlink_swaps() {
        for op in ["replace", "remove", "create"] {
            let f = fixture();
            let dir = f.path().join("data");
            let r = fake(0, true);
            let c = ctx(&r, f.path(), &dir);
            std::fs::write(f.path().join("foreign-target"), "untouched").unwrap();
            if op != "create" {
                std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
            }
            *r.boundary.lock().unwrap() = Some((op.into(), "SYMLINK-SWAP".into()));
            let cmd = if op == "remove" {
                ServiceCommand::Uninstall
            } else {
                ServiceCommand::Install {
                    no_start: true,
                    allow_dev_binary: true,
                }
            };
            assert!(
                execute(
                    &r,
                    cmd,
                    &dir,
                    f.path(),
                    Path::new("/opt/goat2-host"),
                    "test",
                    "/usr/bin:/bin"
                )
                .is_err(),
                "{op}"
            );
            let foreign = if op == "replace" {
                std::fs::read_dir(f.path())
                    .unwrap()
                    .map(|e| e.unwrap().path())
                    .find(|p| {
                        p.file_name()
                            .unwrap()
                            .to_string_lossy()
                            .contains("goat2-conflict-")
                    })
                    .unwrap()
            } else {
                c.unit_path.clone()
            };
            assert!(
                std::fs::symlink_metadata(&foreign)
                    .unwrap()
                    .file_type()
                    .is_symlink()
            );
            assert_eq!(
                std::fs::read_to_string(f.path().join("foreign-target")).unwrap(),
                "untouched"
            );
        }
    }
    #[cfg(unix)]
    #[test]
    fn review2_atomic_boundaries_refuse_identical_content_replacements() {
        use std::os::unix::fs::MetadataExt;
        for op in ["replace", "remove"] {
            let f = fixture();
            let dir = f.path().join("data");
            let r = fake(0, true);
            let c = ctx(&r, f.path(), &dir);
            let body = render_unit(&spec(&dir)).unwrap();
            std::fs::write(&c.unit_path, &body).unwrap();
            let old_ino = std::fs::metadata(&c.unit_path).unwrap().ino();
            *r.boundary.lock().unwrap() = Some((op.into(), "IDENTICAL-SWAP".into()));
            let cmd = if op == "remove" {
                ServiceCommand::Uninstall
            } else {
                ServiceCommand::Install {
                    no_start: true,
                    allow_dev_binary: true,
                }
            };
            assert!(
                execute(
                    &r,
                    cmd,
                    &dir,
                    f.path(),
                    Path::new("/opt/goat2-host"),
                    "test",
                    "/usr/bin:/bin"
                )
                .is_err(),
                "{op}"
            );
            assert_eq!(std::fs::read_to_string(&c.unit_path).unwrap(), body);
            assert_ne!(std::fs::metadata(&c.unit_path).unwrap().ino(), old_ino);
        }
    }
    #[test]
    fn review1_stale_loaded_foreign_definition_is_refused() {
        let f = fixture();
        let dir = f.path().join("data");
        let r = fake(41, true);
        let c = ctx(&r, f.path(), &dir);
        std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
        *r.loaded_exec.lock().unwrap() =
            Some("{ path=/bin/foreign ; argv[]=/bin/foreign ; }".into());
        let result = execute(
            &r,
            ServiceCommand::Restart,
            &dir,
            f.path(),
            Path::new("/opt/goat2-host"),
            "test",
            "/bin",
        );
        assert!(result.unwrap_err().contains("foreign ExecStart"));
        assert!(
            r.calls
                .lock()
                .unwrap()
                .iter()
                .all(|c| !c.contains("--user restart")
                    && !c.contains("--user stop")
                    && !c.contains("--user disable"))
        );
    }
    #[test]
    fn review1_structured_argv_refuses_ambiguous_loaded_arguments() {
        let f = fixture();
        let dir = f.path().join("data with space");
        let r = fake(0, true);
        let c = ctx(&r, f.path(), &dir);
        std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
        *r.loaded_argv.lock().unwrap() = Some(json!([
            "/opt/goat2-host",
            "serve",
            "--wait",
            "--data-dir",
            f.path().join("data"),
            "with",
            "space"
        ]));
        assert!(
            execute(
                &r,
                ServiceCommand::Restart,
                &dir,
                f.path(),
                Path::new("/opt/goat2-host"),
                "test",
                "/bin"
            )
            .unwrap_err()
            .contains("argument vector")
        );
        assert!(
            r.calls
                .lock()
                .unwrap()
                .iter()
                .all(|c| !c.contains("--user restart"))
        );
    }
    #[test]
    fn review1_changed_disk_unit_before_remove_is_refused() {
        let f = fixture();
        let dir = f.path().join("data");
        let r = fake(0, true);
        let c = ctx(&r, f.path(), &dir);
        std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
        *r.change_on_disable.lock().unwrap() = Some("foreign replacement".into());
        let err = execute(
            &r,
            ServiceCommand::Uninstall,
            &dir,
            f.path(),
            Path::new("/opt/goat2-host"),
            "test",
            "/bin",
        )
        .unwrap_err();
        assert!(err.contains("foreign") || err.contains("changed"));
        assert_eq!(
            std::fs::read_to_string(c.unit_path).unwrap(),
            "foreign replacement"
        );
    }
    #[test]
    fn review1_restart_refuses_inactive_app_owner_and_mismatched_pid() {
        let f = fixture();
        let dir = f.path().join("data");
        let r = fake(41, true);
        let c = ctx(&r, f.path(), &dir);
        std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
        for (index, host) in [
            json!({"running":false,"owner":"unknown"}),
            json!({"running":true,"owner":"app","pid":41,"dataDir":dir}),
            json!({"running":true,"owner":"service","pid":42,"dataDir":dir}),
        ]
        .into_iter()
        .enumerate()
        {
            *r.active.lock().unwrap() = index != 0;
            *r.host.lock().unwrap() = Some(host);
            assert!(
                execute(
                    &r,
                    ServiceCommand::Restart,
                    &dir,
                    f.path(),
                    Path::new("/opt/goat2-host"),
                    "test",
                    "/bin"
                )
                .unwrap_err()
                .contains("did not verify")
            );
        }
    }
    #[test]
    fn review1_commands_take_exclusive_lock() {
        let f = fixture();
        let path = f.path().join("lock");
        let _held = lock_unit(&path, Instant::now() + Duration::from_secs(1)).unwrap();
        assert!(
            lock_unit(&path, Instant::now())
                .unwrap_err()
                .contains("timed out")
        );
    }
    #[cfg(unix)]
    #[test]
    fn review1_unit_mode_is_0644_even_with_zero_umask() {
        if std::env::var_os("GOAT2_TEST_UMASK_CHILD").is_none() {
            let status = std::process::Command::new(crate::test_self_exe())
                .args([
                    "--exact",
                    "service::systemd::tests::review1_unit_mode_is_0644_even_with_zero_umask",
                ])
                .env("GOAT2_TEST_UMASK_CHILD", "1")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        // SAFETY: this is a dedicated single-test subprocess, with no other threads using umask.
        unsafe {
            libc::umask(0);
        }
        use std::os::unix::fs::PermissionsExt;
        let f = fixture();
        let dir = f.path().join("data");
        let units = f.path().join("units");
        let r = fake(0, true);
        *r.fragment.lock().unwrap() = units
            .join(format!("{}.service", unit_base(&dir)))
            .display()
            .to_string();
        execute(
            &r,
            ServiceCommand::Install {
                no_start: true,
                allow_dev_binary: true,
            },
            &dir,
            &units,
            Path::new("/opt/goat2-host"),
            "test",
            "/bin",
        )
        .unwrap();
        assert_eq!(
            std::fs::metadata(units.join(format!("{}.service", unit_base(&dir))))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o644
        );
    }
    #[test]
    fn unsupported_os_and_alias_independent_parser() {
        for os in ["macos", "windows"] {
            assert_eq!(
                dispatch(ServiceCommand::Status, Path::new("/x"), os).unwrap_err(),
                (2, "not supported on this OS yet".into())
            );
        }
        // Command::from_env_and_args receives arguments after argv[0], so the goat2 alias is identical.
        let command = crate::config::Command::from_env_and_args(
            ["service", "status", "--data-dir", "/x"]
                .into_iter()
                .map(str::to_owned),
        )
        .unwrap();
        assert!(matches!(
            command,
            crate::config::Command::Service {
                command: ServiceCommand::Status,
                ..
            }
        ));
    }

    #[test]
    fn properties_are_read_without_value_from_old_and_new_systemd_output() {
        assert_eq!(
            property_value("ActiveState=active\n", "ActiveState").unwrap(),
            "active"
        );
        assert_eq!(
            property_value("FragmentPath=\n", "FragmentPath").unwrap(),
            ""
        );
        // systemd skips an empty value it is not asked to show with --all.
        assert_eq!(property_value("", "DropInPaths").unwrap(), "");
        assert_eq!(
            property_value("ExecStart={ path=/a b ; argv[]=/a b }\n", "ExecStart").unwrap(),
            "{ path=/a b ; argv[]=/a b }"
        );
        assert!(property_value("LoadStateX=loaded\n", "LoadState").is_err());
        assert!(property_value("loaded\n", "LoadState").is_err());
        assert!(property_value("Linger=yes\nLinger=no\n", "Linger").is_err());
    }

    #[test]
    fn no_manager_command_passes_value_which_systemd_before_230_rejects() {
        let f = fixture();
        let dir = f.path().join("data");
        let r = fake(0, true);
        let c = ctx(&r, f.path(), &dir);
        std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
        *r.fragment.lock().unwrap() = c.unit_path.display().to_string();
        let report = c.report().unwrap();
        assert_eq!(report["linger"], "yes", "{report}");
        assert_eq!(report["installed"], true, "{report}");
        let calls = r.calls.lock().unwrap();
        assert!(calls.iter().any(|call| call.contains("-p Linger")));
        assert!(
            !calls.iter().any(|call| call.contains("--value")),
            "{calls:?}"
        );
    }

    #[test]
    fn a_systemd_older_than_240_is_refused_before_anything_changes() {
        assert_eq!(systemd_version("systemd 219\n+PAM"), Some(219));
        assert_eq!(systemd_version("systemd 245 (245.4-4ubuntu3)\n"), Some(245));
        assert_eq!(systemd_version("something else"), None);
        let f = fixture();
        let dir = f.path().join("data");
        let r = fake(0, true);
        *r.systemd_version.lock().unwrap() = 219;
        let error = execute(
            &r,
            ServiceCommand::Install {
                no_start: false,
                allow_dev_binary: true,
            },
            &dir,
            f.path(),
            Path::new("/opt/goat2-host"),
            "test",
            "/bin",
        )
        .unwrap_err();
        assert!(error.contains("systemd 219 is too old"), "{error}");
        assert!(
            !f.path()
                .join(format!("{}.service", unit_base(&dir)))
                .exists()
        );
        let calls = r.calls.lock().unwrap();
        assert_eq!(calls.as_slice(), ["systemctl --version"], "{calls:?}");
    }

    #[test]
    fn a_headless_shell_reaches_the_user_manager_through_run_user() {
        let owned = |dir: &Path| dir == Path::new("/run/user/1000");
        let socket = |bus: &Path| bus == Path::new("/run/user/1000/bus");
        let set = |key, value: &str| (key, Some(std::ffi::OsString::from(value)));
        // SSH or cron without a login session: both are filled in.
        assert_eq!(
            user_manager_env_from(None, None, 1000, &owned, &socket),
            vec![
                set("XDG_RUNTIME_DIR", "/run/user/1000"),
                set("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus"),
            ]
        );
        // A session that has them keeps them.
        assert!(
            user_manager_env_from(
                Some("/run/user/1000".into()),
                Some("unix:path=/run/user/1000/bus".into()),
                1000,
                &owned,
                &socket
            )
            .is_empty()
        );
        // su keeps the caller's folder and bus: both are replaced with this user's.
        assert_eq!(
            user_manager_env_from(
                Some("/run/user/0".into()),
                Some("unix:path=/run/user/0/bus".into()),
                1000,
                &owned,
                &socket
            ),
            vec![
                set("XDG_RUNTIME_DIR", "/run/user/1000"),
                set("DBUS_SESSION_BUS_ADDRESS", "unix:path=/run/user/1000/bus"),
            ]
        );
        // No folder of this user's (no manager, or someone else's): nothing is invented, and a
        // foreign or stale inherited pair is removed, never passed on.
        assert!(user_manager_env_from(None, None, 1000, &|_| false, &socket).is_empty());
        assert_eq!(
            user_manager_env_from(
                Some("/run/user/0".into()),
                Some("unix:path=/run/user/0/bus".into()),
                1000,
                &|_| false,
                &socket
            ),
            vec![
                ("XDG_RUNTIME_DIR", None),
                ("DBUS_SESSION_BUS_ADDRESS", None)
            ]
        );
        // A replaced folder without a bus socket: the folder only, and the old bus is dropped
        // (systemctl uses the manager's private socket in the folder).
        assert_eq!(
            user_manager_env_from(
                Some("/run/user/0".into()),
                Some("unix:path=/run/user/0/bus".into()),
                1000,
                &owned,
                &|_| false
            ),
            vec![
                set("XDG_RUNTIME_DIR", "/run/user/1000"),
                ("DBUS_SESSION_BUS_ADDRESS", None)
            ]
        );
        assert_eq!(
            user_manager_env_from(None, None, 1000, &owned, &|_| false),
            vec![set("XDG_RUNTIME_DIR", "/run/user/1000")]
        );
    }
    #[cfg(unix)]
    #[test]
    fn the_service_account_comes_from_the_password_database() {
        // SAFETY: geteuid has no preconditions.
        let account = account_of(unsafe { libc::geteuid() }).expect("this account exists");
        assert!(!account.name.is_empty());
        assert!(account.home.is_absolute());
    }

    /// A user manager: `None` does not answer at all; `Some(version)` answers, and its `UnitPath`
    /// read gives the first field.
    struct UnitPathRunner(Result<String, ()>, Option<u32>);
    impl ManagerRunner for UnitPathRunner {
        fn run(&self, program: &str, args: &[&str], _: Duration) -> Result<Output, RunError> {
            let Some(version) = self.1 else {
                return Err(RunError::Failed("no manager".into()));
            };
            if args == ["--user", "show-environment"] {
                return Ok(Output {
                    stdout: "HOME=/home/a user\n".into(),
                });
            }
            if args == ["--version"] {
                return Ok(Output {
                    stdout: format!("systemd {version} ({version})\n"),
                });
            }
            assert_eq!(program, "busctl");
            assert_eq!(args.last(), Some(&"UnitPath"));
            self.0
                .clone()
                .map(|stdout| Output { stdout })
                .map_err(|()| RunError::Failed("unknown option --json".into()))
        }
    }
    fn answers(unit_path: String) -> UnitPathRunner {
        UnitPathRunner(Ok(unit_path), Some(255))
    }

    #[test]
    fn the_unit_folder_is_one_the_user_manager_reads() {
        let home = Path::new("/home/a user");
        let unit_path = |paths: &[&str]| json!({"type": "as", "data": paths}).to_string();
        let manager = answers(unit_path(&[
            "/home/a user/.config/systemd/user.control",
            "/run/user/1000/systemd/transient",
            "/home/a user/.config/systemd/user",
            "/etc/systemd/user",
            "/home/a user/.local/share/systemd/user",
        ]));
        // Default: the manager reads ~/.config/systemd/user (a path with a space stays whole).
        assert_eq!(
            resolve_unit_dir(&manager, None, home).unwrap(),
            Some(home.join(".config/systemd/user"))
        );
        // The shell's XDG_CONFIG_HOME is not the manager's: the manager's folder wins.
        assert_eq!(
            resolve_unit_dir(&manager, Some("/elsewhere".into()), home).unwrap(),
            Some(home.join(".config/systemd/user"))
        );
        // The manager started with the same XDG_CONFIG_HOME: that folder is used.
        let custom = answers(unit_path(&["/cfg/systemd/user", "/etc/systemd/user"]));
        assert_eq!(
            resolve_unit_dir(&custom, Some("/cfg".into()), home).unwrap(),
            Some(PathBuf::from("/cfg/systemd/user"))
        );
        // No folder under the home the manager reads: refused.
        let system_only = answers(unit_path(&["/etc/systemd/user"]));
        assert!(resolve_unit_dir(&system_only, None, home).is_err());
        let untyped = answers(json!({"type": "s", "data": "/x"}).to_string());
        assert!(resolve_unit_dir(&untyped, None, home).is_err());
        // A manager that answers but whose UnitPath cannot be read is an error, never "unavailable"
        // (which would start a keepalive beside it); an old one gets the version refusal.
        let unreadable = UnitPathRunner(Err(()), Some(255));
        assert!(resolve_unit_dir(&unreadable, None, home).is_err());
        let old = UnitPathRunner(Err(()), Some(219));
        let error = resolve_unit_dir(&old, None, home).unwrap_err();
        assert!(error.contains("systemd 219 is too old"), "{error}");
        // No manager answers: the folder is unknown, whatever the shell says.
        let none = UnitPathRunner(Err(()), None);
        assert_eq!(resolve_unit_dir(&none, None, home).unwrap(), None);
        assert_eq!(
            resolve_unit_dir(&none, Some("/cfg".into()), home).unwrap(),
            None
        );
        let report = manager_unavailable_report(Path::new("/nonexistent/goat2-data"));
        assert_eq!(report["installed"], Value::Null);
        assert_eq!(report["running"], false);
        assert_eq!(report["problems"], json!(["user-manager-unavailable"]));
    }
}
