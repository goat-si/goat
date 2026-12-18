//! C4 security, symlink-ancestor, staging-isolation, FIFO, and root-replacement tests for OPT-15.

use super::spill_path::STAGING_DIR_NAME;
use super::spill_tests::has_staged_files;
use super::*;

#[cfg(unix)]
#[test]
fn path_traversal_reserved_spill_names_and_symlink_escapes_are_rejected() {
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let outside_secret = outside.path().join("secret.bin");
    std::fs::write(&outside_secret, b"top-secret").unwrap();

    for bad_rel in [
        "",
        "../escape.bin",
        "sub/../../escape.bin",
        "/etc/passwd",
        "\\windows\\system.ini",
        "C:evil.bin",
        "a/./b.bin",
        "a//b.bin",
        "bad\0name.bin",
        "bad\nname.bin",
        ".spill-abc.tmp",
        ".spill-stage/secret.tmp",
        ".SPILL-STAGE/secret.tmp",
        ".Spill-Temp.bin",
        "sub/.spill-hidden.bin",
    ] {
        let cfg = default_media_spill_sink_config(
            "tx-trav".into(),
            root.path().display().to_string(),
            bad_rel.into(),
        );
        let err = MediaSpillSink::new(cfg, None).err().expect("must reject");
        assert!(
            matches!(
                err,
                MediaSpillError::InvalidPath { .. } | MediaSpillError::PathEscape { .. }
            ),
            "unexpected error for {bad_rel:?}: {err:?}"
        );

        let src_cfg = default_media_spill_source_config(
            "tx-src-trav".into(),
            root.path().display().to_string(),
            bad_rel.into(),
        );
        let err = MediaSpillSource::open(src_cfg, None)
            .err()
            .expect("must reject");
        assert!(
            matches!(
                err,
                MediaSpillError::InvalidPath { .. } | MediaSpillError::PathEscape { .. }
            ),
            "unexpected source error for {bad_rel:?}: {err:?}"
        );
    }

    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(outside.path(), root.path().join("linkdir")).unwrap();
        let cfg = default_media_spill_sink_config(
            "tx-sym-dir".into(),
            root.path().display().to_string(),
            "linkdir/pwn.bin".into(),
        );
        assert!(matches!(
            MediaSpillSink::new(cfg, None).err(),
            Some(MediaSpillError::PathEscape { .. })
        ));

        symlink(&outside_secret, root.path().join("linkfile.bin")).unwrap();
        let cfg = default_media_spill_sink_config(
            "tx-sym-file".into(),
            root.path().display().to_string(),
            "linkfile.bin".into(),
        );
        assert!(matches!(
            MediaSpillSink::new(cfg, None).err(),
            Some(MediaSpillError::PathEscape { .. })
        ));

        let src_cfg = default_media_spill_source_config(
            "tx-sym-read".into(),
            root.path().display().to_string(),
            "linkfile.bin".into(),
        );
        assert!(matches!(
            MediaSpillSource::open(src_cfg, None).err(),
            Some(MediaSpillError::PathEscape { .. })
        ));
    }
}

#[cfg(unix)]
#[test]
fn root_pinning_rejects_symlink_leaf_trailing_slash_dot_and_symlink_ancestors() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let base = tempfile::tempdir().unwrap();
    let target = base.path().join("target_dir");
    let real_child = target.join("child");
    std::fs::create_dir_all(&real_child).unwrap();
    let sym_link = base.path().join("sym_root");
    symlink(&target, &sym_link).unwrap();

    for bad_root in [
        sym_link.display().to_string(),
        format!("{}/", sym_link.display()),
        format!("{}/.", sym_link.display()),
        sym_link.join("child").display().to_string(),
        sym_link.join("new_missing_leaf").display().to_string(),
        format!("{}/", target.display()),
        format!("{}/.", target.display()),
        "relative/cache/root".to_owned(),
    ] {
        let cfg =
            default_media_spill_sink_config("tx-bad-root".into(), bad_root.clone(), "a.bin".into());
        let err = MediaSpillSink::new(cfg, None)
            .err()
            .expect("must reject untrusted root");
        assert!(
            matches!(
                err,
                MediaSpillError::PathEscape { .. } | MediaSpillError::InvalidPath { .. }
            ),
            "unexpected error for root {bad_root:?}: {err:?}"
        );
    }

    // Missing tail directories under a real non-symlink ancestor are created safely.
    let fresh_root = target.join("fresh_a/fresh_b");
    let ok_cfg = default_media_spill_sink_config(
        "tx-fresh-root".into(),
        fresh_root.display().to_string(),
        "ok.bin".into(),
    );
    assert!(MediaSpillSink::new(ok_cfg, None).is_ok());

    // Pre-existing `.spill-stage` with mode other than exact 0o700 (e.g. 0o755 or 0o600) is rejected.
    for bad_mode in [0o755, 0o711] {
        let bad_stage_root = base.path().join(format!("bad_stage_root_{bad_mode:o}"));
        let stage_dir = bad_stage_root.join(STAGING_DIR_NAME);
        std::fs::create_dir_all(&stage_dir).unwrap();
        std::fs::set_permissions(&stage_dir, std::fs::Permissions::from_mode(bad_mode)).unwrap();
        let stage_cfg = default_media_spill_sink_config(
            "tx-bad-stage".into(),
            bad_stage_root.display().to_string(),
            "a.bin".into(),
        );
        assert!(matches!(
            MediaSpillSink::new(stage_cfg, None).err(),
            Some(MediaSpillError::PathEscape { .. })
        ));
        let _ = std::fs::set_permissions(&stage_dir, std::fs::Permissions::from_mode(0o700));
    }
}

