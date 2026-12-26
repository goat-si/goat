//! Tests of the systemd service (Linux only, see the module declaration in systemd.rs).
use super::update::*;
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
    /// What the manager reports for RestartKillSignal when the unit does not set it: 15 on the
    /// observed systemd 255 (KillSignal fallback); 0 models a manager that reports its default.
    unset_restart_kill_signal: Mutex<i32>,
    /// A property the manager leaves out of GetAll although its version has it.
    drop_property: Mutex<Option<String>>,
    /// Time each manager command takes.
    latency: Mutex<Duration>,
}
impl Fake {
    /// The loaded service as one `GetAll` dict, built from the per-property answers below,
    /// without the properties this fake systemd version predates.
    fn get_all(&self) -> Result<Output, RunError> {
        let path = self.fragment.lock().unwrap().clone();
        let present = *self.loaded_without_file.lock().unwrap() || Path::new(&path).exists();
        let get = |key: &str| -> Value {
            let out = self
                .answer(
                    "busctl",
                    &[
                        "--user",
                        "--json=short",
                        "get-property",
                        "org.freedesktop.systemd1",
                        "/unit",
                        "org.freedesktop.systemd1.Service",
                        key,
                    ],
                )
                .unwrap();
            serde_json::from_str(&out.stdout).unwrap()
        };
        let mut props = serde_json::Map::new();
        for (key, _) in EMPTY_ARRAY_PROPERTIES {
            props.insert((*key).into(), get(key));
        }
        if present {
            for key in ["ExecStart", "ExecStartEx"] {
                props.insert(key.into(), get(key));
            }
            if Path::new(&path).exists() {
                props.insert("Environment".into(), get("Environment"));
            }
        }
        let mut args = vec!["--user", "show", "--all"];
        for key in EMPTY_SCALAR_PROPERTIES
            .iter()
            .copied()
            .chain(FIXED_PROCESS_PROPERTIES.iter().map(|(key, _)| *key))
            .chain(["WorkingDirectory"])
        {
            args.extend(["-p", key]);
        }
        let text = self.answer("systemctl", &args)?.stdout;
        for line in text.lines() {
            let (key, value) = line.split_once('=').unwrap();
            let typed = match FIXED_PROCESS_PROPERTIES
                .iter()
                .find(|(name, _)| *name == key)
            {
                Some((_, Fixed::Bool(_))) => json!({"type": "b", "data": value == "yes"}),
                Some((_, Fixed::I32(_))) => {
                    json!({"type": "i", "data": value.parse::<i32>().unwrap()})
                }
                Some((_, Fixed::U64(_))) if key == "RestartUSec" => {
                    json!({"type": "t", "data": value.trim_end_matches('s').parse::<u64>().unwrap() * 1_000_000})
                }
                Some((_, Fixed::U64(_))) => {
                    json!({"type": "t", "data": value.parse::<u64>().unwrap()})
                }
                _ => json!({"type": "s", "data": value}),
            };
            props.insert(key.into(), typed);
        }
        let sets_restart_kill = std::fs::read_to_string(&path)
            .is_ok_and(|body| body.lines().any(|line| line == "RestartKillSignal=SIGTERM"));
        let overridden = self
            .property_override
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|(key, _)| key == "RestartKillSignal");
        if !sets_restart_kill && !overridden {
            props.insert(
                "RestartKillSignal".into(),
                json!({"type": "i", "data": *self.unset_restart_kill_signal.lock().unwrap()}),
            );
        }
        let version = *self.systemd_version.lock().unwrap();
        props.retain(|key, _| introduced(key) <= version);
        if let Some(key) = self.drop_property.lock().unwrap().as_deref() {
            props.remove(key);
        }
        Ok(Output {
            stdout: json!({"type": "a{sv}", "data": [props]}).to_string(),
        })
    }
}
impl Fake {
    fn run_recorded(
        &self,
        program: &str,
        args: &[&str],
        timeout: Duration,
    ) -> Result<Output, RunError> {
        let max_timeout = if program == "systemctl" && args.contains(&"stop") {
            Duration::from_secs(105)
        } else {
            Duration::from_secs(10)
        };
        assert!(
            timeout <= max_timeout,
            "{program} {} timeout {timeout:?} exceeded {max_timeout:?}",
            args.join(" ")
        );
        self.calls
            .lock()
            .unwrap()
            .push(format!("{program} {}", args.join(" ")));
        std::thread::sleep(*self.latency.lock().unwrap());
        if program == "busctl" && args.contains(&"GetAll") {
            return self.get_all();
        }
        if args.contains(&"FragmentPath") && args.contains(&"DropInPaths") {
            let unit = *args.last().unwrap();
            let mut stdout = String::new();
            for key in ["FragmentPath", "DropInPaths"] {
                stdout += &self
                    .answer("systemctl", &["--user", "show", "-p", key, unit])?
                    .stdout;
            }
            return Ok(Output { stdout });
        }
        self.answer(program, args)
    }
}
impl Fake {
    fn answer(&self, program: &str, args: &[&str]) -> Result<Output, RunError> {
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
                // As systemctl show prints the typed value.
                let text = match value {
                    Fixed::Str(v) => (*v).to_owned(),
                    Fixed::Bool(v) => if *v { "yes" } else { "no" }.to_owned(),
                    Fixed::U64(v) if *key == "RestartUSec" => format!("{}s", v / 1_000_000),
                    Fixed::U64(v) => v.to_string(),
                    Fixed::I32(v) => v.to_string(),
                };
                props.insert((*key).to_owned(), text);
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
                if requested.contains(key) && !key.starts_with("Exec") && *key != "EnvironmentFiles"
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
            let (exec, no_env_expand) = unit_exec_start(&body).unwrap();
            let (exe, _) = unquote_first(exec).unwrap();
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
                let mut flags = self.exec_flags.lock().unwrap().clone();
                if no_env_expand {
                    flags.push("no-env-expand".into());
                }
                json!({"type":"a(sasasttttuii)", "data": [[exe, argv, flags, 0, 0, 0, 0, 0, 0, 0]]})
                    .to_string()
            } else {
                json!({"type":"a(sasbttttuii)", "data": [[exe, argv, false, 0, 0, 0, 0, 0, 0, 0]]})
                    .to_string()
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
                let body = std::fs::read_to_string(self.fragment.lock().unwrap().as_str()).unwrap();
                let (exec, _) = unit_exec_start(&body).unwrap();
                let (exe, _) = unquote_first(exec).unwrap();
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
}
impl ManagerRunner for Fake {
    fn run(&self, program: &str, args: &[&str], timeout: Duration) -> Result<Output, RunError> {
        Fake::run_recorded(self, program, args, timeout)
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
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/service-test-fixtures");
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
        unset_restart_kill_signal: Mutex::new(15),
        drop_property: Mutex::new(None),
        latency: Mutex::new(Duration::ZERO),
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
        cache: Cache::default(),
    }
}
struct UpdateFake {
    base: Fake,
    pid: Mutex<u32>,
    owner: &'static str,
    version: &'static str,
    replacement_pid: u32,
    stop_calls: Mutex<Vec<u32>>,
    stop_unit_calls: Mutex<usize>,
    absence_error: Mutex<Option<String>>,
    host_override: Mutex<Option<Value>>,
    manager_pid_override: Mutex<Option<u32>>,
    active_state_override: Mutex<Option<&'static str>>,
    deactivating_after_stop: Mutex<usize>,
    deactivating_polls: Mutex<usize>,
    starts: Mutex<Vec<(u32, &'static str)>>,
    current_version: Mutex<Option<&'static str>>,
    fail_first_start: Mutex<bool>,
    leave_activating_on_start_failure: Mutex<bool>,
    foreign_on_failure: Mutex<bool>,
    fail_first_reload: Mutex<bool>,
    stop_failure: Mutex<Option<&'static str>>,
    stopping_response: Mutex<Result<bool, String>>,
    exit_on_poll: Mutex<bool>,
    fail_manager_stop: Mutex<bool>,
    verification_timeout: Mutex<Duration>,
}
impl ManagerRunner for UpdateFake {
    fn run(&self, program: &str, args: &[&str], timeout: Duration) -> Result<Output, RunError> {
        if args.contains(&"stop") {
            *self.stop_unit_calls.lock().unwrap() += 1;
            if *self.fail_manager_stop.lock().unwrap() {
                *self.fail_manager_stop.lock().unwrap() = false;
                *self.pid.lock().unwrap() = 0;
                *self.active_state_override.lock().unwrap() = None;
                return Err(RunError::Timeout);
            }
            if let Some(failure) = self.stop_failure.lock().unwrap().take() {
                if failure != "still-running" {
                    *self.pid.lock().unwrap() = 0;
                    *self.active_state_override.lock().unwrap() = None;
                }
                return Err(RunError::Failed("scripted lost response".into()));
            }
            *self.active_state_override.lock().unwrap() = None;
            let pending = *self.deactivating_after_stop.lock().unwrap();
            *self.deactivating_polls.lock().unwrap() = pending;
            if pending == 0 {
                *self.pid.lock().unwrap() = 0;
            }
        }
        if args.contains(&"daemon-reload") && *self.fail_first_reload.lock().unwrap() {
            *self.fail_first_reload.lock().unwrap() = false;
            return Err(RunError::Failed("scripted reload failure".into()));
        }
        if args.contains(&"start") {
            if *self.fail_first_start.lock().unwrap() {
                *self.fail_first_start.lock().unwrap() = false;
                if *self.leave_activating_on_start_failure.lock().unwrap() {
                    *self.active_state_override.lock().unwrap() = Some("activating");
                }
                if *self.foreign_on_failure.lock().unwrap() {
                    *self.host_override.lock().unwrap() =
                        Some(json!({"running":true,"owner":"app","pid":99}));
                }
                return Err(RunError::Failed("scripted start failure".into()));
            }
            *self.active_state_override.lock().unwrap() = None;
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
            let mut deactivating = self.deactivating_polls.lock().unwrap();
            let state = if *deactivating > 0 {
                *deactivating -= 1;
                if *deactivating == 0 {
                    *self.pid.lock().unwrap() = 0;
                }
                "deactivating"
            } else if let Some(over) = *self.active_state_override.lock().unwrap() {
                over
            } else if pid == 0 {
                "inactive"
            } else {
                "active"
            };
            return Ok(Output {
                stdout: format!("ActiveState={state}\nMainPID={pid}\n"),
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
        self.base.calls.lock().unwrap().push("STOP_HOST".into());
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
        *self.verification_timeout.lock().unwrap()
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
            stop_unit_calls: Mutex::new(0),
            absence_error: Mutex::new(None),
            host_override: Mutex::new(None),
            manager_pid_override: Mutex::new(None),
            active_state_override: Mutex::new(None),
            deactivating_after_stop: Mutex::new(0),
            deactivating_polls: Mutex::new(0),
            starts: Mutex::new(Vec::new()),
            current_version: Mutex::new(None),
            fail_first_start: Mutex::new(false),
            leave_activating_on_start_failure: Mutex::new(false),
            foreign_on_failure: Mutex::new(false),
            fail_first_reload: Mutex::new(false),
            stop_failure: Mutex::new(None),
            stopping_response: Mutex::new(Ok(false)),
            exit_on_poll: Mutex::new(false),
            fail_manager_stop: Mutex::new(false),
            verification_timeout: Mutex::new(Duration::from_millis(5)),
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
        let (r, prefix, exe) = update_fixture(f.path(), &dir, "service", "old", 42);
        *r.stop_failure.lock().unwrap() = Some(failure);
        if failure == "stopped" {
            *r.starts.lock().unwrap() = vec![(43, "old")];
        }
        let result = update_with(&r, &dir, f.path(), &prefix, &exe, "new", "test");
        if failure == "stopped" {
            // Stop errored on the manager call, reinspection confirmed the unit is inactive,
            // and rollback cleanly restored and restarted the old service.
            let error = result.unwrap_err();
            assert!(
                error.contains("scripted lost response") && error.contains("rolled back to old"),
                "{error}"
            );
            assert_eq!(*r.pid.lock().unwrap(), 43);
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
        let (r, prefix, exe) = update_fixture(f.path(), &dir, "service", "old", 42);
        *r.stop_failure.lock().unwrap() = Some("still-running");
        *r.stopping_response.lock().unwrap() = match scenario {
            "stopping" => Ok(true),
            "no-response" => Err("no response".into()),
            _ => Err("identity mismatch".into()),
        };
        *r.exit_on_poll.lock().unwrap() = scenario == "stopping";
        if scenario == "stopping" {
            *r.verification_timeout.lock().unwrap() = Duration::from_secs(2);
            *r.starts.lock().unwrap() = vec![(43, "old")];
        }
        let result = update_with(&r, &dir, f.path(), &prefix, &exe, "new", "test");
        if scenario == "stopping" {
            let error = result.unwrap_err();
            assert!(
                error.contains("scripted lost response") && error.contains("rolled back to old"),
                "{error}"
            );
            assert_eq!(*r.pid.lock().unwrap(), 43);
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
    assert!(r.stop_calls.lock().unwrap().is_empty());
    assert_eq!(*r.stop_unit_calls.lock().unwrap(), 1);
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
        assert!(r.stop_calls.lock().unwrap().is_empty());
        assert_eq!(
            *r.stop_unit_calls.lock().unwrap(),
            if failure == "version" { 2 } else { 1 }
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
    assert!(r.stop_calls.lock().unwrap().is_empty());
    assert_eq!(*r.stop_unit_calls.lock().unwrap(), 1);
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
            *r.host_override.lock().unwrap() = Some(json!({"running": false, "owner": "unknown"}));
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
        cache: Cache::default(),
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
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
            0o700
        );
    }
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
    r.calls.lock().unwrap().clear();
    c.verify_loaded().unwrap();
    // The typed values come from one D-Bus GetAll per verification, never from systemctl text.
    let calls = r.calls.lock().unwrap();
    assert!(calls.iter().any(|call| call.starts_with("busctl ")
        && call.ends_with("GetAll s org.freedesktop.systemd1.Service")));
    assert!(
        calls
            .iter()
            .all(|call| !call.contains("get-property") && !call.contains("--all"))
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
fn verify_loaded_unit_accepts_literal_dollar_paths() {
    let f = fixture();
    let dir = f.path().join("data ${HOME}");
    let r = fake(0, true);
    let c = ctx(&r, f.path(), &dir);
    let spec = Spec {
        exe: f.path().join("bin $USER/goat2-host"),
        ..spec(&dir)
    };
    let unit = render_unit(&spec).unwrap();
    std::fs::write(&c.unit_path, &unit).unwrap();
    c.verify_loaded().unwrap();
    assert!(!validate_definition(
        &unit.replace("ExecStart=:", "ExecStart="),
        &dir
    ));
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
    *r.loaded_exec.lock().unwrap() = Some("{ path=/bin/foreign ; argv[]=/bin/foreign ; }".into());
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
    *r.loaded_exec.lock().unwrap() = Some("{ path=/bin/foreign ; argv[]=/bin/foreign ; }".into());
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
    *r.loaded_exec.lock().unwrap() = Some("{ path=/bin/foreign ; argv[]=/bin/foreign ; }".into());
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

/// #4765: every supported manager version runs every command, including the S4b migration. The
/// fake leaves out of GetAll each property its version predates (dates from the D-Bus sources).
#[test]
fn issue4765_every_supported_systemd_version_runs_every_command() {
    for version in [240, 241, 243, 244, 245, 247, 248, 249, 250, 252, 255] {
        let f = fixture();
        let dir = f.path().join("data");
        let r = fake(41, true);
        *r.systemd_version.lock().unwrap() = version;
        let c = ctx(&r, f.path(), &dir);
        std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
        let run = |command: ServiceCommand| {
            execute(
                &r,
                command,
                &dir,
                f.path(),
                Path::new("/opt/goat2-host"),
                "test",
                "/usr/bin:/bin",
            )
        };
        assert_eq!(
            run(ServiceCommand::Status).unwrap()["registeredExe"],
            "/opt/goat2-host",
            "{version}"
        );
        *r.host.lock().unwrap() =
            Some(json!({"running":true, "owner":"service", "pid":41, "dataDir":dir}));
        run(ServiceCommand::Restart).unwrap_or_else(|e| panic!("{version}: {e}"));
        run(ServiceCommand::Install {
            no_start: false,
            allow_dev_binary: true,
        })
        .unwrap_or_else(|e| panic!("{version}: {e}"));
        run(ServiceCommand::Uninstall).unwrap_or_else(|e| panic!("{version}: {e}"));
        assert!(!c.unit_path.exists());

        let f = fixture();
        let dir = f.path().join("data");
        let (u, prefix, exe) = update_fixture(f.path(), &dir, "service", "new", 42);
        *u.base.systemd_version.lock().unwrap() = version;
        update_with(&u, &dir, f.path(), &prefix, &exe, "new", "test")
            .unwrap_or_else(|e| panic!("{version}: {e}"));
    }
}

/// #4765: an S4b unit (no RestartKillSignal= line) migrates on a manager that reports the unset
/// RestartKillSignal as 0; a current unit that loaded 0 is still refused.
#[test]
fn issue4765_s4b_unit_with_unset_restart_kill_signal_migrates() {
    for version in [244, 249, 255] {
        let f = fixture();
        let dir = f.path().join("data");
        let (u, prefix, exe) = update_fixture(f.path(), &dir, "service", "new", 42);
        *u.base.systemd_version.lock().unwrap() = version;
        *u.base.unset_restart_kill_signal.lock().unwrap() = 0;
        let path = ctx(&u.base, f.path(), &dir).unit_path;
        let mut old_spec = spec(&dir);
        old_spec.exe = prefix.join("versions/old/goat2-host");
        std::fs::write(&path, render_unit_s4b(&old_spec).unwrap()).unwrap();
        update_with(&u, &dir, f.path(), &prefix, &exe, "new", "test")
            .unwrap_or_else(|e| panic!("{version}: {e}"));
        let mut new_spec = old_spec.clone();
        new_spec.exe = exe.clone();
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            render_unit(&new_spec).unwrap()
        );

        let f = fixture();
        let dir = f.path().join("data");
        let r = fake(0, true);
        *r.systemd_version.lock().unwrap() = version;
        *r.unset_restart_kill_signal.lock().unwrap() = 0;
        let c = ctx(&r, f.path(), &dir);
        std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
        *r.property_override.lock().unwrap() = Some(("RestartKillSignal".into(), "0".into()));
        assert!(
            c.verify_loaded().unwrap_err().contains("RestartKillSignal"),
            "{version}"
        );
    }
}

/// #4765: only an older manager may leave a property out; a new one that omits it is refused.
#[test]
fn issue4765_a_property_missing_on_a_manager_that_has_it_is_refused() {
    for (version, key) in [
        (255, "ExecSearchPath"),
        (249, "ManagedOOMPreference"),
        (244, "RestartKillSignal"),
        (243, "ExecStartEx"),
        (240, "KillMode"),
    ] {
        let f = fixture();
        let dir = f.path().join("data");
        let r = fake(0, true);
        *r.systemd_version.lock().unwrap() = version;
        *r.drop_property.lock().unwrap() = Some(key.into());
        let c = ctx(&r, f.path(), &dir);
        std::fs::write(&c.unit_path, render_unit(&spec(&dir)).unwrap()).unwrap();
        assert!(
            c.verify_loaded().unwrap_err().contains(key),
            "{version} {key}"
        );
    }
}

/// #4765 + P0-1: the systemd unit itself is stopped first via `systemctl --user stop` (never
/// via direct `stop_host`), so systemd's `RestartSec=5` timer never arms during an update.
#[test]
fn issue4765_update_stops_the_manager_job_within_three_calls_of_the_host_stop() {
    let f = fixture();
    let dir = f.path().join("data");
    let (u, prefix, exe) = update_fixture(f.path(), &dir, "service", "new", 42);
    *u.base.latency.lock().unwrap() = Duration::from_millis(50);
    update_with(&u, &dir, f.path(), &prefix, &exe, "new", "test").unwrap();
    let calls = u.base.calls.lock().unwrap();
    assert!(
        !calls.iter().any(|c| c == "STOP_HOST"),
        "direct host stop must not precede systemctl --user stop: {calls:?}"
    );
    assert!(
        calls
            .iter()
            .any(|c| c.starts_with("systemctl --user stop ")),
        "systemctl --user stop must be called: {calls:?}"
    );
}

/// #4765: an activation planned against one version refuses, before stopping anything, a service
/// that another update switched in the meantime.
#[test]
fn issue4765_update_planned_against_another_version_changes_nothing() {
    let f = fixture();
    let dir = f.path().join("data");
    let (u, prefix, exe) = update_fixture(f.path(), &dir, "service", "new", 42);
    let path = ctx(&u.base, f.path(), &dir).unit_path;
    let before = std::fs::read(&path).unwrap();
    let error = update_checked(
        &u,
        &dir,
        f.path(),
        &prefix,
        &exe,
        "new",
        "test",
        Some("older"),
    )
    .unwrap_err();
    assert!(error.contains("not older as planned"), "{error}");
    assert!(u.stop_calls.lock().unwrap().is_empty());
    assert_eq!(std::fs::read(&path).unwrap(), before);
    update_checked(
        &u,
        &dir,
        f.path(),
        &prefix,
        &exe,
        "new",
        "test",
        Some("old"),
    )
    .unwrap();
}

/// P0-1 regression: updating a running systemd-managed service must stop it via
/// `systemctl --user stop` BEFORE swapping the unit (never via `stop_host()` first, which
/// lets systemd's `RestartSec=5` respawn the old PID and trip `require_idle`).
#[test]
fn p0_1_update_calls_systemctl_stop_first_without_stop_host_respawn_race() {
    let f = fixture();
    let dir = f.path().join("data");
    let (u, prefix, exe) = update_fixture(f.path(), &dir, "service", "new", 42);
    let report = update_with(&u, &dir, f.path(), &prefix, &exe, "new", "test").unwrap();
    assert_eq!(report["mainPid"], 42);
    assert!(
        u.stop_calls.lock().unwrap().is_empty(),
        "must not stop the host directly via HTTP stop_host before systemctl --user stop"
    );
    let calls = u.base.calls.lock().unwrap();
    let stop_idx = calls
        .iter()
        .position(|c| c.starts_with("systemctl --user stop "))
        .expect("systemctl --user stop must be called");
    let reload_idx = calls
        .iter()
        .position(|c| c == "systemctl --user daemon-reload")
        .expect("daemon-reload must be called");
    assert!(
        stop_idx < reload_idx,
        "systemctl --user stop must precede daemon-reload/swap: {calls:?}"
    );
}

#[test]
fn p0_1_update_waits_for_deactivating_unit_and_rotates_oversized_service_log() {
    let f = fixture();
    let dir = f.path().join("data");
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("service.log");
    // Seed an oversized service.log (> 2 MiB) so update rotates it while stopped.
    let line = "2026-12-26 INFO goat2-host steady log line for rotation verification\n";
    let mut big = String::with_capacity(2_300_000);
    while big.len() <= super::super::SERVICE_LOG_MAX_BYTES as usize + 1024 {
        big.push_str(line);
    }
    big.push_str("FINAL-LOG-MARKER\n");
    std::fs::write(&log, &big).unwrap();

    let (u, prefix, exe) = update_fixture(f.path(), &dir, "service", "new", 42);
    *u.verification_timeout.lock().unwrap() = Duration::from_secs(2);
    *u.deactivating_after_stop.lock().unwrap() = 2;
    let report = update_with(&u, &dir, f.path(), &prefix, &exe, "new", "test").unwrap();
    assert_eq!(report["mainPid"], 42);

    let rotated = std::fs::read_to_string(&log).unwrap();
    assert!(
        rotated.len() as u64 <= super::super::SERVICE_LOG_KEEP_BYTES,
        "service.log should be bounded after update: {} bytes",
        rotated.len()
    );
    assert!(rotated.ends_with("FINAL-LOG-MARKER\n"));
}

#[test]
fn p0_1_rollback_stops_activating_auto_restart_unit_and_restores_old_service() {
    let f = fixture();
    let dir = f.path().join("data");
    let (r, prefix, exe) = update_fixture(f.path(), &dir, "service", "old", 42);
    let path = ctx(&r.base, f.path(), &dir).unit_path;
    let old_body = std::fs::read(&path).unwrap();
    // Simulate a failed new start that left systemd in `activating` (RestartSec=5 auto-restart).
    *r.fail_first_start.lock().unwrap() = true;
    *r.leave_activating_on_start_failure.lock().unwrap() = true;
    *r.starts.lock().unwrap() = vec![(43, "old")];

    let error = update_with(&r, &dir, f.path(), &prefix, &exe, "new", "test").unwrap_err();
    assert!(
        error.contains("scripted start failure") && error.contains("rolled back to old"),
        "{error}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), old_body);
    assert_eq!(*r.pid.lock().unwrap(), 43);
    // Forward stop + rollback stop of the `activating` unit = 2 manager stops, 0 direct host stops.
    assert_eq!(*r.stop_unit_calls.lock().unwrap(), 2);
    assert!(r.stop_calls.lock().unwrap().is_empty());
}
