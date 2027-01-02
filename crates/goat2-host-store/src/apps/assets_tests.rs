use std::collections::BTreeSet;
use std::fs;
use std::io::{self, Cursor, Read};
use std::sync::{Arc, Barrier};
use std::thread;

use goat2_host_kit::primitives::sha256_hex;

use super::*;

fn open_store(quota_bytes: u64) -> (tempfile::TempDir, AppAssetStore) {
    let dir = tempfile::tempdir().unwrap();
    let limits = AppAssetLimits {
        quota_bytes,
        min_free_disk_bytes: 0,
    };
    let store = AppAssetStore::open(dir.path().join(ASSETS_DIR), limits).unwrap();
    (dir, store)
}

#[test]
fn streaming_put_get_open_for_app_copy_delete_and_gc() {
    let (dir, store) = open_store(DEFAULT_APP_ASSET_QUOTA_BYTES);
    assert_eq!(store.limits().quota_bytes, 2 * 1024 * 1024 * 1024);

    // Payload larger than the 256 KiB KV value cap streams cleanly.
    let payload: Vec<u8> = (0..(320 * 1024)).map(|i| (i % 251) as u8).collect();
    let expected_sha = sha256_hex(&payload);

    let meta = store.put("goat-canvas", Cursor::new(&payload)).unwrap();
    assert_eq!(meta.sha256, expected_sha);
    assert_eq!(meta.size_bytes, payload.len() as u64);
    assert!(!meta.deduplicated);

    // Re-putting identical bytes deduplicates without growing usage.
    let dup = store.put("goat-canvas", &payload[..]).unwrap();
    assert!(dup.deduplicated);
    assert_eq!(dup.sha256, expected_sha);

    let second = b"font-or-image-blob".to_vec();
    let second_meta = store.put("goat-canvas", &second[..]).unwrap();

    assert_eq!(store.get("goat-canvas", &expected_sha).unwrap(), payload);
    assert_eq!(
        store
            .verify("goat-canvas", &expected_sha)
            .unwrap()
            .size_bytes,
        payload.len() as u64
    );

    // App-scoped read helper streams verified bytes and isolates cross-app/unknown hashes.
    let mut handle = store
        .open_asset_for_app("goat-canvas", &expected_sha)
        .unwrap();
    assert_eq!(handle.sha256(), expected_sha);
    assert_eq!(handle.size_bytes(), payload.len() as u64);
    let mut streamed = Vec::new();
    handle.read_to_end(&mut streamed).unwrap();
    assert_eq!(streamed, payload);

    assert!(matches!(
        store.open_asset_for_app("other-app", &expected_sha),
        Err(AppAssetError::NotFound)
    ));
    assert!(matches!(
        store.open_asset_for_app("goat-canvas", &"0".repeat(64)),
        Err(AppAssetError::NotFound)
    ));

    let mut copied = Vec::new();
    let n = store
        .copy_verified("goat-canvas", &second_meta.sha256, &mut copied)
        .unwrap();
    assert_eq!(n, second.len() as u64);
    assert_eq!(copied, second);

    let usage = store.usage("goat-canvas").unwrap();
    assert_eq!(usage.blob_count, 2);
    assert_eq!(usage.total_bytes, (payload.len() + second.len()) as u64);
    assert_eq!(store.list("goat-canvas").unwrap().len(), 2);

    // GC keeps retained hashes and removes unreferenced ones.
    let keep = BTreeSet::from([expected_sha.clone()]);
    let report = store.gc("goat-canvas", &keep).unwrap();
    assert_eq!(report.removed_blobs, 1);
    assert_eq!(report.freed_bytes, second.len() as u64);
    assert_eq!(report.retained_blobs, 1);
    assert!(matches!(
        store.get("goat-canvas", &second_meta.sha256),
        Err(AppAssetError::NotFound)
    ));

    // Explicit delete returns true once, then false.
    assert!(store.delete("goat-canvas", &expected_sha).unwrap());
    assert!(!store.delete("goat-canvas", &expected_sha).unwrap());
    assert_eq!(store.usage("goat-canvas").unwrap().total_bytes, 0);

    // No temp files leaked.
    let tmp_dir = dir.path().join(ASSETS_DIR).join("app-goat-canvas/tmp");
    assert_eq!(fs::read_dir(tmp_dir).unwrap().count(), 0);
}

