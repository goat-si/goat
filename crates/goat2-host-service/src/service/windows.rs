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
        self.registered().map(|command| command.is_some())
    }
    /// The command of the owned task; None when there is no task.
    fn registered(&self) -> Result<Option<PathBuf>, String> {
        match self.xml()? {
            None => Ok(None),
            Some(xml) => self.owned_command(&xml).map(Some),
        }
    }
    /// The command of `xml` when the whole task is ours: it starts what this command registers,
    /// the stable path of this install, or a version of this install registered before the stable
    /// path existed. Every other definition is foreign.
    fn owned_command(&self, xml: &str) -> Result<PathBuf, String> {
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
        task::verify_xml_owned(xml, &spec, &self.account, &self.sid)?;
        Ok(command)
    }
    /// The managed version executable `path` starts: the stable path through its junction.
    fn resolve(&self, path: &Path) -> Result<PathBuf, String> {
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
    fn xml(&self) -> Result<Option<String>, String> {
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
    fn install(&self, no_start: bool, allow_dev_binary: bool) -> Result<Value, String> {
        if !allow_dev_binary && super::systemd::bad_binary(&self.binary) {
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
                let xml = super::render_task(&self.spec, &self.account)?;
                let temp = TempXml::create(self.dir, &super::task_xml_utf16(&xml))?;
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
    fn undo_install(&self, error: String, changes: InstallChanges<'_>) -> String {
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
                        let temp = TempXml::create(self.dir, &super::task_xml_utf16(xml))?;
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
    fn owned_link(&self, stable: &Stable) -> Result<Option<PathBuf>, String> {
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
    fn execute(&self, command: ServiceCommand) -> Result<Value, String> {
        std::fs::create_dir_all(self.dir).map_err(|e| format!("service data directory: {e}"))?;
        let _lock = super::lock_unit(&self.dir.join(".goat2-service.lock"), self.deadline)?;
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
    let dir = adopted.as_path();
    // A new task gets the plain path a person reads in Task Scheduler; ownership checks accept a
    // task written either way (task::verify_xml_owned).
    let binary = std::env::current_exe()
        .and_then(std::fs::canonicalize)
        .map(|exe| task::plain_windows_path(&exe))
        .map_err(|e| (1, e.to_string()))?;
    // A managed build registers its install's stable path; any other build (a dev build, the
    // desktop app's copy) registers itself.
    let (stable, source) = match windows_stable::managed_parts(&binary) {
        Some((prefix, version)) => (Some(Stable::new(&prefix, dir)), Some(version)),
        None => (None, None),
    };
    let exe = stable
        .as_ref()
        .map_or_else(|| binary.clone(), |stable| stable.exe.clone());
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
    let adopted = super::windows_data_dir::adopt(&runner, dir).map_err(|e| (1, e))?;
    let (account, sid) = identity(&runner).map_err(|e| (1, e))?;
    update_with(&runner, &adopted, prefix, exe, version, &account, &sid).map_err(|e| (1, e))
}

/// Inspect an installed task from any version under this managed prefix.
pub fn status_for_update(dir: &Path, prefix: &Path) -> Result<Value, (i32, String)> {
    let runner = task::ProcessRunner;
    let adopted = super::windows_data_dir::adopt(&runner, dir).map_err(|e| (1, e))?;
    let (account, sid) = identity(&runner).map_err(|e| (1, e))?;
    status_for_update_with(&runner, &adopted, prefix, &account, &sid).map_err(|e| (1, e))
}

fn status_for_update_with(
    runner: &dyn Manager,
    dir: &Path,
    prefix: &Path,
    account: &str,
    sid: &str,
) -> Result<Value, String> {
    let stable = Stable::new(&canonical_prefix(prefix)?, dir);
    let mut ctx = Context {
        runner,
        dir,
        spec: Spec {
            exe: stable.exe.clone(),
            data_dir: dir.into(),
            port: 0,
            path_env: String::new(),
        },
        binary: PathBuf::new(),
        stable: Some(stable),
        source: None,
        name: super::windows_task_name(dir),
        account: account.into(),
        sid: sid.into(),
        deadline: Instant::now() + Duration::from_secs(60),
    };
    let Some(xml) = ctx.xml()? else {
        return Ok(json!({"installed": false, "running": false}));
    };
    let exe = ctx.owned_command(&xml)?;
    let version_exe = ctx.resolve(&exe)?;
    ctx.spec.exe = exe.clone();
    let mut report = ctx.report()?;
    if report["running"] == true {
        let pid = report["mainPid"]
            .as_u64()
            .and_then(|p| u32::try_from(p).ok())
            .ok_or("invalid task pid")?;
        let loaded =
            runner.process_executable(pid, ctx.remaining()?.min(Duration::from_secs(10)))?;
        if ctx.resolve(&loaded)? != version_exe || ctx.pid()? != Some(pid) {
            return Err("running task executable or pid does not match registration".into());
        }
    }
    if ctx.xml()?.as_deref() != Some(xml.as_str()) || ctx.resolve(&exe)? != version_exe {
        return Err("task definition changed during status inspection".into());
    }
    report["registeredExe"] = json!(exe);
    // The version folder the task starts (through the stable path's junction when it has one).
    report["versionExe"] = json!(version_exe);
    Ok(report)
}

/// The install prefix, canonical in its plain Win32 form (the form task commands use).
fn canonical_prefix(prefix: &Path) -> Result<PathBuf, String> {
    std::fs::canonicalize(prefix)
        .map(|p| task::plain_windows_path(&p))
        .map_err(|e| format!("canonicalize prefix: {e}"))
}

fn recovery_commands(
    dir: &Path,
    name: &str,
    old_xml: &str,
    start: bool,
    old_binary: Option<&Path>,
) -> String {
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
    // A task on the stable path is never rewritten by an update: it starts whatever its junction
    // points at, and the old build points it back (leaving the unchanged task alone).
    let restore = match old_binary {
        Some(old) => format!(
            "& '{}' service install --no-start --data-dir '{data_dir}'",
            old.to_string_lossy().replace('\'', "''")
        ),
        None => format!(
            "[IO.File]::WriteAllBytes('{path}', [Convert]::FromBase64String('{encoded}'))\nschtasks.exe /Create /TN '{name}' /XML '{path}' /F"
        ),
    };
    format!(
        "Inspect in PowerShell:\ngoat2-host service status --data-dir '{data_dir}'\nschtasks.exe /Query /TN '{name}' /V\nAfter independently confirming the task is owned and no host or task instance is running, recover in PowerShell:\n{restore}{start_command}"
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
    let new_dir = new_exe
        .parent()
        .ok_or("managed executable has no version folder")?
        .to_path_buf();
    let stable = Stable::new(&canonical_prefix(prefix)?, dir);
    let deadline = Instant::now() + Duration::from_secs(180);
    let _lock = super::lock_unit(&dir.join(".goat2-service.lock"), deadline)?;
    let mut ctx = Context {
        runner,
        dir,
        name: super::windows_task_name(dir),
        spec: Spec {
            exe: stable.exe.clone(),
            data_dir: dir.into(),
            port: 0,
            path_env: String::new(),
        },
        binary: new_exe.clone(),
        stable: Some(stable.clone()),
        source: None,
        account: account.into(),
        sid: sid.into(),
        deadline,
    };
    let old_xml = ctx
        .xml()?
        .ok_or("service is not installed; update will not install it")?;
    // The task starts the stable path (switched by repointing its junction) or, registered before
    // the stable path existed, a version folder of this install (moved to the stable path once).
    let old_command = ctx.owned_command(&old_xml)?;
    let old_stable = old_command == stable.exe;
    let link_before = ctx.owned_link(&stable)?;
    let old_exe = ctx.resolve(&old_command)?;
    let old_installed_version = old_exe
        .parent()
        .and_then(Path::file_name)
        .and_then(|v| v.to_str())
        .filter(|v| !v.is_empty())
        .ok_or("installed version is not UTF-8")?
        .to_owned();
    let new_spec = ctx.spec.clone();
    ctx.spec.exe = old_command.clone();
    let old_spec = ctx.spec.clone();
    let recovery_binary = old_stable.then_some(old_exe.as_path());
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
                            if ctx.resolve(&loaded)? != old_exe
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
                        recovery_commands(dir, &ctx.name, &old_xml, true, recovery_binary)
                    ));
                }
                Err(inspect_error) => {
                    return Err(format!(
                        "service stop failed: {error}; stop outcome is uncertain: {inspect_error}. {}",
                        recovery_commands(dir, &ctx.name, &old_xml, true, recovery_binary)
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
    let mut pointed = false;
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
        if runner.junction_target(&stable.link)? != link_before {
            return Err("the stable path changed during the update; refusing replacement".into());
        }
        if old_stable {
            // The task already starts the stable path: point it at the new version. The task
            // definition is not touched, so a standard token completes the update.
            runner.point_junction(&stable.link, &new_dir)?;
            pointed = true;
            if ctx.xml()?.as_deref() != Some(&old_xml) {
                return Err("service changed during the version switch".into());
            }
            ctx.spec = new_spec.clone();
        } else {
            // Once: move a versioned task to the stable path, pointed at the new version.
            let xml = super::render_task(&new_spec, account)?;
            let temp = TempXml::create(dir, &super::task_xml_utf16(&xml))?;
            if ctx.xml()?.as_deref() != Some(&old_xml) {
                return Err("service changed before replacement".into());
            }
            ctx.ensure_stopped()?;
            runner.ensure_host_absent(dir)?;
            runner.point_junction(&stable.link, &new_dir)?;
            pointed = true;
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
            )
            .map_err(|e| format!("{e}; {}", elevation_hint(&new_exe, dir)))?;
            ctx.spec = new_spec.clone();
            let registered = ctx.xml()?.ok_or("updated task disappeared")?;
            task::verify_xml_owned(&registered, &ctx.spec, account, sid)?;
            registered_xml = Some(registered);
        }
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
                // An instance is the replacement only when this update changed what the task
                // starts: its definition, or the junction of a task on the stable path.
                if current == old_xml && !(old_stable && pointed) {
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
            if pointed {
                ctx.ensure_stopped()?;
                runner.ensure_host_absent(dir)?;
                // Only a junction still pointing where this update put it is restored.
                if runner.junction_target(&stable.link)?.as_deref() != Some(new_dir.as_path()) {
                    return Err("the stable path changed; refusing to restore it".into());
                }
                match &link_before {
                    Some(target) => runner.point_junction(&stable.link, target)?,
                    None => runner.remove_junction(&stable.link)?,
                }
                if runner.junction_target(&stable.link)? != link_before {
                    return Err("the stable path was not restored".into());
                }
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
                    recovery_commands(dir, &ctx.name, &old_xml, pid.is_some(), recovery_binary)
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
        /// The task definition query fails for a task that exists (access denied).
        query_denied: bool,
        /// Scripted answers for the next task definition queries: true fails that query once.
        xml_query_failures: VecDeque<bool>,
        /// The host reports its data dir spelled in upper case (it was started with another
        /// spelling of the same folder, #4763).
        host_dir_upper: bool,
        /// The console's OEM code page is CP949 (a Korean Windows whose console is not UTF-8):
        /// every non-ASCII character a scheduler query prints arrives as CP949 bytes (#4763).
        oem_console: bool,
        /// Junctions by link path (the stable path's), and scripted failures to point one.
        links: std::collections::HashMap<PathBuf, PathBuf>,
        point_failures: VecDeque<bool>,
        /// The scheduler starts an instance (logon trigger, restart on failure, a person's /Run)
        /// at the moment the junction is repointed.
        start_on_point: bool,
        /// Someone else replaces the task definition when the next /Run is attempted, which fails.
        replace_xml_on_run: Option<String>,
    }
    #[derive(Default)]
    struct Fake(RefCell<State>);
    /// What a console in CP949 hands over for `text` when `oem` is set: non-ASCII characters
    /// become double-byte CP949 sequences, which are not UTF-8.
    fn oem_console_bytes(text: &str, oem: bool) -> Vec<u8> {
        if !oem {
            return text.as_bytes().to_vec();
        }
        let mut bytes = Vec::new();
        for c in text.chars() {
            if c.is_ascii() {
                bytes.push(c as u8);
            } else {
                bytes.extend([0xC7, 0xD1]);
            }
        }
        bytes
    }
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
                if script.contains("ToBase64String") {
                    "xml"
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
                "state" | "xml" => "/Query",
                other => other,
            };
            state.calls.push(call.to_owned());
            if verb == "xml" {
                if state.query_denied || state.xml_query_failures.pop_front().unwrap_or(false) {
                    return Ok(task::CommandOutput {
                        code: Some(1),
                        stdout: Vec::new(),
                        stderr: b"Access is denied.\r\n".to_vec(),
                    });
                }
                let answer = match &state.xml {
                    Some(xml) => {
                        let utf16: Vec<u8> =
                            xml.encode_utf16().flat_map(u16::to_le_bytes).collect();
                        format!(
                            "xml:{}",
                            base64::engine::general_purpose::STANDARD.encode(utf16)
                        )
                    }
                    None => "absent".to_owned(),
                };
                return Ok(task::CommandOutput {
                    code: Some(0),
                    stdout: oem_console_bytes(&format!("{answer}\r\n"), state.oem_console),
                    stderr: Vec::new(),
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
                    if let Some(xml) = state.replace_xml_on_run.take() {
                        state.xml = Some(xml);
                        return Err("scripted run failure".into());
                    }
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
                        // The task starts its command; a stable path through its junction.
                        let exe = task::task_executable(xml).unwrap();
                        let folder = exe.parent().map(|link| {
                            state
                                .links
                                .get(link)
                                .cloned()
                                .unwrap_or_else(|| link.to_path_buf())
                        });
                        if let Some(version) = folder
                            .as_deref()
                            .and_then(Path::file_name)
                            .and_then(|v| v.to_str())
                            .map(str::to_owned)
                        {
                            state.version = if version == "new" {
                                state.new_version_override.clone().unwrap_or(version)
                            } else {
                                version
                            };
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
            let dir = if state.host_dir_upper {
                json!(dir.to_string_lossy().to_uppercase())
            } else {
                json!(dir)
            };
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
        fn junction_target(&self, link: &Path) -> Result<Option<PathBuf>, String> {
            Ok(self.0.borrow().links.get(link).cloned())
        }
        fn point_junction(&self, link: &Path, target: &Path) -> Result<(), String> {
            let mut state = self.0.borrow_mut();
            state.calls.push("point".into());
            if state.point_failures.pop_front().unwrap_or(false) {
                return Err("scripted junction failure".into());
            }
            state.links.insert(link.to_path_buf(), target.to_path_buf());
            if std::mem::take(&mut state.start_on_point) {
                let pid = state.last_pid + 1;
                state.pid = Some(pid);
                state.host_pid = pid;
                state.last_pid = pid;
                state.version = "mixed".into();
            }
            Ok(())
        }
        fn remove_junction(&self, link: &Path) -> Result<(), String> {
            let mut state = self.0.borrow_mut();
            state.calls.push("unlink".into());
            state.links.remove(link);
            Ok(())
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
            binary: dir.join("goat2-host.exe"),
            stable: None,
            source: None,
            name: super::super::windows_task_name(dir),
            account: "S-1-5-21-123".into(),
            sid: "S-1-5-21-123".into(),
            deadline: Instant::now() + Duration::from_secs(20),
        }
    }
    /// The command as the build in `prefix/versions/<version>` runs it (dispatch's managed case).
    fn managed_context<'a>(
        fake: &'a Fake,
        dir: &'a Path,
        prefix: &Path,
        version: &str,
    ) -> Context<'a> {
        let prefix = canonical_prefix(prefix).unwrap();
        let binary = prefix.join("versions").join(version).join("goat2-host.exe");
        let (root, source) = windows_stable::managed_parts(&binary).unwrap();
        let stable = Stable::new(&root, dir);
        let mut ctx = context(fake, dir);
        ctx.spec.exe = stable.exe.clone();
        ctx.binary = binary;
        ctx.stable = Some(stable);
        ctx.source = Some(source);
        ctx
    }
    fn stable_of(prefix: &Path, dir: &Path) -> Stable {
        Stable::new(&canonical_prefix(prefix).unwrap(), dir)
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
        // The second install finds the task it would register and leaves it alone.
        assert_eq!(mutations(&fake), ["/Create", "/Run", "/Run"]);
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
    /// scheduled task" because schtasks said "not found" in Korean. The COM API decides by HRESULT:
    /// absent installs, and a task that exists but cannot be read still refuses.
    #[test]
    fn a_missing_task_is_read_through_the_com_api() {
        let tmp = temp();
        let fake = Fake::default();
        fake.0.borrow_mut().oem_console = true;
        let ctx = context(&fake, tmp.path());
        let report = ctx
            .execute(ServiceCommand::Install {
                no_start: true,
                allow_dev_binary: true,
            })
            .unwrap();
        assert_eq!(report["installed"], true);
        assert_eq!(mutations(&fake), ["/Create"]);

        fake.0.borrow_mut().query_denied = true;
        let refused = ctx.execute(ServiceCommand::Uninstall).unwrap_err();
        assert!(
            refused.contains("cannot inspect scheduled task"),
            "{refused}"
        );
        assert_eq!(mutations(&fake), ["/Create"]);
    }
    /// #4763: a task whose definition holds a non-ASCII path (a Korean profile folder) is read back
    /// on a console whose OEM code page is not UTF-8; schtasks /Query /XML wrote it in that code page
    /// and every later status, install or uninstall refused "invalid UTF-8 output".
    #[test]
    fn a_non_ascii_task_reads_back_under_an_oem_console() {
        let tmp = temp();
        let dir = tmp.path().join("사용자");
        std::fs::create_dir_all(&dir).unwrap();
        let fake = Fake::default();
        fake.0.borrow_mut().oem_console = true;
        let ctx = context(&fake, &dir);
        let installed = ctx.execute(install_no_start()).unwrap();
        assert_eq!(installed["installed"], true);
        let status = ctx.execute(ServiceCommand::Status).unwrap();
        assert_eq!(status["installed"], true, "{status}");
        let removed = ctx.execute(ServiceCommand::Uninstall).unwrap();
        assert_eq!(removed["installed"], false);
        assert_eq!(mutations(&fake), ["/Create", "/Delete"]);
    }
    /// #4763: Task Scheduler and people write a task's command and account in any case; a task that
    /// names this executable and account in another case is still this service's.
    #[test]
    fn a_task_naming_the_exe_and_account_in_another_case_is_owned() {
        let tmp = temp();
        let fake = Fake::default();
        let ctx = context(&fake, tmp.path());
        ctx.execute(install_no_start()).unwrap();
        {
            let mut state = fake.0.borrow_mut();
            let exe = ctx.spec.exe.to_string_lossy().into_owned();
            let xml = state.xml.take().unwrap();
            state.xml = Some(
                xml.replace(
                    &format!("<Command>{exe}</Command>"),
                    &format!("<Command>{}</Command>", exe.to_uppercase()),
                )
                .replace(
                    "<UserId>S-1-5-21-123</UserId>",
                    "<UserId>s-1-5-21-123</UserId>",
                ),
            );
        }
        let status = ctx.execute(ServiceCommand::Status).unwrap();
        assert_eq!(status["installed"], true, "{status}");
        // Any other change (here the arguments) is still foreign.
        let other = fake
            .0
            .borrow()
            .xml
            .clone()
            .unwrap()
            .replace("serve", "SERVE");
        fake.0.borrow_mut().xml = Some(other);
        assert!(
            ctx.execute(ServiceCommand::Status)
                .unwrap_err()
                .contains("foreign")
        );
    }
    fn install_no_start() -> ServiceCommand {
        ServiceCommand::Install {
            no_start: true,
            allow_dev_binary: true,
        }
    }
    /// #4763: Windows paths ignore case. A host that records its data dir as C:\USERS\... serves
    /// the task registered for c:\users\...: status says running and restart stops and starts it.
    #[test]
    fn a_host_reporting_another_case_of_the_data_dir_is_the_service() {
        let tmp = temp();
        let fake = Fake::default();
        let ctx = context(&fake, tmp.path());
        ctx.execute(install()).unwrap();
        fake.0.borrow_mut().host_dir_upper = true;
        let status = ctx.execute(ServiceCommand::Status).unwrap();
        assert_eq!(status["running"], true, "{status}");
        let restarted = ctx.execute(ServiceCommand::Restart).unwrap();
        assert_eq!(restarted["running"], true, "{restarted}");
        assert!(mutations(&fake).ends_with(&["/Run".to_owned(), "/Run".to_owned()]));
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
        // The versioned task moved to the stable path, which points at the new version.
        let stable = stable_of(&prefix, tmp.path());
        assert_eq!(
            task::task_executable(state.xml.as_ref().unwrap()).unwrap(),
            stable.exe
        );
        assert_eq!(
            state.links.get(&stable.link),
            Some(&task::plain_windows_path(new.parent().unwrap()))
        );
        let stop = state
            .calls
            .iter()
            .position(|v| v == "graceful-stop")
            .unwrap();
        let point = state.calls.iter().position(|v| v == "point").unwrap();
        let create = state.calls.iter().position(|v| v == "/Create").unwrap();
        let run = state.calls.iter().position(|v| v == "/Run").unwrap();
        assert!(stop < point && point < create && create < run);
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
            None,
        );
        assert!(
            commands
                .contains("goat2-host service status --data-dir 'C:\\Users\\O''Brien\\goat data'")
        );
        assert!(commands.contains("schtasks.exe /Query /TN 'task''s name' /V"));
        assert!(commands.contains("schtasks.exe /Run /TN 'task''s name'"));
        // A task on the stable path is restored by the old build pointing it back; it is never
        // re-registered.
        let commands = recovery_commands(
            Path::new("C:\\Users\\O'Brien\\goat data"),
            "task's name",
            "xml",
            true,
            Some(Path::new("C:\\p\\versions\\v'1\\goat2-host.exe")),
        );
        assert!(commands.contains(
            "& 'C:\\p\\versions\\v''1\\goat2-host.exe' service install --no-start --data-dir 'C:\\Users\\O''Brien\\goat data'\nschtasks.exe /Run /TN 'task''s name'"
        ));
        assert!(!commands.contains("/Create"));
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
        assert_eq!(
            status(&fake).unwrap()["registeredExe"],
            json!(task::plain_windows_path(&old))
        );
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
        assert_eq!(
            status(&fake).unwrap()["registeredExe"],
            json!(task::plain_windows_path(&old))
        );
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
    /// A prefix holding the versions old, new and third (each a goat2-host.exe file).
    fn versions(tmp: &Path) -> PathBuf {
        let prefix = tmp.join("prefix");
        for version in ["old", "new", "third"] {
            let dir = prefix.join("versions").join(version);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("goat2-host.exe"), b"binary").unwrap();
        }
        prefix
    }
    fn version_dir(prefix: &Path, version: &str) -> PathBuf {
        canonical_prefix(prefix)
            .unwrap()
            .join("versions")
            .join(version)
    }
    /// The task the old build installs: the stable path pointed at old, running as pid 42.
    fn stable_fixture(tmp: &Path, fake: &Fake) -> PathBuf {
        let prefix = versions(tmp);
        managed_context(fake, tmp, &prefix, "old")
            .execute(install())
            .unwrap();
        prefix
    }
    fn calls_of(fake: &Fake, call: &str) -> usize {
        fake.0.borrow().calls.iter().filter(|c| *c == call).count()
    }
    const S: &str = "S-1-5-21-123";

    /// #4763: a first install that registered its task and pointed the stable path, then failed,
    /// returned early from its undo and left both behind ("the previous service was left as it
    /// was"). It now deletes exactly the task it registered and removes the junction it made.
    #[test]
    fn a_failed_first_install_removes_its_task_and_junction() {
        let tmp = temp();
        let fake = Fake::default();
        let prefix = versions(tmp.path());
        // Queries: original, before /Create, the created readback, then the check that fails.
        fake.0
            .borrow_mut()
            .xml_query_failures
            .extend([false, false, false, true]);
        let err = managed_context(&fake, tmp.path(), &prefix, "old")
            .execute(install())
            .unwrap_err();
        assert!(err.contains("cannot inspect scheduled task"), "{err}");
        let state = fake.0.borrow();
        assert_eq!(state.xml, None, "{err}");
        assert_eq!(state.links.get(&stable_of(&prefix, tmp.path()).link), None);
        assert!(
            state.calls.iter().filter(|c| *c == "/Delete").count() == 1,
            "{:?}",
            state.calls
        );
    }

    /// #4763: uninstall left `<prefix>\current\<unit>` behind; it removes the install's junction, and an
    /// uninstall that finds no task still removes a junction a failed earlier uninstall left.
    #[test]
    fn uninstall_removes_the_stable_path_junction() {
        let tmp = temp();
        let fake = Fake::default();
        let prefix = stable_fixture(tmp.path(), &fake);
        let link = stable_of(&prefix, tmp.path()).link;
        assert!(fake.0.borrow().links.contains_key(&link));
        let ctx = managed_context(&fake, tmp.path(), &prefix, "old");
        let report = ctx.execute(ServiceCommand::Uninstall).unwrap();
        assert_eq!(report["installed"], false);
        assert!(!fake.0.borrow().links.contains_key(&link));

        fake.0
            .borrow_mut()
            .links
            .insert(link.clone(), version_dir(&prefix, "old"));
        ctx.execute(ServiceCommand::Uninstall).unwrap();
        assert!(!fake.0.borrow().links.contains_key(&link));

        // A junction that points outside this install is never removed.
        fake.0
            .borrow_mut()
            .links
            .insert(link.clone(), tmp.path().join("elsewhere"));
        assert!(ctx.execute(ServiceCommand::Uninstall).is_err());
        assert!(fake.0.borrow().links.contains_key(&link));
    }

    /// #4263: the task one build of an install registered was "foreign or changed" to every other
    /// build, so goat2-host service status from the next release refused it. Every build of the
    /// install recognizes its task, on the stable path or on a version folder of the same install;
    /// another install's task stays foreign.
    #[test]
    fn every_build_of_one_install_recognizes_its_task() {
        let tmp = temp();
        let fake = Fake::default();
        let prefix = stable_fixture(tmp.path(), &fake);
        let newer = managed_context(&fake, tmp.path(), &prefix, "new");
        let report = newer.execute(ServiceCommand::Status).unwrap();
        assert_eq!(report["installed"], true);
        assert_eq!(report["running"], true);
        assert_eq!(
            report["registeredExe"],
            json!(stable_of(&prefix, tmp.path()).exe)
        );
        assert_eq!(report["problems"], json!([]));

        // A task an older build registered on its version folder: ours, to be moved once.
        let mut legacy = context(&fake, tmp.path());
        legacy.spec.exe = version_dir(&prefix, "old").join("goat2-host.exe");
        fake.0.borrow_mut().xml =
            Some(super::super::render_task(&legacy.spec, &legacy.account).unwrap());
        let report = newer.execute(ServiceCommand::Status).unwrap();
        assert_eq!(report["installed"], true);
        assert_eq!(report["problems"], json!(["service-versioned-path"]));

        // Another install's version folder is not this install's task.
        let other = versions(&tmp.path().join("elsewhere"));
        legacy.spec.exe = version_dir(&other, "old").join("goat2-host.exe");
        fake.0.borrow_mut().xml =
            Some(super::super::render_task(&legacy.spec, &legacy.account).unwrap());
        for command in [
            ServiceCommand::Status,
            ServiceCommand::Restart,
            ServiceCommand::Uninstall,
            install(),
        ] {
            let err = newer.execute(command).unwrap_err();
            assert!(err.contains("foreign or changed"), "{err}");
        }
        assert_eq!(mutations(&fake), ["/Create", "/Run"]);
    }

    #[test]
    fn a_managed_install_registers_the_stable_path_pointed_at_its_version() {
        let tmp = temp();
        let fake = Fake::default();
        let prefix = stable_fixture(tmp.path(), &fake);
        let stable = stable_of(&prefix, tmp.path());
        let state = fake.0.borrow();
        assert_eq!(
            task::task_executable(state.xml.as_ref().unwrap()).unwrap(),
            stable.exe
        );
        assert_eq!(
            state.links.get(&stable.link),
            Some(&version_dir(&prefix, "old"))
        );
        assert_eq!(state.version, "old");
        let at = |call: &str| state.calls.iter().position(|c| c == call).unwrap();
        assert!(at("point") < at("/Create") && at("/Create") < at("/Run"));
    }

    /// A standard token may not rewrite a task an administrator session registered (scripted here
    /// as a /Create that always fails): installing another build of the install stops the service,
    /// repoints the junction and starts it again without registering the task.
    #[test]
    fn installing_another_build_repoints_without_registering_the_task() {
        let tmp = temp();
        let fake = Fake::default();
        let prefix = stable_fixture(tmp.path(), &fake);
        let before = fake.0.borrow().xml.clone();
        fake.0.borrow_mut().create_failures.extend([true; 4]);
        let report = managed_context(&fake, tmp.path(), &prefix, "new")
            .execute(install())
            .unwrap();
        assert_eq!(report["server"]["version"], "new");
        assert_eq!(mutations(&fake), ["/Create", "/Run", "/Run"]);
        let state = fake.0.borrow();
        assert_eq!(state.xml, before);
        assert_eq!(
            state.links.get(&stable_of(&prefix, tmp.path()).link),
            Some(&version_dir(&prefix, "new"))
        );
        let stop = state
            .calls
            .iter()
            .position(|c| c == "graceful-stop")
            .unwrap();
        let point = state.calls.iter().rposition(|c| c == "point").unwrap();
        let run = state.calls.iter().rposition(|c| c == "/Run").unwrap();
        assert!(stop < point && point < run);
    }

    /// The installer registers with --no-start while the service runs: the junction under a
    /// running host is left alone and the result says how to switch.
    #[test]
    fn install_no_start_never_repoints_a_running_service() {
        let tmp = temp();
        let fake = Fake::default();
        let prefix = stable_fixture(tmp.path(), &fake);
        let report = managed_context(&fake, tmp.path(), &prefix, "new")
            .execute(ServiceCommand::Install {
                no_start: true,
                allow_dev_binary: true,
            })
            .unwrap();
        assert_eq!(report["running"], true);
        let warning = report["warnings"][0].as_str().unwrap();
        assert!(
            warning.contains("keeps its version") && warning.contains("service install"),
            "{warning}"
        );
        assert_eq!(calls_of(&fake, "point"), 1);
        assert_eq!(mutations(&fake), ["/Create", "/Run"]);
        assert_eq!(
            fake.0
                .borrow()
                .links
                .get(&stable_of(&prefix, tmp.path()).link),
            Some(&version_dir(&prefix, "old"))
        );
    }

    /// --no-start over a running versioned task moves it to the stable path (as it re-registered
    /// the task before), pointed at the new version for its next start; the host keeps running.
    #[test]
    fn install_no_start_moves_a_running_versioned_task_to_the_stable_path() {
        let tmp = temp();
        let fake = Fake::default();
        let prefix = versions(tmp.path());
        let mut legacy = context(&fake, tmp.path());
        legacy.spec.exe = version_dir(&prefix, "old").join("goat2-host.exe");
        {
            let mut state = fake.0.borrow_mut();
            state.xml = Some(super::super::render_task(&legacy.spec, &legacy.account).unwrap());
            state.pid = Some(42);
            state.host_pid = 42;
            state.last_pid = 42;
            state.version = "old".into();
        }
        let report = managed_context(&fake, tmp.path(), &prefix, "new")
            .execute(ServiceCommand::Install {
                no_start: true,
                allow_dev_binary: true,
            })
            .unwrap();
        assert_eq!(report["mainPid"], 42);
        assert_eq!(report["problems"], json!([]));
        let stable = stable_of(&prefix, tmp.path());
        let state = fake.0.borrow();
        assert_eq!(
            task::task_executable(state.xml.as_ref().unwrap()).unwrap(),
            stable.exe
        );
        assert_eq!(
            state.links.get(&stable.link),
            Some(&version_dir(&prefix, "new"))
        );
        assert!(!state.calls.iter().any(|c| c == "graceful-stop"));
        drop(state);
        assert_eq!(mutations(&fake), ["/Create"]);
    }

    /// The unelevated update #4263 needed: a task on the stable path is updated by repointing its
    /// junction, release after release; Task Scheduler is never asked for a new definition.
    #[test]
    fn update_of_a_stable_task_repoints_and_never_registers() {
        let tmp = temp();
        let fake = Fake::default();
        let prefix = stable_fixture(tmp.path(), &fake);
        let before = fake.0.borrow().xml.clone();
        fake.0.borrow_mut().create_failures.extend([true; 4]);
        for (version, pid) in [("new", 43), ("third", 44)] {
            let exe = prefix.join("versions").join(version).join("goat2-host.exe");
            let report = update_with(&fake, tmp.path(), &prefix, &exe, version, S, S).unwrap();
            assert_eq!(report["server"]["version"], version);
            assert_eq!(report["mainPid"], pid);
            assert_eq!(
                fake.0
                    .borrow()
                    .links
                    .get(&stable_of(&prefix, tmp.path()).link),
                Some(&version_dir(&prefix, version))
            );
        }
        assert_eq!(fake.0.borrow().xml, before);
        assert_eq!(mutations(&fake), ["/Create", "/Run", "/Run", "/Run"]);
        let status = status_for_update_with(&fake, tmp.path(), &prefix, S, S).unwrap();
        assert_eq!(
            status["registeredExe"],
            json!(stable_of(&prefix, tmp.path()).exe)
        );
        assert_eq!(
            status["versionExe"],
            json!(version_dir(&prefix, "third").join("goat2-host.exe"))
        );
        fake.0.borrow_mut().loaded_exe = Some(version_dir(&prefix, "new").join("goat2-host.exe"));
        let err = status_for_update_with(&fake, tmp.path(), &prefix, S, S).unwrap_err();
        assert!(err.contains("does not match registration"), "{err}");
    }

    /// A versioned task is moved to the stable path by its first update; later updates only
    /// repoint the junction.
    #[test]
    fn update_moves_a_versioned_task_to_the_stable_path_once() {
        let tmp = temp();
        let fake = Fake::default();
        let (prefix, _, new) = update_fixture(tmp.path(), &fake);
        update_with(&fake, tmp.path(), &prefix, &new, "new", S, S).unwrap();
        let third = prefix.join("versions/third/goat2-host.exe");
        std::fs::create_dir_all(third.parent().unwrap()).unwrap();
        std::fs::write(&third, b"binary").unwrap();
        let report = update_with(&fake, tmp.path(), &prefix, &third, "third", S, S).unwrap();
        assert_eq!(report["server"]["version"], "third");
        assert_eq!(calls_of(&fake, "/Create"), 1);
        assert_eq!(calls_of(&fake, "point"), 2);
    }

    /// Task Scheduler refuses to move a task an administrator session registered: the update rolls
    /// back to the untouched old task (the junction it made is removed again) and names the one
    /// elevated step.
    #[test]
    fn a_refused_move_to_the_stable_path_rolls_back_and_names_the_elevated_step() {
        let tmp = temp();
        let fake = Fake::default();
        let (prefix, _, new) = update_fixture(tmp.path(), &fake);
        let original = fake.0.borrow().xml.clone();
        fake.0.borrow_mut().create_failures.push_back(true);
        let err = update_with(&fake, tmp.path(), &prefix, &new, "new", S, S).unwrap_err();
        assert!(
            err.contains("rolled back to old")
                && err.contains("elevated PowerShell")
                && err.contains("service install --data-dir"),
            "{err}"
        );
        let state = fake.0.borrow();
        assert_eq!(state.xml, original);
        assert_eq!(state.links.get(&stable_of(&prefix, tmp.path()).link), None);
        assert!(state.calls.iter().any(|c| c == "unlink"));
        assert_eq!(state.version, "old");
        assert_eq!(state.pid, Some(43));
    }

    /// A replacement that reports another version is stopped and the junction points back at the
    /// old version, which runs again; the task is never registered.
    #[test]
    fn a_failed_stable_update_points_the_junction_back() {
        let tmp = temp();
        let fake = Fake::default();
        let prefix = stable_fixture(tmp.path(), &fake);
        let before = fake.0.borrow().xml.clone();
        fake.0.borrow_mut().new_version_override = Some("wrong".into());
        let new = prefix.join("versions/new/goat2-host.exe");
        let err = update_with(&fake, tmp.path(), &prefix, &new, "new", S, S).unwrap_err();
        assert!(err.contains("rolled back to old"), "{err}");
        let state = fake.0.borrow();
        assert_eq!(state.xml, before);
        assert_eq!(
            state.links.get(&stable_of(&prefix, tmp.path()).link),
            Some(&version_dir(&prefix, "old"))
        );
        assert_eq!(state.version, "old");
        drop(state);
        assert_eq!(mutations(&fake), ["/Create", "/Run", "/Run", "/Run"]);
    }

    /// The stable path is replaced by something other than its junction: the update refuses to
    /// touch it and restarts the old service.
    #[test]
    fn a_stable_path_that_changed_refuses_the_switch() {
        let tmp = temp();
        let fake = Fake::default();
        let prefix = stable_fixture(tmp.path(), &fake);
        let new = prefix.join("versions/new/goat2-host.exe");
        fake.0.borrow_mut().links.clear();
        let err = update_with(&fake, tmp.path(), &prefix, &new, "new", S, S).unwrap_err();
        assert!(err.contains("points at no version"), "{err}");
        assert_eq!(calls_of(&fake, "graceful-stop"), 0);
        assert_eq!(mutations(&fake), ["/Create", "/Run"]);
    }
    /// Review R1 P1: installing over a running versioned task registers before it stops anything,
    /// so a refused registration (a task an administrator session registered) leaves the service
    /// running as it was and removes the junction the install made.
    #[test]
    fn a_refused_install_leaves_the_running_service_alone() {
        let tmp = temp();
        let fake = Fake::default();
        let (prefix, _, _) = update_fixture(tmp.path(), &fake);
        let original = fake.0.borrow().xml.clone();
        fake.0.borrow_mut().create_failures.push_back(true);
        let err = managed_context(&fake, tmp.path(), &prefix, "new")
            .execute(install())
            .unwrap_err();
        assert!(
            err.contains("elevated PowerShell") && err.contains("left as it was"),
            "{err}"
        );
        let state = fake.0.borrow();
        assert_eq!(state.xml, original);
        assert_eq!(state.pid, Some(42));
        assert_eq!(state.links.get(&stable_of(&prefix, tmp.path()).link), None);
        assert!(!state.calls.iter().any(|c| c == "graceful-stop"));
    }

    /// Review R1 P1: a new build that does not start after the switch is undone: the junction
    /// points back and the version that ran before runs again.
    #[test]
    fn a_failed_start_after_install_restores_the_previous_service() {
        let tmp = temp();
        let fake = Fake::default();
        let prefix = stable_fixture(tmp.path(), &fake);
        fake.0.borrow_mut().run_failures.push_back(true);
        let err = managed_context(&fake, tmp.path(), &prefix, "new")
            .execute(install())
            .unwrap_err();
        assert!(err.contains("restored and restarted"), "{err}");
        let state = fake.0.borrow();
        assert_eq!(
            state.links.get(&stable_of(&prefix, tmp.path()).link),
            Some(&version_dir(&prefix, "old"))
        );
        assert_eq!(state.version, "old");
        assert!(state.pid.is_some());
    }

    /// Review R1 P1: Task Scheduler starts an instance while the junction is being repointed. The
    /// checks after the switch find it; the rollback stops it, points the junction back and starts
    /// the old version, so no host keeps running with another version's helpers.
    #[test]
    fn a_scheduler_start_during_the_switch_is_stopped_and_rolled_back() {
        let tmp = temp();
        let fake = Fake::default();
        let prefix = stable_fixture(tmp.path(), &fake);
        fake.0.borrow_mut().start_on_point = true;
        let new = prefix.join("versions/new/goat2-host.exe");
        let err = update_with(&fake, tmp.path(), &prefix, &new, "new", S, S).unwrap_err();
        assert!(err.contains("rolled back to old"), "{err}");
        assert_eq!(calls_of(&fake, "graceful-stop"), 2);
        let state = fake.0.borrow();
        assert_eq!(
            state.links.get(&stable_of(&prefix, tmp.path()).link),
            Some(&version_dir(&prefix, "old"))
        );
        assert_eq!(state.version, "old");
    }

    /// Review R1 P2: a junction at the stable path that points outside this install is not GOAT's:
    /// install, update and status refuse it and never repoint or remove it.
    #[test]
    fn a_junction_pointing_outside_the_install_is_refused() {
        let tmp = temp();
        let fake = Fake::default();
        let prefix = stable_fixture(tmp.path(), &fake);
        let link = stable_of(&prefix, tmp.path()).link;
        let elsewhere = canonical_prefix(tmp.path()).unwrap().join("elsewhere");
        fake.0
            .borrow_mut()
            .links
            .insert(link.clone(), elsewhere.clone());
        let points = calls_of(&fake, "point");
        let err = managed_context(&fake, tmp.path(), &prefix, "new")
            .execute(install())
            .unwrap_err();
        assert!(err.contains("points outside this installation"), "{err}");
        let new = prefix.join("versions/new/goat2-host.exe");
        let err = update_with(&fake, tmp.path(), &prefix, &new, "new", S, S).unwrap_err();
        assert!(err.contains("points outside this installation"), "{err}");
        assert!(status_for_update_with(&fake, tmp.path(), &prefix, S, S).is_err());
        assert_eq!(calls_of(&fake, "point"), points);
        assert_eq!(calls_of(&fake, "graceful-stop"), 0);
        assert_eq!(fake.0.borrow().links.get(&link), Some(&elsewhere));
    }
    /// Review R2 P1: the original service's stop is refused or its response is lost after the
    /// host exited. Install changes nothing else, never stops a second time and never calls the
    /// original a replacement; it says how to check and restart.
    #[test]
    fn an_unconfirmed_stop_switches_nothing_and_never_stops_twice() {
        for lost_response in [false, true] {
            let tmp = temp();
            let fake = Fake::default();
            let prefix = stable_fixture(tmp.path(), &fake);
            {
                let mut state = fake.0.borrow_mut();
                state.refuse_stop = !lost_response;
                state.stop_response_lost = lost_response;
            }
            let err = managed_context(&fake, tmp.path(), &prefix, "new")
                .execute(install())
                .unwrap_err();
            assert!(
                err.contains("stop is unconfirmed") && err.contains("service restart"),
                "{err}"
            );
            assert_eq!(calls_of(&fake, "graceful-stop"), 1);
            assert_eq!(calls_of(&fake, "point"), 1);
            assert_eq!(mutations(&fake), ["/Create", "/Run"]);
            assert_eq!(
                fake.0
                    .borrow()
                    .links
                    .get(&stable_of(&prefix, tmp.path()).link),
                Some(&version_dir(&prefix, "old"))
            );
        }
    }

    /// Review R2 P1: --no-start never repoints a task already on the stable path, running or not:
    /// the scheduler may start it between any check and the switch, and --no-start has no later
    /// check. The switch is left to install or update.
    #[test]
    fn install_no_start_never_repoints_a_stable_task() {
        let tmp = temp();
        let fake = Fake::default();
        let prefix = stable_fixture(tmp.path(), &fake);
        {
            let mut state = fake.0.borrow_mut();
            state.pid = None;
            state.host_pid = 0;
        }
        let report = managed_context(&fake, tmp.path(), &prefix, "new")
            .execute(ServiceCommand::Install {
                no_start: true,
                allow_dev_binary: true,
            })
            .unwrap();
        assert!(
            report["warnings"][0]
                .as_str()
                .unwrap()
                .contains("keeps its version")
        );
        assert_eq!(calls_of(&fake, "point"), 1);
        assert_eq!(
            fake.0
                .borrow()
                .links
                .get(&stable_of(&prefix, tmp.path()).link),
            Some(&version_dir(&prefix, "old"))
        );
    }

    /// Review R2 P2: a task someone replaced after the install registered its own is not
    /// overwritten by the rollback.
    #[test]
    fn undo_never_replaces_a_task_changed_since_the_install() {
        let tmp = temp();
        let fake = Fake::default();
        let (prefix, _, _) = update_fixture(tmp.path(), &fake);
        // Another build of this install registered its own version folder meanwhile: still this
        // install's task, but not the definition the install made.
        let third = prefix.join("versions/third/goat2-host.exe");
        std::fs::create_dir_all(third.parent().unwrap()).unwrap();
        std::fs::write(&third, b"binary").unwrap();
        let mut other = context(&fake, tmp.path());
        other.spec.exe = version_dir(&prefix, "third").join("goat2-host.exe");
        let replaced = super::super::render_task(&other.spec, &other.account).unwrap();
        fake.0.borrow_mut().replace_xml_on_run = Some(replaced.clone());
        let err = managed_context(&fake, tmp.path(), &prefix, "new")
            .execute(install())
            .unwrap_err();
        assert!(err.contains("refusing to restore it"), "{err}");
        assert_eq!(fake.0.borrow().xml.as_deref(), Some(replaced.as_str()));
        assert_eq!(calls_of(&fake, "/Create"), 1);
    }
}
