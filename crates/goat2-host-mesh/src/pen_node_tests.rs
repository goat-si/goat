use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::*;

const BUNDLED: &str = "pen 0.1.0-nightly.20261207.5";

fn features(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn staleness_reads_the_version_first_and_service_dial_without_one() {
    let dial = features(&["invite.subject/1", SERVICE_DIAL_FEATURE]);
    let old = features(&["invite.subject/1", "invite.cancel/1"]);
    // Versions decide when both are comparable.
    let older = Some("0.1.0-nightly.20261206.9");
    assert_eq!(
        staleness(older, Some(&dial), Some(BUNDLED)),
        Some(Stale::Older)
    );
    assert_eq!(
        staleness(Some("0.1.0-nightly.20261207.5"), Some(&old), Some(BUNDLED)),
        None
    );
    assert_eq!(
        staleness(Some("0.1.0-nightly.20261208.1"), None, Some(BUNDLED)),
        None
    );
    // No version (a node from before status carried one, or a hand build "dev"): service.dial decides.
    assert_eq!(
        staleness(None, Some(&old), Some(BUNDLED)),
        Some(Stale::NoServiceDial)
    );
    assert_eq!(
        staleness(None, None, Some(BUNDLED)),
        Some(Stale::NoServiceDial)
    );
    assert_eq!(
        staleness(Some("dev"), Some(&old), Some(BUNDLED)),
        Some(Stale::NoServiceDial)
    );
    assert_eq!(staleness(Some("dev"), Some(&dial), Some(BUNDLED)), None);
    // An unversioned or unknown bundled goat2-pen never makes a node stale.
    assert_eq!(staleness(None, Some(&old), Some("pen dev")), None);
    assert_eq!(staleness(None, Some(&old), None), None);
}

#[test]
fn exec_start_round_trips_quoted_and_bare_programs() {
    let home = Path::new("/home/u");
    let bare = "[Service]\nExecStart=%h/.local/bin/goat2-pen up --foreground --service\nRestart=on-failure\n";
    let (program, args) = parse_exec_start(bare, home).unwrap();
    assert_eq!(program, PathBuf::from("/home/u/.local/bin/goat2-pen"));
    assert_eq!(args, SERVICE_ARGS);
    let odd = Path::new("/opt/GOAT 2/100% \"x\"\\bin/goat2-pen");
    let rewritten = with_exec_start(bare, odd).unwrap();
    assert!(rewritten.contains("Restart=on-failure\n"), "{rewritten}");
    assert!(
        rewritten.starts_with("[Service]\nExecStart=\""),
        "{rewritten}"
    );
    let (program, args) = parse_exec_start(&rewritten, home).unwrap();
    assert_eq!(
        (program.as_path(), args.as_slice()),
        (odd, &SERVICE_ARGS.map(String::from)[..])
    );
    // systemd cannot carry a $ in the executable path (pen/internal/cli/service.go fill).
    assert_eq!(with_exec_start(bare, Path::new("/opt/$x/goat2-pen")), None);
    assert_eq!(
        with_exec_start("[Service]\n", Path::new("/opt/goat2-pen")),
        None
    );
}

#[cfg(unix)]
#[test]
fn service_target_keeps_a_link_that_reaches_the_bundled_file() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let bundled = home.join("app").join("goat2-pen");
    std::fs::create_dir_all(bundled.parent().unwrap()).unwrap();
    std::fs::write(&bundled, "new").unwrap();
    let bin = home.join(".local").join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let old = home.join("old-goat2-pen");
    std::fs::write(&old, "old").unwrap();
    // A definition naming another file, no link: the bundled file.
    assert_eq!(service_target(&old, &bundled, home), bundled);
    // ~/.local/bin/goat2-pen links to the bundled file: that link (it follows later updates).
    std::os::unix::fs::symlink(&bundled, bin.join("goat2-pen")).unwrap();
    assert_eq!(service_target(&old, &bundled, home), bin.join("goat2-pen"));
    // The definition already reaches the bundled file: unchanged.
    assert_eq!(
        service_target(&bin.join("goat2-pen"), &bundled, home),
        bin.join("goat2-pen")
    );
}

