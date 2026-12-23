//! Bidirectional Pen service reconciliation tests (macOS launchd, Linux systemd, Windows Task Scheduler,
//! direct unmanaged child, fail-closed binary checks, `GOAT_PEN_IMPL` override precedence, and anti-loop bounds).
//! All service manager commands and socket probes are deterministic fakes.

use std::collections::VecDeque;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use goat2_contracts::{PenImplChoice, PenImplSource};
use goat2_mesh::pen::{PenImpl, ResolvedImpl};

use super::*;

fn write_exe(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(path, content).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn sample_task_xml(program: &str, args: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <Principals>
    <Principal id="Author"><UserId>DESKTOP-1\jun</UserId></Principal>
  </Principals>
  <Actions Context="Author">
    <Exec>
      <Command>{program}</Command>
      <Arguments>{args}</Arguments>
    </Exec>
  </Actions>
</Task>"#
    )
}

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

/// The host reads the Labs choice from settings.json at start; anything it cannot read is Rust.
/// `GOAT_PEN_IMPL` always overrides `HostSettings.penImpl` in both directions.
#[test]
fn the_stored_labs_choice_and_env_override_precedence() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(setting_in(dir.path()), PenImplChoice::Rust);
    let file = dir.path().join("settings.json");
    std::fs::write(&file, r#"{"version":1,"settings":{"penImpl":"rust"}}"#).unwrap();
    let rust_setting = setting_in(dir.path());
    assert_eq!(rust_setting, PenImplChoice::Rust);

    // Env override beats persisted setting in both directions.
    let env_go = ResolvedImpl::resolve(Some(OsStr::new("go")), Some(rust_setting));
    assert_eq!(env_go.selection.requested, PenImpl::Go);
    assert_eq!(env_go.source, PenImplSource::Env);

    std::fs::write(&file, r#"{"version":1,"settings":{"penImpl":"go"}}"#).unwrap();
    let go_setting = setting_in(dir.path());
    assert_eq!(go_setting, PenImplChoice::Go);
    let env_rust = ResolvedImpl::resolve(Some(OsStr::new("rust")), Some(go_setting));
    assert_eq!(env_rust.selection.requested, PenImpl::Rust);
    assert_eq!(env_rust.source, PenImplSource::Env);

    // Unset or empty env falls back to the stored setting.
    let from_setting = ResolvedImpl::resolve(Some(OsStr::new("")), Some(PenImplChoice::Rust));
    assert_eq!(from_setting.selection.requested, PenImpl::Rust);
    assert_eq!(from_setting.source, PenImplSource::Default);
    let opted_out = ResolvedImpl::resolve(None, Some(PenImplChoice::Go));
    assert_eq!(opted_out.selection.requested, PenImpl::Go);
    assert_eq!(opted_out.source, PenImplSource::Setting);

    // A newer GOAT's file or invalid value reads as the default, Rust.
    std::fs::write(&file, r#"{"version":2,"settings":{"penImpl":"go"}}"#).unwrap();
    assert_eq!(setting_in(dir.path()), PenImplChoice::Rust);
    std::fs::write(&file, r#"{"version":1,"settings":{"penImpl":"auto"}}"#).unwrap();
    assert_eq!(setting_in(dir.path()), PenImplChoice::Rust);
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
    // schtasks may print the definition as UTF-16: the NULs are dropped.
    let xml = sample_task_xml(r"C:\g\goat2-pen-rust.exe", WINDOWS_TASK_ARGS);
    let utf16ish: String = xml.chars().flat_map(|c| [c, '\0']).collect();
    assert_eq!(
        task_program(&utf16ish).as_deref(),
        Some(r"C:\g\goat2-pen-rust.exe")
    );
    assert_eq!(
        parse_task_exec(&utf16ish),
        Some((
            PathBuf::from(r"C:\g\goat2-pen-rust.exe"),
            WINDOWS_TASK_ARGS.to_owned()
        ))
    );
    assert_eq!(task_program("<Task/>"), None);

    // Rewriting <Command> preserves triggers/principals/arguments and rejects `%`.
    let swapped = with_task_command(
        &utf16ish,
        Path::new(r"C:\Program Files\GOAT & 2\goat2-pen.exe"),
    )
    .unwrap();
    assert_eq!(
        parse_task_exec(&swapped),
        Some((
            PathBuf::from(r"C:\Program Files\GOAT & 2\goat2-pen.exe"),
            WINDOWS_TASK_ARGS.to_owned()
        ))
    );
    assert!(swapped.contains("<UserId>DESKTOP-1\\jun</UserId>"));
    assert_eq!(
        with_task_command(&xml, Path::new(r"C:\%USERPROFILE%\goat2-pen-rust.exe")),
        None
    );
}

#[test]
fn only_the_channel_s_default_folder_has_a_service() {
    let home = Path::new("/Users/u");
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
            Path::new("/tmp/x/pen"),
            Some(home.into())
        ),
        None
    );
    assert_eq!(
        default_home(PenChannel::Release, &home.join(".goat2/pen"), None),
        None
    );
}

/// Records each command; answers `plutil -extract`, `whoami`, `schtasks /Query /XML`, and records task XML writes.
struct Cmds {
    calls: Mutex<Vec<String>>,
    program: Mutex<String>,
    task_xml: Mutex<Option<String>>,
    written_task_xmls: Mutex<Vec<String>>,
    fail_on: Mutex<Option<String>>,
}

impl Cmds {
    fn new(program: &str) -> Self {
        Self {
            calls: Mutex::new(Vec::new()),
            program: Mutex::new(program.to_owned()),
            task_xml: Mutex::new(None),
            written_task_xmls: Mutex::new(Vec::new()),
            fail_on: Mutex::new(None),
        }
    }

    fn with_task_xml(mut self, xml: String) -> Self {
        self.task_xml = Mutex::new(Some(xml));
        self
    }

    fn failing(mut self, needle: &str) -> Self {
        self.fail_on = Mutex::new(Some(needle.to_owned()));
        self
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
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

        // Capture any UTF-16LE task XML file written before `schtasks /Create` removes it.
        if program == "schtasks"
            && args.first().and_then(|a| a.to_str()) == Some("/Create")
            && let Some(pos) = args.iter().position(|a| a == "/XML")
            && let Some(path) = args.get(pos + 1)
            && let Ok(bytes) = std::fs::read(path)
            && bytes.starts_with(&[0xff, 0xfe])
        {
            let u16s: Vec<u16> = bytes[2..]
                .chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect();
            let decoded = String::from_utf16_lossy(&u16s);
            self.written_task_xmls.lock().unwrap().push(decoded);
        }

        if let Some(needle) = self.fail_on.lock().unwrap().as_deref()
            && line.contains(needle)
        {
            return Box::pin(async move { Err(format!("refused: {line}")) });
        }

        let out = if line.starts_with("plutil -extract") {
            let cur = self.program.lock().unwrap().clone();
            Ok(serde_json::to_string(&[cur.as_str(), "up", "--foreground", "--service"]).unwrap())
        } else if program == "plutil" && args.first().and_then(|a| a.to_str()) == Some("-replace") {
            if let Some(pos) = args.iter().position(|a| a == "-json")
                && let Some(json) = args.get(pos + 1).and_then(|a| a.to_str())
                && let Ok(words) = serde_json::from_str::<Vec<String>>(json)
                && let Some(first) = words.first()
            {
                *self.program.lock().unwrap() = first.clone();
            }
            Ok(String::new())
        } else if program == "whoami" {
            Ok(r"DESKTOP-1\jun".to_owned())
        } else if program == "schtasks" && args.first().and_then(|a| a.to_str()) == Some("/Query") {
            match self.task_xml.lock().unwrap().clone() {
                Some(xml) => Ok(xml),
                None => Err("ERROR: The system cannot find the file specified.".to_owned()),
            }
        } else {
            Ok(String::new())
        };
        Box::pin(async move { out })
    }
}

/// Configurable fake probe returning scripted answers and counting yields/stops.
struct ScriptedProbe {
    answers: Mutex<VecDeque<NodeAnswer>>,
    default: Mutex<NodeAnswer>,
    after_yield: Mutex<Option<NodeAnswer>>,
    after_stop: Mutex<Option<NodeAnswer>>,
    yields: AtomicUsize,
    stops: AtomicUsize,
    last_stop_pid: Mutex<Option<u32>>,
}

impl ScriptedProbe {
    fn always(answer: NodeAnswer) -> Self {
        Self {
            answers: Mutex::default(),
            default: Mutex::new(answer),
            after_yield: Mutex::new(None),
            after_stop: Mutex::new(None),
            yields: AtomicUsize::new(0),
            stops: AtomicUsize::new(0),
            last_stop_pid: Mutex::new(None),
        }
    }

    fn with_sequence(seq: impl IntoIterator<Item = NodeAnswer>, default: NodeAnswer) -> Self {
        Self {
            answers: Mutex::new(seq.into_iter().collect()),
            default: Mutex::new(default),
            after_yield: Mutex::new(None),
            after_stop: Mutex::new(None),
            yields: AtomicUsize::new(0),
            stops: AtomicUsize::new(0),
            last_stop_pid: Mutex::new(None),
        }
    }

    fn on_yield(self, next: NodeAnswer) -> Self {
        *self.after_yield.lock().unwrap() = Some(next);
        self
    }

    fn on_stop(self, next: NodeAnswer) -> Self {
        *self.after_stop.lock().unwrap() = Some(next);
        self
    }
}

impl SwitchProbe for ScriptedProbe {
    fn identify(&self) -> ProbeFuture<'_, NodeAnswer> {
        let next = self
            .answers
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| self.default.lock().unwrap().clone());
        Box::pin(async move { next })
    }

    fn yield_rust(&self) -> ProbeFuture<'_, Result<(), String>> {
        self.yields.fetch_add(1, Ordering::SeqCst);
        let next = self.after_yield.lock().unwrap().clone();
        if let Some(a) = next {
            *self.default.lock().unwrap() = a;
            Box::pin(async { Ok(()) })
        } else {
            Box::pin(async { Ok(()) })
        }
    }

    fn stop_external(&self, pid: Option<u32>) -> ProbeFuture<'_, Result<(), String>> {
        self.stops.fetch_add(1, Ordering::SeqCst);
        *self.last_stop_pid.lock().unwrap() = pid;
        let next = self.after_stop.lock().unwrap().clone();
        if let Some(a) = next {
            *self.default.lock().unwrap() = a;
            Box::pin(async { Ok(()) })
        } else {
            Box::pin(async { Err("refused to stop".to_owned()) })
        }
    }
}

