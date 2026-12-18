//! Phase 4a-1 host side: whose Pen service is installed, row 6 with a goat2-pen-rust service, and the default path's
//! rollback of one (pen_node_owner.rs). Commands and the probe are fakes; nothing runs a service manager.

use std::ffi::OsString;
use std::sync::Mutex;
use std::time::Duration;

use goat2_contracts::PenImplChoice;
use goat2_mesh::pen::PenImpl;

use super::*;

#[test]
fn only_this_channel_s_goat2_pen_rust_is_rust() {
    for (program, rust) in [
        ("/Users/u/.local/bin/goat2-pen-rust", true),
        (r"C:\Users\u\AppData\Local\GOAT\goat2-pen-rust.exe", true),
        (r"C:\x\GOAT2-PEN-RUST.EXE", true),
        ("/Users/u/.local/bin/goat2-pen", false),
        ("/opt/goat2-pen-rust/goat2-pen", false),
        ("/x/goat2-dev-pen-rust", false),
    ] {
        assert_eq!(starts_rust(PenChannel::Release, program), rust, "{program}");
    }
    assert!(starts_rust(PenChannel::Dev, "/x/goat2-dev-pen-rust"));
}

/// The host reads the Labs choice from settings.json at start; anything it cannot read is Go.
#[test]
fn the_stored_labs_choice_is_read_and_anything_unreadable_is_go() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(setting_in(dir.path()), PenImplChoice::Go);
    let file = dir.path().join("settings.json");
    std::fs::write(&file, r#"{"version":1,"settings":{"penImpl":"rust"}}"#).unwrap();
    assert_eq!(setting_in(dir.path()), PenImplChoice::Rust);
    std::fs::write(&file, r#"{"version":1,"settings":{"penImpl":"go"}}"#).unwrap();
    assert_eq!(setting_in(dir.path()), PenImplChoice::Go);
    // a newer GOAT's file is not read: its defaults (Go) apply
    std::fs::write(&file, r#"{"version":2,"settings":{"penImpl":"rust"}}"#).unwrap();
    assert_eq!(setting_in(dir.path()), PenImplChoice::Go);
    std::fs::write(&file, r#"{"version":1,"settings":{"penImpl":"auto"}}"#).unwrap();
    assert_eq!(setting_in(dir.path()), PenImplChoice::Go);
}

#[test]
fn the_program_is_read_from_a_plist_a_unit_and_a_task() {
    let dir = tempfile::tempdir().unwrap();
    let plist = dir.path().join("p.plist");
    std::fs::write(
        &plist,
        "<plist><dict><key>Label</key><string>si.goat.goat2.pen</string><key>ProgramArguments</key>\n<array>\n<string>/A &amp; B/goat2-pen-rust</string>\n<string>up</string></array></dict></plist>",
    )
    .unwrap();
    let file = ServiceFile {
        manager: Manager::Launchd,
        path: plist,
        name: "si.goat.goat2.pen",
    };
    assert_eq!(
        file_program(&file, dir.path()).as_deref(),
        Some("/A & B/goat2-pen-rust")
    );
    let unit = dir.path().join("goat2-pen.service");
    std::fs::write(
        &unit,
        "[Service]\nExecStart=\"/home/u/My Apps/goat2-pen-rust\" up --foreground --service\n",
    )
    .unwrap();
    let file = ServiceFile {
        manager: Manager::Systemd,
        path: unit,
        name: "goat2-pen.service",
    };
    assert_eq!(
        file_program(&file, dir.path()).as_deref(),
        Some("/home/u/My Apps/goat2-pen-rust")
    );
    // schtasks may print the definition as UTF-16: the NULs are dropped
    let xml =
        "<Task><Actions><Exec><Command>C:\\g\\goat2-pen-rust.exe</Command></Exec></Actions></Task>";
    let utf16ish: String = xml.chars().flat_map(|c| [c, '\0']).collect();
    assert_eq!(
        task_program(&utf16ish).as_deref(),
        Some(r"C:\g\goat2-pen-rust.exe")
    );
    assert_eq!(task_program("<Task/>"), None);
}

#[test]
fn only_the_channel_s_default_folder_has_a_service() {
    let home = std::path::Path::new("/Users/u");
    assert_eq!(
        default_home(
            PenChannel::Release,
            &home.join(".goat2/pen"),
            Some(home.into())
        ),
        Some(home.into())
    );
    assert_eq!(
        default_home(PenChannel::Dev, &home.join(".goat2/pen"), Some(home.into())),
        None
    );
    assert_eq!(
        default_home(
            PenChannel::Release,
            std::path::Path::new("/tmp/x/pen"),
            Some(home.into())
        ),
        None
    );
    assert_eq!(
        default_home(PenChannel::Release, &home.join(".goat2/pen"), None),
        None
    );
}

/// Records each command; plutil -extract answers the given program.
struct Cmds {
    calls: Mutex<Vec<String>>,
    program: &'static str,
}

impl ServiceCommands for Cmds {
    fn run<'a>(
        &'a self,
        program: &'a str,
        args: Vec<OsString>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send + 'a>>
    {
        let line = std::iter::once(program.to_owned())
            .chain(args.iter().map(|a| a.to_string_lossy().into_owned()))
            .collect::<Vec<_>>()
            .join(" ");
        self.calls.lock().unwrap().push(line.clone());
        let out = if line.starts_with("plutil -extract") {
            Ok(format!(
                r#"["{}","up","--foreground","--service"]"#,
                self.program
            ))
        } else {
            Ok(String::new())
        };
        Box::pin(async move { out })
    }
}

fn cmds(program: &'static str) -> Cmds {
    Cmds {
        calls: Mutex::new(Vec::new()),
        program,
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn install(home: &std::path::Path, program: &str) {
    if cfg!(target_os = "macos") {
        let p = home.join("Library/LaunchAgents/si.goat.goat2.pen.plist");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, format!("<key>ProgramArguments</key><array><string>{program}</string><string>up</string></array>")).unwrap();
    } else {
        let p = home.join(".config/systemd/user/goat2-pen.service");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(
            &p,
            format!("ExecStart=\"{program}\" up --foreground --service\n"),
        )
        .unwrap();
    }
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
#[tokio::test]
async fn installed_service_tells_go_from_rust_by_its_program() {
    let home = tempfile::tempdir().unwrap();
    let pen = home.path().join(".goat2/pen");
    let c = cmds("x");
    let look = |managed| {
        installed_service(
            PenChannel::Release,
            &pen,
            managed,
            Some(home.path().into()),
            &c,
        )
    };
    assert_eq!(look(false).await, InstalledService::None);
    assert_eq!(look(true).await, InstalledService::Go);
    install(home.path(), "/Users/u/.local/bin/goat2-pen");
    assert_eq!(look(false).await, InstalledService::Go);
    install(home.path(), "/Users/u/.local/bin/goat2-pen-rust");
    let InstalledService::Rust(RustService {
        file: Some((file, at)),
    }) = look(false).await
    else {
        panic!("not a goat2-pen-rust service");
    };
    assert_eq!(at, home.path());
    assert!(file.path.starts_with(home.path()));
    // another folder than the channel's default never has one
    let other = installed_service(
        PenChannel::Release,
        &home.path().join("x/pen"),
        false,
        Some(home.path().into()),
        &c,
    )
    .await;
    assert_eq!(other, InstalledService::None);
    assert!(
        c.calls.lock().unwrap().is_empty(),
        "no command for a launchd or systemd lookup"
    );
}

#[test]
fn row6_is_a_mismatch_only_for_a_go_service_and_waits_for_a_rust_one() {
    let absent = || NodeAnswer::Absent("no socket".into());
    let rust = InstalledService::Rust(RustService { file: None });
    assert_eq!(
        rust_rule(false, absent(), &InstalledService::None),
        RustRule::Spawn
    );
    let RustRule::Standby(why) = rust_rule(false, absent(), &InstalledService::Go) else {
        panic!("a Go service is no spawn");
    };
    assert!(why.contains("a Go goat2-pen service is installed"), "{why}");
    assert_eq!(
        rust_rule(false, absent(), &rust),
        RustRule::Standby(RUST_SERVICE_WAIT.into())
    );
    // the earlier rows come first
    assert!(matches!(
        rust_rule(true, absent(), &InstalledService::None),
        RustRule::Standby(_)
    ));
}

/// A node that answers Go once its service was pointed at goat2-pen.
struct Probe;

impl SwitchProbe for Probe {
    fn identify(&self) -> ProbeFuture<'_, NodeAnswer> {
        Box::pin(async {
            NodeAnswer::Go(NodeStatus {
                pid: Some(77),
                ..Default::default()
            })
        })
    }
    fn yield_rust(&self) -> ProbeFuture<'_, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
    fn stop_external(&self, _pid: Option<u32>) -> ProbeFuture<'_, Result<(), String>> {
        Box::pin(async { Ok(()) })
    }
}

fn context<'a>(
    implementation: PenImpl,
    home: &'a std::path::Path,
    binary: &'a std::path::Path,
    report: &'a (dyn Fn(Option<String>) + Sync),
    commands: &'a dyn ServiceCommands,
) -> SwitchContext<'a> {
    SwitchContext {
        implementation,
        pen_home: home,
        probe_timeout: Duration::from_millis(200),
        graceful: Duration::from_millis(200),
        bundled: None,
        report,
        binary,
        commands,
    }
}

/// The default path's switch step runs the rollback when nothing answers (on Windows only after a yield, so this step
/// runs no command there; [back_to_go] itself is tested on every OS below).
#[cfg(not(windows))]
#[tokio::test]
async fn the_default_path_points_a_rust_launchd_service_back_at_goat2_pen() {
    let dir = tempfile::tempdir().unwrap();
    let bundled = dir.path().join("goat2-pen");
    std::fs::write(&bundled, "go").unwrap();
    let file = ServiceFile {
        manager: Manager::Launchd,
        path: dir.path().join("si.goat.goat2.pen.plist"),
        name: "si.goat.goat2.pen",
    };
    let reports = Mutex::new(Vec::new());
    let report = |r: Option<String>| reports.lock().unwrap().push(r);
    let c = cmds("/Users/u/.local/bin/goat2-pen-rust");
    let pen = dir.path().join("pen");
    let cx = context(PenImpl::Go, &pen, &bundled, &report, &c);
    let installed = InstalledService::Rust(RustService {
        file: Some((file, dir.path().into())),
    });
    let step = switch_step(
        &cx,
        &Probe,
        NodeAnswer::Absent("no socket".into()),
        false,
        async { installed },
    )
    .await;
    assert_eq!(step, SwitchStep::Spawn);
    let calls = c.calls.lock().unwrap().clone();
    assert!(
        calls
            .iter()
            .any(|l| l.starts_with("plutil -replace ProgramArguments")
                && l.contains(json_path(&bundled).as_str())),
        "{calls:?}"
    );
    // no failure in diagnostics, only the cleared report of the step
    assert!(
        reports.lock().unwrap().iter().all(Option::is_none),
        "{:?}",
        reports.lock().unwrap()
    );
}

#[tokio::test]
async fn a_rust_windows_task_is_named_for_the_person_and_nothing_else_runs() {
    let reports = Mutex::new(Vec::new());
    let report = |r: Option<String>| reports.lock().unwrap().push(r);
    let c = cmds("x");
    let p = std::path::Path::new("/x/pen");
    let cx = context(PenImpl::Go, p, p, &report, &c);
    back_to_go(
        &cx,
        &Probe,
        InstalledService::Rust(RustService { file: None }),
    )
    .await;
    back_to_go(&cx, &Probe, InstalledService::Go).await;
    back_to_go(&cx, &Probe, InstalledService::None).await;
    let got = reports.lock().unwrap().clone();
    assert_eq!(got.len(), 1);
    assert!(got[0].as_deref().unwrap().contains("run goat2-pen up"));
    assert!(c.calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn with_rust_selected_an_installed_rust_service_is_waited_for() {
    let reports = Mutex::new(Vec::new());
    let report = |r: Option<String>| reports.lock().unwrap().push(r);
    let c = cmds("x");
    let p = std::path::Path::new("/x/pen");
    let cx = context(PenImpl::Rust, p, p, &report, &c);
    let installed = InstalledService::Rust(RustService { file: None });
    let step = switch_step(
        &cx,
        &Probe,
        NodeAnswer::Absent("no socket".into()),
        false,
        async { installed },
    )
    .await;
    assert_eq!(step, SwitchStep::Standby);
    assert_eq!(
        reports.lock().unwrap().last().cloned().flatten().as_deref(),
        Some(RUST_SERVICE_WAIT)
    );
    assert!(
        c.calls.lock().unwrap().is_empty(),
        "the Rust path changes no service"
    );
}

/// The rollback itself on every OS: a goat2-pen-rust launchd job is pointed at the bundled goat2-pen through the
/// existing refresh, with nothing in diagnostics.
#[tokio::test]
async fn back_to_go_repoints_a_rust_job_at_the_bundled_goat2_pen() {
    let dir = tempfile::tempdir().unwrap();
    let bundled = dir.path().join("goat2-pen");
    std::fs::write(&bundled, "go").unwrap();
    let file = ServiceFile {
        manager: Manager::Launchd,
        path: dir.path().join("si.goat.goat2.pen.plist"),
        name: "si.goat.goat2.pen",
    };
    let reports = Mutex::new(Vec::new());
    let report = |r: Option<String>| reports.lock().unwrap().push(r);
    let c = cmds("/Users/u/.local/bin/goat2-pen-rust");
    let cx = context(PenImpl::Go, dir.path(), &bundled, &report, &c);
    let installed = InstalledService::Rust(RustService {
        file: Some((file, dir.path().into())),
    });
    back_to_go(&cx, &Probe, installed).await;
    let calls = c.calls.lock().unwrap().clone();
    assert!(
        calls
            .iter()
            .any(|l| l.starts_with("plutil -replace ProgramArguments")
                && l.contains(json_path(&bundled).as_str())),
        "{calls:?}"
    );
    assert!(
        reports.lock().unwrap().is_empty(),
        "{:?}",
        reports.lock().unwrap()
    );
}

/// A path as plutil's -json argument carries it (JSON string text: a Windows path's backslashes doubled).
fn json_path(p: &std::path::Path) -> String {
    let quoted = serde_json::to_string(&p.display().to_string()).unwrap();
    quoted[1..quoted.len() - 1].to_owned()
}

/// A node the operator stopped (down) or that left keeps its goat2-pen-rust service as it is on the default path
/// (review r1 finding 4), and a rollback is tried once per service and process (finding 8).
#[tokio::test]
async fn no_rollback_under_a_stop_marker_and_one_try_per_service() {
    let dir = tempfile::tempdir().unwrap();
    let bundled = dir.path().join("goat2-pen");
    std::fs::write(&bundled, "go").unwrap();
    let file = || ServiceFile {
        manager: Manager::Launchd,
        path: dir.path().join("si.goat.goat2.pen.plist"),
        name: "si.goat.goat2.pen",
    };
    let installed = || {
        InstalledService::Rust(RustService {
            file: Some((file(), dir.path().into())),
        })
    };
    let report = |_: Option<String>| {};
    let c = cmds("/Users/u/.local/bin/goat2-pen-rust");
    let pen = dir.path().join("pen");
    let cx = context(PenImpl::Go, &pen, &bundled, &report, &c);
    let absent = || NodeAnswer::Absent("no socket".into());
    let step = switch_step(&cx, &Probe, absent(), true, async { installed() }).await;
    assert_eq!(step, SwitchStep::Spawn);
    assert!(
        c.calls.lock().unwrap().is_empty(),
        "a stopped node's service was touched"
    );
    back_to_go(&cx, &Probe, installed()).await;
    let first = c.calls.lock().unwrap().len();
    assert!(first > 0);
    back_to_go(&cx, &Probe, installed()).await;
    assert_eq!(
        c.calls.lock().unwrap().len(),
        first,
        "a second rollback of the same service ran"
    );
}

/// Service commands that all fail (a launchd that refuses everything).
struct Refusing(Mutex<usize>);

impl ServiceCommands for Refusing {
    fn run<'a>(
        &'a self,
        _program: &'a str,
        _args: Vec<OsString>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send + 'a>>
    {
        *self.0.lock().unwrap() += 1;
        Box::pin(async { Err("launchd refused".to_owned()) })
    }
}

/// A rollback that failed is said again whenever it is asked for (a later yield clears diagnostics) and never tried
/// again (review r2 finding 2).
#[tokio::test]
async fn a_failed_rollback_is_reported_again_and_not_retried() {
    let dir = tempfile::tempdir().unwrap();
    let bundled = dir.path().join("goat2-pen");
    std::fs::write(&bundled, "go").unwrap();
    let installed = || {
        InstalledService::Rust(RustService {
            file: Some((
                ServiceFile {
                    manager: Manager::Launchd,
                    path: dir.path().join("si.goat.goat2.pen.plist"),
                    name: "si.goat.goat2.pen",
                },
                dir.path().into(),
            )),
        })
    };
    let reports = Mutex::new(Vec::new());
    let report = |r: Option<String>| reports.lock().unwrap().push(r);
    let c = Refusing(Mutex::new(0));
    let cx = context(PenImpl::Go, dir.path(), &bundled, &report, &c);
    back_to_go(&cx, &Probe, installed()).await;
    let ran = *c.0.lock().unwrap();
    assert!(ran > 0);
    back_to_go(&cx, &Probe, installed()).await;
    assert_eq!(*c.0.lock().unwrap(), ran, "the failed rollback ran again");
    let got = reports.lock().unwrap().clone();
    assert_eq!(got.len(), 2, "{got:?}");
    assert_eq!(got[0], got[1]);
    assert!(
        got[0]
            .as_deref()
            .unwrap()
            .contains("pointing it back at goat2-pen failed")
    );
}
