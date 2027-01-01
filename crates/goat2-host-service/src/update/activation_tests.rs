//! #4768 crash injection: launcher switches roll back whole, an interrupted update is settled by the
//! next one, and version GC never removes what a launcher, a service or this process still names.

use super::*;
use std::time::{Duration, SystemTime};

/// Runs a program copied a moment ago. `cp` wrote it, so no fork of a sibling test holds it open for writing. Should
/// it be busy all the same (Linux ETXTBSY), the start is tried again for up to 2 s.
#[cfg(unix)]
fn output_of_fresh(command: &mut std::process::Command) -> std::process::Output {
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        match command.output() {
            Err(e)
                if e.kind() == std::io::ErrorKind::ExecutableFileBusy
                    && std::time::Instant::now() < deadline =>
            {
                // discipline-allow: test-fixed-sleep bounded ETXTBSY retry backoff before a spawn, as run_fresh_program does
                std::thread::sleep(Duration::from_millis(20));
            }
            result => return result.unwrap(),
        }
    }
}

#[cfg(unix)]
#[test]
fn shared_launcher_lock_and_service_activation() {
    use std::process::Command;
    if let Some(mode) = std::env::var_os("GOAT_LOCK_TEST_MODE") {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap());
        let a = home.join("a");
        let b = home.join("b");
        let bin = home.join(".local/bin");
        fs::create_dir_all(&bin).unwrap();
        fs::create_dir_all(&a).unwrap();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let holder = std::thread::spawn(move || {
            let guard = lock_update(&a).unwrap();
            ready_tx.send(()).unwrap();
            done_rx.recv().unwrap();
            drop(guard);
        });
        ready_rx.recv().unwrap();
        fs::write(bin.join("goat2"), "installed by the first updater").unwrap();
        let before = snapshot_launchers(&bin).unwrap();
        let result = if mode == "prefix" {
            lock_update(&b).map(|_| ())
        } else {
            crate::service::activate::run(&home.join("data"), "v1")
                .map(|_| ())
                .map_err(|(_, e)| e)
        };
        let after = snapshot_launchers(&bin).unwrap();
        done_tx.send(()).unwrap();
        holder.join().unwrap();
        let error = result.expect_err("concurrent activation must be refused");
        assert!(error.contains("another update"), "{error}");
        assert_eq!(before, after);
        return;
    }
    let mut failures = Vec::new();
    for mode in ["prefix", "service"] {
        let home = tempfile::tempdir().unwrap();
        let fake_bin = home.path().join("fake-bin");
        for name in ["launchctl", "systemctl"] {
            crate::service::runtime_install::tests::exe(
                &fake_bin.join(name),
                "#!/bin/sh\nexit 1\n",
            );
        }
        let exe = home.path().join("a/versions/v1/goat2-host");
        fs::create_dir_all(exe.parent().unwrap()).unwrap();
        let copied = Command::new("cp")
            .arg(std::env::current_exe().unwrap())
            .arg(&exe)
            .status()
            .unwrap();
        assert!(copied.success());
        let output = output_of_fresh(
            goat2_host_testkit::with_only_home(&mut Command::new(exe), home.path())
                .env("PATH", &fake_bin)
                .env("GOAT_LOCK_TEST_MODE", mode)
                .arg("--exact")
                .arg("update::activation::tests::shared_launcher_lock_and_service_activation")
                .arg("--nocapture"),
        );
        if !output.status.success() {
            failures.push(format!(
                "{mode}: {} {}",
                String::from_utf8_lossy(&output.stdout),
                String::from_utf8_lossy(&output.stderr)
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

struct Prefix {
    _dir: tempfile::TempDir,
    prefix: PathBuf,
    bin: PathBuf,
}

fn prefix_with(versions: &[&str]) -> Prefix {
    let dir = tempfile::tempdir().unwrap();
    let prefix = dir.path().join("prefix");
    let bin = dir.path().join("bin");
    fs::create_dir_all(&bin).unwrap();
    for v in versions {
        let folder = prefix.join("versions").join(v);
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("goat2-host"), v).unwrap();
    }
    fs::create_dir_all(prefix.join("versions")).unwrap();
    Prefix {
        _dir: dir,
        prefix,
        bin,
    }
}

#[test]
fn update_refuses_a_locked_prefix_before_recovery() {
    if std::env::var_os("GOAT_PREFIX_LOCK_TEST").is_none() {
        let home = tempfile::tempdir().unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        goat2_host_testkit::with_only_home(&mut child, home.path())
            .env("GOAT_PREFIX_LOCK_TEST", "1");
        // Without them the temp folder is the Windows folder. The real profile stays out.
        #[cfg(windows)]
        child.env("TEMP", home.path()).env("TMP", home.path());
        let result = child
            .args([
                "--exact",
                "update::activation::tests::update_refuses_a_locked_prefix_before_recovery",
                "--nocapture",
            ])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{} {}",
            String::from_utf8_lossy(&result.stdout),
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }
    let p = prefix_with(&["v1"]);
    let journal = Journal {
        pid: std::process::id(),
        started_ms: now_ms(),
        target: p.prefix.join("versions/v1"),
        previous: snapshot_launchers(&p.bin).unwrap(),
        on_crash: OnCrash::Restore,
    };
    let path = p.prefix.join("versions").join(JOURNAL);
    let bytes = serde_json::to_vec(&journal).unwrap();
    fs::write(&path, &bytes).unwrap();
    let lock_path = p.prefix.join("update.lock");
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let holder = std::thread::spawn(move || {
        let lock = fs::File::create(lock_path).unwrap();
        lock.try_lock().unwrap();
        ready_tx.send(()).unwrap();
        let _ = release_rx.recv();
    });
    ready_rx.recv().unwrap();
    let options = crate::update::Options {
        archive: Some(p.prefix.join("missing")),
        sha256: None,
        signature: None,
        public_key: None,
        mldsa65_signature: None,
        mldsa65_public_key: None,
        mldsa65_policy: None,
        base_url: None,
        version: "v1".into(),
        prefix: p.prefix.clone(),
        data_dir: p.prefix.join("data"),
        yes: false,
        stage_only: false,
        restart_unmanaged: false,
        not_after_ms: None,
        go_file: None,
        fence_file: None,
        target_policy: Default::default(),
        interrupt_running: false,
        no_delta: false,
    };
    let err = crate::update::run(&options).unwrap_err();
    let journal_after = fs::read(path).unwrap();
    release_tx.send(()).unwrap();
    holder.join().unwrap();
    assert!(err.contains("another update"), "{err}");
    assert_eq!(journal_after, bytes);
}

#[test]
fn commit_never_deletes_another_activations_journal() {
    completion_preserves_foreign_journal(false);
}

#[test]
fn recovery_refuses_a_journal_for_an_unlocked_bin() {
    let p = prefix_with(&["v1"]);
    let other = p.prefix.join("other-bin");
    fs::create_dir_all(&other).unwrap();
    let journal = Journal {
        pid: std::process::id(),
        started_ms: now_ms(),
        target: p.prefix.join("versions/v1"),
        previous: snapshot_launchers(&p.bin).unwrap(),
        on_crash: OnCrash::Restore,
    };
    let path = p.prefix.join("versions").join(JOURNAL);
    let bytes = serde_json::to_vec(&journal).unwrap();
    fs::write(&path, &bytes).unwrap();
    let error =
        recover_for_bin(&p.prefix, &other, None, now_ms(), |_| false, |_| Ok(())).unwrap_err();
    assert!(error.contains("different launcher directory"), "{error}");
    assert_eq!(fs::read(path).unwrap(), bytes);
}

#[test]
fn rollback_never_deletes_another_activations_journal() {
    completion_preserves_foreign_journal(true);
}

fn completion_preserves_foreign_journal(rollback: bool) {
    let p = prefix_with(&["v1"]);
    let activation = Activation::switch(
        &p.prefix,
        &p.bin,
        None,
        &p.prefix.join("versions/v1"),
        OnCrash::Restore,
        || Ok(()),
    )
    .unwrap();
    let path = p.prefix.join("versions").join(JOURNAL);
    let mut foreign: Journal = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    foreign.started_ms = foreign.started_ms.wrapping_add(1);
    let bytes = serde_json::to_vec(&foreign).unwrap();
    fs::write(&path, &bytes).unwrap();
    if rollback {
        let _ = activation.roll_back();
    } else {
        activation.commit();
    }
    assert_eq!(fs::read(path).unwrap(), bytes, "rollback={rollback}");
}

#[cfg(unix)]
#[test]
fn gc_keeps_a_version_named_by_a_custom_config_unit() {
    const CHILD: &str = "GOAT2_TEST_GC_CONFIG_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let home = tempfile::tempdir().unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap());
        let status = goat2_host_testkit::with_only_home(&mut child, home.path())
            .env("XDG_CONFIG_HOME", home.path().join("custom"))
            .env(CHILD, "1")
            .args([
                "--exact",
                "update::activation::tests::gc_keeps_a_version_named_by_a_custom_config_unit",
                "--nocapture",
            ])
            .status()
            .unwrap();
        assert!(status.success(), "isolated GC check failed");
        return;
    }
    let p = prefix_with(&["v1", "v2"]);
    let versions = p.prefix.join("versions");
    let config = PathBuf::from(std::env::var_os("XDG_CONFIG_HOME").unwrap());
    let units = config.join("systemd/user");
    fs::create_dir_all(&units).unwrap();
    fs::write(
        units.join("goat2.service"),
        format!(
            "[Service]\nExecStart={} serve\n",
            versions.join("v1/goat2-host").display()
        ),
    )
    .unwrap();
    let definitions = service_definition_texts().expect("every definition is readable");
    let protected = Protected::gather(&versions, &p.bin, None, &[], &definitions);
    collect_garbage(&versions, &protected, 0, SystemTime::now());
    assert!(
        versions.join("v1").is_dir(),
        "unit-named version must survive GC"
    );
    assert!(
        !versions.join("v2").exists(),
        "unreferenced version is collected"
    );
}

#[cfg(unix)]
fn link(p: &Prefix, name: &str, version: &str) {
    let path = launcher_file(&p.bin, name);
    let _ = fs::remove_file(&path);
    std::os::unix::fs::symlink(
        p.prefix.join("versions").join(version).join("goat2-host"),
        path,
    )
    .unwrap();
}

#[cfg(unix)]
#[test]
fn a_switch_that_fails_part_way_restores_every_launcher() {
    let p = prefix_with(&["v1", "v2"]);
    link(&p, "goat2-host", "v1");
    link(&p, "goat2", "v1");
    let before = snapshot_launchers(&p.bin).unwrap();
    let target = p.prefix.join("versions/v2");
    let err = Activation::switch(&p.prefix, &p.bin, None, &target, OnCrash::Restore, || {
        // The first launcher moved, the second did not, and goat2-pen appeared.
        link(&p, "goat2-host", "v2");
        link(&p, "goat2-pen", "v2");
        Err("rename failed".to_owned())
    })
    .unwrap_err();
    assert!(err.contains("previous launchers were restored"), "{err}");
    assert_eq!(snapshot_launchers(&p.bin).unwrap(), before);
    assert!(!p.prefix.join("versions").join(JOURNAL).exists());
}

#[cfg(unix)]
#[test]
fn an_unmanaged_restart_that_fails_switches_the_launchers_back() {
    let p = prefix_with(&["v1", "v2"]);
    link(&p, "goat2-host", "v1");
    link(&p, "goat2", "v1");
    let before = snapshot_launchers(&p.bin).unwrap();
    let switched = Activation::switch(
        &p.prefix,
        &p.bin,
        None,
        &p.prefix.join("versions/v2"),
        OnCrash::Restore,
        || {
            link(&p, "goat2-host", "v2");
            link(&p, "goat2", "v2");
            Ok(())
        },
    )
    .unwrap();
    assert!(
        p.prefix.join("versions").join(JOURNAL).exists(),
        "journal on disk while it runs"
    );
    // The restart failed (run::activate): the launchers go back with the server.
    switched.roll_back().unwrap();
    assert_eq!(snapshot_launchers(&p.bin).unwrap(), before);
    assert!(!p.prefix.join("versions").join(JOURNAL).exists());
}

#[cfg(unix)]
#[test]
fn an_update_that_died_before_its_restart_is_rolled_back_by_the_next_one() {
    let p = prefix_with(&["v1", "v2"]);
    link(&p, "goat2-host", "v1");
    link(&p, "goat2", "v1");
    let before = snapshot_launchers(&p.bin).unwrap();
    let switched = Activation::switch(
        &p.prefix,
        &p.bin,
        None,
        &p.prefix.join("versions/v2"),
        OnCrash::Restore,
        || {
            link(&p, "goat2-host", "v2");
            Ok(())
        },
    )
    .unwrap();
    // The updater dies here: the journal stays on disk.
    std::mem::forget(switched);
    let note = recover(
        &p.prefix,
        None,
        now_ms(),
        |_| true,
        |_| panic!("never completed"),
    )
    .unwrap()
    .unwrap();
    assert!(note.contains("restored"), "{note}");
    assert_eq!(snapshot_launchers(&p.bin).unwrap(), before);
    assert_eq!(
        recover(&p.prefix, None, now_ms(), |_| true, |_| Ok(())).unwrap(),
        None
    );
}

#[cfg(unix)]
#[test]
fn an_update_that_died_after_its_restart_is_finished_by_the_next_one() {
    let p = prefix_with(&["v1", "v2"]);
    link(&p, "goat2-host", "v1");
    let switched = Activation::switch(
        &p.prefix,
        &p.bin,
        None,
        &p.prefix.join("versions/v2"),
        OnCrash::Complete,
        || Ok(()),
    )
    .unwrap();
    std::mem::forget(switched);
    let completed = std::cell::RefCell::new(None);
    recover(
        &p.prefix,
        None,
        now_ms(),
        |_| true,
        |target| {
            *completed.borrow_mut() = Some(target.to_path_buf());
            Ok(())
        },
    )
    .unwrap()
    .unwrap();
    assert_eq!(completed.into_inner(), Some(p.prefix.join("versions/v2")));
}

#[test]
fn a_journal_whose_updater_still_runs_is_left_alone_until_it_is_stale() {
    let p = prefix_with(&["v1"]);
    let journal = Journal {
        pid: std::process::id().wrapping_add(1),
        started_ms: 1_000,
        target: p.prefix.join("versions/v1"),
        previous: snapshot_launchers(&p.bin).unwrap(),
        on_crash: OnCrash::Restore,
    };
    write_atomic(
        &p.prefix.join("versions").join(JOURNAL),
        &serde_json::to_vec(&journal).unwrap(),
    )
    .unwrap();
    let err = recover(&p.prefix, None, 2_000, |_| true, |_| Ok(())).unwrap_err();
    assert!(err.contains("another update"), "{err}");
    // Its pid is gone, or the journal is older than any updater: settled.
    assert!(
        recover(&p.prefix, None, 2_000, |_| false, |_| Ok(()))
            .unwrap()
            .is_some()
    );
    write_atomic(
        &p.prefix.join("versions").join(JOURNAL),
        &serde_json::to_vec(&journal).unwrap(),
    )
    .unwrap();
    let stale = 1_000 + u64::try_from(JOURNAL_STALE.as_millis()).unwrap() + 1;
    assert!(
        recover(&p.prefix, None, stale, |_| true, |_| Ok(()))
            .unwrap()
            .is_some()
    );
}

fn age(path: &Path, by: Duration) {
    let when = SystemTime::now() - by;
    let mut options = fs::OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    // FILE_GENERIC_READ and FILE_WRITE_ATTRIBUTES, and FILE_FLAG_BACKUP_SEMANTICS for a folder
    std::os::windows::fs::OpenOptionsExt::custom_flags(
        std::os::windows::fs::OpenOptionsExt::access_mode(&mut options, 0x0012_0189),
        0x0200_0000,
    );
    options.open(path).unwrap().set_modified(when).unwrap();
}

#[cfg(unix)]
#[test]
fn gc_keeps_the_newest_and_everything_still_named_and_sweeps_stale_staging() {
    let p = prefix_with(&["v1", "v2", "v3", "v4", "v5", "v6", "v7"]);
    let versions = p.prefix.join("versions");
    for (i, v) in ["v1", "v2", "v3", "v4", "v5", "v6", "v7"]
        .iter()
        .enumerate()
    {
        age(
            &versions.join(v),
            Duration::from_secs(3600 * (10 - i as u64)),
        );
    }
    let stale = versions.join(".update.old");
    let live = versions.join(".update.live");
    let kept = kept_dir(&p.prefix, "v0");
    for dir in [&stale, &live, &kept] {
        fs::create_dir_all(dir).unwrap();
    }
    age(&stale, STAGING_STALE + Duration::from_secs(60));
    age(&kept, STAGING_STALE + Duration::from_secs(60));
    // v1: a launcher points at it; v2: a service unit runs it; v3: this process runs from it.
    link(&p, "goat2", "v1");
    let unit = format!(
        "[Service]\nExecStart=\"{}\" serve\n",
        versions.join("v2/goat2-host").display()
    );
    let running = versions.join("v3/goat2-host");
    let protected = Protected::gather(&versions, &p.bin, None, &[&running], &[unit]);
    let removed = collect_garbage(&versions, &protected, KEEP_NEWEST, SystemTime::now());
    let mut names: Vec<String> = removed
        .iter()
        .map(|p| p.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, vec![".kept-v0", ".update.old", "v4"]);
    for v in ["v1", "v2", "v3", "v5", "v6", "v7"] {
        assert!(versions.join(v).is_dir(), "{v} kept");
    }
    assert!(live.is_dir(), "a staging folder in use is kept");
}

#[cfg(windows)]
#[test]
fn gc_on_windows_removes_whole_folders_and_none_in_use() {
    use crate::service::windows_stable::point;
    use crate::update::old_versions::{named_now, remove_unused_with};
    let p = prefix_with(&[]);
    let versions = p.prefix.join("versions");
    let add = |v: &str, hours: u64| {
        let bin = versions.join(v).join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::copy(std::env::var_os("ComSpec").unwrap(), bin.join("tool.exe")).unwrap();
        fs::write(versions.join(v).join("a-file"), v).unwrap();
        age(&versions.join(v), Duration::from_secs(3600 * hours));
    };
    let is_whole = |v: &str| {
        let dir = versions.join(v);
        dir.join("a-file").is_file() && dir.join("bin/tool.exe").is_file()
    };
    // Waits for input until it is killed or this test ends.
    let run_from = |dir: &Path| {
        std::process::Command::new(dir.join("bin/tool.exe"))
            .args(["/d", "/q"])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap()
    };
    for (i, v) in (0..).zip(["v1", "v2", "v3", "v4", "v5", "v6", "v7", "v8", "v9"]) {
        add(v, 20 - i);
    }
    // v1 and v9: junctions; v2: a launcher; v3 runs; v4 holds a link; v5 runs through a junction that moved on.
    let (current, bin) = (p.prefix.join("current"), p.prefix.join("bin"));
    fs::create_dir(&current).unwrap();
    fs::create_dir(&bin).unwrap();
    let (unit, outside) = (current.join("unit"), p.prefix.join("outside"));
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("file"), "").unwrap();
    point(&versions.join("v4/link"), &outside).unwrap();
    age(&versions.join("v4"), Duration::from_secs(3600 * 17));
    point(&current.join("other"), &versions.join("v1")).unwrap();
    point(&unit, &versions.join("v5")).unwrap();
    let shim = format!("@\"{}\\goat2.exe\" %*", versions.join("v2").display());
    fs::write(bin.join("goat2.cmd"), shim).unwrap();
    let mut children = vec![run_from(&versions.join("v3")), run_from(&unit)];
    point(&unit, &versions.join("v9")).unwrap();
    let clean = || {
        let protected = Protected {
            versions: named_now(&versions).unwrap(),
        };
        assert_eq!(Vec::from_iter(&protected.versions), ["v1", "v2", "v9"]);
        let removed = collect_garbage(&versions, &protected, KEEP_NEWEST, SystemTime::now());
        let names = removed
            .iter()
            .map(|p| p.file_name().unwrap().to_string_lossy());
        let mut names: Vec<String> = names.map(String::from).collect();
        names.sort();
        names
    };
    assert_eq!(clean(), ["v4", "v6"]);
    assert!(outside.join("file").is_file(), "a link is not followed");
    for v in ["v1", "v2", "v3", "v5", "v7", "v8", "v9"] {
        assert!(is_whole(v), "{v}");
    }

    // A program starts, or a service is pointed at it, between the first look and the rename.
    add("v4", 17);
    let kept = remove_unused_with(&versions.join("v4"), || {
        children.push(run_from(&versions.join("v4")));
    });
    assert_eq!((kept, is_whole("v4")), (ControlFlow::Continue(false), true));
    add("v6", 15);
    let kept = remove_unused_with(&versions.join("v6"), || {
        point(&unit, &versions.join("v6")).unwrap();
    });
    assert_eq!((kept, is_whole("v6")), (ControlFlow::Continue(false), true));
    point(&unit, &versions.join("v9")).unwrap();

    // The cleanup was stopped part way. One in use gets its name back, unless files may be missing already.
    for (v, left) in [
        ("v3", ".removing.v3"),
        ("v5", ".deleting.v5"),
        ("v6", ".removing.v6"),
    ] {
        fs::rename(versions.join(v), versions.join(left)).unwrap();
    }
    fs::remove_file(versions.join(".deleting.v5/a-file")).unwrap();
    assert_eq!(clean(), [".removing.v6"]);
    assert!(is_whole("v3") && is_whole("v4"));
    assert!(versions.join(".deleting.v5/bin/tool.exe").is_file());
    for child in &mut children {
        child.kill().unwrap();
        child.wait().unwrap();
    }
    assert_eq!(clean(), [".deleting.v5", "v3", "v4"]);

    // A service whose version cannot be read.
    fs::write(current.join("other.txt"), "").unwrap();
    assert!(named_now(&versions).is_err());
}

#[test]
fn a_kept_release_is_found_with_its_signed_checksums_only() {
    let p = prefix_with(&[]);
    let dl = p.prefix.join("versions/.update.dl");
    fs::create_dir_all(&dl).unwrap();
    for name in [
        "goat2-host-linux-x64.tar.gz",
        "SHA256SUMS",
        "SHA256SUMS.sig",
        "m.sig",
    ] {
        fs::write(dl.join(name), name).unwrap();
    }
    let kept = keep_release(
        &p.prefix,
        "v9",
        &dl.join("goat2-host-linux-x64.tar.gz"),
        &dl.join("SHA256SUMS"),
        &dl.join("SHA256SUMS.sig"),
        Some(&dl.join("m.sig")),
    )
    .unwrap();
    assert_eq!(kept_release(&p.prefix, "v9"), Some(kept.clone()));
    assert!(kept.with_file_name(pq::SIGNATURE_FILE).is_file());
    fs::remove_file(kept.with_file_name("SHA256SUMS.sig")).unwrap();
    assert_eq!(
        kept_release(&p.prefix, "v9"),
        None,
        "never without its signature"
    );
}

/// C-Gate R1 P1: right before the unmanaged restart stops the old server the journal turns to
/// Complete, so a crash during the restart never puts the old launchers back under a new server.
#[cfg(unix)]
#[test]
fn a_crash_during_the_unmanaged_restart_keeps_the_new_launchers() {
    let p = prefix_with(&["v1", "v2"]);
    link(&p, "goat2-host", "v1");
    let mut switched = Activation::switch(
        &p.prefix,
        &p.bin,
        None,
        &p.prefix.join("versions/v2"),
        OnCrash::Restore,
        || {
            link(&p, "goat2-host", "v2");
            Ok(())
        },
    )
    .unwrap();
    switched.now_complete_on_crash().unwrap();
    std::mem::forget(switched);
    let completed = std::cell::Cell::new(false);
    recover(
        &p.prefix,
        None,
        now_ms(),
        |_| true,
        |_| {
            completed.set(true);
            Ok(())
        },
    )
    .unwrap()
    .unwrap();
    assert!(completed.get(), "finished forward, not restored");
    assert_eq!(
        read_state(&launcher_file(&p.bin, "goat2-host")).unwrap(),
        LauncherState::Link {
            target: p.prefix.join("versions/v2/goat2-host")
        }
    );
}
#[cfg(unix)]
fn run_isolated(test: &str, child: &str, home: &Path, fake_bin: &Path) {
    let mut again = std::process::Command::new(std::env::current_exe().unwrap());
    let status = goat2_host_testkit::with_only_home(&mut again, home)
        .env("PATH", format!("{}:/usr/bin:/bin", fake_bin.display()))
        .env(child, "1")
        .args(["--exact", test, "--nocapture"])
        .status()
        .unwrap();
    assert!(status.success(), "isolated check {test} failed");
}

/// A scratch folder of stand-in service manager commands; `systemctl` answers with `systemctl`.
#[cfg(unix)]
fn fake_manager(home: &Path, systemctl: &str, busctl: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let bin = home.join("fake-bin");
    fs::create_dir_all(&bin).unwrap();
    for (name, body) in [("systemctl", systemctl), ("busctl", busctl)] {
        let path = bin.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    bin
}

#[cfg(unix)]
const NO_MANAGER: &str = "exit 1";

#[cfg(unix)]
#[test]
fn gc_definitions_include_unit_drop_ins() {
    const CHILD: &str = "GOAT2_TEST_GC_DROPIN_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let home = tempfile::tempdir().unwrap();
        let fake = fake_manager(home.path(), NO_MANAGER, NO_MANAGER);
        let drop_ins = home.path().join(".config/systemd/user/goat2.service.d");
        fs::create_dir_all(&drop_ins).unwrap();
        fs::write(
            drop_ins.join("override.conf"),
            "[Service]\nExecStart=\nExecStart=/opt/goat/versions/v1/goat2-host serve\n",
        )
        .unwrap();
        run_isolated(
            "update::activation::tests::gc_definitions_include_unit_drop_ins",
            CHILD,
            home.path(),
            &fake,
        );
        return;
    }
    let found = format!("{:?}", service_definition_texts());
    assert!(
        found.contains("versions/v1/goat2-host"),
        "drop-in not read: {found}"
    );
}

#[cfg(unix)]
#[test]
fn gc_definitions_are_unknown_when_a_unit_cannot_be_read() {
    const CHILD: &str = "GOAT2_TEST_GC_UNREADABLE_CHILD";
    if std::env::var_os(CHILD).is_none() {
        use std::os::unix::fs::PermissionsExt;
        let home = tempfile::tempdir().unwrap();
        let fake = fake_manager(home.path(), NO_MANAGER, NO_MANAGER);
        let units = home.path().join(".config/systemd/user");
        fs::create_dir_all(&units).unwrap();
        let unit = units.join("goat2.service");
        fs::write(
            &unit,
            "[Service]\nExecStart=/opt/goat/versions/v1/goat2-host serve\n",
        )
        .unwrap();
        fs::set_permissions(&unit, fs::Permissions::from_mode(0o000)).unwrap();
        run_isolated(
            "update::activation::tests::gc_definitions_are_unknown_when_a_unit_cannot_be_read",
            CHILD,
            home.path(),
            &fake,
        );
        fs::set_permissions(&unit, fs::Permissions::from_mode(0o600)).unwrap();
        return;
    }
    // Unknown definitions make garbage collection remove nothing.
    assert_eq!(format!("{:?}", service_definition_texts()), "None");
}

#[cfg(unix)]
#[test]
fn gc_definitions_read_the_folder_the_running_manager_uses() {
    const CHILD: &str = "GOAT2_TEST_GC_MANAGER_DIR_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let home = tempfile::tempdir().unwrap();
        let manager_units = home.path().join("manager-config/systemd/user");
        fs::create_dir_all(&manager_units).unwrap();
        fs::write(
            manager_units.join("goat2.service"),
            "[Service]\nExecStart=/opt/goat/versions/v1/goat2-host serve\n",
        )
        .unwrap();
        let systemctl = "case \"$*\" in *show-environment*) exit 0;; *--version*) echo 'systemd 255 (255.4-1)'; exit 0;; esac; exit 1";
        let busctl = format!(
            "echo '{{\"type\":\"as\",\"data\":[\"{}\"]}}'",
            manager_units.display()
        );
        let fake = fake_manager(home.path(), systemctl, &busctl);
        run_isolated(
            "update::activation::tests::gc_definitions_read_the_folder_the_running_manager_uses",
            CHILD,
            home.path(),
            &fake,
        );
        return;
    }
    let found = format!("{:?}", service_definition_texts());
    assert!(
        found.contains("versions/v1/goat2-host"),
        "manager's unit folder not read: {found}"
    );
}
#[cfg(unix)]
#[test]
fn gc_definitions_read_every_folder_the_running_manager_lists() {
    const CHILD: &str = "GOAT2_TEST_GC_MANAGER_DIRS_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let home = tempfile::tempdir().unwrap();
        let config_units = home.path().join(".config/systemd/user");
        let share_units = home.path().join(".local/share/systemd/user");
        fs::create_dir_all(&config_units).unwrap();
        fs::create_dir_all(&share_units).unwrap();
        fs::write(
            share_units.join("goat2-other.service"),
            "[Service]\nExecStart=/opt/goat/versions/v1/goat2-host serve\n",
        )
        .unwrap();
        let systemctl = "case \"$*\" in *show-environment*) exit 0;; *--version*) echo 'systemd 255 (255.4-1)'; exit 0;; esac; exit 1";
        let busctl = format!(
            "echo '{{\"type\":\"as\",\"data\":[\"{}\",\"/etc/systemd/user\",\"{}\"]}}'",
            config_units.display(),
            share_units.display()
        );
        let fake = fake_manager(home.path(), systemctl, &busctl);
        run_isolated(
            "update::activation::tests::gc_definitions_read_every_folder_the_running_manager_lists",
            CHILD,
            home.path(),
            &fake,
        );
        return;
    }
    let found = format!("{:?}", service_definition_texts());
    assert!(
        found.contains("versions/v1/goat2-host"),
        "a unit folder the manager lists was not read: {found}"
    );
}