fn go_status(pid: u32) -> NodeStatus {
    NodeStatus {
        version: Some("0.1.0-nightly.20261220.4".into()),
        pid: Some(pid),
        features: Some(vec![SERVICE_DIAL_FEATURE.into()]),
    }
}

fn rust_status(pid: u32) -> NodeStatus {
    NodeStatus {
        version: Some("0.1.0-nightly.20261220.4".into()),
        pid: Some(pid),
        features: Some(vec![SERVICE_DIAL_FEATURE.into()]),
    }
}

fn context<'a>(
    implementation: PenImpl,
    home: &'a Path,
    binary: &'a Path,
    report: &'a (dyn Fn(Option<String>) + Sync),
    commands: &'a dyn ServiceCommands,
) -> SwitchContext<'a> {
    SwitchContext {
        implementation,
        pen_home: home,
        probe_timeout: Duration::from_millis(200),
        graceful: Duration::from_millis(200),
        bundled: Some("pen 0.1.0-nightly.20261220.4"),
        report,
        binary,
        commands,
        may_fall_back: false,
        may_run_own: false,
    }
}

/// A path as plutil's -json argument carries it (JSON string text: Windows backslashes doubled).
fn json_path(p: &Path) -> String {
    let quoted = serde_json::to_string(&p.display().to_string()).unwrap();
    quoted[1..quoted.len() - 1].to_owned()
}