/// #4766: a macOS host runs from its stable install copy, another file with the bytes of the version
/// ~/.local/bin/goat2-pen names; the unit keeps the link (it follows later updates) instead of the copy.
/// A definition naming a versioned file with the same bytes still moves (the version folder goes later).
#[cfg(unix)]
#[test]
fn service_target_keeps_a_link_to_a_file_with_the_bundled_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path();
    let stable = home.join("stable").join("goat2-pen");
    let versioned = home.join("versions").join("2").join("goat2-pen");
    for file in [&stable, &versioned] {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, "build 2").unwrap();
    }
    let bin = home.join(".local").join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::os::unix::fs::symlink(&versioned, bin.join("goat2-pen")).unwrap();
    assert_eq!(
        service_target(&versioned, &stable, home),
        bin.join("goat2-pen")
    );
    std::fs::write(&versioned, "build 1").unwrap();
    assert_eq!(service_target(&versioned, &stable, home), stable);
}

/// Records each command and answers from a script (program and first argument).
struct Fake {
    calls: Mutex<Vec<String>>,
    answer: fn(&str, &[OsString]) -> Result<String, String>,
}

impl ServiceCommands for Fake {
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
        self.calls.lock().unwrap().push(line);
        let out = (self.answer)(program, &args);
        Box::pin(async move { out })
    }
}

fn fake(answer: fn(&str, &[OsString]) -> Result<String, String>) -> Fake {
    Fake {
        calls: Mutex::new(Vec::new()),
        answer,
    }
}

