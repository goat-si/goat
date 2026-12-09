//! Parsing of the launchd user-service manager's diagnostic output.
//!
//! The grammar deliberately distinguishes the job's `environment` block from launchd's
//! inherited and default environment blocks. Ambiguous output must not authorize mutation.

use std::collections::BTreeMap;

#[derive(Debug, PartialEq, Eq)]
pub struct Job {
    pub program: String,
    pub arguments: Vec<String>,
    pub environment: BTreeMap<String, String>,
    pub state: String,
    pub pid: Option<u32>,
}

/// Parse a successful `launchctl print gui/<uid>/<label>` result. Refuse ambiguous fields.
pub fn parse_job(output: &str) -> Result<Job, String> {
    let mut program = None;
    let mut arguments = None;
    let mut environment = None;
    let mut state = None;
    let mut pid = None;
    let mut lines = output.lines();
    let header = lines.next().ok_or("empty launchctl output")?;
    if !header.starts_with("gui/") || !header.ends_with(" = {") {
        return Err("invalid launchctl job header".into());
    }
    let mut closed = false;
    while let Some(line) = lines.next() {
        if line == "}" {
            closed = true;
            break;
        }
        if let Some(value) = line.strip_prefix("\tprogram = ") {
            set_once(&mut program, value.to_owned(), "program")?;
        } else if let Some(value) = line.strip_prefix("\tstate = ") {
            set_once(&mut state, value.to_owned(), "state")?;
        } else if let Some(value) = line.strip_prefix("\tpid = ") {
            let value = value.parse::<u32>().map_err(|_| "invalid launchctl pid")?;
            if value == 0 {
                return Err("invalid launchctl pid".into());
            }
            set_once(&mut pid, value, "pid")?;
        } else if line == "\targuments = {" {
            let mut values = Vec::new();
            read_block(&mut lines, |line| {
                values.push(line.to_owned());
                Ok(())
            })?;
            set_once(&mut arguments, values, "arguments")?;
        } else if line == "\tenvironment = {" {
            let mut values = BTreeMap::new();
            read_block(&mut lines, |line| {
                let (key, value) = line.split_once(" => ").ok_or("invalid environment entry")?;
                if key.is_empty() || values.insert(key.to_owned(), value.to_owned()).is_some() {
                    return Err("duplicate or empty environment key".into());
                }
                Ok(())
            })?;
            set_once(&mut environment, values, "environment")?;
        }
    }
    if !closed || lines.any(|line| !line.trim().is_empty()) {
        return Err("unterminated or trailing launchctl output".into());
    }
    Ok(Job {
        program: program.ok_or("missing program")?,
        arguments: arguments.ok_or("missing arguments")?,
        environment: environment.ok_or("missing environment")?,
        state: state.ok_or("missing state")?,
        pid,
    })
}

/// A loaded job must match the service definition before any manager mutation.
pub fn verify_loaded(job: &Job, spec: &super::Spec) -> Result<(), String> {
    let exe = spec.exe.to_str().ok_or("non-UTF-8 executable")?;
    let mut expected = vec![exe.to_owned()];
    expected.extend(super::args(spec));
    let unit = format!("{}.plist", super::label(&spec.data_dir));
    if job.program != exe || job.arguments != expected {
        return Err("launchd loaded a foreign program or arguments; refusing change".into());
    }
    if job.environment.get("GOAT2_HOST_OWNER").map(String::as_str) != Some("service")
        || job
            .environment
            .get("GOAT2_SERVICE_UNIT")
            .map(String::as_str)
            != Some(unit.as_str())
    {
        return Err("launchd loaded foreign or missing service markers; refusing change".into());
    }
    Ok(())
}

fn set_once<T>(slot: &mut Option<T>, value: T, field: &str) -> Result<(), String> {
    if slot.replace(value).is_some() {
        return Err(format!("duplicate launchctl {field}"));
    }
    Ok(())
}

fn read_block<'a>(
    lines: &mut impl Iterator<Item = &'a str>,
    mut entry: impl FnMut(&str) -> Result<(), String>,
) -> Result<(), String> {
    for line in lines {
        if line == "\t}" {
            return Ok(());
        }
        entry(line.strip_prefix("\t\t").ok_or("invalid launchctl block")?)?;
    }
    Err("unterminated launchctl block".into())
}

/// The folder of this user's launchd agents under `home`: the host's LaunchAgent is written there
/// only by the explicit service install; the updater only reads it (update::activation).
#[must_use]
pub fn agents_dir(home: &std::path::Path) -> std::path::PathBuf {
    home.join("Library/LaunchAgents")
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAPTURE: &str = include_str!("fixtures/launchctl-macos-capture.txt");

    fn capture(command: &str) -> &'static str {
        CAPTURE
            .split_once(command)
            .unwrap()
            .1
            .split_once("\n[exit code:")
            .unwrap()
            .0
            .trim_start_matches('\n')
    }

    #[test]
    fn captured_running_and_stopped_jobs_are_parsed() {
        let running = parse_job(capture("$ launchctl print gui/$(id -u)/si.goat.pen\n")).unwrap();
        assert_eq!(running.program, "/Users/user/.local/bin/pen");
        assert_eq!(
            running.arguments,
            [
                "/Users/user/.local/bin/pen",
                "up",
                "--foreground",
                "--service"
            ]
        );
        assert_eq!(running.state, "running");
        assert_eq!(running.pid, Some(30983));
        assert_eq!(
            running.environment.get("XPC_SERVICE_NAME").unwrap(),
            "si.goat.pen"
        );
        assert!(!running.environment.contains_key("PATH"));
        let stopped = parse_job(capture(
            "$ launchctl print gui/$(id -u)/local.reap-skycomputeruseclient\n",
        ))
        .unwrap();
        assert_eq!(stopped.state, "not running");
        assert_eq!(stopped.pid, None);
    }

    #[test]
    fn ownership_requires_exact_program_arguments_and_job_environment() {
        let spec = super::super::Spec {
            exe: "/Users/user/bin/goat2-host".into(),
            data_dir: "/Users/user/data".into(),
            port: 0,
            path_env: "/bin".into(),
        };
        let unit = format!("{}.plist", super::super::label(&spec.data_dir));
        let text = format!(
            "gui/501/example = {{\n\tstate = running\n\tprogram = /Users/user/bin/goat2-host\n\targuments = {{\n\t\t/Users/user/bin/goat2-host\n\t\tserve\n\t\t--wait\n\t\t--data-dir\n\t\t/Users/user/data\n\t}}\n\tenvironment = {{\n\t\tGOAT2_HOST_OWNER => service\n\t\tGOAT2_SERVICE_UNIT => {unit}\n\t}}\n\tpid = 42\n}}\n"
        );
        let job = parse_job(&text).unwrap();
        assert!(verify_loaded(&job, &spec).is_ok());
        assert!(
            verify_loaded(
                &parse_job(&text.replace("--wait", "--other")).unwrap(),
                &spec
            )
            .is_err()
        );
        assert!(
            verify_loaded(
                &parse_job(&text.replace("GOAT2_HOST_OWNER => service", "GOAT2_HOST_OWNER => app"))
                    .unwrap(),
                &spec
            )
            .is_err()
        );
        assert!(
            verify_loaded(
                &parse_job(&text.replace("\tenvironment = {", "\tinherited environment = {"))
                    .unwrap_or_else(|_| Job {
                        environment: BTreeMap::new(),
                        ..job
                    }),
                &spec
            )
            .is_err()
        );
    }

    #[test]
    fn foreign_and_ambiguous_output_cannot_supply_markers() {
        let original = capture("$ launchctl print gui/$(id -u)/si.goat.pen\n");
        let spoofed = original.replace(
            "\tdefault environment = {",
            "\tdefault environment = {\n\t\tGOAT2_HOST_OWNER => service",
        );
        let job = parse_job(&spoofed).unwrap();
        assert!(!job.environment.contains_key("GOAT2_HOST_OWNER"));
        assert!(
            parse_job(&original.replace("\tprogram = ", "\tprogram = /foreign\n\tprogram = "))
                .is_err()
        );
        assert!(parse_job("Bad request.\nCould not find service").is_err());
        assert!(parse_job(&original.replace("\tpid = 30983", "\tpid = 0")).is_err());
    }
}