#[cfg(any(target_os = "macos", target_os = "linux"))]
fn install(home: &Path, program: &str) {
    if cfg!(target_os = "macos") {
        let p = home.join("Library/LaunchAgents/si.goat.goat2.pen.plist");
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(
            &p,
            format!(
                "<key>ProgramArguments</key><array><string>{program}</string><string>up</string></array>"
            ),
        )
        .unwrap();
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
async fn installed_service_tells_go_from_rust_and_keeps_service_file_for_both() {
    let home = tempfile::tempdir().unwrap();
    let pen = home.path().join(".goat2/pen");
    let c = Cmds::new("x");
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
    assert_eq!(
        look(true).await,
        InstalledService::Go(ServiceKind::External)
    );
    install(home.path(), "/Users/u/.local/bin/goat2-pen");
    let InstalledService::Go(ServiceKind::File(go_file, go_home)) = look(false).await else {
        panic!("expected Go file service");
    };
    assert_eq!(go_home, home.path());
    assert!(go_file.path.starts_with(home.path()));

    install(home.path(), "/Users/u/.local/bin/goat2-pen-rust");
    let InstalledService::Rust(ServiceKind::File(rust_file, rust_home)) = look(false).await else {
        panic!("expected Rust file service");
    };
    assert_eq!(rust_home, home.path());
    assert!(rust_file.path.starts_with(home.path()));

    // Another folder than the channel's default never has a service.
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
        c.calls().is_empty(),
        "no command for a launchd or systemd lookup"
    );
}

#[tokio::test]
async fn installed_windows_service_detects_go_and_rust_tasks() {
    let dir = tempfile::tempdir().unwrap();
    let go_cmds = Cmds::new("x").with_task_xml(sample_task_xml(
        r"C:\Users\jun\AppData\Local\Programs\goat2-pen\goat2-pen.exe",
        WINDOWS_TASK_ARGS,
    ));
    let InstalledService::Go(ServiceKind::WindowsTask(go_task)) =
        installed_windows_service(PenChannel::Release, dir.path().into(), &go_cmds).await
    else {
        panic!("expected Go WindowsTask");
    };
    assert_eq!(
        go_task.name,
        task_name(PenChannel::Release, r"DESKTOP-1\jun")
    );

    let rust_cmds = Cmds::new("x").with_task_xml(sample_task_xml(
        r"C:\Users\jun\AppData\Local\Programs\goat2-pen\goat2-pen-rust.exe",
        WINDOWS_TASK_ARGS,
    ));
    let InstalledService::Rust(ServiceKind::WindowsTask(rust_task)) =
        installed_windows_service(PenChannel::Release, dir.path().into(), &rust_cmds).await
    else {
        panic!("expected Rust WindowsTask");
    };
    assert_eq!(
        rust_task.name,
        task_name(PenChannel::Release, r"DESKTOP-1\jun")
    );
}

#[test]
fn row6_is_a_mismatch_only_for_a_go_service_and_waits_for_a_rust_one() {
    let absent = || NodeAnswer::Absent("no socket".into());
    let rust = InstalledService::Rust(ServiceKind::External);
    assert_eq!(
        rust_rule(false, absent(), &InstalledService::None),
        RustRule::Spawn
    );
    let RustRule::Standby(why) = rust_rule(
        false,
        absent(),
        &InstalledService::Go(ServiceKind::External),
    ) else {
        panic!("a Go service is no spawn");
    };
    assert!(why.contains("a Go goat2-pen service is installed"), "{why}");
    assert_eq!(
        rust_rule(false, absent(), &rust),
        RustRule::Standby(RUST_SERVICE_WAIT.into())
    );
    assert!(matches!(
        rust_rule(true, absent(), &InstalledService::None),
        RustRule::Standby(_)
    ));
}

/// Real-world travel-mbp bug: macOS LaunchAgent runs Go `goat2-pen` continuously across GOAT restart while Rust Pen is
/// requested. `switch_step` repoints `si.goat.goat2.pen.plist` to `goat2-pen-rust`, runs `bootout` + `bootstrap` +
/// `kickstart`, waits for Rust to answer, and attaches. Then toggling back (`rust -> go`) yields Rust, repoints the
/// plist back to `goat2-pen`, restarts launchd, and attaches to Go!
#[tokio::test]
async fn macos_launchd_reconciles_go_to_rust_and_rust_back_to_go() {
    let dir = tempfile::tempdir().unwrap();
    let pen_home = dir.path().join("pen");
    std::fs::create_dir_all(&pen_home).unwrap();
    // Preserved identity/state marker to prove zero state loss.
    std::fs::write(pen_home.join("identity.key"), "secret-key").unwrap();

    let go_bin = dir.path().join("goat2-pen");
    let rust_bin = dir.path().join("goat2-pen-rust");
    write_exe(&go_bin, "go-bin");
    write_exe(&rust_bin, "rust-bin");

    let plist_path = dir.path().join("si.goat.goat2.pen.plist");
    let file = ServiceFile {
        manager: Manager::Launchd,
        path: plist_path.clone(),
        name: "si.goat.goat2.pen",
    };

    // --- Phase 1: go -> rust (Go daemon running under LaunchAgent) ---
    let cmds = Cmds::new("/Users/u/.local/bin/goat2-pen");
    // While bootout finishes, probe sees Go once, then Rust answers ready.
    let probe_to_rust = ScriptedProbe::with_sequence(
        [NodeAnswer::Go(go_status(100))],
        NodeAnswer::Rust(rust_status(200)),
    );
    let reports = Mutex::new(Vec::new());
    let report = |r: Option<String>| reports.lock().unwrap().push(r);
    let cx = context(PenImpl::Rust, &pen_home, &rust_bin, &report, &cmds);

    let step = switch_step(
        &cx,
        &probe_to_rust,
        NodeAnswer::Go(go_status(100)),
        false,
        async { InstalledService::Go(ServiceKind::File(file.clone(), dir.path().into())) },
    )
    .await;

    assert_eq!(step, SwitchStep::Attach(rust_status(200)));
    let calls = cmds.calls();
    assert!(
        calls.iter().any(|l| {
            l.starts_with("plutil -replace ProgramArguments")
                && l.contains(json_path(&rust_bin).as_str())
        }),
        "plist not updated to goat2-pen-rust: {calls:?}"
    );
    assert!(calls.iter().any(|l| l.starts_with("launchctl bootout")));
    assert!(calls.iter().any(|l| l.starts_with("launchctl bootstrap")));
    assert!(calls.iter().any(|l| l.starts_with("launchctl kickstart")));
    assert_eq!(
        std::fs::read_to_string(pen_home.join("identity.key")).unwrap(),
        "secret-key",
        "pen state must be preserved"
    );

    // --- Phase 2: rust -> go (Rust daemon running under LaunchAgent) ---
    let probe_to_go = ScriptedProbe::always(NodeAnswer::Go(go_status(300)))
        .on_yield(NodeAnswer::Absent("yielded".into()));
    // After yield sets default to Absent, queue Go answer for ImplProbeReady once launchd restarts Go.
    let probe_to_go = {
        let p = probe_to_go;
        // First identify after yield returns Absent (confirming Rust exited), then Go answers ready!
        p.answers
            .lock()
            .unwrap()
            .push_back(NodeAnswer::Absent("yielded".into()));
        *p.after_yield.lock().unwrap() = Some(NodeAnswer::Go(go_status(300)));
        p
    };
    let reports_go = Mutex::new(Vec::new());
    let report_go = |r: Option<String>| reports_go.lock().unwrap().push(r);
    let cx_go = context(PenImpl::Go, &pen_home, &go_bin, &report_go, &cmds);

    let step = switch_step(
        &cx_go,
        &probe_to_go,
        NodeAnswer::Rust(rust_status(200)),
        false,
        async { InstalledService::Rust(ServiceKind::File(file.clone(), dir.path().into())) },
    )
    .await;

    assert_eq!(step, SwitchStep::Attach(go_status(300)));
    assert_eq!(probe_to_go.yields.load(Ordering::SeqCst), 1);
    let calls = cmds.calls();
    assert!(
        calls.iter().rev().any(|l| {
            l.starts_with("plutil -replace ProgramArguments")
                && l.contains(json_path(&go_bin).as_str())
        }),
        "plist not reverted to goat2-pen: {calls:?}"
    );
    assert_eq!(
        std::fs::read_to_string(pen_home.join("identity.key")).unwrap(),
        "secret-key"
    );
    assert!(!pen_home.join("down").exists());
}

/// Linux systemd `--user`: reconciles `ExecStart=` and runs `daemon-reload` + `restart` in BOTH directions
/// (`go -> rust` and `rust -> go`).
#[tokio::test]
async fn linux_systemd_reconciles_go_to_rust_and_rust_back_to_go() {
    let dir = tempfile::tempdir().unwrap();
    let pen_home = dir.path().join("pen");
    std::fs::create_dir_all(&pen_home).unwrap();
    let go_bin = dir.path().join("goat2-pen");
    let rust_bin = dir.path().join("goat2-pen-rust");
    write_exe(&go_bin, "go-bin");
    write_exe(&rust_bin, "rust-bin");

    let unit_path = dir.path().join("goat2-pen.service");
    std::fs::write(
        &unit_path,
        format!(
            "[Service]\nExecStart=\"{}\" up --foreground --service\nRestart=on-failure\n",
            go_bin.display()
        ),
    )
    .unwrap();
    let file = ServiceFile {
        manager: Manager::Systemd,
        path: unit_path.clone(),
        name: "goat2-pen.service",
    };

    // --- go -> rust ---
    let cmds = Cmds::new("unused");
    let probe_rust = ScriptedProbe::always(NodeAnswer::Rust(rust_status(401)));
    let reports = Mutex::new(Vec::new());
    let report = |r: Option<String>| reports.lock().unwrap().push(r);
    let cx = context(PenImpl::Rust, &pen_home, &rust_bin, &report, &cmds);

    let step = switch_step(
        &cx,
        &probe_rust,
        NodeAnswer::Go(go_status(400)),
        false,
        async { InstalledService::Go(ServiceKind::File(file.clone(), dir.path().into())) },
    )
    .await;

    assert_eq!(step, SwitchStep::Attach(rust_status(401)));
    let unit_text = std::fs::read_to_string(&unit_path).unwrap();
    assert_eq!(
        parse_exec_start(&unit_text, dir.path()).unwrap().0,
        rust_bin
    );
    assert_eq!(
        cmds.calls(),
        [
            "systemctl --user daemon-reload",
            "systemctl --user reset-failed goat2-pen.service",
            "systemctl --user restart goat2-pen.service",
        ]
    );

    // --- rust -> go ---
    let cmds_back = Cmds::new("unused");
    let probe_go = ScriptedProbe::with_sequence(
        [NodeAnswer::Absent("stopped".into())],
        NodeAnswer::Go(go_status(402)),
    );
    let reports_back = Mutex::new(Vec::new());
    let report_back = |r: Option<String>| reports_back.lock().unwrap().push(r);
    let cx_back = context(PenImpl::Go, &pen_home, &go_bin, &report_back, &cmds_back);

    let step = switch_step(
        &cx_back,
        &probe_go,
        NodeAnswer::Rust(rust_status(401)),
        false,
        async { InstalledService::Rust(ServiceKind::File(file.clone(), dir.path().into())) },
    )
    .await;

    assert_eq!(step, SwitchStep::Attach(go_status(402)));
    let unit_text = std::fs::read_to_string(&unit_path).unwrap();
    assert_eq!(parse_exec_start(&unit_text, dir.path()).unwrap().0, go_bin);
    assert_eq!(
        cmds_back.calls(),
        [
            "systemctl --user daemon-reload",
            "systemctl --user reset-failed goat2-pen.service",
            "systemctl --user restart goat2-pen.service",
        ]
    );
}

/// Windows Task Scheduler logon task: updates `<Command>` in UTF-16LE XML, runs `/End`, `/Create /F`, `/Run` in BOTH
/// directions (`go -> rust` and `rust -> go`), and rolls back the XML on failure.
#[tokio::test]
async fn windows_task_reconciles_go_to_rust_and_rust_back_to_go() {
    let dir = tempfile::tempdir().unwrap();
    let pen_home = dir.path().join("pen");
    std::fs::create_dir_all(&pen_home).unwrap();
    let go_bin = dir.path().join("goat2-pen.exe");
    let rust_bin = dir.path().join("goat2-pen-rust.exe");
    write_exe(&go_bin, "go-exe");
    write_exe(&rust_bin, "rust-exe");

    let task_id = format!(
        "goat2-pen-test-{}",
        dir.path().file_name().unwrap().to_string_lossy()
    );
    let go_xml = sample_task_xml(&go_bin.display().to_string(), WINDOWS_TASK_ARGS);
    let go_task = WindowsTask {
        name: task_id.clone(),
        home: dir.path().to_path_buf(),
        xml: go_xml,
    };

    // --- go -> rust ---
    let cmds = Cmds::new("unused");
    let probe_rust = ScriptedProbe::always(NodeAnswer::Rust(rust_status(501)));
    let reports = Mutex::new(Vec::new());
    let report = |r: Option<String>| reports.lock().unwrap().push(r);
    let cx = context(PenImpl::Rust, &pen_home, &rust_bin, &report, &cmds);

    let step = switch_step(
        &cx,
        &probe_rust,
        NodeAnswer::Go(go_status(500)),
        false,
        async { InstalledService::Go(ServiceKind::WindowsTask(go_task.clone())) },
    )
    .await;

    assert_eq!(step, SwitchStep::Attach(rust_status(501)));
    let calls = cmds.calls();
    assert!(
        calls
            .iter()
            .any(|c| c == &format!("schtasks /End /TN {task_id}"))
    );
    assert!(
        calls.iter().any(
            |c| c.starts_with(&format!("schtasks /Create /TN {task_id} /XML "))
                && c.ends_with(" /F")
        ),
        "{calls:?}"
    );
    assert!(
        calls
            .iter()
            .any(|c| c == &format!("schtasks /Run /TN {task_id}"))
    );
    let written = cmds.written_task_xmls.lock().unwrap().clone();
    assert_eq!(written.len(), 1);
    assert_eq!(
        parse_task_exec(&written[0]),
        Some((rust_bin.clone(), WINDOWS_TASK_ARGS.to_owned()))
    );
    assert!(
        std::fs::read_dir(&pen_home)
            .unwrap()
            .filter_map(Result::ok)
            .all(|e| !e
                .file_name()
                .to_string_lossy()
                .starts_with(".pen-task-swap-")),
        "temp XML file must be cleaned up"
    );

    // --- rust -> go ---
    let rust_task = WindowsTask {
        name: task_id.clone(),
        home: dir.path().to_path_buf(),
        xml: written[0].clone(),
    };
    let cmds_back = Cmds::new("unused");
    let probe_go = ScriptedProbe::with_sequence(
        [NodeAnswer::Absent("yielded".into())],
        NodeAnswer::Go(go_status(502)),
    );
    let reports_back = Mutex::new(Vec::new());
    let report_back = |r: Option<String>| reports_back.lock().unwrap().push(r);
    let cx_back = context(PenImpl::Go, &pen_home, &go_bin, &report_back, &cmds_back);

    let step = switch_step(
        &cx_back,
        &probe_go,
        NodeAnswer::Rust(rust_status(501)),
        false,
        async { InstalledService::Rust(ServiceKind::WindowsTask(rust_task)) },
    )
    .await;

    assert_eq!(step, SwitchStep::Attach(go_status(502)));
    let written_back = cmds_back.written_task_xmls.lock().unwrap().clone();
    assert_eq!(written_back.len(), 1);
    assert_eq!(
        parse_task_exec(&written_back[0]),
        Some((go_bin.clone(), WINDOWS_TASK_ARGS.to_owned()))
    );
}

/// Fail-closed safety: when `PenImpl::Rust` is requested and `goat2-pen-rust` is missing OR not executable, NEVER
/// rewrite, stop, or corrupt the existing Go service, and report a clear diagnostic.
#[tokio::test]
async fn fail_closed_when_rust_binary_is_missing_or_not_executable_leaves_go_service_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let pen_home = dir.path().join("pen");
    std::fs::create_dir_all(&pen_home).unwrap();
    let unit_path = dir.path().join("goat2-pen.service");
    let original_unit =
        "[Service]\nExecStart=\"/usr/local/bin/goat2-pen\" up --foreground --service\n";
    std::fs::write(&unit_path, original_unit).unwrap();
    let file = ServiceFile {
        manager: Manager::Systemd,
        path: unit_path.clone(),
        name: "goat2-pen.service",
    };

    // Case 1: missing binary
    let missing_bin = dir.path().join("goat2-pen-rust-missing");
    let cmds = Cmds::new("/usr/local/bin/goat2-pen");
    let probe = ScriptedProbe::always(NodeAnswer::Go(go_status(600)));
    let reports = Mutex::new(Vec::new());
    let report = |r: Option<String>| reports.lock().unwrap().push(r);
    let cx = context(PenImpl::Rust, &pen_home, &missing_bin, &report, &cmds);

    let step = switch_step(&cx, &probe, NodeAnswer::Go(go_status(600)), false, async {
        InstalledService::Go(ServiceKind::File(file.clone(), dir.path().into()))
    })
    .await;

    assert_eq!(step, SwitchStep::Standby);
    assert!(
        cmds.calls().is_empty(),
        "zero OS commands when binary missing"
    );
    assert_eq!(probe.stops.load(Ordering::SeqCst), 0);
    assert_eq!(std::fs::read_to_string(&unit_path).unwrap(), original_unit);
    assert!(
        reports
            .lock()
            .unwrap()
            .last()
            .unwrap()
            .as_deref()
            .unwrap()
            .contains("missing or not executable")
    );

    // Case 2: non-executable file on Unix
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let nonexec_bin = dir.path().join("goat2-pen-rust-nonexec");
        std::fs::write(&nonexec_bin, "not executable").unwrap();
        std::fs::set_permissions(&nonexec_bin, std::fs::Permissions::from_mode(0o644)).unwrap();
        let reports2 = Mutex::new(Vec::new());
        let report2 = |r: Option<String>| reports2.lock().unwrap().push(r);
        let cx2 = context(PenImpl::Rust, &pen_home, &nonexec_bin, &report2, &cmds);

        let step2 = switch_step(&cx2, &probe, NodeAnswer::Go(go_status(600)), false, async {
            InstalledService::Go(ServiceKind::File(file.clone(), dir.path().into()))
        })
        .await;

        assert_eq!(step2, SwitchStep::Standby);
        assert!(
            cmds.calls().is_empty(),
            "zero OS commands when binary not executable"
        );
        assert_eq!(std::fs::read_to_string(&unit_path).unwrap(), original_unit);
    }
}

