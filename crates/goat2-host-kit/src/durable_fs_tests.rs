use super::*;

#[test]
fn write_file_atomic_enforces_strict_durability_stage_order() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("state.json");
    let mut stages = Vec::new();

    write_file_atomic_observed(&target, br#"{"v":1}"#, Some(0o600), &mut |stage| {
        stages.push(stage);
        Ok(())
    })
    .unwrap();

    assert_eq!(
        stages,
        vec![
            AtomicWriteStage::CreateTemp,
            AtomicWriteStage::WriteBytes,
            AtomicWriteStage::SyncFile,
            AtomicWriteStage::CloseFile,
            AtomicWriteStage::Rename,
            AtomicWriteStage::SyncParentDir,
        ]
    );
    assert_eq!(fs::read(&target).unwrap(), br#"{"v":1}"#);
    // Zero leftover temp files after commit.
    let entries: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(entries, vec!["state.json"]);
}

#[test]
fn write_file_atomic_failure_before_rename_preserves_target_and_cleans_temp() {
    for fail_stage in [
        AtomicWriteStage::WriteBytes,
        AtomicWriteStage::SyncFile,
        AtomicWriteStage::CloseFile,
        AtomicWriteStage::Rename,
    ] {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("state.json");
        write_file_atomic(&target, b"original-bytes").unwrap();

        let mut saw_cleanup = false;
        let err = write_file_atomic_observed(&target, b"new-bytes", None, &mut |stage| {
            if stage == AtomicWriteStage::CleanupTemp {
                saw_cleanup = true;
            }
            if stage == fail_stage {
                return Err(io::Error::other(format!("injected failure at {stage:?}")));
            }
            Ok(())
        })
        .unwrap_err();

        assert!(err.to_string().contains("injected failure"), "{err}");
        assert!(saw_cleanup, "expected CleanupTemp stage for {fail_stage:?}");
        assert_eq!(
            fs::read(&target).unwrap(),
            b"original-bytes",
            "existing target must remain intact on {fail_stage:?} failure"
        );
        let entries: Vec<_> = fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            entries,
            vec!["state.json"],
            "temp file must be removed after {fail_stage:?} failure"
        );
    }
}

#[test]
fn sweep_stale_temps_removes_crash_torn_temps_only_and_preserves_live_and_symlinks() {
    let dir = tempfile::tempdir().unwrap();
    let live = dir.path().join("groups.json");
    let unrelated = dir.path().join("other.txt");
    let stale_a = dir.path().join(".groups.json.99999991.aaaa.tmp");
    let stale_b = dir.path().join(".groups.json.99999992.bbbb.tmp");
    let active_mine = dir
        .path()
        .join(format!(".groups.json.{}.cccc.tmp", std::process::id()));
    let unparseable_pid = dir.path().join(".groups.json.legacy-no-pid.tmp");

    fs::write(&live, b"live").unwrap();
    fs::write(&unrelated, b"keep").unwrap();
    fs::write(&stale_a, b"torn-a").unwrap();
    fs::write(&stale_b, b"torn-b").unwrap();
    fs::write(&active_mine, b"in-flight").unwrap();
    fs::write(&unparseable_pid, b"unknown-owner").unwrap();

    #[cfg(unix)]
    let link = {
        let link = dir.path().join(".groups.json.99999993.link.tmp");
        std::os::unix::fs::symlink(&live, &link).unwrap();
        link
    };

    // PID-aware sweep removes dead-PID stale temps, keeps live-PID, unparseable-PID, and symlinks.
    let removed = sweep_stale_temps_if_pid_dead(dir.path(), ".groups.json.", ".tmp").unwrap();
    assert_eq!(removed, 2);
    assert!(!stale_a.exists());
    assert!(!stale_b.exists());
    assert!(
        active_mine.exists(),
        "in-flight temp for live PID must stay"
    );
    assert!(
        unparseable_pid.exists(),
        "unparseable-PID temp must fail closed under PID-aware sweep"
    );
    assert_eq!(fs::read(&live).unwrap(), b"live");
    assert_eq!(fs::read(&unrelated).unwrap(), b"keep");
    #[cfg(unix)]
    assert!(
        fs::symlink_metadata(&link).is_ok(),
        "symlink must never be unlinked by sweep"
    );

    // Exclusive-lock sweep removes remaining regular temps (still skipping symlinks).
    let removed_locked = sweep_stale_temps(dir.path(), ".groups.json.", ".tmp").unwrap();
    assert_eq!(removed_locked, 2);
    assert!(!active_mine.exists());
    assert!(!unparseable_pid.exists());
    assert_eq!(fs::read(&live).unwrap(), b"live");
}