#[cfg(target_os = "macos")]
mod manager {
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
        fn service_stopping(
            &self,
            dir: &Path,
            pid: u32,
            timeout: Duration,
        ) -> Result<bool, String> {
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

    impl Context<'_> {
        fn remaining(&self) -> Result<Duration, String> {
            self.deadline
                .checked_duration_since(Instant::now())
                .filter(|d| !d.is_zero())
                .ok_or_else(|| "service command timed out after 180 seconds".into())
        }
        fn run(&self, program: &str, args: &[&str]) -> Result<String, String> {
            self.run_with_timeout(program, args, Duration::from_secs(10))
        }
        fn run_with_timeout(
            &self,
            program: &str,
            args: &[&str],
            limit: Duration,
        ) -> Result<String, String> {
            self.runner
                .run(program, args, self.remaining()?.min(limit))
                .map(|o| o.stdout)
                .map_err(|e| format!("{program} {}: {e:?}", args.join(" ")))
        }
        fn target(&self) -> String {
            format!("{}/{}", self.domain, self.label)
        }
        fn job(&self) -> Result<Option<Job>, String> {
            let target = self.target();
            match self.runner.run(
                "launchctl",
                &["print", &target],
                self.remaining()?.min(Duration::from_secs(10)),
            ) {
                Ok(out) => {
                    let expected = format!("{target} = {{");
                    if out.stdout.lines().next() != Some(expected.as_str()) {
                        return Err("launchctl returned a different job; refusing change".into());
                    }
                    Ok(Some(parse_job(&out.stdout)?))
                }
                Err(RunError::Failed(message))
                    if message.contains(&format!(
                        "Could not find service \"{}\" in domain for user gui:",
                        self.label
                    )) =>
                {
                    Ok(None)
                }
                Err(e) => Err(format!("cannot inspect launchd job {target}: {e:?}")),
            }
        }
        fn json_file(&self, path: &Path) -> Result<Value, String> {
            let path = path.to_str().ok_or("non-UTF-8 plist path")?;
            let out = self.run("plutil", &["-convert", "json", "-o", "-", path])?;
            serde_json::from_str(&out).map_err(|_| "cannot parse plist JSON".into())
        }
        fn temp(&self, bytes: &[u8]) -> Result<PathBuf, String> {
            let parent = self.plist.parent().ok_or("plist has no parent")?;
            let p = parent.join(format!(".goat2-plist-{}", uuid::Uuid::new_v4().simple()));
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&p)
                .map_err(|e| e.to_string())?;
            if let Err(e) = f
                .write_all(bytes)
                .and_then(|()| f.set_permissions(std::fs::Permissions::from_mode(0o644)))
            {
                let _ = std::fs::remove_file(&p);
                return Err(e.to_string());
            }
            Ok(p)
        }
        fn snapshot(&self) -> Result<Option<Snapshot>, String> {
            let mut file = match std::fs::OpenOptions::new()
                .read(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(&self.plist)
            {
                Ok(f) => f,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(e) => return Err(format!("open plist: {e}")),
            };
            let meta = file.metadata().map_err(|e| e.to_string())?;
            if !meta.is_file() {
                return Err("plist is not a regular file".into());
            }
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
            let tmp = self.temp(&bytes)?;
            let result = self.json_file(&tmp);
            std::fs::remove_file(&tmp).map_err(|e| e.to_string())?;
            let value = result?;
            let argv = value["ProgramArguments"]
                .as_array()
                .ok_or("foreign plist: missing arguments")?;
            let exe = argv
                .first()
                .and_then(Value::as_str)
                .ok_or("foreign plist: missing program")?;
            if Path::new(exe).file_name().and_then(|x| x.to_str()) != Some("goat2-host") {
                return Err("foreign plist program".into());
            }
            let path = value["EnvironmentVariables"]["PATH"]
                .as_str()
                .ok_or("foreign plist PATH")?;
            let port = match argv.as_slice() {
                [_, _, _, _, _] => 0,
                [_, _, _, _, _, flag, p] if flag.as_str() == Some("--port") => p
                    .as_str()
                    .and_then(|p| p.parse().ok())
                    .filter(|p: &u16| *p != 0)
                    .ok_or("foreign plist port")?,
                _ => return Err("foreign plist arguments".into()),
            };
            let spec = Spec {
                exe: exe.into(),
                data_dir: self.dir.into(),
                port,
                path_env: path.into(),
            };
            service::render_plist(&spec)?;
            owned_plist(&value, &spec, &self.label)?;
            Ok(Some(Snapshot {
                file,
                bytes,
                dev: meta.dev(),
                ino: meta.ino(),
                spec,
            }))
        }
        fn loaded(&self, snap: Option<&Snapshot>) -> Result<Option<Job>, String> {
            let job = self.job()?;
            if let Some(job) = &job {
                verify_loaded(
                    job,
                    &snap
                        .ok_or("loaded job without owned plist; refusing change")?
                        .spec,
                )?;
            }
            Ok(job)
        }
        fn enabled(&self) -> Result<bool, String> {
            let out = self.run("launchctl", &["print-disabled", &self.domain])?;
            let needle = format!("\"{}\" => ", self.label);
            let mut found = None;
            for line in out.lines() {
                if let Some(v) = line.trim().strip_prefix(&needle) {
                    if found.is_some() {
                        return Err("ambiguous launchctl disabled state".into());
                    }
                    found = Some(match v {
                        "enabled" => true,
                        "disabled" => false,
                        _ => return Err("unknown launchctl disabled state".into()),
                    });
                }
            }
            if !out.contains("disabled services = {") {
                return Err("invalid launchctl disabled state".into());
            }
            Ok(found.unwrap_or(true))
        }
        fn report(&self) -> Result<Value, String> {
            let snapshot = self.snapshot()?;
            let job = self.loaded(snapshot.as_ref())?;
            let enabled = self.enabled()?;
            let host = self
                .runner
                .host_status(self.dir, self.remaining()?.min(Duration::from_secs(2)));
            let pid = job.as_ref().and_then(|j| j.pid).unwrap_or(0);
            let running = pid != 0
                && job.as_ref().is_some_and(|j| j.state == "running")
                && host["running"] == true
                && host["owner"] == "service"
                && host["pid"].as_u64() == Some(pid.into())
                && host["dataDir"].as_str() == self.dir.to_str();
            let mut problems = Vec::new();
            if snapshot.is_some() && !enabled {
                problems.push("service-disabled");
            }
            if snapshot.is_some() && !running {
                problems.push("service-stopped");
            }
            Ok(
                json!({"installed":snapshot.is_some(),"running":running,"state":if running {"running"} else if snapshot.is_none() {"not installed"} else if host["running"] == true {"held by another host"} else {"inactive"},"manager":"launchd","registeredExe":snapshot.as_ref().map(|s| &s.spec.exe),"name":self.label,"mainPid":pid,"enabled":enabled,"problems":problems,"server":host}),
            )
        }
        fn verify_running(&self, previous: Option<u64>) -> Result<Value, String> {
            let until = Instant::now() + Duration::from_secs(20);
            loop {
                let report = self.report()?;
                if report["running"] == true && previous != report["mainPid"].as_u64() {
                    return Ok(report);
                }
                if Instant::now() >= until {
                    return Err(format!("service did not verify as running: {report}"));
                }
                std::thread::sleep(Duration::from_millis(200).min(self.remaining()?));
            }
        }
        fn checked_job(&self) -> Result<(Snapshot, Option<Job>), String> {
            let snap = self.snapshot()?.ok_or("service is not installed")?;
            let job = self.loaded(Some(&snap))?;
            Ok((snap, job))
        }
        fn unchanged(&self, original: &Snapshot) -> bool {
            let Ok(meta) = std::fs::symlink_metadata(&self.plist) else {
                return false;
            };
            meta.is_file()
                && !meta.file_type().is_symlink()
                && meta.dev() == original.dev
                && meta.ino() == original.ino
                && std::fs::read(&self.plist).is_ok_and(|b| b == original.bytes)
        }
        fn displaced_matches(path: &Path, original: &Snapshot) -> bool {
            let Ok(meta) = std::fs::symlink_metadata(path) else {
                return false;
            };
            let held = original.file.metadata().ok();
            meta.is_file()
                && !meta.file_type().is_symlink()
                && meta.dev() == original.dev
                && meta.ino() == original.ino
                && held.is_some_and(|m| m.dev() == original.dev && m.ino() == original.ino)
                && std::fs::read(path).is_ok_and(|b| b == original.bytes)
        }
        fn replace(&self, tmp: &Path, original: Option<&Snapshot>) -> Result<(), String> {
            self.runner.before_boundary(
                if original.is_some() {
                    "replace"
                } else {
                    "create"
                },
                &self.plist,
            );
            if let Some(original) = original {
                rename(tmp, &self.plist, libc::RENAME_SWAP)?;
                if !Self::displaced_matches(tmp, original) {
                    return Err(format!(
                        "plist changed at replacement; preserve {} and {}",
                        self.plist.display(),
                        tmp.display()
                    ));
                }
                std::fs::remove_file(tmp).map_err(|e| e.to_string())?;
            } else {
                rename(tmp, &self.plist, libc::RENAME_EXCL)?;
            }
            Ok(())
        }
        fn remove(&self, original: &Snapshot) -> Result<(), String> {
            let saved = self
                .plist
                .parent()
                .ok_or("plist has no parent")?
                .join(format!(".goat2-remove-{}", uuid::Uuid::new_v4().simple()));
            self.runner.before_boundary("remove", &self.plist);
            rename(&self.plist, &saved, libc::RENAME_EXCL)?;
            if !Self::displaced_matches(&saved, original) {
                rename(&saved, &self.plist, libc::RENAME_EXCL)
                    .map_err(|e| format!("plist changed; preserve {}: {e}", saved.display()))?;
                return Err("plist changed at removal; refusing change".into());
            }
            std::fs::remove_file(saved).map_err(|e| e.to_string())
        }
        fn safe_host_record(&self) -> Result<(), String> {
            let path = self.dir.join("host.json");
            match std::fs::symlink_metadata(&path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => {}
                _ => {
                    return Err(
                        "host.json cannot be safely inspected; refusing manager change".into(),
                    );
                }
            }
            let bytes = std::fs::read(&path).map_err(|_| "host.json cannot be read")?;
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
            Ok(())
        }
        fn bootstrap(&self) -> Result<(), String> {
            self.safe_host_record()?;
            let snap = self.snapshot()?.ok_or("plist disappeared")?;
            if !self.unchanged(&snap) || self.loaded(Some(&snap))?.is_some() {
                return Err("plist or job changed before bootstrap".into());
            }
            self.run("launchctl", &["enable", &self.target()])?;
            if !self.unchanged(&snap) || self.job()?.is_some() {
                return Err("plist or job changed before bootstrap".into());
            }
            self.run(
                "launchctl",
                &[
                    "bootstrap",
                    &self.domain,
                    self.plist.to_str().ok_or("non-UTF-8 plist")?,
                ],
            )?;
            let (loaded_snapshot, loaded) = self.checked_job()?;
            if loaded.is_none() || !self.unchanged(&loaded_snapshot) {
                return Err("bootstrap did not load owned job".into());
            }
            Ok(())
        }
        /// Whether `launchctl bootout --wait` is available: macOS 15 or later (reported in #4765 for
        /// 13 and 14; an unreadable version takes the portable path).
        fn bootout_waits(&self) -> bool {
            let major = self.macos_major.get_or_init(|| {
                let raw = self.run("sw_vers", &["-productVersion"]).ok()?;
                raw.trim().split('.').next()?.parse().ok()
            });
            major.is_some_and(|major| major >= 15)
        }
        /// Unload the job and wait until it is gone, within the 120 s a graceful exit may take
        /// (ExitTimeOut 90). Without `--wait` the job must be reported absent by `launchctl print`
        /// (any other answer is not absence) and the old pid must have exited.
        fn bootout(&self, pid: Option<u32>) -> Result<(), String> {
            let target = self.target();
            let limit = Duration::from_secs(120);
            if self.bootout_waits() {
                self.run_with_timeout("launchctl", &["bootout", "--wait", &target], limit)?;
                return Ok(());
            }
            let until = Instant::now() + self.remaining()?.min(limit);
            self.run_with_timeout("launchctl", &["bootout", &target], limit)?;
            while self.job()?.is_some() {
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Err(format!(
                        "launchd job {target} is still loaded after bootout; stop remains uncertain"
                    ));
                }
                self.runner
                    .wait_for_stop_poll(left.min(Duration::from_millis(200)));
            }
            if let Some(pid) = pid {
                let left = until.saturating_duration_since(Instant::now());
                self.runner.wait_for_exit(pid, left)?;
            }
            Ok(())
        }
        fn mutate(&self, verb: &str) -> Result<(), String> {
            self.safe_host_record()?;
            let (snap, job) = self.checked_job()?;
            if job.is_none() || !self.unchanged(&snap) {
                return Err("launchd job is not loaded or plist changed".into());
            }
            if verb == "kickstart" {
                self.run("launchctl", &[verb, &self.target()])?;
            } else if verb == "restart" {
                self.run("launchctl", &["kickstart", "-k", &self.target()])?;
            } else if verb == "bootout" {
                self.bootout(job.as_ref().and_then(|job| job.pid))?;
            } else {
                return Err("unsupported launchd mutation".into());
            }
            Ok(())
        }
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
        let from =
            std::ffi::CString::new(from.as_os_str().as_bytes()).map_err(|_| "NUL in path")?;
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
        let root =
            std::fs::canonicalize(prefix).map_err(|e| format!("canonicalize prefix: {e}"))?;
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
    #[allow(clippy::too_many_arguments)] // discipline-allow: suppression-reason update_with plus the planned old version (#4765)
    fn update_checked(
        runner: &dyn LaunchdRunner,
        dir: &Path,
        agent_dir: &Path,
        prefix: &Path,
        exe: &Path,
        version: &str,
        uid: u32,
        expected_old: Option<&str>,
    ) -> Result<Value, String> {
        let new_exe = managed_exe(prefix, exe, Some(version))?;
        let new_dir = new_exe
            .parent()
            .ok_or("managed executable has no version folder")?
            .to_path_buf();
        let label = service::label(dir);
        // The service runs from <prefix>/current/<label>/goat2-host so macOS TCC grants survive
        // updates (stable_install.rs).
        let layout = stable_install::Layout::new(prefix, &label)?;
        let ctx = Context {
            runner,
            dir,
            plist: agent_dir.join(format!("{label}.plist")),
            label,
            domain: format!("gui/{uid}"),
            deadline: Instant::now() + Duration::from_secs(180),
            macos_major: std::cell::OnceCell::new(),
        };
        let _lock = service::lock_unit(
            &agent_dir.join(format!(".{}.goat2.lock", ctx.label)),
            ctx.deadline,
        )?;
        let old = ctx
            .snapshot()?
            .ok_or("service is not installed; update will not install it")?;
        let old_stable = old.spec.exe == layout.exe();
        let old_exe = if old_stable {
            let canonical = std::fs::canonicalize(&old.spec.exe)
                .map_err(|e| format!("canonicalize installed executable: {e}"))?;
            if !std::fs::metadata(&canonical).is_ok_and(|m| m.is_file()) {
                return Err("installed stable executable is not a file".into());
            }
            canonical
        } else {
            managed_exe(prefix, &old.spec.exe, None)?
        };
        if old_exe != old.spec.exe {
            return Err("installed executable path is not canonical; refusing update".into());
        }
        let job = ctx.loaded(Some(&old))?;
        let pid = match &job {
            Some(job) if job.state == "running" && job.pid.is_some() => job.pid,
            Some(job) if job.state == "not running" && job.pid.is_none() => None,
            None => None,
            _ => return Err("ambiguous launchd service state; refusing update".into()),
        };
        let host = runner.host_status(dir, ctx.remaining()?.min(Duration::from_secs(2)));
        if let Some(pid) = pid {
            if host["running"] != true
                || host["owner"] != "service"
                || host["pid"].as_u64() != Some(u64::from(pid))
                || host["dataDir"].as_str() != dir.to_str()
            {
                return Err(
                    "running host does not match the loaded service; refusing update".into(),
                );
            }
        } else {
            if host["running"] != false {
                return Err("host status is not idle; refusing update".into());
            }
            runner.ensure_host_absent(dir)?;
        }
        let old_version = if pid.is_some() {
            Some(
                host["version"]
                    .as_str()
                    .filter(|v| !v.is_empty())
                    .ok_or("running service has no version; refusing update")?
                    .to_owned(),
            )
        } else if old_stable {
            Some(
                layout
                    .version()?
                    .ok_or("installed stable copy has no version; refusing update")?,
            )
        } else {
            Some(
                old_exe
                    .parent()
                    .and_then(Path::file_name)
                    .and_then(|v| v.to_str())
                    .ok_or("installed version is not UTF-8")?
                    .to_owned(),
            )
        };
        if let Some(expected) = expected_old
            && old_version.as_deref() != Some(expected)
        {
            return Err(format!(
                "the service now runs {}, not {expected} as planned; refusing update",
                old_version.as_deref().unwrap_or("an unknown version")
            ));
        }
        let spec = Spec {
            exe: layout.exe(),
            data_dir: old.spec.data_dir.clone(),
            port: old.spec.port,
            path_env: old.spec.path_env.clone(),
        };
        let body = service::render_plist(&spec)?;
        // Copy the new version beside the stable folder while the old one still runs.
        let mut staged = Some(layout.prepare(&new_dir, version)?);
        let mut warnings: Vec<String> = staged
            .as_ref()
            .and_then(stable_install::Staged::note)
            .map(str::to_owned)
            .into_iter()
            .collect();
        let mut activation: Option<stable_install::Activation> = None;
        if !ctx.unchanged(&old) || ctx.loaded(Some(&old))? != job {
            return Err("service changed before update; refusing stop".into());
        }
        ctx.safe_host_record()?;
        if pid.is_none() {
            runner.ensure_host_absent(dir)?;
        }
        let mut stop_failed = false;
        let update_result = (|| {
            if job.is_some()
                && let Err(error) = ctx.bootout(pid)
            {
                stop_failed = true;
                return Err(error);
            }
            if !ctx.unchanged(&old) || ctx.loaded(Some(&old))?.is_some() {
                return Err("service changed after stop; refusing replacement".into());
            }
            let after_stop = runner.host_status(dir, ctx.remaining()?.min(Duration::from_secs(2)));
            if after_stop["running"] != false {
                return Err("a host is running after service stop; refusing replacement".into());
            }
            runner.ensure_host_absent(dir)?;
            activation = Some(
                staged
                    .take()
                    .ok_or("stable copy was already used")?
                    .activate()?,
            );
            let tmp = ctx.temp(body.as_bytes())?;
            ctx.replace(&tmp, Some(&old))?;
            runner.ensure_host_absent(dir)?;
            ctx.bootstrap()?;
            ctx.mutate("kickstart")?;
            let report = ctx.verify_running(pid.map(u64::from))?;
            if report["server"]["version"].as_str() != Some(version) {
                return Err(format!(
                    "updated service reports unexpected version: {report}"
                ));
            }
            Ok(report)
        })();
        let Err(update_error) = update_result else {
            let mut report = update_result?;
            if let Some(activation) = activation.take()
                && let Err(error) = activation.commit()
            {
                warnings.push(format!(
                    "updated, but the replaced copy was not moved to {} (the next update keeps it there): {error}",
                    layout.previous().display()
                ));
            }
            if !warnings.is_empty() {
                report["warnings"] = json!(warnings);
            }
            return Ok(report);
        };
        let old_version = old_version.expect("old version was established before stopping");
        // Recovery gets its own deadline, but retains the same unit lock.
        let recovery = Context {
            deadline: Instant::now() + Duration::from_secs(180),
            ..ctx
        };
        if stop_failed
            && recovery.unchanged(&old)
            && let Ok(Some(current_job)) = recovery.loaded(Some(&old))
        {
            let host = recovery.runner.host_status(dir, Duration::from_secs(2));
            if Some(&current_job) == job.as_ref()
                && pid.is_some()
                && host["running"] == true
                && host["owner"] == "service"
                && host["pid"].as_u64() == pid.map(u64::from)
                && host["dataDir"].as_str() == dir.to_str()
                && host["version"].as_str() == Some(&old_version)
                && recovery.remaining().and_then(|remaining| {
                    recovery.runner.service_stopping(
                        dir,
                        pid.expect("checked above"),
                        remaining.min(Duration::from_secs(2)),
                    )
                }) == Ok(false)
            {
                // A bootout whose client timed out can still be carried out after this probe (S9c
                // final review P1): nothing was replaced, but never call it a clean abort.
                let dir_arg = dir.display();
                return Err(format!(
                    "update failed: {update_error}; old service still answered unchanged and nothing was replaced, but the stop may still be pending; if 'goat2-host service status --data-dir {dir_arg}' then shows it stopped, run: goat2-host service restart --data-dir {dir_arg}"
                ));
            }
        }
        let mut restore_files = || match activation.take() {
            Some(activation) => activation.revert(),
            None => Ok(()),
        };
        let recovery_result = if stop_failed {
            (|| {
                if !recovery.unchanged(&old) {
                    return Err("service definition changed after uncertain stop".into());
                }
                if let Some(pid) = pid {
                    recovery
                        .runner
                        .wait_for_exit(pid, recovery.remaining()?.min(Duration::from_secs(10)))?;
                }
                let job = recovery.loaded(Some(&old))?;
                if !match &job {
                    None => true,
                    Some(job) => job.state == "not running" && job.pid.is_none(),
                } {
                    return Err("service state is uncertain after stop".into());
                }
                if recovery
                    .runner
                    .host_status(dir, recovery.remaining()?.min(Duration::from_secs(2)))["running"]
                    != false
                {
                    return Err("host state is uncertain after stop".into());
                }
                recovery.runner.ensure_host_absent(dir)?;
                rollback(
                    &recovery,
                    &old,
                    body.as_bytes(),
                    pid,
                    &old_version,
                    &mut restore_files,
                )
            })()
        } else {
            rollback(
                &recovery,
                &old,
                body.as_bytes(),
                pid,
                &old_version,
                &mut restore_files,
            )
        };
        let kept = activation.as_ref().map_or_else(String::new, |a| {
            format!(
                "; the replaced version's files are kept at {}",
                a.aside().display()
            )
        });
        let noted: String = warnings.iter().map(|w| format!("; {w}")).collect();
        match recovery_result {
            Ok(()) => Err(format!(
                "update failed: {update_error}; rolled back to {old_version}{noted}"
            )),
            Err(rollback_error) => {
                let backup = recovery.temp(&old.bytes);
                let dir_arg = shell_quote(&dir.to_string_lossy());
                let target = shell_quote(&recovery.target());
                let plist = shell_quote(&recovery.plist.to_string_lossy());
                let inspect = format!(
                    "launchctl print {target}; goat2-host service status --data-dir {dir_arg}"
                );
                let recovery_instructions = match backup {
                    Ok(backup) => {
                        let restore = format!(
                            "launchctl bootout {target}; cp {} {plist}",
                            shell_quote(&backup.to_string_lossy())
                        );
                        let start = if pid.is_some() {
                            format!(
                                "; launchctl bootstrap {} {plist}; goat2-host service restart --data-dir {dir_arg}",
                                shell_quote(&recovery.domain)
                            )
                        } else {
                            format!(
                                "; to start later: goat2-host service restart --data-dir {dir_arg}"
                            )
                        };
                        format!(
                            "original plist saved at {}; after inspecting and confirming no foreign host is running, recovery commands: {inspect}; {restore}; goat2-host service status --data-dir {dir_arg}{start}",
                            backup.display()
                        )
                    }
                    Err(e) => format!(
                        "could not save original plist for manual recovery: {e}; original executable: {}; inspect with: {inspect}; goat2-host service restart --data-dir {dir_arg}",
                        old.spec.exe.display()
                    ),
                };
                Err(format!(
                    "update failed: {update_error}; rollback failed: {rollback_error}; {recovery_instructions}{kept}{noted}"
                ))
            }
        }
    }