#[cfg(unix)]
#[test]
fn staged_file_mutation_and_inode_replacement_are_rejected_before_publish() {
    let dir = tempfile::tempdir().unwrap();
    let payload = vec![0xABu8; MEDIA_SPILL_THRESHOLD_BYTES as usize + 1024];

    // 1. In-place mutation of the staged file on disk is caught by persisted FD SHA-256 verification.
    let cfg = default_media_spill_sink_config(
        "tx-mutate".into(),
        dir.path().display().to_string(),
        "mutated.bin".into(),
    );
    let sink = MediaSpillSink::new(cfg, None).unwrap();
    sink.write_chunk(payload.clone()).unwrap();
    let staged = sink.staged_path_for_test().unwrap();
    let mut tampered = payload.clone();
    tampered[0] ^= 0xFF;
    std::fs::write(&staged, &tampered).unwrap();

    let err = sink.finalize().unwrap_err();
    assert!(
        matches!(err, MediaSpillError::DigestMismatch { .. }),
        "{err:?}"
    );
    assert_eq!(sink.state(), MediaSpillState::Failed);
    assert!(!dir.path().join("mutated.bin").exists());
    assert!(!staged.exists());

    // 2. Replacing the staged directory entry with a different inode (even identical bytes) is rejected.
    let cfg2 = default_media_spill_sink_config(
        "tx-swap".into(),
        dir.path().display().to_string(),
        "swapped.bin".into(),
    );
    let sink2 = MediaSpillSink::new(cfg2, None).unwrap();
    sink2.write_chunk(payload.clone()).unwrap();
    let staged2 = sink2.staged_path_for_test().unwrap();
    let decoy = dir.path().join("decoy.bin");
    std::fs::write(&decoy, &payload).unwrap();
    std::fs::rename(&decoy, &staged2).unwrap();

    let err2 = sink2.finalize().unwrap_err();
    assert!(
        matches!(err2, MediaSpillError::PathEscape { .. }),
        "{err2:?}"
    );
    assert_eq!(sink2.state(), MediaSpillState::Failed);
    assert!(!dir.path().join("swapped.bin").exists());
    assert!(
        staged2.exists(),
        "identity-checked cleanup must never delete a foreign substituted inode"
    );
}

