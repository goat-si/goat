use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::*;

const BUNDLED: &str = "pen 0.1.0-nightly.20261207.5";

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
    write_exe(&bundled, "new");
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
    write_exe(&bundled, "new");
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
    let done = refresh_service_with(&file, &bundled, dir.path(), &lasting(), &cmds, &ready(&[]))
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
            format!("launchctl bootout {job}"),
            format!("launchctl print {job}"),
            format!(
                "plutil -replace ProgramArguments -json [{},\"up\",\"--foreground\",\"--service\"] {}",
                // JSON text of the path: Windows' backslashes come escaped
                serde_json::to_string(&bundled.display().to_string()).unwrap(),
                plist.display()
            ),
            format!("launchctl enable {job}"),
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
    write_exe(&bundled, "new");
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
    refresh_service_with(&file, &bundled, dir.path(), &lasting(), &cmds, &ready(&[]))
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
        refresh_service_with(&file, &bundled, dir.path(), &lasting(), &same, &ready(&[]))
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
        refresh_service_with(
            &file,
            &bundled,
            dir.path(),
            &lasting(),
            &foreign,
            &ready(&[])
        )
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
    write_exe(&bundled, "new");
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
    refresh_service_with(&file, &bundled, dir.path(), &lasting(), &cmds, &ready(&[]))
        .await
        .unwrap();
    let text = std::fs::read_to_string(&unit).unwrap();
    assert_eq!(parse_exec_start(&text, dir.path()).unwrap().0, bundled);
    assert!(text.ends_with("Restart=on-failure\n"));
    assert_eq!(
        *cmds.calls.lock().unwrap(),
        [
            "systemctl --user daemon-reload",
            "systemctl --user reset-failed goat2-pen.service",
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
    write_exe(&bundled, "new");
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
    let err = refresh_service_with(&file, &bundled, dir.path(), &lasting(), &cmds, &ready(&[]))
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
    write_exe(&bundled, "new");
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
    let err = refresh_service_with(&file, &bundled, dir.path(), &lasting(), &cmds, &ready(&[]))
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

/// No folder of this GOAT counts as temporary.
fn lasting() -> Temporary {
    Temporary {
        appdir: None,
        read_only: |_| false,
    }
}

// launchd reports success, but the new program never brings Pen up: the job goes back to the old program.
#[tokio::test]
async fn a_launchd_job_whose_new_program_never_answers_goes_back_to_the_old_one() {
    let dir = tempfile::tempdir().unwrap();
    let bundled = dir.path().join("goat2-pen");
    write_exe(&bundled, "new");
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
    let err = refresh_service_with(
        &file,
        &bundled,
        dir.path(),
        &lasting(),
        &cmds,
        &ready(&[false]),
    )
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
    write_exe(&bundled, "new");
    let unit = dir.path().join("goat2-pen.service");
    let old = "[Service]\nExecStart=\"/old/goat2-pen\" up --foreground --service\n";
    std::fs::write(&unit, old).unwrap();
    let file = ServiceFile {
        manager: Manager::Systemd,
        path: unit.clone(),
        name: "goat2-pen.service",
    };
    let cmds = fake(|_, _| Ok(String::new()));
    let err = refresh_service_with(
        &file,
        &bundled,
        dir.path(),
        &lasting(),
        &cmds,
        &ready(&[false]),
    )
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

/// #4766: the signs the desktop's own update check reads (apps/desktop/src/updates/updateInstallation.ts), on paths
/// that need not exist.
#[test]
fn temporary_folders_are_the_appimage_mount_app_translocation_and_a_read_only_disk_image() {
    let temporary = Temporary {
        appdir: Some(PathBuf::from("/tmp/.mount_GOATab12")),
        read_only: |path| path.starts_with("/Volumes/GOAT 2"),
    };
    for path in [
        "/tmp/.mount_GOATab12/resources/bin/goat2-pen",
        "/private/var/folders/x/T/AppTranslocation/0A1B/d/GOAT 2.app/Contents/Resources/bin/goat2-pen",
        "/private/var/folders/x/T/apptranslocation/0A1B/d/GOAT 2.app/Contents/Resources/bin/goat2-pen",
        "/Volumes/GOAT 2/GOAT 2.app/Contents/Resources/bin/goat2-pen",
    ] {
        assert!(temporary.reason(Path::new(path)).is_some(), "{path}");
    }
    for path in [
        "/Applications/GOAT 2.app/Contents/Resources/bin/goat2-pen",
        // An app kept on a writable external disk, and a folder that only starts like the mount.
        "/Volumes/Apps/GOAT 2.app/Contents/Resources/bin/goat2-pen",
        "/tmp/.mount_GOATab12-other/goat2-pen",
    ] {
        assert_eq!(temporary.reason(Path::new(path)), None, "{path}");
    }
    let empty = Temporary {
        appdir: Some(PathBuf::new()),
        read_only: |_| false,
    };
    assert_eq!(empty.reason(Path::new("/opt/goat2/goat2-pen")), None);
}

#[cfg(unix)]
#[test]
fn read_only_volume_reads_the_volume_flag() {
    let dir = tempfile::tempdir().unwrap();
    assert!(!read_only_volume(dir.path()));
    assert!(!read_only_volume(&dir.path().join("missing")));
    // The sealed system volume of macOS 11 and later.
    #[cfg(target_os = "macos")]
    assert!(read_only_volume(Path::new("/System/Library")));
}

/// #4766: a host running from an AppImage mount finds its bundled goat2-pen in a folder that goes away when GOAT quits.
/// The unit stays on the program it runs and nothing restarts: whether the bundled file itself, a ~/.local/bin link or
/// the unit already leads there. A link to a lasting file with the bundled bytes is still used.
#[cfg(unix)]
#[tokio::test]
async fn a_systemd_unit_is_never_pointed_at_the_appimage_mount() {
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let mount = dir.path().join(".mount_GOATab12");
    let bundled = mount.join("resources").join("bin").join("goat2-pen");
    let bin = home.join(".local").join("bin");
    for folder in [bundled.parent().unwrap(), bin.as_path()] {
        std::fs::create_dir_all(folder).unwrap();
    }
    write_exe(&bundled, "new");
    let appimage = Temporary {
        appdir: Some(mount.clone()),
        read_only: |_| false,
    };
    let unit = home.join("goat2-pen.service");
    let file = ServiceFile {
        manager: Manager::Systemd,
        path: unit.clone(),
        name: "goat2-pen.service",
    };
    let old = "[Service]\nExecStart=\"/old/goat2-pen\" up --foreground --service\n";
    let link = bin.join("goat2-pen");
    let on_mount = format!(
        "[Service]\nExecStart=\"{}\" up --foreground --service\n",
        bundled.display()
    );
    // The bundled file itself, a link into the mount, and a unit that already names the mount.
    for (case, text, linked) in [
        ("bundled", old, false),
        ("link", old, true),
        ("unit", on_mount.as_str(), false),
    ] {
        std::fs::write(&unit, text).unwrap();
        let _ = std::fs::remove_file(&link);
        if linked {
            std::os::unix::fs::symlink(&bundled, &link).unwrap();
        }
        let cmds = fake(|_, _| Ok(String::new()));
        let err = refresh_service_with(&file, &bundled, &home, &appimage, &cmds, &ready(&[]))
            .await
            .unwrap_err();
        assert!(err.contains("AppImage"), "{case}: {err}");
        assert_eq!(std::fs::read_to_string(&unit).unwrap(), text, "{case}");
        assert!(
            cmds.calls.lock().unwrap().is_empty(),
            "{case}: nothing runs"
        );
    }
    let lasting_copy = home.join("goat2-pen-copy");
    write_exe(&lasting_copy, "new");
    // The last case above left no link.
    std::os::unix::fs::symlink(&lasting_copy, &link).unwrap();
    std::fs::write(&unit, old).unwrap();
    let cmds = fake(|_, _| Ok(String::new()));
    let done = refresh_service_with(&file, &bundled, &home, &appimage, &cmds, &ready(&[]))
        .await
        .unwrap();
    assert_eq!(
        done,
        Refreshed::Repointed {
            was: "/old/goat2-pen".into(),
            target: link.clone()
        }
    );
    assert_eq!(
        parse_exec_start(&std::fs::read_to_string(&unit).unwrap(), &home)
            .unwrap()
            .0,
        link
    );
}

/// #4766: a macOS host running from an App Translocation copy or from a disk image under /Volumes: the launchd job keeps
/// its program (only the read runs).
#[tokio::test]
async fn a_launchd_job_is_never_pointed_at_a_translocated_or_disk_image_copy() {
    let dir = tempfile::tempdir().unwrap();
    let translocated = dir
        .path()
        .join("AppTranslocation")
        .join("0A1B")
        .join("d")
        .join("goat2-pen");
    std::fs::create_dir_all(translocated.parent().unwrap()).unwrap();
    std::fs::write(&translocated, "new").unwrap();
    let file = ServiceFile {
        manager: Manager::Launchd,
        path: dir.path().join("si.goat.goat2.pen.plist"),
        name: "si.goat.goat2.pen",
    };
    let old = |program: &str, args: &[OsString]| match (program, args[0].to_str().unwrap()) {
        ("plutil", "-extract") => {
            Ok(r#"["/old/goat2-pen","up","--foreground","--service"]"#.into())
        }
        _ => Ok(String::new()),
    };
    let image = Path::new("/Volumes/GOAT 2/GOAT 2.app/Contents/Resources/bin/goat2-pen");
    let disk_image = Temporary {
        appdir: None,
        read_only: |path| path.starts_with("/Volumes/GOAT 2"),
    };
    for (bundled, temporary, why) in [
        (translocated.as_path(), lasting(), "App Translocation"),
        (image, disk_image, "disk image"),
    ] {
        let cmds = fake(old);
        let err = refresh_service_with(&file, bundled, dir.path(), &temporary, &cmds, &ready(&[]))
            .await
            .unwrap_err();
        assert!(err.contains(why), "{err}");
        assert_eq!(cmds.calls.lock().unwrap().len(), 1, "nothing but the read");
    }
}

#[tokio::test(start_paused = true)]
async fn launchd_polls_print_until_unloaded_and_fast_fails_on_exit_125() {
    static PRINTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = tempfile::tempdir().unwrap();
    let bundled = dir.path().join("goat2-pen-rust");
    write_exe(&bundled, "rust");
    let file = ServiceFile {
        manager: Manager::Launchd,
        path: dir.path().join("si.goat.goat2.pen.plist"),
        name: "si.goat.goat2.pen",
    };
    // First 2 `launchctl print` calls report still loaded, 3rd returns ESRCH/113 (unloaded);
    // first `bootstrap` fails with 36 (EINPROGRESS), second succeeds.
    static BOOTSTRAPS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let cmds = fake(|program, args| match (program, args[0].to_str().unwrap()) {
        ("plutil", "-extract") => {
            Ok(r#"["/old/goat2-pen","up","--foreground","--service"]"#.into())
        }
        ("launchctl", "print") if PRINTS.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 2 => {
            Ok("gui/501/si.goat.goat2.pen = {\n\tstate = running\n}\n".into())
        }
        ("launchctl", "print") => {
            Err("Could not find service \"si.goat.goat2.pen\" in domain".into())
        }
        ("launchctl", "bootstrap")
            if BOOTSTRAPS.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 =>
        {
            Err("Bootstrap failed: 36: Operation now in progress".into())
        }
        _ => Ok(String::new()),
    });
    let done = refresh_service_with(&file, &bundled, dir.path(), &lasting(), &cmds, &ready(&[]))
        .await
        .unwrap();
    assert!(matches!(done, Refreshed::Repointed { .. }));
    let calls = cmds.calls.lock().unwrap().clone();
    let bootout_idx = calls
        .iter()
        .position(|c| c.starts_with("launchctl bootout"))
        .unwrap();
    let replace_idx = calls
        .iter()
        .position(|c| c.starts_with("plutil -replace"))
        .unwrap();
    assert!(
        bootout_idx < replace_idx,
        "bootout must run before plutil -replace: {calls:?}"
    );
    assert_eq!(
        calls
            .iter()
            .filter(|c| c.starts_with("launchctl print"))
            .count(),
        3
    );
    assert_eq!(
        calls
            .iter()
            .filter(|c| c.starts_with("launchctl bootstrap"))
            .count(),
        2
    );

    // Non-retryable exit 125 (headless SSH without Aqua GUI domain): fails on the very first bootstrap try (no 6x retry).
    let headless = fake(|program, args| match (program, args[0].to_str().unwrap()) {
        ("plutil", "-extract") => {
            Ok(r#"["/old/goat2-pen","up","--foreground","--service"]"#.into())
        }
        ("launchctl", "bootstrap") => {
            Err("Bootstrap failed: 125: Domain does not support specified action".into())
        }
        _ => Ok(String::new()),
    });
    let err = refresh_service_with(
        &file,
        &bundled,
        dir.path(),
        &lasting(),
        &headless,
        &ready(&[]),
    )
    .await
    .unwrap_err();
    assert!(err.contains("125"), "{err}");
    // 1 forward attempt + 1 rollback attempt = 2 total (NOT 12).
    assert_eq!(
        headless
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.starts_with("launchctl bootstrap"))
            .count(),
        2
    );
}

#[tokio::test]
async fn systemd_bus_unavailable_restores_unit_file_without_futile_rollback_commands() {
    let dir = tempfile::tempdir().unwrap();
    let bundled = dir.path().join("goat2-pen-rust");
    write_exe(&bundled, "rust");
    let unit = dir.path().join("goat2-pen.service");
    let old = "[Service]\nExecStart=\"/old/goat2-pen\" up --foreground --service\n";
    std::fs::write(&unit, old).unwrap();
    let file = ServiceFile {
        manager: Manager::Systemd,
        path: unit.clone(),
        name: "goat2-pen.service",
    };
    let cmds = fake(|_, _| {
        Err("systemctl --user: Failed to connect to bus: $DBUS_SESSION_BUS_ADDRESS and $XDG_RUNTIME_DIR not defined".into())
    });
    let err = refresh_service_with(&file, &bundled, dir.path(), &lasting(), &cmds, &ready(&[]))
        .await
        .unwrap_err();
    assert!(err.contains("systemd --user is unavailable"), "{err}");
    assert_eq!(std::fs::read_to_string(&unit).unwrap(), old);
    assert_eq!(
        cmds.calls.lock().unwrap().len(),
        1,
        "no futile rollback systemctl calls when D-Bus is unavailable"
    );
}

#[test]
fn systemd_user_env_fallback_derives_safe_runtime_dir_and_bus_socket() {
    let env = systemd_user_env_fallback(
        None,
        None,
        1000,
        |p| p == Path::new("/run/user/1000"),
        |p| p == Path::new("/run/user/1000/bus"),
    );
    assert_eq!(
        env,
        vec![
            ("XDG_RUNTIME_DIR", OsString::from("/run/user/1000")),
            (
                "DBUS_SESSION_BUS_ADDRESS",
                OsString::from("unix:path=/run/user/1000/bus")
            ),
        ]
    );
    // Unowned runtime dir -> no fallback injected.
    assert!(systemd_user_env_fallback(None, None, 1000, |_| false, |_| true).is_empty());
    // Already-set XDG + DBUS -> untouched.
    let xdg = OsString::from("/custom/run");
    let dbus = OsString::from("unix:path=/custom/bus");
    assert!(
        systemd_user_env_fallback(Some(&xdg), Some(&dbus), 1000, |_| true, |_| true).is_empty()
    );
    // Already-set XDG (with or without trailing `/`) and missing DBUS -> derives POSIX `<xdg>/bus`.
    for xdg_val in ["/custom/run", "/custom/run/"] {
        let xdg = OsString::from(xdg_val);
        let derived = systemd_user_env_fallback(
            Some(&xdg),
            None,
            1000,
            |_| false,
            |p| p.as_os_str() == "/custom/run/bus",
        );
        assert_eq!(
            derived,
            vec![(
                "DBUS_SESSION_BUS_ADDRESS",
                OsString::from("unix:path=/custom/run/bus")
            )]
        );
    }
}