/// Direct unmanaged child restart: when no OS service is installed (`InstalledService::None`), a running Go daemon is
/// stopped cleanly without writing a `down` marker and `switch_step` returns `Spawn` so the supervisor boots
/// `goat2-pen-rust`.
#[tokio::test]
async fn unmanaged_go_daemon_is_stopped_cleanly_for_rust_spawn() {
    let dir = tempfile::tempdir().unwrap();
    let pen_home = dir.path().join("pen");
    std::fs::create_dir_all(&pen_home).unwrap();
    let rust_bin = dir.path().join("goat2-pen-rust");
    write_exe(&rust_bin, "rust-bin");

    let cmds = Cmds::new("unused");
    let probe = ScriptedProbe::always(NodeAnswer::Go(go_status(777)))
        .on_stop(NodeAnswer::Absent("stopped".into()));
    let reports = Mutex::new(Vec::new());
    let report = |r: Option<String>| reports.lock().unwrap().push(r);
    let cx = context(PenImpl::Rust, &pen_home, &rust_bin, &report, &cmds);

    let step = switch_step(&cx, &probe, NodeAnswer::Go(go_status(777)), false, async {
        InstalledService::None
    })
    .await;

    assert_eq!(step, SwitchStep::Spawn);
    assert_eq!(probe.stops.load(Ordering::SeqCst), 1);
    assert_eq!(*probe.last_stop_pid.lock().unwrap(), Some(777));
    assert!(!pen_home.join("down").exists());
    assert!(cmds.calls().is_empty());
}