#[test]
fn enforces_per_app_quota_across_independent_handles_and_live_sweeps() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join(ASSETS_DIR);
    let limits = AppAssetLimits {
        quota_bytes: 100,
        min_free_disk_bytes: 0,
    };
    let h1 = AppAssetStore::open(&root, limits.clone()).unwrap();
    let h2 = AppAssetStore::open(&root, limits).unwrap();

    // Two independent handles racing distinct 60-byte puts under a 100-byte quota: only one wins.
    let gate = Arc::new(Barrier::new(2));
    let (s1, g1) = (h1.clone(), Arc::clone(&gate));
    let t1 = thread::spawn(move || {
        g1.wait();
        s1.put("race-app", &[b'a'; 60][..])
    });
    let (s2, g2) = (h2.clone(), Arc::clone(&gate));
    let t2 = thread::spawn(move || {
        g2.wait();
        s2.put("race-app", &[b'b'; 60][..])
    });
    let r1 = t1.join().unwrap();
    let r2 = t2.join().unwrap();
    assert_eq!(usize::from(r1.is_ok()) + usize::from(r2.is_ok()), 1);
    assert!(matches!(
        (&r1, &r2),
        (Ok(_), Err(AppAssetError::QuotaExceeded { .. }))
            | (Err(AppAssetError::QuotaExceeded { .. }), Ok(_))
    ));
    assert_eq!(h1.usage("race-app").unwrap().total_bytes, 60);

    // Re-putting the surviving blob at 100% quota succeeds idempotently.
    h1.put("race-app", &[b'c'; 40][..]).unwrap();
    assert_eq!(h1.usage("race-app").unwrap().total_bytes, 100);
    let dup = h2.put("race-app", &[b'c'; 40][..]).unwrap();
    assert!(dup.deduplicated);

    // A concurrent sweep_tmp on a second handle never removes a live in-flight put temp file.
    struct BarrierReader {
        started: Arc<Barrier>,
        done: bool,
    }
    impl Read for BarrierReader {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.done {
                return Ok(0);
            }
            self.started.wait();
            self.done = true;
            buf[..5].copy_from_slice(b"alive");
            Ok(5)
        }
    }
    let started = Arc::new(Barrier::new(2));
    let s_put = h1.clone();
    let b_put = Arc::clone(&started);
    let putter = thread::spawn(move || {
        s_put.put(
            "live-app",
            BarrierReader {
                started: b_put,
                done: false,
            },
        )
    });
    started.wait();
    assert_eq!(h2.sweep_tmp().unwrap(), 0);
    let meta = putter.join().unwrap().unwrap();
    assert_eq!(h2.get("live-app", &meta.sha256).unwrap(), b"alive");
}