#[tokio::test]
async fn launchd_definition_is_repointed_at_the_bundled_file_and_reloaded() {
    let dir = tempfile::tempdir().unwrap();
    let bundled = dir.path().join("goat2-pen");
    std::fs::write(&bundled, "new").unwrap();
    let plist = dir.path().join("si.goat.goat2.pen.plist");
    let file = ServiceFile {
        manager: Manager::Launchd,
        path: plist.clone(),
        name: "si.goat.goat2.pen",
    };
    let cmds = fake(|program, args| match (program, args[0].to_str().unwrap()) {
        ("plutil", "-extract") => {
            Ok(r#"["/Users/u/.local/bin/goat2-pen","up","--foreground","--service"]"#.into())
        }
        _ => Ok(String::new()),
    });
    let done = refresh_service(&file, &bundled, dir.path(), &cmds, &ready(&[]))
        .await
        .unwrap();
    assert_eq!(
        done,
        Refreshed::Repointed {
            was: "/Users/u/.local/bin/goat2-pen".into(),
            target: bundled.clone()
        }
    );
    let job = format!("gui/{}/si.goat.goat2.pen", uid());
    let calls = cmds.calls.lock().unwrap().clone();
    assert_eq!(
        calls[1..],
        [
            format!(
                "plutil -replace ProgramArguments -json [{},\"up\",\"--foreground\",\"--service\"] {}",
                // JSON text of the path: Windows' backslashes come escaped
                serde_json::to_string(&bundled.display().to_string()).unwrap(),
                plist.display()
            ),
            format!("launchctl bootout {job}"),
            format!("launchctl bootstrap gui/{} {}", uid(), plist.display()),
            format!("launchctl kickstart {job}"),
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn launchd_bootstrap_is_retried_while_the_old_job_still_exits() {
    static TRIES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = tempfile::tempdir().unwrap();
    let bundled = dir.path().join("goat2-pen");
    std::fs::write(&bundled, "new").unwrap();
    let file = ServiceFile {
        manager: Manager::Launchd,
        path: dir.path().join("x.plist"),
        name: "si.goat.goat2.pen",
    };
    let cmds = fake(|program, args| match (program, args[0].to_str().unwrap()) {
        ("plutil", "-extract") => {
            Ok(r#"["/old/goat2-pen","up","--foreground","--service"]"#.into())
        }
        ("launchctl", "bootstrap")
            if TRIES.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 2 =>
        {
            Err("Bootstrap failed: 5: Input/output error".into())
        }
        _ => Ok(String::new()),
    });
    refresh_service(&file, &bundled, dir.path(), &cmds, &ready(&[]))
        .await
        .unwrap();
    let bootstraps = cmds
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|c| c.contains(" bootstrap "))
        .count();
    assert_eq!(bootstraps, 3);
}

#[tokio::test]
async fn launchd_definition_already_on_the_bundled_file_only_restarts_and_foreign_ones_are_left() {
    let dir = tempfile::tempdir().unwrap();
    let bundled = PathBuf::from("/bin/sh");
    let file = ServiceFile {
        manager: Manager::Launchd,
        path: dir.path().join("x.plist"),
        name: "si.goat.goat2.dev.pen",
    };
    let same = fake(|_, args| match args[0].to_str().unwrap() {
        "-extract" => Ok(r#"["/bin/sh","up","--foreground","--service"]"#.into()),
        _ => Ok(String::new()),
    });
    assert_eq!(
        refresh_service(&file, &bundled, dir.path(), &same, &ready(&[]))
            .await
            .unwrap(),
        Refreshed::Restarted
    );
    assert_eq!(
        same.calls.lock().unwrap()[1],
        format!("launchctl kickstart -k gui/{}/si.goat.goat2.dev.pen", uid())
    );
    let foreign = fake(|_, _| Ok(r#"["/bin/sh","up","--foreground"]"#.into()));
    assert!(
        refresh_service(&file, &bundled, dir.path(), &foreign, &ready(&[]))
            .await
            .is_err()
    );
    assert_eq!(
        foreign.calls.lock().unwrap().len(),
        1,
        "nothing but the read"
    );
}

#[tokio::test]
async fn systemd_unit_is_rewritten_reloaded_and_restarted() {
    let dir = tempfile::tempdir().unwrap();
    let bundled = dir.path().join("goat2-pen");
    std::fs::write(&bundled, "new").unwrap();
    let unit = dir.path().join("goat2-pen.service");
    std::fs::write(
        &unit,
        "[Service]\nExecStart=\"/old/goat2-pen\" up --foreground --service\nRestart=on-failure\n",
    )
    .unwrap();
    let file = ServiceFile {
        manager: Manager::Systemd,
        path: unit.clone(),
        name: "goat2-pen.service",
    };
    let cmds = fake(|_, _| Ok(String::new()));
    refresh_service(&file, &bundled, dir.path(), &cmds, &ready(&[]))
        .await
        .unwrap();
    let text = std::fs::read_to_string(&unit).unwrap();
    assert_eq!(parse_exec_start(&text, dir.path()).unwrap().0, bundled);
    assert!(text.ends_with("Restart=on-failure\n"));
    assert_eq!(
        *cmds.calls.lock().unwrap(),
        [
            "systemctl --user daemon-reload",
            "systemctl --user restart goat2-pen.service"
        ]
    );
}

/// The plutil forms refresh_service uses read and write a real plist (macOS).
#[cfg(target_os = "macos")]
#[tokio::test]
async fn plutil_reads_and_replaces_the_program_of_a_real_plist() {
    let dir = tempfile::tempdir().unwrap();
    let plist = dir.path().join("p.plist");
    std::fs::write(
        &plist,
        r#"<?xml version="1.0" encoding="UTF-8"?>
<plist version="1.0"><dict><key>Label</key><string>t</string><key>ProgramArguments</key>
<array><string>/old/goat2-pen</string><string>up</string><string>--foreground</string><string>--service</string></array></dict></plist>
"#,
    )
    .unwrap();
    let p = plist.as_os_str().to_owned();
    let list = r#"["/Applications/GOAT 2.app/goat2-pen","up","--foreground","--service"]"#;
    let set = os(&["-replace", "ProgramArguments", "-json", list], Some(&p));
    SystemCommands.run("plutil", set).await.unwrap();
    let out = SystemCommands
        .run(
            "plutil",
            os(
                &["-extract", "ProgramArguments", "json", "-o", "-"],
                Some(&p),
            ),
        )
        .await
        .unwrap();
    let words: Vec<String> = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(
        words,
        [
            "/Applications/GOAT 2.app/goat2-pen",
            "up",
            "--foreground",
            "--service"
        ]
    );
}

#[tokio::test(start_paused = true)]
async fn a_launchd_job_that_will_not_load_the_new_program_goes_back_to_the_old_one() {
    static TRIES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = tempfile::tempdir().unwrap();
    let bundled = dir.path().join("goat2-pen");
    std::fs::write(&bundled, "new").unwrap();
    let file = ServiceFile {
        manager: Manager::Launchd,
        path: dir.path().join("x.plist"),
        name: "si.goat.goat2.pen",
    };
    // Every bootstrap of the new program fails (six tries); the first one after the restore works.
    let cmds = fake(|program, args| match (program, args[0].to_str().unwrap()) {
        ("plutil", "-extract") => {
            Ok(r#"["/old/goat2-pen","up","--foreground","--service"]"#.into())
        }
        ("launchctl", "bootstrap")
            if TRIES.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 6 =>
        {
            Err("Bootstrap failed: 5: Input/output error".into())
        }
        _ => Ok(String::new()),
    });
    let err = refresh_service(&file, &bundled, dir.path(), &cmds, &ready(&[]))
        .await
        .unwrap_err();
    assert!(err.contains("earlier program again"), "{err}");
    let calls = cmds.calls.lock().unwrap().clone();
    let last_set = calls.iter().rev().find(|c| c.contains("-replace")).unwrap();
    assert!(
        last_set.contains(r#"["/old/goat2-pen","up","--foreground","--service"]"#),
        "{last_set}"
    );
    assert!(calls.last().unwrap().contains("kickstart"), "{calls:?}");
}

#[tokio::test]
async fn a_systemd_unit_whose_restart_fails_goes_back_to_the_old_program() {
    static RESTARTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = tempfile::tempdir().unwrap();
    let bundled = dir.path().join("goat2-pen");
    std::fs::write(&bundled, "new").unwrap();
    let unit = dir.path().join("goat2-pen.service");
    let old = "[Service]\nExecStart=\"/old/goat2-pen\" up --foreground --service\n";
    std::fs::write(&unit, old).unwrap();
    let file = ServiceFile {
        manager: Manager::Systemd,
        path: unit.clone(),
        name: "goat2-pen.service",
    };
    let cmds = fake(|_, args| match args[1].to_str().unwrap() {
        "restart" if RESTARTS.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 => {
            Err("Job failed".into())
        }
        _ => Ok(String::new()),
    });
    let err = refresh_service(&file, &bundled, dir.path(), &cmds, &ready(&[]))
        .await
        .unwrap_err();
    assert!(err.contains("earlier program again"), "{err}");
    assert_eq!(std::fs::read_to_string(&unit).unwrap(), old);
}

/// Answers the readiness waits in order (true once the list is used up).
struct Ready(Mutex<std::collections::VecDeque<bool>>);

impl NodeReady for Ready {
    fn wait_ready<'a>(
        &'a self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = bool> + Send + 'a>> {
        let ok = self.0.lock().unwrap().pop_front().unwrap_or(true);
        Box::pin(async move { ok })
    }
}

fn ready(answers: &[bool]) -> Ready {
    Ready(Mutex::new(answers.iter().copied().collect()))
}

// launchd reports success, but the new program never brings Pen up: the job goes back to the old program.
#[tokio::test]
async fn a_launchd_job_whose_new_program_never_answers_goes_back_to_the_old_one() {
    let dir = tempfile::tempdir().unwrap();
    let bundled = dir.path().join("goat2-pen");
    std::fs::write(&bundled, "new").unwrap();
    let file = ServiceFile {
        manager: Manager::Launchd,
        path: dir.path().join("x.plist"),
        name: "si.goat.goat2.pen",
    };
    let cmds = fake(|program, args| match (program, args[0].to_str().unwrap()) {
        ("plutil", "-extract") => {
            Ok(r#"["/old/goat2-pen","up","--foreground","--service"]"#.into())
        }
        _ => Ok(String::new()),
    });
    let err = refresh_service(&file, &bundled, dir.path(), &cmds, &ready(&[false]))
        .await
        .unwrap_err();
    assert!(
        err.contains("did not answer") && err.contains("earlier program again"),
        "{err}"
    );
    let calls = cmds.calls.lock().unwrap().clone();
    let last_set = calls.iter().rev().find(|c| c.contains("-replace")).unwrap();
    assert!(
        last_set.contains(r#"["/old/goat2-pen","up","--foreground","--service"]"#),
        "{last_set}"
    );
}

// systemd reports success, but the new program never brings Pen up: the unit goes back to the old program.
#[tokio::test]
async fn a_systemd_unit_whose_new_program_never_answers_goes_back_to_the_old_one() {
    let dir = tempfile::tempdir().unwrap();
    let bundled = dir.path().join("goat2-pen");
    std::fs::write(&bundled, "new").unwrap();
    let unit = dir.path().join("goat2-pen.service");
    let old = "[Service]\nExecStart=\"/old/goat2-pen\" up --foreground --service\n";
    std::fs::write(&unit, old).unwrap();
    let file = ServiceFile {
        manager: Manager::Systemd,
        path: unit.clone(),
        name: "goat2-pen.service",
    };
    let cmds = fake(|_, _| Ok(String::new()));
    let err = refresh_service(&file, &bundled, dir.path(), &cmds, &ready(&[false]))
        .await
        .unwrap_err();
    assert!(err.contains("earlier program again"), "{err}");
    assert_eq!(std::fs::read_to_string(&unit).unwrap(), old);
    assert_eq!(
        cmds.calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.contains("restart"))
            .count(),
        2
    );
}
