//! Scheduled task install, start, stop and removal steps on [`Context`].

use super::*;

impl Context<'_> {
    pub(super) fn remaining(&self) -> Result<Duration, String> {
        self.deadline
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| "service command timed out".into())
    }
    pub(super) fn raw(&self, program: &str, args: &[&str]) -> Result<task::CommandOutput, String> {
        self.runner.run(
            program,
            args,
            self.remaining()?.min(Duration::from_secs(10)),
        )
    }
    pub(super) fn checked_output(&self, program: &str, args: &[&str]) -> Result<Vec<u8>, String> {
        let out = self.raw(program, args)?;
        if out.code != Some(0) {
            return Err(format!("{program} failed with exit {:?}", out.code));
        }
        Ok(out.stdout)
    }
    pub(super) fn verify_owned(&self) -> Result<bool, String> {
        self.registered().map(|command| command.is_some())
    }
    /// The command of the owned task; None when there is no task.
    pub(super) fn registered(&self) -> Result<Option<PathBuf>, String> {
        match self.xml()? {
            None => Ok(None),
            Some(xml) => self.owned_command(&xml).map(Some),
        }
    }
    /// The command of `xml` when the whole task is ours: it starts what this command registers,
    /// the stable path of this install, or a version of this install registered before the stable
    /// path existed. Every other definition is foreign.
    pub(super) fn owned_command(&self, xml: &str) -> Result<PathBuf, String> {
        let command = task::plain_windows_path(&task::task_executable(xml).map_err(|_| FOREIGN)?);
        // Windows paths ignore case (#4763).
        let same = |a: &Path, b: &Path| {
            crate::windows_system::same_path_text(&a.to_string_lossy(), &b.to_string_lossy(), true)
        };
        let accepted = same(&command, &self.spec.exe)
            || self.stable.as_ref().is_some_and(|stable| {
                same(&command, &stable.exe)
                    || managed_exe(&stable.prefix, &command, None)
                        .is_ok_and(|exe| same(&exe, &command))
            });
        if !accepted {
            return Err(FOREIGN.into());
        }
        let spec = Spec {
            exe: command.clone(),
            ..self.spec.clone()
        };
        task::verify_named_task(xml, &spec, &self.account, &self.sid, &self.name)?;
        Ok(command)
    }
    /// The managed version executable `path` starts: the stable path through its junction.
    pub(super) fn resolve(&self, path: &Path) -> Result<PathBuf, String> {
        let stable = self.stable.as_ref().ok_or("not a managed installation")?;
        let path = task::plain_windows_path(path);
        if path == stable.exe {
            let target = self
                .runner
                .junction_target(&stable.link)?
                .ok_or("the stable path points at no version")?;
            return managed_exe(&stable.prefix, &target.join(windows_stable::HOST_EXE), None);
        }
        managed_exe(&stable.prefix, &path, None)
    }
    pub(super) fn xml(&self) -> Result<Option<String>, String> {
        let out = self.raw(
            "powershell.exe",
            &[
                "-NoProfile",
                "-NonInteractive",
                "-EncodedCommand",
                &encode_script(&task_xml_script(&self.name)),
            ],
        )?;
        task::parse_com_xml(out.code, &out.stdout)
    }
    pub(super) fn pid(&self) -> Result<Option<u32>, String> {
        self.pid_before(self.deadline)
    }
    pub(super) fn pid_before(&self, deadline: Instant) -> Result<Option<u32>, String> {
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
    pub(super) fn scheduler_state(&self) -> Result<(bool, bool), String> {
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
    pub(super) fn report(&self) -> Result<Value, String> {
        let registered = self.registered()?;
        let installed = registered.is_some();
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
            && same_dir(&host, self.dir);
        let mut problems = Vec::new();
        if installed && !enabled {
            problems.push("service-disabled");
        }
        if installed && !running {
            problems.push("service-stopped");
        }
        // A task of this install that still names a version folder: the next install or update
        // moves it to the stable path (once; after that updates never change the task).
        if let (Some(stable), Some(command)) = (&self.stable, &registered)
            && *command != stable.exe
        {
            problems.push("service-versioned-path");
        }
        Ok(
            json!({"installed":installed,"running":running,"state":if running {"running"} else if !installed {"not installed"} else if host["running"] == true {"held by another host"} else {"inactive"},"manager":"task","name":self.name,"registeredExe":registered,"mainPid":pid,"enabled":enabled,"problems":problems,"server":host}),
        )
    }
    pub(super) fn verify_running(&self, previous: Option<u32>) -> Result<Value, String> {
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
    pub(super) fn ensure_idle(&self) -> Result<(), String> {
        if !self.verify_owned()? {
            return Err("service is not installed".into());
        }
        if self.pid()?.is_some() {
            return Err("task has a running instance; refusing change".into());
        }
        Ok(())
    }
    pub(super) fn ensure_stopped(&self) -> Result<(), String> {
        self.ensure_idle()?;
        if self.scheduler_state()?.0 || self.pid()?.is_some() {
            return Err("task is running or changed; refusing update".into());
        }
        Ok(())
    }
    pub(super) fn start(&self) -> Result<(), String> {
        self.ensure_idle()?;
        self.checked_output("schtasks.exe", &["/Run", "/TN", &self.name])?;
        Ok(())
    }
    pub(super) fn stop(&self) -> Result<Option<u32>, String> {
        self.stop_expected(None)
    }
    pub(super) fn stop_expected(&self, expected: Option<u32>) -> Result<Option<u32>, String> {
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
                || !same_dir(&host, self.dir)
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
    /// Register what this build starts and, unless --no-start, restart the service on it. The task
    /// is registered before anything is stopped, so a refused registration (a task an administrator
    /// session registered) leaves the running service alone; a later failure restores the task
    /// definition, the stable path and the running service.
    pub(super) fn install(&self, no_start: bool, allow_dev_binary: bool) -> Result<Value, String> {
        if !allow_dev_binary && crate::service::systemd::bad_binary(&self.binary) {
            return Err("refusing binary under a temporary or cargo target directory; use --allow-dev-binary".into());
        }
        if self.binary.file_name().and_then(|s| s.to_str()) != Some("goat2-host.exe") {
            return Err("executable must be named goat2-host.exe".into());
        }
        let original = self.xml()?;
        let existing = match &original {
            Some(xml) => Some(self.owned_command(xml)?),
            None => None,
        };
        let link_before = match &self.stable {
            Some(stable) => self.owned_link(stable)?,
            None => None,
        };
        // A managed install points the stable path at this build's version folder.
        let target = match (&self.stable, &self.source) {
            (Some(stable), Some(source)) if link_before.as_deref() != Some(source.as_path()) => {
                Some((stable.link.clone(), source.clone()))
            }
            _ => None,
        };
        let mut pointed = false;
        let mut created: Option<Option<String>> = None;
        // A task that already starts what this install registers is left alone, so a standard
        // token can reinstall over a task an administrator session registered. Otherwise no
        // instance runs through the junction yet (the task does not start it), so it may be
        // pointed before the registration.
        if existing.as_deref() != Some(self.spec.exe.as_path()) {
            let outcome = (|| -> Result<(), String> {
                if let Some((link, source)) = &target {
                    self.runner.point_junction(link, source)?;
                    pointed = true;
                }
                let xml = crate::service::render_named_task(&self.spec, &self.account, &self.name)?;
                let temp = TempXml::create(self.dir, &crate::service::task_xml_utf16(&xml))?;
                if self.xml()? != original {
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
                )
                .map_err(|e| {
                    if original.is_some() {
                        format!("{e}; {}", elevation_hint(&self.binary, self.dir))
                    } else {
                        e
                    }
                })?;
                // What this install registered, read back at once: a rollback restores the
                // original only over exactly this definition.
                created = Some(self.xml().ok().flatten());
                drop(temp);
                if self.registered()?.as_deref() != Some(self.spec.exe.as_path()) {
                    return Err("created task disappeared".into());
                }
                Ok(())
            })();
            if let Err(error) = outcome {
                return Err(self.undo_install(
                    error,
                    InstallChanges {
                        original: &original,
                        created: &created,
                        link_before: &link_before,
                        pointed_to: pointed
                            .then(|| target.as_ref().map(|(_, source)| source.as_path()))
                            .flatten(),
                        restarted: false,
                        restart: false,
                    },
                ));
            }
        }
        if no_start {
            if target.is_some() && !pointed {
                // The task already starts the stable path, and the scheduler may start it at any
                // moment: only a restart through install or update switches it, because those
                // check for an instance after the switch and undo it.
                let mut report = self.report()?;
                report["warnings"] = json!([format!(
                    "the service keeps its version; to switch to this one run '{}' service install --data-dir '{}' (it restarts the service) or goat2-host update --yes",
                    self.binary.display(),
                    self.dir.display()
                )]);
                return Ok(report);
            }
            return self.report();
        }
        // The original service must be confirmed stopped before anything else changes: after an
        // unconfirmed stop (a refusal, a lost response) it may still run or may have exited, and
        // neither may be taken for an instance this install started.
        let previous = if original.is_some() {
            self.stop().map_err(|e| {
                format!(
                    "{e}; the stop is unconfirmed, so nothing else was changed{}. Check goat2-host service status --data-dir '{}' and run goat2-host service restart --data-dir '{}' if the service is stopped",
                    if created.is_some() {
                        " (the task is already registered for this version and starts it on its next start)"
                    } else {
                        ""
                    },
                    self.dir.display(),
                    self.dir.display()
                )
            })?
        } else {
            None
        };
        let result = (|| -> Result<Value, String> {
            if let Some((link, source)) = target.as_ref().filter(|_| !pointed) {
                self.ensure_idle()?;
                self.runner.point_junction(link, source)?;
                pointed = true;
            }
            self.start()?;
            self.verify_running(None)
        })();
        match result {
            // A fresh install has no earlier service to restore.
            Err(error) if original.is_some() => Err(self.undo_install(
                error,
                InstallChanges {
                    original: &original,
                    created: &created,
                    link_before: &link_before,
                    pointed_to: pointed
                        .then(|| target.as_ref().map(|(_, source)| source.as_path()))
                        .flatten(),
                    restarted: true,
                    restart: previous.is_some(),
                },
            )),
            other => other,
        }
    }

    /// Put back what a failed install changed, under the same lock: stop an instance it started,
    /// restore the original task definition and the stable path (only while it still points where
    /// this install put it), and start the service again when it ran before.
    pub(super) fn undo_install(&self, error: String, changes: InstallChanges<'_>) -> String {
        let InstallChanges {
            original,
            created,
            link_before,
            pointed_to,
            restarted,
            restart,
        } = changes;
        let undo = (|| -> Result<(), String> {
            // After the restart began, any instance is the one this install started: stop it.
            // Before it, the instance running is the original service, which is left running.
            if restarted {
                if self.pid()?.is_some() {
                    self.stop()?;
                }
                if self.xml()?.is_some() {
                    self.ensure_idle()?;
                }
            }
            if let Some(created) = created
                && self.xml()? != *original
            {
                // Only the definition this install registered is replaced by the original; a
                // task changed since then (or a registration that could not be read back) is
                // left for a person.
                if created.is_none() || self.xml()? != *created {
                    return Err(
                        "task definition changed or registration outcome is unknown; refusing to restore it"
                            .into(),
                    );
                }
                match original {
                    // A first install: delete exactly the task it registered (checked just
                    // above), once no instance of it runs, then go on to the junction (#4763).
                    None => {
                        if self.pid()?.is_some() {
                            return Err(
                                "the task this install registered is running; refusing to delete it"
                                    .into(),
                            );
                        }
                        self.checked_output("schtasks.exe", &["/Delete", "/TN", &self.name, "/F"])?;
                        if self.xml()?.is_some() {
                            return Err("the task this install registered is still there".into());
                        }
                    }
                    Some(xml) => {
                        let temp = TempXml::create(self.dir, &crate::service::task_xml_utf16(xml))?;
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
                        if self.xml()? != *original {
                            return Err("restored task definition differs from the original".into());
                        }
                    }
                }
            }
            if let (Some(stable), Some(now)) = (&self.stable, pointed_to) {
                if self.runner.junction_target(&stable.link)?.as_deref() != Some(now) {
                    return Err("the stable path changed; refusing to restore it".into());
                }
                match link_before {
                    Some(before) => self.runner.point_junction(&stable.link, before)?,
                    None => self.runner.remove_junction(&stable.link)?,
                }
            }
            if restart {
                self.start()?;
                self.verify_running(None)?;
            }
            Ok(())
        })();
        match undo {
            Ok(()) if restart => {
                format!("{error}; the previous service was restored and restarted")
            }
            Ok(()) => format!("{error}; the previous service was left as it was"),
            Err(e) => format!(
                "{error}; restoring the previous service failed: {e}. Inspect with goat2-host service status --data-dir '{}' and schtasks.exe /Query /TN '{}' /V",
                self.dir.to_string_lossy().replace('\'', "''"),
                self.name.replace('\'', "''")
            ),
        }
    }

    /// The version folder the stable path points at, which must be one of this install's; a
    /// junction to anything else is not GOAT's and is never repointed or removed.
    pub(super) fn owned_link(&self, stable: &Stable) -> Result<Option<PathBuf>, String> {
        let target = self.runner.junction_target(&stable.link)?;
        if let Some(target) = &target
            && (target.parent() != Some(stable.prefix.join("versions").as_path())
                || target.file_name().is_none())
        {
            return Err(format!(
                "the stable path {} points outside this installation ({}); refusing change",
                stable.link.display(),
                target.display()
            ));
        }
        Ok(target)
    }
    pub(super) fn execute(&self, command: ServiceCommand) -> Result<Value, String> {
        std::fs::create_dir_all(self.dir).map_err(|e| format!("service data directory: {e}"))?;
        // An install may point the junction back at the version before it, which no update may remove meanwhile.
        let _prefix = match (&command, &self.stable) {
            (ServiceCommand::Install { .. }, Some(stable)) => {
                let wait = (self.deadline - Instant::now()).min(Duration::from_secs(60));
                let lock = crate::update::activation::lock_prefix_within(&stable.prefix, wait)?;
                Some(lock)
            }
            _ => None,
        };
        let _lock =
            crate::service::lock_unit(&self.dir.join(".goat2-service.lock"), self.deadline)?;
        match command {
            ServiceCommand::Status => self.report(),
            ServiceCommand::Install {
                no_start,
                allow_dev_binary,
            } => self.install(no_start, allow_dev_binary),
            ServiceCommand::Restart => {
                let old = self.stop()?;
                self.start()?;
                self.verify_running(old)
            }
            ServiceCommand::Uninstall => {
                // The stable path goes with the task (#4763). It is checked to be this install's
                // before anything changes, and removed even when no task is left, so an uninstall
                // whose junction removal failed is finished by the next one.
                let link = match &self.stable {
                    Some(stable) => self.owned_link(stable)?.map(|_| stable.link.clone()),
                    None => None,
                };
                if self.verify_owned()? {
                    self.stop()?;
                    self.ensure_idle()?;
                    self.checked_output("schtasks.exe", &["/Delete", "/TN", &self.name, "/F"])?;
                }
                if let Some(link) = link {
                    self.runner.remove_junction(&link)?;
                }
                Ok(json!({"installed":false,"running":false}))
            }
        }
    }
}