#[test]
fn detects_corrupt_hash_isolates_snapshot_and_refuses_invalid_inputs() {
    let (dir, store) = open_store(1024);
    let meta = store.put("my-app", &b"authentic-bytes"[..]).unwrap();
    let blob_path = dir
        .path()
        .join(ASSETS_DIR)
        .join("app-my-app/sha256")
        .join(&meta.sha256[0..2])
        .join(&meta.sha256[2..4])
        .join(format!("{}.blob", meta.sha256));

    // Snapshot opened before on-disk tampering stays intact and unaffected.
    let mut snap = store.open_asset_for_app("my-app", &meta.sha256).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&blob_path, fs::Permissions::from_mode(0o600)).unwrap();
    }
    fs::write(&blob_path, b"tampered!!bytes").unwrap();
    let mut snap_bytes = Vec::new();
    snap.read_to_end(&mut snap_bytes).unwrap();
    assert_eq!(snap_bytes, b"authentic-bytes");

    assert!(matches!(
        store.get("my-app", &meta.sha256),
        Err(AppAssetError::Corrupt { .. })
    ));
    assert!(matches!(
        store.verify("my-app", &meta.sha256),
        Err(AppAssetError::Corrupt { .. })
    ));
    assert!(matches!(
        store.open_asset_for_app("my-app", &meta.sha256),
        Err(AppAssetError::Corrupt { .. })
    ));
    let mut sink = Vec::new();
    assert!(matches!(
        store.copy_verified("my-app", &meta.sha256, &mut sink),
        Err(AppAssetError::Corrupt { .. })
    ));
    assert!(
        sink.is_empty(),
        "corrupt bytes must never be written to sink"
    );

    // Re-putting authentic bytes heals the corrupt blob in place.
    let healed = store.put("my-app", &b"authentic-bytes"[..]).unwrap();
    assert!(!healed.deduplicated);
    assert_eq!(
        store.get("my-app", &meta.sha256).unwrap(),
        b"authentic-bytes"
    );

    for bad_id in ["", "../escape", "Upper", "a/b", "a.b", &"a".repeat(65)] {
        assert!(matches!(
            store.put(bad_id, &b"x"[..]),
            Err(AppAssetError::Invalid(_))
        ));
    }
    for bad_sha in ["", "not-a-hash", &"A".repeat(64), &"a".repeat(63)] {
        assert!(matches!(
            store.get("my-app", bad_sha),
            Err(AppAssetError::Invalid(_))
        ));
    }

    // Free-space floor fails closed on both put and snapshot open when above available volume space.
    let strict_root = dir.path().join("strict-assets");
    let open_loose = AppAssetStore::open(
        &strict_root,
        AppAssetLimits {
            quota_bytes: 1024,
            min_free_disk_bytes: 0,
        },
    )
    .unwrap();
    let seeded = open_loose.put("my-app", &b"seeded"[..]).unwrap();
    let strict = AppAssetStore::open(
        &strict_root,
        AppAssetLimits {
            quota_bytes: 1024,
            min_free_disk_bytes: u64::MAX,
        },
    )
    .unwrap();
    assert!(matches!(
        strict.put("my-app", &b"x"[..]),
        Err(AppAssetError::DiskSpaceLow)
    ));
    assert!(matches!(
        strict.open_asset_for_app("my-app", &seeded.sha256),
        Err(AppAssetError::DiskSpaceLow)
    ));
}

#[test]
fn startup_sweeps_orphan_tmp_files_and_remove_app_clears_all() {
    let (dir, store) = open_store(1024);
    let meta = store.put("sweep-app", &b"hello"[..]).unwrap();
    let stale = dir
        .path()
        .join(ASSETS_DIR)
        .join("app-sweep-app/tmp/orphan.tmp");
    fs::write(&stale, b"partial").unwrap();

    drop(store);
    let reopened = AppAssetStore::open(
        dir.path().join(ASSETS_DIR),
        AppAssetLimits {
            quota_bytes: 1024,
            min_free_disk_bytes: 0,
        },
    )
    .unwrap();
    assert!(!stale.exists());
    assert_eq!(reopened.get("sweep-app", &meta.sha256).unwrap(), b"hello");

    // Live open snapshot stays isolated across gc, sweep_tmp, and remove_app.
    let mut live_snap = reopened
        .open_asset_for_app("sweep-app", &meta.sha256)
        .unwrap();
    assert_eq!(reopened.sweep_tmp().unwrap(), 0);
    reopened.remove_app("sweep-app").unwrap();
    let mut snap_out = Vec::new();
    live_snap.read_to_end(&mut snap_out).unwrap();
    assert_eq!(snap_out, b"hello");
    assert!(matches!(
        reopened.get("sweep-app", &meta.sha256),
        Err(AppAssetError::NotFound)
    ));
}