    fn shell_quote(value: &str) -> String {
        format!("'{}'", value.replace('\'', "'\\''"))
    }

    fn rollback(
        ctx: &Context<'_>,
        old: &Snapshot,
        new_bytes: &[u8],
        previous_pid: Option<u32>,
        old_version: &str,
        restore_files: &mut dyn FnMut() -> Result<(), String>,
    ) -> Result<(), String> {
        let current = ctx.snapshot()?.ok_or("plist disappeared during update")?;
        if current.bytes != old.bytes && current.bytes != new_bytes {
            return Err("plist changed during update; refusing rollback".into());
        }
        let job = ctx.loaded(Some(&current))?;
        let host = ctx
            .runner
            .host_status(ctx.dir, ctx.remaining()?.min(Duration::from_secs(2)));
        match &job {
            Some(job) if job.state == "running" && job.pid.is_some() => {
                if host["running"] != true
                    || host["owner"] != "service"
                    || host["pid"].as_u64() != job.pid.map(u64::from)
                    || host["dataDir"].as_str() != ctx.dir.to_str()
                {
                    return Err(
                        "running host does not match loaded service; refusing rollback stop".into(),
                    );
                }
            }
            Some(job) if job.state == "not running" && job.pid.is_none() => {
                if host["running"] != false {
                    return Err("host status is not idle; refusing rollback".into());
                }
                ctx.runner.ensure_host_absent(ctx.dir)?;
            }
            None => {
                if host["running"] != false {
                    return Err("host status is not idle; refusing rollback".into());
                }
                ctx.runner.ensure_host_absent(ctx.dir)?;
            }
            _ => return Err("ambiguous job state; refusing rollback".into()),
        }
        if job.is_some() {
            ctx.mutate("bootout")?;
        }
        if !ctx.unchanged(&current) || ctx.loaded(Some(&current))?.is_some() {
            return Err("service changed during rollback stop".into());
        }
        if ctx
            .runner
            .host_status(ctx.dir, ctx.remaining()?.min(Duration::from_secs(2)))["running"]
            != false
        {
            return Err("host is running after rollback stop".into());
        }
        ctx.runner.ensure_host_absent(ctx.dir)?;
        // Put the old version's files back at the stable path before its definition returns.
        restore_files()?;
        if current.bytes != old.bytes {
            let tmp = ctx.temp(&old.bytes)?;
            ctx.replace(&tmp, Some(&current))?;
        }
        let Some(previous_pid) = previous_pid else {
            return Ok(());
        };
        ctx.bootstrap()?;
        ctx.mutate("kickstart")?;
        let report = ctx.verify_running(Some(u64::from(previous_pid)))?;
        if report["server"]["version"].as_str() != Some(old_version) {
            return Err(format!(
                "restored service reports unexpected version: {report}"
            ));
        }
        Ok(())
    }
    fn execute(
        runner: &dyn LaunchdRunner,
        command: ServiceCommand,
        dir: &Path,
        agent_dir: &Path,
        exe: &Path,
        path: &str,
        uid: u32,
    ) -> Result<Value, String> {
        let label = service::label(dir);
        let ctx = Context {
            runner,
            dir,
            plist: agent_dir.join(format!("{label}.plist")),
            label,
            domain: format!("gui/{uid}"),
            deadline: Instant::now() + Duration::from_secs(180),
            macos_major: std::cell::OnceCell::new(),
        };
        std::fs::create_dir_all(agent_dir).map_err(|e| e.to_string())?;
        let _lock = service::lock_unit(
            &agent_dir.join(format!(".{}.goat2.lock", ctx.label)),
            ctx.deadline,
        )?;
        match command {
            ServiceCommand::Status => ctx.report(),
            ServiceCommand::Install {
                no_start,
                allow_dev_binary,
            } => {
                if !allow_dev_binary && systemd::bad_binary(exe) {
                    return Err("refusing binary under a temporary or cargo target directory; use --allow-dev-binary".into());
                }
                if exe.file_name().and_then(|n| n.to_str()) != Some("goat2-host") {
                    return Err("executable must be named goat2-host".into());
                }
                // A managed install registers its stable copy (stable_install.rs), so TCC grants
                // given to the service keep applying after updates. Any other binary (a dev build,
                // an app bundle's) is registered where it is.
                let (registered, mut staged) = match stable_install::managed_source(exe) {
                    Some(source) => {
                        let layout = stable_install::Layout::new(&source.prefix, &ctx.label)?;
                        // Reuse the stable copy only when its goat2-host is this version's.
                        let staged = if source.dir == layout.dir()
                            || layout.holds(&source.dir, &source.version)
                        {
                            None
                        } else {
                            Some(layout.prepare(&source.dir, &source.version)?)
                        };
                        (layout.exe(), staged)
                    }
                    None => (exe.to_path_buf(), None),
                };
                let mut spec = Spec {
                    exe: registered,
                    data_dir: dir.into(),
                    port: 0,
                    path_env: path.into(),
                };
                let old = ctx.snapshot()?;
                let job = ctx.loaded(old.as_ref())?;
                if no_start && job.is_some() {
                    // The loaded job keeps running as it is: never swap its executable under it,
                    // and keep its saved PATH and port, so only the plist's schema converges
                    // (applied at its next load). The caller's shell PATH is not the service's.
                    if staged.is_some() || old.as_ref().is_some_and(|s| s.spec.exe != spec.exe) {
                        return Err(
                            "loaded service would change; refusing --no-start replacement".into(),
                        );
                    }
                    if let Some(old) = &old {
                        spec.path_env.clone_from(&old.spec.path_env);
                        spec.port = old.spec.port;
                    }
                }
                let body = service::render_plist(&spec)?;
                std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
                if !no_start && job.is_some() {
                    ctx.mutate("bootout")?;
                }
                if old.as_ref().is_some_and(|s| !ctx.unchanged(s)) {
                    return Err("plist changed before replacement".into());
                }
                if let Some(staged) = staged.take() {
                    staged.activate()?.commit()?;
                }
                let tmp = ctx.temp(body.as_bytes())?;
                ctx.replace(&tmp, old.as_ref())?;
                if no_start {
                    return ctx.report();
                }
                ctx.bootstrap()?;
                ctx.mutate("kickstart")?;
                ctx.verify_running(None)
            }
            ServiceCommand::Restart => {
                let (_, job) = ctx.checked_job()?;
                let previous = job.as_ref().and_then(|j| j.pid).map(u64::from);
                if job.is_none() {
                    ctx.bootstrap()?;
                    ctx.mutate("kickstart")?;
                } else {
                    ctx.mutate("restart")?;
                }
                ctx.verify_running(previous)
            }
            ServiceCommand::Uninstall => {
                let Some(original) = ctx.snapshot()? else {
                    ctx.loaded(None)?;
                    return Ok(json!({"installed":false,"running":false}));
                };
                if ctx.loaded(Some(&original))?.is_some() {
                    ctx.mutate("bootout")?;
                }
                if !ctx.unchanged(&original) {
                    return Err("plist changed before removal".into());
                }
                ctx.remove(&original)?;
                Ok(json!({"installed":false,"running":false}))
            }
        }
    }
    #[cfg(test)]
    mod tests {
        use super::*;
        use crate::service::systemd::Output;
        use std::cell::RefCell;