#[tokio::test]
async fn with_rust_selected_an_installed_rust_service_is_waited_for() {
    let reports = Mutex::new(Vec::new());
    let report = |r: Option<String>| reports.lock().unwrap().push(r);
    let c = Cmds::new("x");
    let p = Path::new("/x/pen");
    let cx = context(PenImpl::Rust, p, p, &report, &c);
    let installed = InstalledService::Rust(ServiceKind::External);
    let probe = ScriptedProbe::always(NodeAnswer::Absent("no socket".into()));
    let step = switch_step(
        &cx,
        &probe,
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
    assert!(c.calls().is_empty());
}

/// A node the operator stopped (`down`) or that left keeps its service untouched in both directions, and reconciliation
/// is tried at most once per `(service, wanted PenImpl)`.
#[tokio::test]
async fn no_reconciliation_under_stop_marker_and_bounded_to_one_try_per_direction() {
    let dir = tempfile::tempdir().unwrap();
    let bundled = dir.path().join("goat2-pen");
    write_exe(&bundled, "go");
    let file = || ServiceFile {
        manager: Manager::Launchd,
        path: dir.path().join("si.goat.goat2.pen.plist"),
        name: "si.goat.goat2.pen",
    };
    let installed = || InstalledService::Rust(ServiceKind::File(file(), dir.path().into()));
    let report = |_: Option<String>| {};
    let c = Cmds::new("/Users/u/.local/bin/goat2-pen-rust");
    let probe = ScriptedProbe::always(NodeAnswer::Go(go_status(77)));
    let pen = dir.path().join("pen");
    let cx = context(PenImpl::Go, &pen, &bundled, &report, &c);

    // Under a stop marker: untouched.
    let step = switch_step(
        &cx,
        &probe,
        NodeAnswer::Absent("no socket".into()),
        true,
        async { installed() },
    )
    .await;
    assert_eq!(step, SwitchStep::Spawn);
    assert!(c.calls().is_empty(), "a stopped node's service was touched");

    // First try runs; second try on the same (service, Go) is blocked by anti-loop.
    let first_outcome = back_to_go(&cx, &probe, installed()).await;
    assert!(matches!(first_outcome, ReconcileOutcome::Switched(_)));
    let first_calls = c.calls().len();
    assert!(first_calls > 0);
    let second_outcome = back_to_go(&cx, &probe, installed()).await;
    assert!(matches!(second_outcome, ReconcileOutcome::Failed(_)));
    assert_eq!(
        c.calls().len(),
        first_calls,
        "a second reconciliation of the same service ran"
    );
}

/// Anti-loop guard on failure: if `launchctl` refuses (or the new binary crashes and never answers ready),
/// reconciliation fails cleanly, restores the earlier binary, re-reports the cached error on subsequent probes, and
/// NEVER tight-loops `launchctl`.
#[tokio::test(start_paused = true)]
async fn anti_loop_guard_bounds_failed_go_to_rust_reconciliation_and_rolls_back() {
    let dir = tempfile::tempdir().unwrap();
    let pen_home = dir.path().join("pen");
    std::fs::create_dir_all(&pen_home).unwrap();
    let rust_bin = dir.path().join("goat2-pen-rust");
    write_exe(&rust_bin, "rust-crashing");

    let file = ServiceFile {
        manager: Manager::Launchd,
        path: dir.path().join("si.goat.goat2.pen.plist"),
        name: "si.goat.goat2.pen",
    };
    let installed = || InstalledService::Go(ServiceKind::File(file.clone(), dir.path().into()));

    // Simulate a crashing goat2-pen-rust: launchd runs, but control socket keeps answering Absent (never Rust!).
    let cmds = Cmds::new("/Users/u/.local/bin/goat2-pen");
    let probe = ScriptedProbe::always(NodeAnswer::Absent("crashed".into()));
    let reports = Mutex::new(Vec::new());
    let report = |r: Option<String>| reports.lock().unwrap().push(r);
    let cx = context(PenImpl::Rust, &pen_home, &rust_bin, &report, &cmds);

    // Attempt 1: tries swap, times out waiting for Rust, rolls back to Go.
    let step1 = switch_step(&cx, &probe, NodeAnswer::Go(go_status(800)), false, async {
        installed()
    })
    .await;
    assert_eq!(step1, SwitchStep::Standby);
    let calls_after_first = cmds.calls().len();
    assert!(calls_after_first > 0);
    // Verify rollback restored the Go program.
    assert_eq!(
        cmds.program.lock().unwrap().as_str(),
        "/Users/u/.local/bin/goat2-pen"
    );

    // Attempts 2 and 3: anti-loop guard prevents ANY further launchctl/plutil calls and re-reports the error.
    for _ in 0..2 {
        let step = switch_step(&cx, &probe, NodeAnswer::Go(go_status(800)), false, async {
            installed()
        })
        .await;
        assert_eq!(step, SwitchStep::Standby);
    }
    assert_eq!(
        cmds.calls().len(),
        calls_after_first,
        "anti-loop guard failed: launchctl ran again"
    );
    let got = reports.lock().unwrap().clone();
    assert_eq!(got.len(), 3, "{got:?}");
    assert_eq!(got[0], got[1]);
    assert_eq!(got[1], got[2]);
    assert!(
        got[0]
            .as_deref()
            .unwrap()
            .contains("pointing it at goat2-pen-rust failed"),
        "{:?}",
        got[0]
    );
}

/// Windows task rollback: when `schtasks /Run` fails after `/Create`, the original XML is restored cleanly.
#[tokio::test(start_paused = true)]
async fn windows_task_restores_original_xml_when_start_fails() {
    let dir = tempfile::tempdir().unwrap();
    let pen_home = dir.path().join("pen");
    std::fs::create_dir_all(&pen_home).unwrap();
    let go_bin = dir.path().join("goat2-pen.exe");
    let rust_bin = dir.path().join("goat2-pen-rust.exe");
    write_exe(&go_bin, "go-exe");
    write_exe(&rust_bin, "rust-exe");

    let task = WindowsTask {
        name: "goat2-pen-rollback-test".into(),
        home: dir.path().to_path_buf(),
        xml: sample_task_xml(&go_bin.display().to_string(), WINDOWS_TASK_ARGS),
    };
    let cmds = Cmds::new("unused").failing("schtasks /Run");
    let probe = ScriptedProbe::always(NodeAnswer::Absent("down".into()));
    let ready = ImplProbeReady::new(&probe, Duration::from_millis(50), PenImpl::Rust, None);
    let err = refresh_windows_task_with(
        &task,
        &rust_bin,
        &pen_home,
        &Temporary {
            appdir: None,
            read_only: |_| false,
        },
        &cmds,
        &ready,
    )
    .await
    .unwrap_err();
    assert!(
        err.contains("restoring the earlier program failed") || err.contains("earlier program"),
        "{err}"
    );
    let written = cmds.written_task_xmls.lock().unwrap().clone();
    assert_eq!(written.len(), 2, "expected forward write + rollback write");
    assert_eq!(parse_task_exec(&written[0]).unwrap().0, rust_bin);
    assert_eq!(parse_task_exec(&written[1]).unwrap().0, go_bin);
}

/// A Rust task that starts but never answers is ended, and gone, before the Go task is put back: Task Scheduler ignores
/// /Run while an instance runs.
#[tokio::test(start_paused = true)]
async fn windows_task_rollback_ends_the_failed_instance_first() {
    let dir = tempfile::tempdir().unwrap();
    let go_bin = dir.path().join("goat2-pen.exe");
    let rust_bin = dir.path().join("goat2-pen-rust.exe");
    write_exe(&go_bin, "go-exe");
    write_exe(&rust_bin, "rust-exe");
    let task = WindowsTask {
        name: "goat2-pen-hung".into(),
        home: dir.path().to_path_buf(),
        xml: sample_task_xml(&go_bin.display().to_string(), WINDOWS_TASK_ARGS),
    };
    let cmds = Cmds::new("unused");
    let probe = ScriptedProbe::always(NodeAnswer::Unverified("hangs".into()));
    let ready = ImplProbeReady::new(&probe, Duration::from_millis(50), PenImpl::Rust, None);
    let started = tokio::time::Instant::now();
    refresh_windows_task_with(
        &task,
        &rust_bin,
        dir.path(),
        &Temporary {
            appdir: None,
            read_only: |_| false,
        },
        &cmds,
        &ready,
    )
    .await
    .unwrap_err();
    let verbs: Vec<String> = cmds
        .calls()
        .iter()
        .filter_map(|c| c.split_whitespace().nth(1).map(str::to_owned))
        .collect();
    assert_eq!(
        verbs,
        ["/End", "/Create", "/Run", "/End", "/Create", "/Run"]
    );
    assert!(
        started.elapsed() >= Duration::from_secs(30),
        "20 s for the start and 10 s for the hung instance to go"
    );
}

/// Review P0: after a fallback the service could not be pointed back at Go and that one attempt is used. When Rust then
/// answers after all it yields, and Go runs as the host's child instead of nothing.
#[tokio::test(start_paused = true)]
async fn a_used_up_rollback_runs_go_as_the_hosts_child() {
    let dir = tempfile::tempdir().unwrap();
    let pen_home = dir.path().join("pen");
    let go_bin = dir.path().join("goat2-pen");
    write_exe(&go_bin, "go");
    let file = ServiceFile {
        manager: Manager::Launchd,
        path: dir.path().join("si.goat.goat2.pen.plist"),
        name: "si.goat.goat2.pen",
    };
    let installed = || InstalledService::Rust(ServiceKind::File(file.clone(), dir.path().into()));
    let cmds = Cmds::new("/Users/u/.local/bin/goat2-pen-rust");
    let report = |_: Option<String>| {};
    let cx = SwitchContext {
        may_run_own: true,
        ..context(PenImpl::Go, &pen_home, &go_bin, &report, &cmds)
    };
    let silent = ScriptedProbe::always(NodeAnswer::Absent("slow login".into()));
    let absent = || NodeAnswer::Absent("slow login".into());
    let step = switch_step(&cx, &silent, absent(), false, async { installed() }).await;
    assert_eq!(step, SwitchStep::SpawnOwn, "the rollback failed");
    let bootouts = || {
        let calls = cmds.calls();
        let job = calls.iter().filter(|c| c.starts_with("launchctl bootout"));
        (job.count(), calls.len())
    };
    let (stopped, calls) = bootouts();

    let late = ScriptedProbe::always(NodeAnswer::Rust(rust_status(820)))
        .on_yield(NodeAnswer::Absent("yielded".into()));
    let step = switch_step(
        &cx,
        &late,
        NodeAnswer::Rust(rust_status(820)),
        false,
        async { installed() },
    )
    .await;
    assert_eq!(step, SwitchStep::SpawnOwn);
    assert_eq!(late.yields.load(Ordering::SeqCst), 1);
    assert_eq!(
        bootouts(),
        (stopped + 1, calls + 1),
        "the service is stopped, and not rolled back a second time"
    );

    // review round 2: a daemon that hangs holds daemon.lock, so its service is stopped, and gone, before Go starts
    let hung = ScriptedProbe::with_sequence(
        [NodeAnswer::Unverified("still hangs".into())],
        NodeAnswer::Absent("stopped".into()),
    );
    let answer = NodeAnswer::Unverified("hangs".into());
    let step = switch_step(&cx, &hung, answer, false, async { installed() }).await;
    assert_eq!(step, SwitchStep::SpawnOwn);
    assert_eq!(bootouts(), (stopped + 2, calls + 2));
    assert!(
        hung.answers.lock().unwrap().is_empty(),
        "it waited for the hung daemon to go"
    );
    // a node the person stopped still starts nothing of its own
    let step = switch_step(&cx, &silent, absent(), true, async { installed() }).await;
    assert_eq!(
        step,
        SwitchStep::Spawn,
        "the supervisor's marker check holds it"
    );
}

/// Auto-update (vA -> vB) while Rust Pen is enabled: an installed Rust Pen service running an older version
/// automatically repoints and restarts onto the newer bundled `goat2-pen-rust` (staying on Rust Pen, never reverting
/// to Go).
#[tokio::test]
async fn rust_pen_auto_update_upgrades_stale_service_without_reverting_to_go() {
    let dir = tempfile::tempdir().unwrap();
    let pen_home = dir.path().join("pen");
    std::fs::create_dir_all(&pen_home).unwrap();
    let new_rust_bin = dir.path().join("vB").join("goat2-pen-rust");
    write_exe(&new_rust_bin, "rust-vB");

    let file = ServiceFile {
        manager: Manager::Launchd,
        path: dir.path().join("si.goat.goat2.pen.plist"),
        name: "si.goat.goat2.pen",
    };
    let cmds = Cmds::new("/Applications/GOAT-vA.app/Contents/Resources/bin/goat2-pen-rust");
    let old_rust = NodeStatus {
        version: Some("0.1.0-nightly.20261220.4".into()),
        pid: Some(900),
        features: Some(vec![SERVICE_DIAL_FEATURE.into()]),
    };
    let new_rust = NodeStatus {
        version: Some("0.1.0-nightly.20261221.1".into()),
        pid: Some(901),
        features: Some(vec![SERVICE_DIAL_FEATURE.into()]),
    };
    // First identify (wait_stopped) sees old Rust gone; second identify (wait_ready) sees new vB Rust!
    let probe = ScriptedProbe::with_sequence(
        [NodeAnswer::Absent("restarting".into())],
        NodeAnswer::Rust(new_rust.clone()),
    );
    let reports = Mutex::new(Vec::new());
    let report = |r: Option<String>| reports.lock().unwrap().push(r);
    let mut cx = context(PenImpl::Rust, &pen_home, &new_rust_bin, &report, &cmds);
    cx.bundled = Some("pen 0.1.0-nightly.20261221.1");

    let step = switch_step(&cx, &probe, NodeAnswer::Rust(old_rust), false, async {
        InstalledService::Rust(ServiceKind::File(file.clone(), dir.path().into()))
    })
    .await;

    assert_eq!(step, SwitchStep::Attach(new_rust));
    assert_eq!(
        cmds.program.lock().unwrap().as_str(),
        new_rust_bin.to_string_lossy(),
        "auto-update must point service to vB goat2-pen-rust (never Go)"
    );
}

/// Regression: on Windows, `tempdir()` paths contain backslashes (`C:\Users\...\goat2-pen-rust`).
/// After `plutil -replace` updates `Cmds.program` with an unescaped Windows path, a subsequent
/// `plutil -extract` must still emit valid JSON so Phase 2 (`rust -> go`) succeeds on Windows too.
#[tokio::test]
async fn cmds_fake_plutil_round_trips_windows_backslash_paths() {
    let win_rust = r"C:\Users\runner\AppData\Local\Temp\.tmp1234\goat2-pen-rust";
    let cmds = Cmds::new("/Users/u/.local/bin/goat2-pen");
    let json = serde_json::to_string(&[win_rust, "up", "--foreground", "--service"]).unwrap();
    cmds.run(
        "plutil",
        vec![
            OsString::from("-replace"),
            OsString::from("ProgramArguments"),
            OsString::from("-json"),
            OsString::from(json),
            OsString::from(r"C:\Users\runner\si.goat.goat2.pen.plist"),
        ],
    )
    .await
    .unwrap();
    let extracted = cmds
        .run(
            "plutil",
            vec![
                OsString::from("-extract"),
                OsString::from("ProgramArguments"),
                OsString::from("json"),
                OsString::from("-o"),
                OsString::from("-"),
                OsString::from(r"C:\Users\runner\si.goat.goat2.pen.plist"),
            ],
        )
        .await
        .unwrap();
    let words: Vec<String> = serde_json::from_str(extracted.trim()).unwrap();
    assert_eq!(words, [win_rust, "up", "--foreground", "--service"]);
}

/// Phase 4b, (e): a default Rust that cannot take the node gives way to Go with the reason, after the same single
/// attempt; the same failures under GOAT_PEN_IMPL=rust (no fallback allowed) stay in standby, (f).
#[tokio::test]
async fn a_failed_swap_gives_way_to_go_only_when_rust_was_the_default() {
    for may_fall_back in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let pen_home = dir.path().join("pen");
        std::fs::create_dir_all(&pen_home).unwrap();
        let rust_bin = dir.path().join("goat2-pen-rust");
        write_exe(&rust_bin, "rust-crashing");
        let file = ServiceFile {
            manager: Manager::Launchd,
            path: dir.path().join("si.goat.goat2.pen.plist"),
            name: "si.goat.goat2.pen",
        };
        let cmds = Cmds::new("/Users/u/.local/bin/goat2-pen");
        let probe = ScriptedProbe::always(NodeAnswer::Absent("crashed".into()));
        let report = |_: Option<String>| {};
        let cx = SwitchContext {
            may_fall_back,
            ..context(PenImpl::Rust, &pen_home, &rust_bin, &report, &cmds)
        };
        let step = switch_step(&cx, &probe, NodeAnswer::Go(go_status(810)), false, async {
            InstalledService::Go(ServiceKind::File(file, dir.path().into()))
        })
        .await;
        if may_fall_back {
            let SwitchStep::FallBack(f) = step else {
                panic!("expected a fallback, got {step:?}");
            };
            assert_eq!(f.reason, goat2_contracts::PenImplFallbackReason::SwapFailed);
            assert!(
                f.detail.contains("pointing it at goat2-pen-rust failed"),
                "{}",
                f.detail
            );
        } else {
            assert_eq!(step, SwitchStep::Standby);
        }
        assert_eq!(
            cmds.program.lock().unwrap().as_str(),
            "/Users/u/.local/bin/goat2-pen",
            "the service runs Go again"
        );
    }
}