#[cfg(unix)]
#[test]
fn refuses_symlinks_at_root_app_dir_shard_and_blob_levels() {
    use std::os::unix::fs::symlink;

    let (dir, store) = open_store(1024);
    let outside = dir.path().join("outside");
    fs::create_dir_all(&outside).unwrap();
    let secret = outside.join("secret.txt");
    fs::write(&secret, b"do-not-read").unwrap();

    symlink(&outside, dir.path().join(ASSETS_DIR).join("app-linked")).unwrap();
    assert!(matches!(
        store.put("linked", &b"data"[..]),
        Err(AppAssetError::SymlinkRefused)
    ));
    assert!(matches!(
        store.remove_app("linked"),
        Err(AppAssetError::SymlinkRefused)
    ));

    let meta = store.put("real-app", &b"real"[..]).unwrap();
    let blob_path = dir
        .path()
        .join(ASSETS_DIR)
        .join("app-real-app/sha256")
        .join(&meta.sha256[0..2])
        .join(&meta.sha256[2..4])
        .join(format!("{}.blob", meta.sha256));
    fs::remove_file(&blob_path).unwrap();
    symlink(&secret, &blob_path).unwrap();

    assert!(matches!(
        store.get("real-app", &meta.sha256),
        Err(AppAssetError::SymlinkRefused)
    ));
    assert!(matches!(
        store.open_asset_for_app("real-app", &meta.sha256),
        Err(AppAssetError::SymlinkRefused)
    ));
    assert!(matches!(
        store.delete("real-app", &meta.sha256),
        Err(AppAssetError::SymlinkRefused)
    ));
    assert!(matches!(
        store.gc("real-app", &BTreeSet::new()),
        Err(AppAssetError::SymlinkRefused)
    ));
    assert_eq!(fs::read(&secret).unwrap(), b"do-not-read");

    let link_root = dir.path().join("linked-root");
    symlink(&outside, &link_root).unwrap();
    assert!(matches!(
        AppAssetStore::open(
            &link_root,
            AppAssetLimits {
                quota_bytes: 1024,
                min_free_disk_bytes: 0,
            },
        ),
        Err(AppAssetError::SymlinkRefused)
    ));

    // Cross-mount EXDEV fallback enforces destination headroom, stages in destination dir, and publishes.
    let src_dir = dir.path().join("exdev-src");
    let dst_dir = dir.path().join("exdev-dst");
    fs::create_dir_all(&src_dir).unwrap();
    fs::create_dir_all(&dst_dir).unwrap();
    let exdev_bytes = b"cross-mount-bytes";
    fs::write(src_dir.join("in.tmp"), exdev_bytes).unwrap();
    let src_held = HeldFolder::at(&src_dir).unwrap();
    let dst_held = HeldFolder::at(&dst_dir).unwrap();
    let strict_store = AppAssetStore::open(
        dir.path().join("exdev-strict"),
        AppAssetLimits {
            quota_bytes: 1024,
            min_free_disk_bytes: u64::MAX,
        },
    )
    .unwrap();
    assert!(matches!(
        fs_ops::stage_and_rename_in_dir(
            &dst_dir,
            &src_held,
            "in.tmp",
            &dst_held,
            "final.blob",
            exdev_bytes.len() as u64,
            |p, b| strict_store.reserve_space_on(p, b),
        ),
        Err(AppAssetError::DiskSpaceLow)
    ));
    assert_eq!(fs::read_dir(&dst_dir).unwrap().count(), 0);
    fs_ops::stage_and_rename_in_dir(
        &dst_dir,
        &src_held,
        "in.tmp",
        &dst_held,
        "final.blob",
        exdev_bytes.len() as u64,
        |p, b| store.reserve_space_on(p, b),
    )
    .unwrap();
    assert_eq!(fs::read(dst_dir.join("final.blob")).unwrap(), exdev_bytes);
    assert!(!src_dir.join("in.tmp").exists());
    assert_eq!(fs::read_dir(&dst_dir).unwrap().count(), 1);
    assert_eq!(*store.coord.reserved_bytes.lock().unwrap(), 0);
}