        struct Fake {
            job: RefCell<Option<String>>,
            calls: RefCell<Vec<String>>,
            host: RefCell<Value>,
            bootstrap_job: String,
            bootstrap_host: Option<Value>,
            bootout_delay: Duration,
            contest: bool,
            /// What `sw_vers -productVersion` prints.
            macos: RefCell<&'static str>,
            /// `launchctl print` calls that still find the job after a plain bootout.
            lingers: RefCell<u32>,
            /// The job a plain bootout is still unloading.
            unloading: RefCell<Option<String>>,
            /// What host status answers once a bootout unloaded the job.
            host_after_bootout: RefCell<Option<Value>>,
            /// `launchctl print` fails with this (not absence) after a plain bootout.
            print_error: RefCell<Option<&'static str>>,
        }
        impl ManagerRunner for Fake {
            fn run(
                &self,
                program: &str,
                args: &[&str],
                timeout: Duration,
            ) -> Result<Output, RunError> {
                if program == "plutil" {
                    return ProcessRunner.run(program, args, timeout);
                }
                self.calls
                    .borrow_mut()
                    .push(format!("{program} {}", args.join(" ")));
                if program == "sw_vers" {
                    return Ok(Output {
                        stdout: format!(
                            "{}
",
                            self.macos.borrow()
                        ),
                    });
                }
                match args.first().copied() {
                    Some("print")
                        if self.job.borrow().is_none() && self.print_error.borrow().is_some() =>
                    {
                        Err(RunError::Failed(self.print_error.borrow().unwrap().into()))
                    }
                    Some("print")
                        if *self.lingers.borrow() > 0 && self.unloading.borrow().is_some() =>
                    {
                        *self.lingers.borrow_mut() -= 1;
                        Ok(Output {
                            stdout: self.unloading.borrow().clone().unwrap(),
                        })
                    }
                    Some("print") => self
                        .job
                        .borrow()
                        .clone()
                        .map(|stdout| Output { stdout })
                        .ok_or_else(|| {
                            let label = args[1].rsplit('/').next().unwrap();
                            RunError::Failed(format!(
                                "Could not find service \"{label}\" in domain for user gui: 501"
                            ))
                        }),
                    Some("print-disabled") => Ok(Output {
                        stdout: "disabled services = {\n}\n".into(),
                    }),
                    Some("bootstrap") => {
                        *self.job.borrow_mut() = Some(self.bootstrap_job.clone());
                        if let Some(host) = &self.bootstrap_host {
                            *self.host.borrow_mut() = host.clone();
                        }
                        Ok(Output {
                            stdout: String::new(),
                        })
                    }
                    Some("kickstart") if args.get(1) == Some(&"-k") => {
                        let updated = self
                            .job
                            .borrow()
                            .as_ref()
                            .map(|s| s.replace("\tpid = 42", "\tpid = 43"));
                        *self.job.borrow_mut() = updated;
                        self.host.borrow_mut()["pid"] = json!(43);
                        Ok(Output {
                            stdout: String::new(),
                        })
                    }
                    Some("bootout") => {
                        if timeout < self.bootout_delay {
                            return Err(RunError::Timeout);
                        }
                        let unloading = self.job.borrow_mut().take();
                        if args.get(1) != Some(&"--wait") {
                            *self.unloading.borrow_mut() = unloading;
                        }
                        if let Some(host) = self.host_after_bootout.borrow().clone() {
                            *self.host.borrow_mut() = host;
                        }
                        Ok(Output {
                            stdout: String::new(),
                        })
                    }
                    _ => Ok(Output {
                        stdout: String::new(),
                    }),
                }
            }
            fn host_status(&self, _: &Path, _: Duration) -> Value {
                self.host.borrow().clone()
            }
            fn before_boundary(&self, operation: &str, path: &Path) {
                if self.contest && operation == "replace" {
                    std::fs::write(path, b"foreign edit").unwrap();
                }
            }
        }
        impl LaunchdRunner for Fake {
            fn wait_for_exit(&self, _: u32, _: Duration) -> Result<(), String> {
                if self.job.borrow().is_some() {
                    return Err("old service pid has not exited".into());
                }
                Ok(())
            }
        }
        fn setup() -> (tempfile::TempDir, PathBuf, PathBuf, Spec) {
            let temp = tempfile::tempdir().unwrap();
            let dir = temp.path().join("data");
            let agents = temp.path().join("agents");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::create_dir_all(&agents).unwrap();
            let spec = Spec {
                exe: "/opt/goat2-host".into(),
                data_dir: dir.clone(),
                port: 0,
                path_env: "/bin".into(),
            };
            (temp, dir, agents, spec)
        }
        fn fake(spec: &Spec) -> Fake {
            let label = service::label(&spec.data_dir);
            let job = format!(
                "gui/501/{label} = {{\n\tstate = running\n\tprogram = {}\n\targuments = {{\n\t\t{}\n\t\tserve\n\t\t--wait\n\t\t--data-dir\n\t\t{}\n\t}}\n\tenvironment = {{\n\t\tGOAT2_HOST_OWNER => service\n\t\tGOAT2_SERVICE_UNIT => {label}.plist\n\t}}\n\tpid = 42\n}}\n",
                spec.exe.display(),
                spec.exe.display(),
                spec.data_dir.display()
            );
            Fake {
                job: RefCell::new(Some(job.clone())),
                calls: RefCell::new(Vec::new()),
                host: RefCell::new(
                    json!({"running":true,"owner":"service","pid":42,"dataDir":spec.data_dir}),
                ),
                bootstrap_job: job,
                bootstrap_host: None,
                bootout_delay: Duration::ZERO,
                contest: false,
                macos: RefCell::new("15.0"),
                lingers: RefCell::new(0),
                unloading: RefCell::new(None),
                host_after_bootout: RefCell::new(None),
                print_error: RefCell::new(None),
            }
        }
        fn plist(agents: &Path, spec: &Spec) -> PathBuf {
            agents.join(format!("{}.plist", service::label(&spec.data_dir)))
        }
        fn owned(agents: &Path, spec: &Spec) {
            std::fs::write(plist(agents, spec), service::render_plist(spec).unwrap()).unwrap();
        }
        fn execute_for(
            fake: &Fake,
            cmd: ServiceCommand,
            dir: &Path,
            agents: &Path,
            spec: &Spec,
        ) -> Result<Value, String> {
            execute(fake, cmd, dir, agents, &spec.exe, &spec.path_env, 501)
        }
        fn stopped_update_fixture() -> (
            tempfile::TempDir,
            PathBuf,
            PathBuf,
            PathBuf,
            PathBuf,
            Spec,
            Fake,
        ) {
            let (tmp, dir, agents, mut spec) = setup();
            let prefix = tmp.path().join("prefix");
            let old = prefix.join("versions/old/goat2-host");
            let new = prefix.join("versions/new/goat2-host");
            std::fs::create_dir_all(old.parent().unwrap()).unwrap();
            std::fs::create_dir_all(new.parent().unwrap()).unwrap();
            std::fs::write(&old, b"old").unwrap();
            std::fs::write(&new, b"new").unwrap();
            spec.exe = std::fs::canonicalize(old).unwrap();
            owned(&agents, &spec);
            let mut runner = fake(&spec);
            let stopped = runner
                .job
                .borrow()
                .as_ref()
                .unwrap()
                .replace("state = running", "state = not running")
                .replace("\tpid = 42\n", "");
            *runner.job.borrow_mut() = Some(stopped);
            *runner.host.borrow_mut() = json!({"running": false});
            let mut updated = spec.clone();
            // The updated service runs from its stable copy (stable_install.rs), not versions/new.
            updated.exe = stable(&prefix, &dir).exe();
            runner.bootstrap_job = fake(&updated).bootstrap_job;
            runner.bootstrap_host = Some(
                json!({"running":true,"owner":"service","pid":42,"dataDir":dir,"version":"new"}),
            );
            (tmp, dir, agents, prefix, new, spec, runner)
        }
        fn stable(prefix: &Path, dir: &Path) -> crate::service::stable_install::Layout {
            crate::service::stable_install::Layout::new(prefix, &service::label(dir)).unwrap()
        }
        /// A stopped service registered as `spec` that starts as `started` reporting `version`.
        fn stopped_runner(spec: &Spec, dir: &Path, started: &Spec, version: &str) -> Fake {
            let mut runner = fake(spec);
            let stopped = runner
                .job
                .borrow()
                .as_ref()
                .unwrap()
                .replace("state = running", "state = not running")
                .replace("\tpid = 42\n", "");
            *runner.job.borrow_mut() = Some(stopped);
            *runner.host.borrow_mut() = json!({"running": false});
            runner.bootstrap_job = fake(started).bootstrap_job;
            runner.bootstrap_host = Some(
                json!({"running":true,"owner":"service","pid":42,"dataDir":dir,"version":version}),
            );
            runner
        }
        /// After a first update the service runs `new` from its stable copy; `newer` is published.
        fn stable_update_fixture() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf, PathBuf, Spec)
        {
            let (tmp, dir, agents, prefix, new, spec, runner) = stopped_update_fixture();
            update_with(&runner, &dir, &agents, &prefix, &new, "new", 501).unwrap();
            let newer = prefix.join("versions/newer/goat2-host");
            std::fs::create_dir_all(newer.parent().unwrap()).unwrap();
            std::fs::write(&newer, b"newer").unwrap();
            let mut stable_spec = spec;
            stable_spec.exe = stable(&prefix, &dir).exe();
            (tmp, dir, agents, prefix, newer, stable_spec)
        }