#[test]
fn clone_file_backup_creates_durable_copy_and_refuses_symlinks() {
    let dir = tempfile::tempdir().unwrap();
    let src = dir.path().join("store.sqlite");
    let dst = dir.path().join("store.sqlite.pre-v4.bak");
    let payload = b"SQLite format 3\0durable backup payload";
    fs::write(&src, payload).unwrap();

    let method = clone_file_backup(&src, &dst).unwrap();
    #[cfg(not(target_os = "macos"))]
    assert_eq!(method, BackupMethod::CopyFallback);
    #[cfg(target_os = "macos")]
    assert!(matches!(
        method,
        BackupMethod::Clonefile | BackupMethod::CopyFallback
    ));
    assert_eq!(fs::read(&dst).unwrap(), payload);

    // Explicit copy-fallback path works identically on every OS (including macOS).
    let dst_fallback = dir.path().join("store.sqlite.fallback.bak");
    let fallback_method = clone_file_backup_force_copy(&src, &dst_fallback).unwrap();
    assert_eq!(fallback_method, BackupMethod::CopyFallback);
    assert_eq!(fs::read(&dst_fallback).unwrap(), payload);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(&dst).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            fs::metadata(&dst_fallback).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // Read-only regular source file (`0o444`) and symlinked parent directory both succeed.
        let ro_src = dir.path().join("readonly.sqlite");
        fs::write(&ro_src, payload).unwrap();
        fs::set_permissions(&ro_src, fs::Permissions::from_mode(0o444)).unwrap();
        let real_subdir = dir.path().join("real_bak_dir");
        fs::create_dir(&real_subdir).unwrap();
        let link_subdir = dir.path().join("link_bak_dir");
        std::os::unix::fs::symlink(&real_subdir, &link_subdir).unwrap();
        let ro_dst = link_subdir.join("readonly.bak");
        clone_file_backup(&ro_src, &ro_dst).unwrap();
        assert_eq!(fs::read(&ro_dst).unwrap(), payload);
        assert_eq!(
            fs::metadata(&ro_dst).unwrap().permissions().mode() & 0o777,
            0o600
        );
        // Symlink source is refused fail-closed.
        let src_link = dir.path().join("src.link");
        std::os::unix::fs::symlink(&src, &src_link).unwrap();
        let err = clone_file_backup(&src_link, &dir.path().join("out.bak")).unwrap_err();
        assert!(
            err.kind() == io::ErrorKind::InvalidInput
                || err.raw_os_error() == Some(libc::ELOOP)
                || err.raw_os_error() == Some(libc::EMLINK),
            "unexpected symlink error: {err:?}"
        );
        // Symlink destination is refused fail-closed.
        let dst_link = dir.path().join("dst.link");
        std::os::unix::fs::symlink(&src, &dst_link).unwrap();
        let err = clone_file_backup(&src, &dst_link).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }

    // No temp files left behind.
    let leftover_tmps: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".tmp"))
        .collect();
    assert!(leftover_tmps.is_empty(), "leftover tmps: {leftover_tmps:?}");
}

#[cfg(windows)]
#[test]
fn windows_pin_regular_dir_blocks_rename_and_junctions_while_held() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("team-routines");
    fs::create_dir(&dir).unwrap();
    let file = dir.join("ops.toml");
    fs::write(&file, "ok").unwrap();

    let guard = pin_regular_dir(&dir).unwrap();
    assert!(fs::rename(&dir, root.path().join("moved")).is_err());
    assert_eq!(read_confined_utf8_file(&dir, "ops.toml", 64).unwrap(), "ok");
    drop(guard);
    fs::rename(&dir, root.path().join("moved")).unwrap();

    let target = root.path().join("junction-target");
    fs::create_dir(&target).unwrap();
    let junction = root.path().join("junction-dir");
    let out = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&junction)
        .arg(&target)
        .output()
        .unwrap();
    assert!(out.status.success(), "mklink /J failed");
    assert_eq!(
        pin_regular_dir(&junction).unwrap_err().kind(),
        io::ErrorKind::InvalidInput
    );
}