/// A Go daemon under a service manager the host does not change, or one that refuses to stop, is followed instead.
#[tokio::test]
async fn a_go_daemon_the_host_cannot_replace_is_followed() {
    let dir = tempfile::tempdir().unwrap();
    let rust_bin = dir.path().join("goat2-pen-rust");
    write_exe(&rust_bin, "rust");
    let report = |_: Option<String>| {};
    let cmds = Cmds::new("x");
    let probe = ScriptedProbe::always(NodeAnswer::Go(go_status(811)));
    for (home, service) in [
        ("external", InstalledService::Go(ServiceKind::External)),
        ("unmanaged", InstalledService::None),
    ] {
        let home = dir.path().join(home);
        let cx = SwitchContext {
            may_fall_back: true,
            ..context(PenImpl::Rust, &home, &rust_bin, &report, &cmds)
        };
        let step = switch_step(&cx, &probe, NodeAnswer::Go(go_status(811)), false, async {
            service
        })
        .await;
        let SwitchStep::FallBack(f) = step else {
            panic!("expected a fallback, got {step:?}");
        };
        assert_eq!(f.reason, goat2_contracts::PenImplFallbackReason::SwapFailed);
    }
    // a person's down is no failure: nothing gives way
    let home = dir.path().join("stopped");
    let cx = SwitchContext {
        may_fall_back: true,
        ..context(PenImpl::Rust, &home, &rust_bin, &report, &cmds)
    };
    let step = switch_step(
        &cx,
        &probe,
        NodeAnswer::Absent("gone".into()),
        true,
        async { InstalledService::None },
    )
    .await;
    assert_eq!(step, SwitchStep::Standby);
}