        struct RollbackRunner {
            inner: Fake,
            old_job: String,
            old_host: Value,
            bootstraps: RefCell<usize>,
            foreign_on_failure: bool,
        }
        impl ManagerRunner for RollbackRunner {
            fn run(
                &self,
                program: &str,
                args: &[&str],
                timeout: Duration,
            ) -> Result<Output, RunError> {
                if program == "launchctl" && args.first() == Some(&"bootstrap") {
                    let mut count = self.bootstraps.borrow_mut();
                    *count += 1;
                    if *count == 1 {
                        self.inner
                            .calls
                            .borrow_mut()
                            .push(format!("{program} {}", args.join(" ")));
                        if self.foreign_on_failure {
                            *self.inner.job.borrow_mut() = Some(self.inner.bootstrap_job.clone());
                            *self.inner.host.borrow_mut() =
                                json!({"running": true, "owner": "app", "pid": 99});
                        }
                        return Err(RunError::Failed("scripted bootstrap failure".into()));
                    }
                    self.inner
                        .calls
                        .borrow_mut()
                        .push(format!("{program} {}", args.join(" ")));
                    *self.inner.job.borrow_mut() = Some(self.old_job.clone());
                    *self.inner.host.borrow_mut() = self.old_host.clone();
                    return Ok(Output {
                        stdout: String::new(),
                    });
                }
                let result = self.inner.run(program, args, timeout);
                if program == "launchctl" && args.first() == Some(&"bootout") && result.is_ok() {
                    *self.inner.host.borrow_mut() = json!({"running": false});
                }
                result
            }
            fn host_status(&self, _: &Path, _: Duration) -> Value {
                self.inner.host.borrow().clone()
            }
            fn ensure_host_absent(&self, _: &Path) -> Result<(), String> {
                Ok(())
            }
        }
        impl LaunchdRunner for RollbackRunner {}
        fn running_rollback_fixture(
            foreign_on_failure: bool,
        ) -> (
            tempfile::TempDir,
            PathBuf,
            PathBuf,
            PathBuf,
            PathBuf,
            Spec,
            RollbackRunner,
        ) {
            let (tmp, dir, agents, prefix, new, spec, inner) = stopped_update_fixture();
            let old_job = fake(&spec).bootstrap_job.replace("pid = 42", "pid = 44");
            *inner.job.borrow_mut() = Some(fake(&spec).bootstrap_job);
            *inner.host.borrow_mut() = json!({"running": true, "owner": "service", "pid": 42, "dataDir": dir, "version": "old"});
            let old_host = json!({"running": true, "owner": "service", "pid": 44, "dataDir": dir, "version": "old"});
            (
                tmp,
                dir,
                agents,
                prefix,
                new,
                spec,
                RollbackRunner {
                    inner,
                    old_job,
                    old_host,
                    bootstraps: RefCell::new(0),
                    foreign_on_failure,
                },
            )
        }
        #[test]
        fn status_reports_owned_registration_executable() {
            let (_tmp, dir, agents, _prefix, _new, spec, runner) = stopped_update_fixture();
            let report =
                execute_for(&runner, ServiceCommand::Status, &dir, &agents, &spec).unwrap();
            assert_eq!(report["registeredExe"].as_str(), spec.exe.to_str());
            *runner.job.borrow_mut() = Some(
                fake(&spec)
                    .bootstrap_job
                    .replace(spec.exe.to_str().unwrap(), "/foreign/goat2-host"),
            );
            assert!(execute_for(&runner, ServiceCommand::Status, &dir, &agents, &spec).is_err());
        }

        #[test]
        fn failed_stopped_update_restores_bytes_and_stays_stopped() {
            let (_tmp, dir, agents, prefix, new, spec, inner) = stopped_update_fixture();
            let original = std::fs::read(plist(&agents, &spec)).unwrap();
            let runner = RollbackRunner {
                inner,
                old_job: String::new(),
                old_host: json!({}),
                bootstraps: RefCell::new(0),
                foreign_on_failure: false,
            };
            let error = update_with(&runner, &dir, &agents, &prefix, &new, "new", 501).unwrap_err();
            assert!(error.contains("scripted bootstrap failure"));
            assert!(error.contains("rolled back to old"));
            assert_eq!(std::fs::read(plist(&agents, &spec)).unwrap(), original);
            assert!(runner.inner.job.borrow().is_none());
            assert_eq!(runner.inner.host.borrow()["running"], false);
            assert_eq!(*runner.bootstraps.borrow(), 1);
        }

        #[test]
        fn failed_stopped_rollback_reports_both_errors_and_commands() {
            let (_tmp, dir, agents, prefix, new, _spec, inner) = stopped_update_fixture();
            let runner = RollbackRunner {
                inner,
                old_job: String::new(),
                old_host: json!({}),
                bootstraps: RefCell::new(0),
                foreign_on_failure: true,
            };
            let error = update_with(&runner, &dir, &agents, &prefix, &new, "new", 501).unwrap_err();
            assert!(error.contains("scripted bootstrap failure"));
            assert!(error.contains("rollback failed"));
            assert!(error.contains("refusing rollback stop"));
            assert!(error.contains("launchctl print"));
            assert!(error.contains("launchctl bootout"));
            assert!(error.contains("goat2-host service status"));
            assert!(error.contains("goat2-host service restart"));
        }

