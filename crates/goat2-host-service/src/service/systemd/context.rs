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
pub(super) const FIXED_PROCESS_PROPERTIES: &[(&str, &str)] = &[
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

pub(super) struct Context<'a> {
    pub(super) runner: &'a dyn ManagerRunner,
    pub(super) deadline: Instant,
    pub(super) dir: &'a Path,
    pub(super) unit_path: PathBuf,
    pub(super) unit: String,
    pub(super) user: String,
}
impl Context<'_> {
    pub(super) fn remaining(&self) -> Result<Duration, String> {
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| "service command timed out after 60 seconds".into())
    }
    pub(super) fn run(&self, program: &str, args: &[&str]) -> Result<String, String> {
        let timeout = self.remaining()?.min(Duration::from_secs(10));
        self.runner
            .run(program, args, timeout)
            .map(|o| o.stdout)
            .map_err(|e| format!("{program} {}: {e:?}", args.join(" ")))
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
        let raw = self.run("systemctl", &["--version"])?;
        supported_systemd(&raw)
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
    pub(super) fn verify_fragment(&self) -> Result<(), String> {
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
    /// Compare the loaded job with the verified or rendered unit, including typed argv.
    pub(super) fn verify_loaded_values(&self, body: &str) -> Result<(), String> {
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
    pub(super) fn account_home(&self) -> Result<PathBuf, String> {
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
    pub(super) fn account_home(&self) -> Result<PathBuf, String> {
        Err("account home unavailable".into())
    }
    /// Compares every entry in EMPTY_ARRAY_PROPERTIES, EMPTY_SCALAR_PROPERTIES and
    /// FIXED_PROCESS_PROPERTIES, plus WorkingDirectory against the account home. Loaded
    /// output modes must be append. Systemd 255 does not expose loaded append paths;
    /// configured paths are checked only through the exact locked on-disk unit body.
    pub(super) fn verify_process_properties(&self) -> Result<(), String> {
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
    pub(super) fn report(&self) -> Result<Value, String> {
        let timeout = self.remaining()?.min(Duration::from_secs(2));
        self.report_with(self.runner.host_status(self.dir, timeout))
    }
    pub(super) fn require_idle(&self, allow_activating: bool) -> Result<(), String> {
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