/// A Rust service whose program is gone (the app it pointed into was deleted) is pointed at this host's executable at once.
#[tokio::test]
async fn a_rust_service_whose_program_is_gone_is_repointed() {
    let dir = tempfile::tempdir().unwrap();
    let gone = dir.path().join("Deleted.app/goat2-pen-rust");
    let rust_bin = dir.path().join("goat2-pen-rust");
    write_exe(&rust_bin, "rust");
    let plist = dir.path().join("si.goat.goat2.pen.plist");
    std::fs::write(
        &plist,
        format!(
            "<key>ProgramArguments</key><array><string>{}</string></array>",
            gone.display()
        ),
    )
    .unwrap();
    let file = ServiceFile {
        manager: Manager::Launchd,
        path: plist,
        name: "si.goat.goat2.pen",
    };
    let cmds = Cmds::new(&gone.display().to_string());
    let probe = ScriptedProbe::always(NodeAnswer::Rust(rust_status(812)));
    let report = |_: Option<String>| {};
    let pen_home = dir.path().join("pen");
    let cx = context(PenImpl::Rust, &pen_home, &rust_bin, &report, &cmds);
    let step = switch_step(
        &cx,
        &probe,
        NodeAnswer::Absent("dead".into()),
        false,
        async { InstalledService::Rust(ServiceKind::File(file, dir.path().into())) },
    )
    .await;
    assert_eq!(step, SwitchStep::Attach(rust_status(812)));
    assert_eq!(
        cmds.program.lock().unwrap().as_str(),
        rust_bin.display().to_string()
    );
}