        struct LostStop {
            inner: Fake,
            accepted: bool,
            inspect_timeout: bool,
            stopping: Result<bool, String>,
            exits: bool,
        }
        impl ManagerRunner for LostStop {
            fn run(
                &self,
                program: &str,
                args: &[&str],
                timeout: Duration,
            ) -> Result<Output, RunError> {
                if program == "launchctl" && args.first() == Some(&"bootout") {
                    self.inner
                        .calls
                        .borrow_mut()
                        .push("launchctl bootout scripted".into());
                    if self.accepted {
                        *self.inner.job.borrow_mut() = None;
                        *self.inner.host.borrow_mut() = json!({"running": false});
                    }
                    return Err(RunError::Timeout);
                }
                if program == "launchctl"
                    && args.first() == Some(&"print")
                    && self.inspect_timeout
                    && self
                        .inner
                        .calls
                        .borrow()
                        .iter()
                        .any(|c| c == "launchctl bootout scripted")
                {
                    return Err(RunError::Timeout);
                }
                self.inner.run(program, args, timeout)
            }
            fn host_status(&self, _: &Path, _: Duration) -> Value {
                self.inner.host.borrow().clone()
            }
            fn ensure_host_absent(&self, _: &Path) -> Result<(), String> {
                Ok(())
            }
        }
        impl LaunchdRunner for LostStop {
            fn service_stopping(&self, _: &Path, _: u32, _: Duration) -> Result<bool, String> {
                self.stopping.clone()
            }
            fn wait_for_exit(&self, _: u32, _: Duration) -> Result<(), String> {
                if self.exits {
                    *self.inner.job.borrow_mut() = None;
                    *self.inner.host.borrow_mut() = json!({"running": false});
                    Ok(())
                } else {
                    Err("old service pid has not exited; stop remains uncertain".into())
                }
            }
        }
        #[test]
        fn uncertain_stop_recovers_if_accepted_and_reports_unknown_on_inspection_timeout() {
            for inspect_timeout in [false, true] {
                let (_tmp, dir, agents, prefix, new, spec, inner) = stopped_update_fixture();
                let original = std::fs::read(plist(&agents, &spec)).unwrap();
                let runner = LostStop {
                    inner,
                    accepted: true,
                    inspect_timeout,
                    stopping: Ok(true),
                    exits: true,
                };
                let error =
                    update_with(&runner, &dir, &agents, &prefix, &new, "new", 501).unwrap_err();
                assert!(error.contains("Timeout"));
                if inspect_timeout {
                    assert!(error.contains("rollback failed"));
                    assert!(error.contains("launchctl print"));
                    assert!(error.contains("goat2-host service status"));
                } else {
                    assert!(error.contains("rolled back to old"));
                }
                assert_eq!(std::fs::read(plist(&agents, &spec)).unwrap(), original);
            }
        }
        #[test]
        fn uncertain_stop_with_running_unchanged_aborts() {
            let (_tmp, dir, agents, prefix, new, spec, inner) = stopped_update_fixture();
            *inner.job.borrow_mut() = Some(fake(&spec).bootstrap_job);
            *inner.host.borrow_mut() =
                json!({"running":true,"owner":"service","pid":42,"dataDir":dir,"version":"old"});
            let runner = LostStop {
                inner,
                accepted: false,
                inspect_timeout: false,
                stopping: Ok(false),
                exits: false,
            };
            let error = update_with(&runner, &dir, &agents, &prefix, &new, "new", 501).unwrap_err();
            assert!(error.contains("nothing was replaced, but the stop may still be pending"));
            assert!(error.contains("goat2-host service restart"));
            assert!(
                !runner
                    .inner
                    .calls
                    .borrow()
                    .iter()
                    .any(|c| c.starts_with("launchctl bootstrap"))
            );
        }

        #[test]
        fn uncertain_stop_waits_when_host_is_stopping_or_does_not_respond() {
            for (stopping, exits) in [(Ok(true), true), (Err("no response".into()), false)] {
                let (_tmp, dir, agents, prefix, new, spec, inner) = stopped_update_fixture();
                *inner.job.borrow_mut() = Some(fake(&spec).bootstrap_job);
                *inner.host.borrow_mut() = json!({"running":true,"owner":"service","pid":42,"dataDir":dir,"version":"old"});
                let runner = LostStop {
                    inner,
                    accepted: false,
                    inspect_timeout: false,
                    stopping,
                    exits,
                };
                let error =
                    update_with(&runner, &dir, &agents, &prefix, &new, "new", 501).unwrap_err();
                assert!(!error.contains("nothing was replaced, but the stop may still be pending"));
                if exits {
                    assert!(
                        error.contains("rolled back to old")
                            || error.contains("recovery commands:")
                    );
                } else {
                    assert!(error.contains("stop remains uncertain"));
                    assert!(error.contains("recovery commands:"));
                    assert!(
                        !runner
                            .inner
                            .calls
                            .borrow()
                            .iter()
                            .any(|c| c.starts_with("launchctl bootstrap"))
                    );
                }
            }
        }

        #[test]
        fn failed_update_restores_exact_running_definition() {
            let (_tmp, dir, agents, prefix, new, spec, runner) = running_rollback_fixture(false);
            let original = std::fs::read(plist(&agents, &spec)).unwrap();
            let error = update_with(&runner, &dir, &agents, &prefix, &new, "new", 501).unwrap_err();
            assert!(error.contains("scripted bootstrap failure"));
            assert!(error.contains("rolled back to old"));
            assert_eq!(std::fs::read(plist(&agents, &spec)).unwrap(), original);
            assert_eq!(runner.inner.host.borrow()["pid"], 44);
            assert_eq!(*runner.bootstraps.borrow(), 2);
        }
        #[test]
        fn rollback_refuses_to_stop_foreign_host_and_reports_recovery() {
            let (_tmp, dir, agents, prefix, new, _spec, runner) = running_rollback_fixture(true);
            let error = update_with(&runner, &dir, &agents, &prefix, &new, "new", 501).unwrap_err();
            assert!(error.contains("scripted bootstrap failure"));
            assert!(error.contains("rollback failed"));
            assert!(error.contains("refusing rollback stop"));
            assert!(error.contains("recovery commands:"));
            assert_eq!(
                runner
                    .inner
                    .calls
                    .borrow()
                    .iter()
                    .filter(|c| c.starts_with("launchctl bootout "))
                    .count(),
                1
            );
        }

        #[test]
        fn update_stopped_owned_job_and_unloaded_install() {
            for loaded in [true, false] {
                let (_tmp, dir, agents, prefix, new, spec, runner) = stopped_update_fixture();
                if !loaded {
                    *runner.job.borrow_mut() = None;
                }
                let report =
                    update_with(&runner, &dir, &agents, &prefix, &new, "new", 501).unwrap();
                assert_eq!(report["server"]["version"], "new");
                assert_eq!(report["mainPid"], 42);
                let calls = runner.calls.borrow();
                assert_eq!(
                    calls
                        .iter()
                        .filter(|s| s.starts_with("launchctl bootout "))
                        .count(),
                    usize::from(loaded)
                );
                let bootstrap = calls
                    .iter()
                    .position(|s| s.starts_with("launchctl bootstrap "))
                    .unwrap();
                let kickstart = calls
                    .iter()
                    .position(|s| s.starts_with("launchctl kickstart gui/"))
                    .unwrap();
                assert!(bootstrap < kickstart);
                let body = std::fs::read_to_string(plist(&agents, &spec)).unwrap();
                let layout = stable(&prefix, &dir);
                assert!(body.contains(layout.exe().to_str().unwrap()));
                assert!(!body.contains(new.to_str().unwrap()));
                assert_eq!(std::fs::read(layout.exe()).unwrap(), b"new");
                assert_eq!(layout.version().unwrap().as_deref(), Some("new"));
            }
        }

        /// TCC keys grants by path: once on its stable path, an update keeps the registered path,
        /// swaps the files under it and keeps the replaced copy.
        #[test]
        fn update_keeps_the_stable_path_and_keeps_the_replaced_copy() {
            let (_tmp, dir, agents, prefix, newer, spec) = stable_update_fixture();
            let layout = stable(&prefix, &dir);
            let registered = std::fs::read(plist(&agents, &spec)).unwrap();
            assert_eq!(registered, service::render_plist(&spec).unwrap().as_bytes());
            let runner = stopped_runner(&spec, &dir, &spec, "newer");
            let report =
                update_with(&runner, &dir, &agents, &prefix, &newer, "newer", 501).unwrap();
            assert_eq!(report["server"]["version"], "newer");
            assert_eq!(report["registeredExe"].as_str(), layout.exe().to_str());
            assert_eq!(std::fs::read(plist(&agents, &spec)).unwrap(), registered);
            assert_eq!(std::fs::read(layout.exe()).unwrap(), b"newer");
            assert_eq!(layout.version().unwrap().as_deref(), Some("newer"));
            assert_eq!(
                std::fs::read(layout.previous().join("goat2-host")).unwrap(),
                b"new"
            );
        }

        #[test]
        fn failed_update_puts_the_old_stable_copy_back() {
            let (_tmp, dir, agents, prefix, newer, spec) = stable_update_fixture();
            let layout = stable(&prefix, &dir);
            let original = std::fs::read(plist(&agents, &spec)).unwrap();
            let runner = RollbackRunner {
                inner: stopped_runner(&spec, &dir, &spec, "newer"),
                old_job: String::new(),
                old_host: json!({}),
                bootstraps: RefCell::new(0),
                foreign_on_failure: false,
            };
            let error =
                update_with(&runner, &dir, &agents, &prefix, &newer, "newer", 501).unwrap_err();
            assert!(error.contains("scripted bootstrap failure"), "{error}");
            assert!(error.contains("rolled back to new"), "{error}");
            assert_eq!(std::fs::read(plist(&agents, &spec)).unwrap(), original);
            assert_eq!(std::fs::read(layout.exe()).unwrap(), b"new");
            assert_eq!(layout.version().unwrap().as_deref(), Some("new"));
            assert!(!layout.previous().exists());
        }

        #[test]
        fn failed_first_update_leaves_no_stable_copy() {
            let (_tmp, dir, agents, prefix, new, spec, runner) = running_rollback_fixture(false);
            let error = update_with(&runner, &dir, &agents, &prefix, &new, "new", 501).unwrap_err();
            assert!(error.contains("rolled back to old"), "{error}");
            assert!(!stable(&prefix, &dir).dir().exists());
            assert_eq!(
                std::fs::read(plist(&agents, &spec)).unwrap(),
                service::render_plist(&spec).unwrap().as_bytes()
            );
        }

        /// The updater dies (here: panics) after the swap, at the bootstrap.
        struct DiesAtBootstrap(Fake);
        impl ManagerRunner for DiesAtBootstrap {
            fn run(
                &self,
                program: &str,
                args: &[&str],
                timeout: Duration,
            ) -> Result<Output, RunError> {
                assert!(
                    !(program == "launchctl" && args.first() == Some(&"bootstrap")),
                    "updater killed at bootstrap"
                );
                self.0.run(program, args, timeout)
            }
            fn host_status(&self, dir: &Path, timeout: Duration) -> Value {
                self.0.host_status(dir, timeout)
            }
        }
        impl LaunchdRunner for DiesAtBootstrap {}

