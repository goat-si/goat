//! LaunchAgent install, start, stop and removal steps on [`Context`].

use super::*;

impl Context<'_> {
    pub(super) fn remaining(&self) -> Result<Duration, String> {
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| "service command timed out after 180 seconds".into())
    }
    pub(super) fn run(&self, program: &str, args: &[&str]) -> Result<String, String> {
        self.run_with_timeout(program, args, Duration::from_secs(10))
    }
    pub(super) fn run_with_timeout(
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
    pub(super) fn target(&self) -> String {
        format!("{}/{}", self.domain, self.label)
    }
    pub(super) fn job(&self) -> Result<Option<Job>, String> {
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
    pub(super) fn json_file(&self, path: &Path) -> Result<Value, String> {
        let path = path.to_str().ok_or("non-UTF-8 plist path")?;
        let out = self.run("plutil", &["-convert", "json", "-o", "-", path])?;
        serde_json::from_str(&out).map_err(|_| "cannot parse plist JSON".into())
    }
    pub(super) fn temp(&self, bytes: &[u8]) -> Result<PathBuf, String> {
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
    pub(super) fn snapshot(&self) -> Result<Option<Snapshot>, String> {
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
    pub(super) fn loaded(&self, snap: Option<&Snapshot>) -> Result<Option<Job>, String> {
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
    pub(super) fn enabled(&self) -> Result<bool, String> {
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
    pub(super) fn report(&self) -> Result<Value, String> {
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
    pub(super) fn verify_running(&self, previous: Option<u64>) -> Result<Value, String> {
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
    pub(super) fn checked_job(&self) -> Result<(Snapshot, Option<Job>), String> {
        let snap = self.snapshot()?.ok_or("service is not installed")?;
        let job = self.loaded(Some(&snap))?;
        Ok((snap, job))
    }
    pub(super) fn unchanged(&self, original: &Snapshot) -> bool {
        let Ok(meta) = std::fs::symlink_metadata(&self.plist) else {
            return false;
        };
        meta.is_file()
            && !meta.file_type().is_symlink()
            && meta.dev() == original.dev
            && meta.ino() == original.ino
            && std::fs::read(&self.plist).is_ok_and(|b| b == original.bytes)
    }
    pub(super) fn displaced_matches(path: &Path, original: &Snapshot) -> bool {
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
    pub(super) fn replace(&self, tmp: &Path, original: Option<&Snapshot>) -> Result<(), String> {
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
    pub(super) fn remove(&self, original: &Snapshot) -> Result<(), String> {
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
    pub(super) fn safe_host_record(&self) -> Result<(), String> {
        let path = self.dir.join("host.json");
        match std::fs::symlink_metadata(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Ok(meta) if meta.is_file() && !meta.file_type().is_symlink() => {}
            _ => {
                return Err("host.json cannot be safely inspected; refusing manager change".into());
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
                "host.json has an unknown owner or invalid record; refusing manager change".into(),
            );
        }
        Ok(())
    }
    pub(super) fn bootstrap(&self) -> Result<(), String> {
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
    pub(super) fn bootout_waits(&self) -> bool {
        let major = self.macos_major.get_or_init(|| {
            let raw = self.run("sw_vers", &["-productVersion"]).ok()?;
            raw.trim().split('.').next()?.parse().ok()
        });
        major.is_some_and(|major| major >= 15)
    }
    /// Unload the job and wait until it is gone, within the 120 s a graceful exit may take
    /// (ExitTimeOut 90). Without `--wait` the job must be reported absent by `launchctl print`
    /// (any other answer is not absence) and the old pid must have exited.
    pub(super) fn bootout(&self, pid: Option<u32>) -> Result<(), String> {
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
    pub(super) fn mutate(&self, verb: &str) -> Result<(), String> {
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
