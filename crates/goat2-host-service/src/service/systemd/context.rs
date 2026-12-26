//! The loaded-unit checks and manager calls of one service command: [Context].
use super::*;

// D-Bus arrays cannot be verified from `systemctl show`: systemd omits some empty
// arrays and prints others as `[unprintable]`. Check both type and value directly.
pub(super) const EMPTY_ARRAY_PROPERTIES: &[(&str, &str)] = &[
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
pub(super) const EMPTY_SCALAR_PROPERTIES: &[&str] = &[
    "User",
    "Group",
    "RootDirectory",
    "RootImage",
    "PIDFile",
    "RootHashPath",
    "RootHashSignaturePath",
    "RootVerity",
];
/// A loaded scalar's expected D-Bus value, as `busctl --json` prints the variant.
#[derive(Clone, Copy)]
pub(super) enum Fixed {
    Str(&'static str),
    Bool(bool),
    U64(u64),
    I32(i32),
}
impl Fixed {
    pub(super) fn typed(self) -> Value {
        match self {
            Fixed::Str(v) => json!({"type": "s", "data": v}),
            Fixed::Bool(v) => json!({"type": "b", "data": v}),
            Fixed::U64(v) => json!({"type": "t", "data": v}),
            Fixed::I32(v) => json!({"type": "i", "data": v}),
        }
    }
}
pub(super) const FIXED_PROCESS_PROPERTIES: &[(&str, Fixed)] = &[
    ("Type", Fixed::Str("simple")),
    ("KillMode", Fixed::Str("mixed")),
    ("DynamicUser", Fixed::Bool(false)),
    ("RemainAfterExit", Fixed::Bool(false)),
    ("RootDirectoryStartOnly", Fixed::Bool(false)),
    ("OOMPolicy", Fixed::Str("continue")),
    ("Restart", Fixed::Str("always")),
    ("RestartUSec", Fixed::U64(5_000_000)),
    ("CPUWeight", Fixed::U64(1000)),
    ("IOWeight", Fixed::U64(1000)),
    ("MemoryLow", Fixed::U64(1_610_612_736)),
    ("ManagedOOMPreference", Fixed::Str("avoid")),
    ("StandardOutput", Fixed::Str("append")),
    ("StandardError", Fixed::Str("append")),
    ("KillSignal", Fixed::I32(15)),
    ("RestartKillSignal", Fixed::I32(15)),
    ("FinalKillSignal", Fixed::I32(9)),
    ("SendSIGKILL", Fixed::Bool(true)),
    ("SendSIGHUP", Fixed::Bool(false)),
    ("PrivateMounts", Fixed::Bool(false)),
];

/// The first systemd whose `org.freedesktop.systemd1.Service` interface has `key` (found in the
/// tagged `src/core/dbus-*.c` sources; man-page directive dates differ). An older manager omits
/// it from GetAll; every other checked property is present from [MIN_SYSTEMD] on.
pub(super) fn introduced(key: &str) -> u32 {
    match key {
        "ExecCondition" | "ExecStartPreEx" | "ExecStartEx" | "ExecStartPostEx" | "OOMPolicy" => 243,
        "ExecConditionEx" | "ExecReloadEx" | "ExecStopEx" | "ExecStopPostEx"
        | "RestartKillSignal" => 244,
        "RootHash"
        | "RootHashPath"
        | "RootHashSignature"
        | "RootHashSignaturePath"
        | "RootVerity" => 246,
        "RootImageOptions" | "MountImages" => 247,
        "ExecPaths" | "NoExecPaths" | "ManagedOOMPreference" | "ExtensionImages" => 248,
        "ExecSearchPath" => 250,
        "ExtensionDirectories" => 251,
        _ => MIN_SYSTEMD,
    }
}

/// Facts read once per locked command: the manager version and the account home.
#[derive(Default)]
pub(super) struct Cache {
    version: std::cell::OnceCell<u32>,
    home: std::cell::OnceCell<PathBuf>,
}

pub(super) struct Context<'a> {
    pub(super) runner: &'a dyn ManagerRunner,
    pub(super) deadline: Instant,
    pub(super) dir: &'a Path,
    pub(super) unit_path: PathBuf,
    pub(super) unit: String,
    pub(super) user: String,
    pub(super) cache: Cache,
}
impl Context<'_> {
    pub(super) fn remaining(&self) -> Result<Duration, String> {
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| "service command timed out after 60 seconds".into())
    }
    pub(super) fn run_with_timeout(
        &self,
        program: &str,
        args: &[&str],
        timeout: Duration,
    ) -> Result<String, String> {
        self.runner
            .run(program, args, timeout)
            .map(|o| o.stdout)
            .map_err(|e| format!("{program} {}: {e:?}", args.join(" ")))
    }
    pub(super) fn run(&self, program: &str, args: &[&str]) -> Result<String, String> {
        let timeout = self.remaining()?.min(Duration::from_secs(10));
        self.run_with_timeout(program, args, timeout)
    }
    /// Stops the systemd user unit cleanly, disarming `Restart=always` / `RestartSec=5`.
    /// Timeout exceeds systemd's 90 s `DefaultTimeoutStopSec` by 15 s so a host that reaches
    /// `FinalKillSignal=SIGKILL` still finishes cleanly instead of tripping a client timeout.
    pub(super) fn stop_unit(&self) -> Result<(), String> {
        let timeout = self.remaining()?.min(Duration::from_secs(105));
        self.run_with_timeout("systemctl", &["--user", "stop", &self.unit], timeout)?;
        Ok(())
    }
    pub(super) fn prerequisites(&self) -> Result<(), String> {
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
    pub(super) fn show(&self, key: &str) -> Result<String, String> {
        let raw = self.run("systemctl", &["--user", "show", "-p", key, &self.unit])?;
        property_value(&raw, key)
    }
    pub(super) fn linger(&self) -> Result<String, String> {
        let raw = self.run("loginctl", &["show-user", &self.user, "-p", "Linger"])?;
        property_value(&raw, "Linger")
    }
    /// Refuse a systemd older than [MIN_SYSTEMD] before changing anything: the typed checks of the
    /// loaded job need `busctl --json` (systemd 240), and an older manager would fail midway.
    pub(super) fn require_systemd(&self) -> Result<(), String> {
        let version = self.manager_version()?;
        supported_systemd(&format!("systemd {version}"))
    }
    /// The user manager's version, read once per command (see [Cache]).
    pub(super) fn manager_version(&self) -> Result<u32, String> {
        if let Some(version) = self.cache.version.get() {
            return Ok(*version);
        }
        let raw = self.run("systemctl", &["--version"])?;
        let version = systemd_version(&raw).ok_or("cannot read the systemd version")?;
        Ok(*self.cache.version.get_or_init(|| version))
    }
    pub(super) fn definition(&self) -> Result<bool, String> {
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
    pub(super) fn no_dropins(&self) -> Result<(), String> {
        let drops = self.show("DropInPaths")?;
        if !drops.trim().is_empty() {
            return Err("service has systemd drop-ins; refusing to change it".into());
        }
        Ok(())
    }
    /// The loaded definition is our file with no drop-ins, read in one manager call.
    pub(super) fn verify_fragment(&self) -> Result<(), String> {
        let raw = self.run(
            "systemctl",
            &[
                "--user",
                "show",
                "-p",
                "FragmentPath",
                "-p",
                "DropInPaths",
                &self.unit,
            ],
        )?;
        let (mut fragment, mut drops) = (None, None);
        for line in raw.lines().filter(|line| !line.trim().is_empty()) {
            let (slot, value) = match line.split_once('=') {
                Some(("FragmentPath", value)) => (&mut fragment, value),
                Some(("DropInPaths", value)) => (&mut drops, value),
                _ => return Err("unexpected systemd output for FragmentPath".into()),
            };
            if slot.replace(value).is_some() {
                return Err("duplicate systemd output for FragmentPath".into());
            }
        }
        if Path::new(fragment.unwrap_or("").trim()) != self.unit_path {
            return Err(format!(
                "systemd has a different or missing loaded definition for {}; refusing change",
                self.unit
            ));
        }
        if !drops.unwrap_or("").trim().is_empty() {
            return Err("service has systemd drop-ins; refusing to change it".into());
        }
        Ok(())
    }
    pub(super) fn disk_body(&self) -> Result<String, String> {
        if !self.definition()? {
            return Err("service definition is missing".into());
        }
        std::fs::read_to_string(&self.unit_path).map_err(|e| e.to_string())
    }
    pub(super) fn unchanged(&self, expected: &str) -> Result<(), String> {
        if self.disk_body()? != expected {
            return Err("service definition changed during command; refusing change".into());
        }
        Ok(())
    }
    pub(super) fn verify_loaded(&self) -> Result<(), String> {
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
    /// Every property of the loaded service in one typed D-Bus call (`busctl --json` arrived in
    /// systemd 240): a property this manager does not have is absent from the dict.
    pub(super) fn service_properties(&self) -> Result<serde_json::Map<String, Value>, String> {
        let object = format!(
            "/org/freedesktop/systemd1/unit/{}",
            bus_unit_path(&self.unit)
        );
        let raw = self.run(
            "busctl",
            &[
                "--user",
                "--json=short",
                "call",
                "org.freedesktop.systemd1",
                &object,
                "org.freedesktop.DBus.Properties",
                "GetAll",
                "s",
                "org.freedesktop.systemd1.Service",
            ],
        )?;
        let reply: Value =
            serde_json::from_str(&raw).map_err(|_| "cannot parse loaded service properties")?;
        match reply["data"].as_array().map(Vec::as_slice) {
            Some([Value::Object(props)]) if reply["type"] == "a{sv}" => Ok(props.clone()),
            _ => Err("invalid loaded service properties".into()),
        }
    }
    /// The typed value of `key`; `None` only when this manager predates the property.
    fn property<'p>(
        &self,
        props: &'p serde_json::Map<String, Value>,
        key: &str,
    ) -> Result<Option<&'p Value>, String> {
        match props.get(key) {
            Some(value) => Ok(Some(value)),
            None if self.manager_version()? < introduced(key) => Ok(None),
            None => Err(format!(
                "systemd loaded unexpected or unavailable {key}; refusing change"
            )),
        }
    }
    /// Compare the loaded job with the verified or rendered unit, including typed argv.
    pub(super) fn verify_loaded_values(&self, body: &str) -> Result<(), String> {
        let data = self.dir.to_str().ok_or("data directory is not UTF-8")?;
        let props = self.service_properties()?;
        // `systemctl show` flattens argv, so it cannot prove argument boundaries for paths
        // containing spaces. The typed D-Bus property is authoritative for the exact argv.
        let property = self
            .property(&props, "ExecStart")?
            .ok_or("systemd has no loaded ExecStart; refusing change")?;
        let entries = property["data"]
            .as_array()
            .ok_or("invalid systemd ExecStart property")?;
        if entries.is_empty() {
            return Err("systemd has no loaded ExecStart; refusing change".into());
        }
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
        let (exec, no_env_expand) = unit_exec_start(body).ok_or("unit has no ExecStart")?;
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
        // ExecStartEx (systemd 243) exposes execution flags that the legacy ExecStart tuple omits.
        if let Some(start_ex) = self.property(&props, "ExecStartEx")? {
            let extended = start_ex["data"]
                .as_array()
                .filter(|entries| entries.len() == 1)
                .and_then(|entries| entries[0].as_array())
                .ok_or("invalid systemd ExecStartEx")?;
            let flags = if no_env_expand {
                json!(["no-env-expand"])
            } else {
                json!([])
            };
            if start_ex["type"] != "a(sasasttttuii)"
                || extended.first().and_then(Value::as_str) != Some(exe)
                || extended.get(1) != Some(&expected)
                || extended.get(2) != Some(&flags)
            {
                return Err(
                    "systemd loaded foreign ExecStart execution flags; refusing change".into(),
                );
            }
        }
        self.verify_process_properties(&props, body)?;
        let env = self
            .property(&props, "Environment")?
            .ok_or("invalid loaded systemd Environment")?;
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
    /// The account home, read once per command (see [Cache]).
    pub(super) fn account_home(&self) -> Result<PathBuf, String> {
        if let Some(home) = self.cache.home.get() {
            return Ok(home.clone());
        }
        let home = self.read_account_home()?;
        Ok(self.cache.home.get_or_init(|| home).clone())
    }
    #[cfg(unix)]
    fn read_account_home(&self) -> Result<PathBuf, String> {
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
    fn read_account_home(&self) -> Result<PathBuf, String> {
        Err("account home unavailable".into())
    }
    /// Compares every entry in EMPTY_ARRAY_PROPERTIES, EMPTY_SCALAR_PROPERTIES and
    /// FIXED_PROCESS_PROPERTIES, plus WorkingDirectory against the account home, as typed D-Bus
    /// values. A property may be missing only on a manager older than [introduced]. Loaded
    /// output modes must be append; configured paths are checked only through the exact locked
    /// on-disk unit body (systemd 255 does not expose loaded append paths).
    pub(super) fn verify_process_properties(
        &self,
        props: &serde_json::Map<String, Value>,
        body: &str,
    ) -> Result<(), String> {
        let home = self.account_home()?;
        let refuse =
            |key: &str| format!("systemd loaded unexpected or unavailable {key}; refusing change");
        for (key, expected_type) in EMPTY_ARRAY_PROPERTIES {
            if let Some(property) = self.property(props, key)?
                && (property["type"] != *expected_type || property["data"] != json!([]))
            {
                return Err(refuse(key));
            }
        }
        for key in EMPTY_SCALAR_PROPERTIES {
            if let Some(property) = self.property(props, key)?
                && *property != json!({"type": "s", "data": ""})
            {
                return Err(refuse(key));
            }
        }
        // The S4b render has no RestartKillSignal= line; a manager may report that unset value
        // as 0 (its own default) instead of the KillSignal it falls back to.
        let legacy = !body.lines().any(|line| line == "RestartKillSignal=SIGTERM");
        for (key, expected) in FIXED_PROCESS_PROPERTIES {
            if let Some(property) = self.property(props, key)?
                && *property != expected.typed()
                && !(legacy && *key == "RestartKillSignal" && *property == Fixed::I32(0).typed())
            {
                return Err(refuse(key));
            }
        }
        let working = self.property(props, "WorkingDirectory")?;
        if working.map(|p| p["type"] != "s" || p["data"].as_str() != home.to_str()) != Some(false) {
            return Err("systemd loaded a foreign WorkingDirectory; refusing change".into());
        }
        Ok(())
    }
    pub(super) fn mutate(&self, verb: &str) -> Result<(), String> {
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
    pub(super) fn status_advisories(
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
    pub(super) fn report_with(&self, host: Value) -> Result<Value, String> {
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
                let (exec, _) = unit_exec_start(&snapshot.body)?;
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
    pub(super) fn report(&self) -> Result<Value, String> {
        let timeout = self.remaining()?.min(Duration::from_secs(2));
        self.report_with(self.runner.host_status(self.dir, timeout))
    }
    pub(super) fn unit_state(&self) -> Result<(String, u32), String> {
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
        let (mut state, mut pid) = (None, None);
        for line in output.lines().filter(|line| !line.trim().is_empty()) {
            match line.split_once('=') {
                Some(("ActiveState", value)) => {
                    if state.replace(value.trim().to_owned()).is_some() {
                        return Err("duplicate systemd output for ActiveState".into());
                    }
                }
                Some(("MainPID", value)) => {
                    let parsed = value
                        .trim()
                        .parse::<u32>()
                        .map_err(|_| "invalid systemd output for MainPID".to_owned())?;
                    if pid.replace(parsed).is_some() {
                        return Err("duplicate systemd output for MainPID".into());
                    }
                }
                _ => return Err("unexpected systemd output for ActiveState/MainPID".into()),
            }
        }
        let state = state.ok_or("missing systemd output for ActiveState")?;
        let pid = pid.ok_or("missing systemd output for MainPID")?;
        Ok((state, pid))
    }
    /// Waits (bounded by verification timeout and command deadline) until the unit reaches
    /// `inactive` / `dead` / `failed` with `MainPID=0`, any expected old PID has exited, and
    /// no host answers for this data directory.
    pub(super) fn wait_for_inactive(
        &self,
        old_pid: Option<(u32, Option<&str>)>,
    ) -> Result<(), String> {
        let until = Instant::now() + self.runner.verification_timeout().min(self.remaining()?);
        loop {
            let (state, main_pid) = self.unit_state()?;
            let inactive = matches!(state.as_str(), "inactive" | "dead" | "failed");
            let pid_exited = old_pid.is_none_or(|(pid, id)| self.runner.pid_gone(pid, id));
            let mut host_running = None;
            if inactive && main_pid == 0 && pid_exited {
                let host = self
                    .runner
                    .host_status(self.dir, self.remaining()?.min(Duration::from_secs(2)));
                if host["running"] == false {
                    return Ok(());
                }
                host_running = Some(host["running"].clone());
            }
            let remaining = until.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(format!(
                    "service did not become inactive after stop (state={state}, main_pid={main_pid}, pid_exited={pid_exited}, host_running={})",
                    host_running
                        .map(|v| v.to_string())
                        .unwrap_or_else(|| "unchecked".into())
                ));
            }
            self.runner
                .wait_for_stop_poll(remaining.min(Duration::from_millis(200)));
        }
    }
    pub(super) fn require_idle(&self) -> Result<(), String> {
        let (state, main_pid) = self.unit_state()?;
        let host = self
            .runner
            .host_status(self.dir, self.remaining()?.min(Duration::from_secs(2)));
        if !matches!(state.as_str(), "inactive" | "dead" | "failed")
            || main_pid != 0
            || host["running"] != false
        {
            return Err(format!(
                "service or host changed after stop; refusing change (state={state}, main_pid={main_pid}, host_running={})",
                host["running"]
            ));
        }
        Ok(())
    }
}