#[cfg(unix)]
#[test]
fn concurrent_root_replacement_fails_closed_on_receipt_and_confines_cancel_drop_and_read() {
    use std::os::unix::fs::symlink;

    let base = tempfile::tempdir().unwrap();
    let payload = vec![0x5Au8; MEDIA_SPILL_THRESHOLD_BYTES as usize + 2048];

    // 1. Root swapped with symlink to `outside`: publication aborts BEFORE `renameat`, leaving
    //    both `outside` AND the pre-existing `v1` cache entry inside `moved_a` completely intact!
    let root_a = base.path().join("root_a");
    let moved_a = base.path().join("moved_a");
    let outside_a = base.path().join("outside_a");
    std::fs::create_dir_all(root_a.join("nested")).unwrap();
    std::fs::write(root_a.join("nested/out.bin"), b"previous-v1-cache-entry").unwrap();
    std::fs::create_dir_all(outside_a.join("nested")).unwrap();
    std::fs::write(outside_a.join("nested/out.bin"), b"unrelated-outside-file").unwrap();

    let cfg = default_media_spill_sink_config(
        "tx-race-pub".into(),
        root_a.display().to_string(),
        "nested/out.bin".into(),
    );
    let sink = MediaSpillSink::new(cfg, None).unwrap();
    sink.write_chunk(payload.clone()).unwrap();
    std::fs::rename(&root_a, &moved_a).unwrap();
    symlink(&outside_a, &root_a).unwrap();

    let err = sink.finalize().unwrap_err();
    assert!(matches!(err, MediaSpillError::PathEscape { .. }), "{err:?}");
    assert_eq!(sink.state(), MediaSpillState::Failed);
    assert_eq!(
        std::fs::read(outside_a.join("nested/out.bin")).unwrap(),
        b"unrelated-outside-file",
        "outside target must remain completely untouched"
    );
    assert_eq!(
        std::fs::read(moved_a.join("nested/out.bin")).unwrap(),
        b"previous-v1-cache-entry",
        "failed replacement must preserve the previous cache entry intact"
    );
    assert!(!has_staged_files(&moved_a));

    // 2. Cancel & drop after cache_root swap clean up only inside the original pinned staging dir.
    let root_b = base.path().join("root_b");
    let moved_b = base.path().join("moved_b");
    let outside_b = base.path().join("outside_b");
    std::fs::create_dir_all(&root_b).unwrap();
    std::fs::create_dir_all(&outside_b).unwrap();

    let sink_c = MediaSpillSink::new(
        default_media_spill_sink_config(
            "tx-race-cancel".into(),
            root_b.display().to_string(),
            "c.bin".into(),
        ),
        None,
    )
    .unwrap();
    let sink_d = MediaSpillSink::new(
        default_media_spill_sink_config(
            "tx-race-drop".into(),
            root_b.display().to_string(),
            "d.bin".into(),
        ),
        None,
    )
    .unwrap();
    sink_c.write_chunk(payload.clone()).unwrap();
    sink_d.write_chunk(payload.clone()).unwrap();

    std::fs::rename(&root_b, &moved_b).unwrap();
    symlink(&outside_b, &root_b).unwrap();

    assert!(sink_c.cancel());
    drop(sink_d);
    assert!(!has_staged_files(&moved_b));
    assert!(!outside_b.join("c.bin").exists());

    // 3. Read source remains pinned to the original file even after root swap.
    let read_root = base.path().join("read_root");
    let read_moved = base.path().join("read_moved");
    std::fs::create_dir_all(read_root.join("nested")).unwrap();
    std::fs::write(read_root.join("nested/in.bin"), &payload).unwrap();

    let src = MediaSpillSource::open(
        default_media_spill_source_config(
            "tx-race-read".into(),
            read_root.display().to_string(),
            "nested/in.bin".into(),
        ),
        None,
    )
    .unwrap();
    std::fs::rename(&read_root, &read_moved).unwrap();
    symlink(&outside_a, &read_root).unwrap();

    let mut read_back = Vec::new();
    loop {
        let ch = src.read_next_chunk(32 * 1024).unwrap();
        if ch.eof {
            break;
        }
        read_back.extend_from_slice(&ch.data);
    }
    assert_eq!(read_back, payload);
}