        /// Review P1: after an update killed between the swap and its verification, a retry that
        /// fails again must still leave the last known-good copy on disk.
        #[test]
        fn an_update_killed_after_the_swap_keeps_the_known_good_copy() {
            let (_tmp, dir, agents, prefix, newer, spec) = stable_update_fixture();
            let layout = stable(&prefix, &dir);
            let dying = DiesAtBootstrap(stopped_runner(&spec, &dir, &spec, "newer"));
            let killed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                update_with(&dying, &dir, &agents, &prefix, &newer, "newer", 501)
            }));
            assert!(killed.is_err());
            assert_eq!(std::fs::read(layout.exe()).unwrap(), b"newer");

            let retry = RollbackRunner {
                inner: stopped_runner(&spec, &dir, &spec, "newer"),
                old_job: String::new(),
                old_host: json!({}),
                bootstraps: RefCell::new(0),
                foreign_on_failure: false,
            };
            let error =
                update_with(&retry, &dir, &agents, &prefix, &newer, "newer", 501).unwrap_err();
            assert!(error.contains("rolled back to newer"), "{error}");
            assert!(error.contains("had replaced version new"), "{error}");
            assert_eq!(
                std::fs::read(layout.previous().join("goat2-host")).unwrap(),
                b"new"
            );
            assert_eq!(std::fs::read(layout.exe()).unwrap(), b"newer");
        }

        #[test]
        fn install_from_a_managed_version_registers_the_stable_path() {
            let (_tmp, dir, agents, prefix, new, spec, runner) = stopped_update_fixture();
            std::fs::remove_file(plist(&agents, &spec)).unwrap();
            *runner.job.borrow_mut() = None;
            let new = std::fs::canonicalize(new).unwrap();
            let install = ServiceCommand::Install {
                no_start: true,
                allow_dev_binary: true,
            };
            let report = execute(&runner, install, &dir, &agents, &new, "/bin", 501).unwrap();
            let layout = stable(&prefix, &dir);
            assert_eq!(report["registeredExe"].as_str(), layout.exe().to_str());
            assert_eq!(std::fs::read(layout.exe()).unwrap(), b"new");
            // Installing again from the stable copy itself changes nothing.
            let install = ServiceCommand::Install {
                no_start: true,
                allow_dev_binary: true,
            };
            let again =
                execute(&runner, install, &dir, &agents, &layout.exe(), "/bin", 501).unwrap();
            assert_eq!(again["registeredExe"].as_str(), layout.exe().to_str());
            assert!(!layout.previous().exists());
        }

        #[test]
        fn no_start_install_never_swaps_files_under_a_loaded_service() {
            let (_tmp, dir, agents, prefix, newer, spec) = stable_update_fixture();
            let layout = stable(&prefix, &dir);
            let original = std::fs::read(plist(&agents, &spec)).unwrap();
            let runner = fake(&spec);
            let newer = std::fs::canonicalize(newer).unwrap();
            let install = ServiceCommand::Install {
                no_start: true,
                allow_dev_binary: true,
            };
            let error = execute(&runner, install, &dir, &agents, &newer, "/bin", 501).unwrap_err();
            assert!(error.contains("refusing --no-start replacement"), "{error}");
            assert_eq!(std::fs::read(layout.exe()).unwrap(), b"new");
            assert_eq!(std::fs::read(plist(&agents, &spec)).unwrap(), original);
        }

        /// What a remote upgrade's activation (host_prepare_upgrade.rs) relies on: under a loaded
        /// service, `restart` restarts the stable copy it already runs, while `install` from the new
        /// version stops the job, swaps that copy and starts it again.
        #[test]
        fn install_switches_a_loaded_service_to_the_new_version_and_restart_does_not() {
            let (_tmp, dir, agents, prefix, newer, spec) = stable_update_fixture();
            let layout = stable(&prefix, &dir);
            let runner = fake(&spec);
            execute(
                &runner,
                ServiceCommand::Restart,
                &dir,
                &agents,
                &spec.exe,
                "/bin",
                501,
            )
            .unwrap();
            assert_eq!(std::fs::read(layout.exe()).unwrap(), b"new");

            let runner = fake(&spec);
            let newer = std::fs::canonicalize(newer).unwrap();
            let install = ServiceCommand::Install {
                no_start: false,
                allow_dev_binary: true,
            };
            let report = execute(&runner, install, &dir, &agents, &newer, "/bin", 501).unwrap();
            assert_eq!(report["running"], true, "{report}");
            assert_eq!(std::fs::read(layout.exe()).unwrap(), b"newer");
            assert_eq!(report["registeredExe"].as_str(), layout.exe().to_str());
            let calls = runner.calls.borrow();
            let at = |p: &str| calls.iter().position(|s| s.starts_with(p)).unwrap();
            assert!(at("launchctl bootout ") < at("launchctl bootstrap "));
            assert!(at("launchctl bootstrap ") < at("launchctl kickstart "));
        }

        #[test]
        fn update_stopped_refuses_unknown_host_and_ambiguous_job() {
            for case in 0..4 {
                let (_tmp, dir, agents, prefix, new, spec, runner) = stopped_update_fixture();
                match case {
                    0 => *runner.host.borrow_mut() = json!({"running": true, "owner": "app"}),
                    1 => *runner.host.borrow_mut() = json!({}),
                    2 => std::fs::write(dir.join("host.json"), b"invalid").unwrap(),
                    _ => {
                        let job = runner
                            .job
                            .borrow()
                            .as_ref()
                            .unwrap()
                            .replace("state = not running", "state = not running\n\tpid = 99");
                        *runner.job.borrow_mut() = Some(job);
                    }
                }
                assert!(update_with(&runner, &dir, &agents, &prefix, &new, "new", 501).is_err());
                assert!(
                    !runner
                        .calls
                        .borrow()
                        .iter()
                        .any(|s| s.starts_with("launchctl bootout ")
                            || s.starts_with("launchctl bootstrap "))
                );
                assert_eq!(
                    std::fs::read(plist(&agents, &spec)).unwrap(),
                    service::render_plist(&spec).unwrap().as_bytes()
                );
            }
        }

        #[test]
        fn update_stopped_rejects_wrong_started_version() {
            let (_tmp, dir, agents, prefix, new, _spec, mut runner) = stopped_update_fixture();
            runner.bootstrap_host.as_mut().unwrap()["version"] = json!("wrong");
            let error = update_with(&runner, &dir, &agents, &prefix, &new, "new", 501).unwrap_err();
            assert!(error.contains("unexpected version"));
        }
        #[test]
        fn update_refuses_another_host_before_stopping_service() {
            let (tmp, dir, agents, mut spec) = setup();
            let prefix = tmp.path().join("prefix");
            let old = prefix.join("versions/old/goat2-host");
            let new = prefix.join("versions/new/goat2-host");
            std::fs::create_dir_all(old.parent().unwrap()).unwrap();
            std::fs::create_dir_all(new.parent().unwrap()).unwrap();
            std::fs::write(&old, b"old").unwrap();
            std::fs::write(&new, b"new").unwrap();
            spec.exe = std::fs::canonicalize(old).unwrap();
            owned(&agents, &spec);
            let runner = fake(&spec);
            runner.host.borrow_mut()["owner"] = json!("app");
            assert!(update_with(&runner, &dir, &agents, &prefix, &new, "new", 501).is_err());
            assert!(!runner.calls.borrow().iter().any(|s| s.contains("bootout")));
            assert_eq!(
                std::fs::read(plist(&agents, &spec)).unwrap(),
                service::render_plist(&spec).unwrap().as_bytes()
            );
        }
        #[test]
        fn update_refuses_executable_outside_requested_version() {
            let (tmp, dir, agents, spec) = setup();
            let prefix = tmp.path().join("prefix");
            let exe = prefix.join("versions/other/goat2-host");
            std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
            std::fs::write(&exe, b"host").unwrap();
            let runner = fake(&spec);
            assert!(update_with(&runner, &dir, &agents, &prefix, &exe, "new", 501).is_err());
            assert!(runner.calls.borrow().is_empty());
        }
        #[test]
        fn previous_render_is_owned_and_converges_without_touching_the_loaded_job() {
            let previous = |agents: &Path, spec: &Spec| {
                std::fs::write(
                    plist(agents, spec),
                    service::render_plist_previous(spec).unwrap(),
                )
                .unwrap()
            };
            let install = ServiceCommand::Install {
                no_start: true,
                allow_dev_binary: true,
            };
            // Loaded job, registration only (the server installer's first step).
            let (_tmp, dir, agents, spec) = setup();
            previous(&agents, &spec);
            let runner = fake(&spec);
            execute_for(&runner, install, &dir, &agents, &spec).unwrap();
            assert_eq!(
                std::fs::read(plist(&agents, &spec)).unwrap(),
                service::render_plist(&spec).unwrap().as_bytes()
            );
            assert!(!runner.calls.borrow().iter().any(|s| s.contains("bootout")
                || s.contains("bootstrap")
                || s.contains("kickstart")));
            // Unloaded job: a normal install rewrites and starts it.
            let (_tmp, dir, agents, spec) = setup();
            previous(&agents, &spec);
            let runner = fake(&spec);
            *runner.job.borrow_mut() = None;
            let install = ServiceCommand::Install {
                no_start: false,
                allow_dev_binary: true,
            };
            execute_for(&runner, install, &dir, &agents, &spec).unwrap();
            assert_eq!(
                std::fs::read(plist(&agents, &spec)).unwrap(),
                service::render_plist(&spec).unwrap().as_bytes()
            );
            // Uninstall still recognizes it.
            let (_tmp, dir, agents, spec) = setup();
            previous(&agents, &spec);
            let runner = fake(&spec);
            execute_for(&runner, ServiceCommand::Uninstall, &dir, &agents, &spec).unwrap();
            assert!(!plist(&agents, &spec).exists());
        }
        #[test]
        fn foreign_plist_is_refused_before_manager_mutation() {
            let (_tmp, dir, agents, spec) = setup();
            std::fs::write(plist(&agents,&spec), b"<plist version=\"1.0\"><dict><key>Label</key><string>foreign</string></dict></plist>").unwrap();
            let runner = fake(&spec);
            assert!(execute_for(&runner, ServiceCommand::Uninstall, &dir, &agents, &spec).is_err());
            assert!(runner.calls.borrow().is_empty());
            assert!(plist(&agents, &spec).exists());
        }
        #[test]
        fn loaded_foreign_arguments_are_refused_before_bootout() {
            let (_tmp, dir, agents, spec) = setup();
            owned(&agents, &spec);
            let runner = fake(&spec);
            let foreign = runner
                .job
                .borrow()
                .as_ref()
                .map(|s| s.replace("\t\t--wait", "\t\t--other"));
            *runner.job.borrow_mut() = foreign;
            assert!(execute_for(&runner, ServiceCommand::Uninstall, &dir, &agents, &spec).is_err());
            assert!(!runner.calls.borrow().iter().any(|s| s.contains("bootout")));
            assert!(plist(&agents, &spec).exists());
        }
        #[test]
        fn status_requires_host_pid_to_match_job() {
            let (_tmp, dir, agents, spec) = setup();
            owned(&agents, &spec);
            let runner = fake(&spec);
            runner.host.borrow_mut()["pid"] = json!(43);
            let status =
                execute_for(&runner, ServiceCommand::Status, &dir, &agents, &spec).unwrap();
            assert_eq!(status["mainPid"], 42);
            assert_eq!(status["running"], false);
        }
        #[test]
        fn uninstall_removes_only_owned_plist_and_keeps_data() {
            let (_tmp, dir, agents, spec) = setup();
            owned(&agents, &spec);
            std::fs::write(dir.join("keep"), b"important").unwrap();
            let runner = fake(&spec);
            let status =
                execute_for(&runner, ServiceCommand::Uninstall, &dir, &agents, &spec).unwrap();
            assert_eq!(status["installed"], false);
            assert!(!plist(&agents, &spec).exists());
            assert_eq!(std::fs::read(dir.join("keep")).unwrap(), b"important");
            assert!(runner.calls.borrow().iter().any(|s| s.contains("bootout")));
        }
        #[test]
        fn delayed_bootout_gets_enough_time_for_graceful_exit() {
            let (_tmp, dir, agents, spec) = setup();
            owned(&agents, &spec);
            let mut runner = fake(&spec);
            // A simulated 119-second stop fails immediately if the caller's timeout is shorter.
            runner.bootout_delay = Duration::from_secs(119);
            let report =
                execute_for(&runner, ServiceCommand::Uninstall, &dir, &agents, &spec).unwrap();
            assert_eq!(report["installed"], false);
            assert!(!plist(&agents, &spec).exists());
        }

        #[test]
        fn bootstrap_uses_plain_kickstart_and_loaded_restart_uses_force() {
            let (_tmp, dir, agents, spec) = setup();
            let runner = fake(&spec);
            *runner.job.borrow_mut() = None;
            let installed = execute_for(
                &runner,
                ServiceCommand::Install {
                    no_start: false,
                    allow_dev_binary: true,
                },
                &dir,
                &agents,
                &spec,
            )
            .unwrap();
            assert_eq!(installed["mainPid"], 42);
            let target = format!("gui/501/{}", service::label(&dir));
            let calls = runner.calls.borrow();
            let bootstrap = calls
                .iter()
                .position(|s| s.starts_with("launchctl bootstrap "))
                .unwrap();
            let kickstart = calls
                .iter()
                .position(|s| s == &format!("launchctl kickstart {target}"))
                .unwrap();
            assert!(bootstrap < kickstart);
            assert!(
                !calls
                    .iter()
                    .any(|s| s.starts_with("launchctl kickstart -k "))
            );
            drop(calls);
            let restarted =
                execute_for(&runner, ServiceCommand::Restart, &dir, &agents, &spec).unwrap();
            assert_eq!(restarted["mainPid"], 43);
            assert!(
                runner
                    .calls
                    .borrow()
                    .iter()
                    .any(|s| s == &format!("launchctl kickstart -k {target}"))
            );
        }

        #[test]
        fn restart_after_unloaded_install_bootstraps_with_plain_kickstart() {
            let (_tmp, dir, agents, spec) = setup();
            owned(&agents, &spec);
            let runner = fake(&spec);
            *runner.job.borrow_mut() = None;
            let report =
                execute_for(&runner, ServiceCommand::Restart, &dir, &agents, &spec).unwrap();
            assert_eq!(report["mainPid"], 42);
            let calls = runner.calls.borrow();
            assert!(calls.iter().any(|s| s.starts_with("launchctl bootstrap ")));
            assert!(
                calls
                    .iter()
                    .any(|s| s.starts_with("launchctl kickstart gui/"))
            );
            assert!(
                !calls
                    .iter()
                    .any(|s| s.starts_with("launchctl kickstart -k "))
            );
        }

        #[test]
        fn contested_swap_never_swaps_back_or_unlinks_the_displaced_file() {
            let (_tmp, dir, agents, spec) = setup();
            owned(&agents, &spec);
            let mut runner = fake(&spec);
            runner.contest = true;
            *runner.job.borrow_mut() = None;
            let result = execute_for(
                &runner,
                ServiceCommand::Install {
                    no_start: true,
                    allow_dev_binary: true,
                },
                &dir,
                &agents,
                &spec,
            );
            assert!(result.unwrap_err().contains("plist changed at replacement"));
            assert_eq!(
                std::fs::read(plist(&agents, &spec)).unwrap(),
                service::render_plist(&spec).unwrap().as_bytes()
            );
            assert!(
                std::fs::read_dir(&agents)
                    .unwrap()
                    .any(|e| std::fs::read(e.unwrap().path()).is_ok_and(|b| b == b"foreign edit"))
            );
        }

        /// #4765: an activation planned against one version refuses, before any change, a service
        /// another update switched in the meantime.
        #[test]
        fn issue4765_update_planned_against_another_version_changes_nothing() {
            let (_tmp, dir, agents, prefix, new, spec, runner) = stopped_update_fixture();
            let before = std::fs::read(plist(&agents, &spec)).unwrap();
            let error = update_checked(
                &runner,
                &dir,
                &agents,
                &prefix,
                &new,
                "new",
                501,
                Some("older"),
            )
            .unwrap_err();
            assert!(error.contains("not older as planned"), "{error}");
            assert!(
                !runner
                    .calls
                    .borrow()
                    .iter()
                    .any(|c| c.contains("bootout") || c.contains("bootstrap"))
            );
            assert_eq!(std::fs::read(plist(&agents, &spec)).unwrap(), before);
            update_checked(
                &runner,
                &dir,
                &agents,
                &prefix,
                &new,
                "new",
                501,
                Some("old"),
            )
            .unwrap();
        }

        /// #4765: macOS 13 and 14 have no `bootout --wait`: a plain bootout is followed by a poll
        /// until launchctl reports the job absent; macOS 15 and later keep --wait.
        #[test]
        fn issue4765_bootout_without_wait_before_macos_15() {
            for (macos, waits) in [
                ("13.6.1", false),
                ("14.7", false),
                ("15.1", true),
                ("27.0", true),
            ] {
                let (_tmp, dir, agents, prefix, new, _spec, runner) = stopped_update_fixture();
                // Running: the update must stop the loaded job.

                *runner.macos.borrow_mut() = macos;
                *runner.lingers.borrow_mut() = 2;
                *runner.host_after_bootout.borrow_mut() = Some(json!({"running": false}));
                let old_job = fake(&_spec)
                    .bootstrap_job
                    .replace("\tpid = 42", "\tpid = 41");
                *runner.job.borrow_mut() = Some(old_job);
                *runner.host.borrow_mut() = json!({"running":true,"owner":"service","pid":41,"dataDir":dir,"version":"old"});
                update_with(&runner, &dir, &agents, &prefix, &new, "new", 501)
                    .unwrap_or_else(|e| panic!("{macos}: {e}"));
                let calls = runner.calls.borrow();
                let bootouts: Vec<_> = calls
                    .iter()
                    .filter(|c| c.starts_with("launchctl bootout "))
                    .collect();
                assert_eq!(bootouts.len(), 1, "{macos}: {bootouts:?}");
                assert_eq!(bootouts[0].contains("--wait"), waits, "{macos}");
                if !waits {
                    let after = calls
                        .iter()
                        .position(|c| c.starts_with("launchctl bootout "))
                        .unwrap();
                    assert!(
                        calls[after + 1..]
                            .iter()
                            .take(3)
                            .all(|c| c.starts_with("launchctl print ")),
                        "{macos}: {calls:?}"
                    );
                }
                assert_eq!(calls.iter().filter(|c| c.starts_with("sw_vers")).count(), 1);
            }
        }

        /// #4765: after a plain bootout only launchctl's own "not found" answer is absence.
        #[test]
        fn issue4765_bootout_poll_refuses_an_unclear_answer() {
            let (_tmp, dir, agents, spec) = setup();
            owned(&agents, &spec);
            let runner = fake(&spec);
            *runner.macos.borrow_mut() = "14.7";
            *runner.print_error.borrow_mut() = Some("Bad request: operation not permitted");
            let error =
                execute_for(&runner, ServiceCommand::Uninstall, &dir, &agents, &spec).unwrap_err();
            assert!(error.contains("cannot inspect launchd job"), "{error}");
            assert!(plist(&agents, &spec).exists());
        }

        /// #4765: every shipped plist generation and a differently spelled home are ours; anything
        /// beyond the render's keys and values is refused.
        #[test]
        fn issue4765_plist_ownership_is_structural() {
            let (tmp, dir, agents, spec) = setup();
            let home = service::home().unwrap();
            let alias = tmp.path().join("home-alias");
            std::os::unix::fs::symlink(&home, &alias).unwrap();
            let current = service::render_plist(&spec).unwrap();
            let home_xml = format!("<string>{}</string>", home.display());
            assert!(current.contains(&home_xml));
            let aliased =
                current.replace(&home_xml, &format!("<string>{}</string>", alias.display()));
            for (name, body) in [
                ("current", current.clone()),
                ("previous", service::render_plist_previous(&spec).unwrap()),
                ("aliased home", aliased),
            ] {
                std::fs::write(plist(&agents, &spec), &body).unwrap();
                let runner = fake(&spec);
                let status = execute_for(&runner, ServiceCommand::Status, &dir, &agents, &spec)
                    .unwrap_or_else(|e| panic!("{name}: {e}"));
                assert_eq!(status["installed"], true, "{name}");
            }
            let env_key = "\t\t<key>GOAT2_HOST_OWNER</key>";
            for (name, body) in [
                ("dyld", current.replace(env_key, &format!("\t\t<key>DYLD_INSERT_LIBRARIES</key>\n\t\t<string>/tmp/x.dylib</string>\n{env_key}"))),
                ("watch paths", current.replace("\t<key>RunAtLoad</key>", "\t<key>WatchPaths</key>\n\t<array/>\n\t<key>RunAtLoad</key>")),
                ("program", current.replace("\t<key>RunAtLoad</key>", "\t<key>Program</key>\n\t<string>/bin/sh</string>\n\t<key>RunAtLoad</key>")),
                ("no keepalive", current.replace("\t<key>KeepAlive</key>\n\t<true/>\n", "")),
                ("exit timeout", current.replace("<integer>90</integer>", "<integer>5</integer>")),
                ("half allocator", current.replace("\t\t<key>MallocNanoZone</key>\n\t\t<string>0</string>\n", "")),
                ("foreign home", current.replace(&home_xml, "<string>/private/tmp</string>")),
                ("log", current.replace("service.log", "other.log")),
            ] {
                assert_ne!(body, current, "{name}: fixture did not change");
                std::fs::write(plist(&agents, &spec), &body).unwrap();
                let runner = fake(&spec);
                let error = execute_for(&runner, ServiceCommand::Status, &dir, &agents, &spec).unwrap_err();
                assert!(error.contains("foreign"), "{name}: {error}");
            }
        }

        /// #4765: a --no-start reinstall of the same executable from a shell with another PATH keeps
        /// the loaded job and its saved PATH; the plist only converges to the current schema.
        #[test]
        fn issue4765_no_start_reinstall_keeps_the_saved_path() {
            let (_tmp, dir, agents, spec) = setup();
            let mut saved = spec.clone();
            saved.path_env = "/opt/homebrew/bin:/usr/bin:/bin".into();
            std::fs::write(
                plist(&agents, &saved),
                service::render_plist_previous(&saved).unwrap(),
            )
            .unwrap();
            let runner = fake(&spec);
            let install = ServiceCommand::Install {
                no_start: true,
                allow_dev_binary: true,
            };
            execute(
                &runner,
                install.clone(),
                &dir,
                &agents,
                &spec.exe,
                "/usr/bin:/bin",
                501,
            )
            .unwrap();
            assert_eq!(
                std::fs::read_to_string(plist(&agents, &spec)).unwrap(),
                service::render_plist(&saved).unwrap()
            );
            assert!(
                !runner
                    .calls
                    .borrow()
                    .iter()
                    .any(|c| c.contains("bootout") || c.contains("bootstrap"))
            );
            // A different executable under the loaded job is still refused.
            let mut other = spec.clone();
            other.exe = "/opt/other/goat2-host".into();
            let error = execute(
                &runner,
                install,
                &dir,
                &agents,
                &other.exe,
                "/usr/bin:/bin",
                501,
            )
            .unwrap_err();
            assert!(error.contains("refusing --no-start replacement"), "{error}");
        }
    }
}

#[cfg(target_os = "macos")]
pub use manager::{dispatch, update, update_expecting};
