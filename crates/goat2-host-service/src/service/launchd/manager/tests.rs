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
    fn run(&self, program: &str, args: &[&str], timeout: Duration) -> Result<Output, RunError> {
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
            Some("print") if self.job.borrow().is_none() && self.print_error.borrow().is_some() => {
                Err(RunError::Failed(self.print_error.borrow().unwrap().into()))
            }
            Some("print") if *self.lingers.borrow() > 0 && self.unloading.borrow().is_some() => {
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
    runner.bootstrap_host =
        Some(json!({"running":true,"owner":"service","pid":42,"dataDir":dir,"version":"new"}));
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
    runner.bootstrap_host =
        Some(json!({"running":true,"owner":"service","pid":42,"dataDir":dir,"version":version}));
    runner
}
/// After a first update the service runs `new` from its stable copy; `newer` is published.
fn stable_update_fixture() -> (tempfile::TempDir, PathBuf, PathBuf, PathBuf, PathBuf, Spec) {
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
    fn run(&self, program: &str, args: &[&str], timeout: Duration) -> Result<Output, RunError> {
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
    *inner.host.borrow_mut() =
        json!({"running": true, "owner": "service", "pid": 42, "dataDir": dir, "version": "old"});
    let old_host =
        json!({"running": true, "owner": "service", "pid": 44, "dataDir": dir, "version": "old"});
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
    let report = execute_for(&runner, ServiceCommand::Status, &dir, &agents, &spec).unwrap();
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
    fn run(&self, program: &str, args: &[&str], timeout: Duration) -> Result<Output, RunError> {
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
        let error = update_with(&runner, &dir, &agents, &prefix, &new, "new", 501).unwrap_err();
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
        *inner.host.borrow_mut() =
            json!({"running":true,"owner":"service","pid":42,"dataDir":dir,"version":"old"});
        let runner = LostStop {
            inner,
            accepted: false,
            inspect_timeout: false,
            stopping,
            exits,
        };
        let error = update_with(&runner, &dir, &agents, &prefix, &new, "new", 501).unwrap_err();
        assert!(!error.contains("nothing was replaced, but the stop may still be pending"));
        if exits {
            assert!(error.contains("rolled back to old") || error.contains("recovery commands:"));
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
        let report = update_with(&runner, &dir, &agents, &prefix, &new, "new", 501).unwrap();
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
    let report = update_with(&runner, &dir, &agents, &prefix, &newer, "newer", 501).unwrap();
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
    let error = update_with(&runner, &dir, &agents, &prefix, &newer, "newer", 501).unwrap_err();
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
    fn run(&self, program: &str, args: &[&str], timeout: Duration) -> Result<Output, RunError> {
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
    let error = update_with(&retry, &dir, &agents, &prefix, &newer, "newer", 501).unwrap_err();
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
    let again = execute(&runner, install, &dir, &agents, &layout.exe(), "/bin", 501).unwrap();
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
    assert!(
        !runner
            .calls
            .borrow()
            .iter()
            .any(|s| s.contains("bootout") || s.contains("bootstrap") || s.contains("kickstart"))
    );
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
    std::fs::write(
        plist(&agents, &spec),
        b"<plist version=\"1.0\"><dict><key>Label</key><string>foreign</string></dict></plist>",
    )
    .unwrap();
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
    let status = execute_for(&runner, ServiceCommand::Status, &dir, &agents, &spec).unwrap();
    assert_eq!(status["mainPid"], 42);
    assert_eq!(status["running"], false);
}
#[test]
fn uninstall_removes_only_owned_plist_and_keeps_data() {
    let (_tmp, dir, agents, spec) = setup();
    owned(&agents, &spec);
    std::fs::write(dir.join("keep"), b"important").unwrap();
    let runner = fake(&spec);
    let status = execute_for(&runner, ServiceCommand::Uninstall, &dir, &agents, &spec).unwrap();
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
    let report = execute_for(&runner, ServiceCommand::Uninstall, &dir, &agents, &spec).unwrap();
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
    let restarted = execute_for(&runner, ServiceCommand::Restart, &dir, &agents, &spec).unwrap();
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
    let report = execute_for(&runner, ServiceCommand::Restart, &dir, &agents, &spec).unwrap();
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
        *runner.host.borrow_mut() =
            json!({"running":true,"owner":"service","pid":41,"dataDir":dir,"version":"old"});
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
    let error = execute_for(&runner, ServiceCommand::Uninstall, &dir, &agents, &spec).unwrap_err();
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
    let aliased = current.replace(&home_xml, &format!("<string>{}</string>", alias.display()));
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