#[cfg(unix)]
#[test]
fn post_rename_failure_restores_previous_cache_entry_atomically() {
    use std::os::unix::fs::{MetadataExt, symlink};

    let base = tempfile::tempdir().unwrap();
    let payload_v2 = vec![0x99u8; MEDIA_SPILL_THRESHOLD_BYTES as usize + 2048];

    // Case 1: Root replaced RIGHT AFTER `renameat` (during post-rename verification).
    // The transactional backup hardlink must atomically restore the exact v1 file & inode!
    let root = base.path().join("tx_root");
    let moved = base.path().join("tx_moved");
    let outside = base.path().join("tx_outside");
    std::fs::create_dir_all(root.join("nested")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let v1_path = root.join("nested/entry.bin");
    std::fs::write(&v1_path, b"v1-original-bytes").unwrap();
    let v1_ino = std::fs::metadata(&v1_path).unwrap().ino();

    let sink = MediaSpillSink::new(
        default_media_spill_sink_config(
            "tx-post-rename-move".into(),
            root.display().to_string(),
            "nested/entry.bin".into(),
        ),
        None,
    )
    .unwrap();
    sink.write_chunk(payload_v2.clone()).unwrap();

    let mut move_hook = || -> Result<(), MediaSpillError> {
        std::fs::rename(&root, &moved).map_err(|e| MediaSpillError::Io {
            reason: e.to_string(),
        })?;
        symlink(&outside, &root).map_err(|e| MediaSpillError::Io {
            reason: e.to_string(),
        })?;
        Ok(())
    };
    let err = sink
        .finalize_with_post_rename_hook(&mut move_hook)
        .unwrap_err();
    assert!(matches!(err, MediaSpillError::PathEscape { .. }), "{err:?}");
    assert_eq!(sink.state(), MediaSpillState::Failed);
    let restored = moved.join("nested/entry.bin");
    assert_eq!(std::fs::read(&restored).unwrap(), b"v1-original-bytes");
    assert_eq!(
        std::fs::metadata(&restored).unwrap().ino(),
        v1_ino,
        "rollback must restore exact original v1 inode"
    );
    assert!(!has_staged_files(&moved));

    // Case 2: Post-rename fault (e.g. reopen / I/O error) restores exact v1 entry & cleans backup.
    let root2 = base.path().join("tx_root2");
    std::fs::create_dir_all(root2.join("nested")).unwrap();
    let v1_path2 = root2.join("nested/entry.bin");
    std::fs::write(&v1_path2, b"v1-reopen-guard").unwrap();
    let v1_ino2 = std::fs::metadata(&v1_path2).unwrap().ino();

    let sink2 = MediaSpillSink::new(
        default_media_spill_sink_config(
            "tx-post-rename-io".into(),
            root2.display().to_string(),
            "nested/entry.bin".into(),
        ),
        None,
    )
    .unwrap();
    sink2.write_chunk(payload_v2).unwrap();

    let mut io_hook = || -> Result<(), MediaSpillError> {
        Err(MediaSpillError::Io {
            reason: "simulated post-rename reopen failure".into(),
        })
    };
    let err2 = sink2
        .finalize_with_post_rename_hook(&mut io_hook)
        .unwrap_err();
    assert!(matches!(err2, MediaSpillError::Io { .. }), "{err2:?}");
    assert_eq!(sink2.state(), MediaSpillState::Failed);
    assert_eq!(std::fs::read(&v1_path2).unwrap(), b"v1-reopen-guard");
    assert_eq!(std::fs::metadata(&v1_path2).unwrap().ino(), v1_ino2);
    assert!(!has_staged_files(&root2));
}

#[cfg(unix)]
#[test]
fn fifo_special_files_are_rejected_without_blocking() {
    let dir = tempfile::tempdir().unwrap();
    let fifo_path = dir.path().join("pipe.fifo");
    let cpath = std::ffi::CString::new(fifo_path.to_str().unwrap()).unwrap();
    // SAFETY: `mkfifo` creates a FIFO inside our disposable tempdir.
    let rc = unsafe { libc::mkfifo(cpath.as_ptr(), 0o600) };
    assert_eq!(rc, 0, "mkfifo failed");

    let sink_err = MediaSpillSink::new(
        default_media_spill_sink_config(
            "tx-fifo-sink".into(),
            dir.path().display().to_string(),
            "pipe.fifo".into(),
        ),
        None,
    )
    .err()
    .expect("sink must reject FIFO");
    assert!(matches!(sink_err, MediaSpillError::InvalidPath { .. }));

    let src_err = MediaSpillSource::open(
        default_media_spill_source_config(
            "tx-fifo-src".into(),
            dir.path().display().to_string(),
            "pipe.fifo".into(),
        ),
        None,
    )
    .err()
    .expect("source must reject FIFO");
    assert!(matches!(src_err, MediaSpillError::InvalidPath { .. }));
}

#[cfg(unix)]
#[test]
fn traversal_only_0111_ancestor_permits_pinned_spill_and_source_reads() {
    use std::os::unix::fs::PermissionsExt;

    let base = tempfile::tempdir().unwrap();
    let ancestor = base.path().join("traverse_only");
    let cache_root = ancestor.join("app_cache");
    std::fs::create_dir_all(&cache_root).unwrap();
    // Simulate Android `/data/user/0` or iOS sandbox ancestors with execute-only (`0o111`) mode.
    std::fs::set_permissions(&ancestor, std::fs::Permissions::from_mode(0o111)).unwrap();

    let payload = vec![0x2Cu8; MEDIA_SPILL_THRESHOLD_BYTES as usize + 1024];
    let sink_res = MediaSpillSink::new(
        default_media_spill_sink_config(
            "tx-traverse".into(),
            cache_root.display().to_string(),
            "media/item.bin".into(),
        ),
        None,
    );
    let write_and_read = sink_res.and_then(|sink| {
        sink.write_chunk(payload.clone())?;
        let receipt = sink.finalize()?;
        let src = MediaSpillSource::open(
            default_media_spill_source_config(
                "tx-traverse-read".into(),
                cache_root.display().to_string(),
                "media/item.bin".into(),
            ),
            None,
        )?;
        let mut out = Vec::new();
        loop {
            let chunk = src.read_next_chunk(32 * 1024)?;
            if chunk.eof {
                break;
            }
            out.extend_from_slice(&chunk.data);
        }
        Ok((receipt, out))
    });

    // Restore permissions before assertions so tempdir cleanup always succeeds.
    let _ = std::fs::set_permissions(&ancestor, std::fs::Permissions::from_mode(0o700));
    let (receipt, read_back) = write_and_read.expect("0o111 ancestor must succeed");
    assert!(receipt.spilled_to_disk);
    assert_eq!(read_back, payload);
}