/// An older Rust daemon no service runs yields once and makes room for the bundled one, as Go's catch-up does.
#[tokio::test]
async fn an_unmanaged_older_rust_daemon_makes_room_for_the_bundled_one() {
    let dir = tempfile::tempdir().unwrap();
    let rust_bin = dir.path().join("goat2-pen-rust");
    write_exe(&rust_bin, "rust");
    let mut old = rust_status(813);
    old.version = Some("0.1.0-nightly.20261201.1".into());
    let probe = ScriptedProbe::always(NodeAnswer::Rust(old.clone()))
        .on_yield(NodeAnswer::Absent("gone".into()));
    let report = |_: Option<String>| {};
    let cmds = Cmds::new("x");
    let pen_home = dir.path().join("pen");
    let cx = context(PenImpl::Rust, &pen_home, &rust_bin, &report, &cmds);
    let run = || {
        switch_step(&cx, &probe, NodeAnswer::Rust(old.clone()), false, async {
            InstalledService::None
        })
    };
    assert_eq!(run().await, SwitchStep::Spawn);
    assert_eq!(probe.yields.load(Ordering::SeqCst), 1);
    // still older after one try: adopted, not yielded in a loop
    assert_eq!(run().await, SwitchStep::Attach(old.clone()));
    assert_eq!(probe.yields.load(Ordering::SeqCst), 1);
}
