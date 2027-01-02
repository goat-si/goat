use std::collections::BTreeSet;
use std::fs;
use std::io::{Cursor, Read};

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
fn streaming_put_get_verify_copy_delete_and_gc() {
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

    let mut opened = store.open_verified("goat-canvas", &expected_sha).unwrap();
    let mut streamed = Vec::new();
    opened.read_to_end(&mut streamed).unwrap();
    assert_eq!(streamed, payload);

    let mut copied = Vec::new();
    let n = store
        .copy_verified("goat-canvas", &second_meta.sha256, &mut copied)
        .unwrap();
    assert_eq!(n, second.len() as u64);
    assert_eq!(copied, second);

    // Apps are isolated: another app cannot read goat-canvas's blob.
    assert!(matches!(
        store.get("other-app", &expected_sha),
        Err(AppAssetError::NotFound)
    ));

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
fn enforces_per_app_quota_and_idempotent_dedup_at_limit() {
    let (_dir, store) = open_store(100);
    let a = [b'a'; 60];
    let b = [b'b'; 40];
    let c = [b'c'; 1];

    let meta_a = store.put("app-one", &a[..]).unwrap();
    store.put("app-one", &b[..]).unwrap();
    assert_eq!(store.usage("app-one").unwrap().total_bytes, 100);

    // New blob over quota is rejected and leaves no temp file.
    assert!(matches!(
        store.put("app-one", &c[..]),
        Err(AppAssetError::QuotaExceeded {
            used_bytes: 100,
            quota_bytes: 100,
            ..
        })
    ));

    // Re-putting an existing blob at 100% quota succeeds idempotently.
    let again = store.put("app-one", &a[..]).unwrap();
    assert!(again.deduplicated);
    assert_eq!(again.sha256, meta_a.sha256);

    // A single stream exceeding total quota fails immediately without committing.
    let huge = [b'x'; 200];
    assert!(matches!(
        store.put("app-two", &huge[..]),
        Err(AppAssetError::QuotaExceeded { .. })
    ));
    assert_eq!(store.usage("app-two").unwrap().total_bytes, 0);

    // Quota is per-app: app-two still has its own 100-byte budget.
    store.put("app-two", &a[..]).unwrap();
    assert_eq!(store.usage("app-two").unwrap().total_bytes, 60);
}

#[test]
fn detects_corrupt_hash_and_refuses_invalid_inputs_and_low_disk() {
    let (dir, store) = open_store(1024);
    let meta = store.put("my-app", &b"authentic-bytes"[..]).unwrap();
    let blob_path = dir
        .path()
        .join(ASSETS_DIR)
        .join("app-my-app/sha256")
        .join(&meta.sha256[0..2])
        .join(&meta.sha256[2..4])
        .join(format!("{}.blob", meta.sha256));
    fs::write(&blob_path, b"tampered!!bytes").unwrap();

    assert!(matches!(
        store.get("my-app", &meta.sha256),
        Err(AppAssetError::Corrupt { .. })
    ));
    assert!(matches!(
        store.verify("my-app", &meta.sha256),
        Err(AppAssetError::Corrupt { .. })
    ));
    assert!(matches!(
        store.open_verified("my-app", &meta.sha256),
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

    // Free-space floor fails closed when above available volume space.
    let strict = AppAssetStore::open(
        dir.path().join("strict-assets"),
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

    reopened.remove_app("sweep-app").unwrap();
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

    // 1. Symlinked app directory.
    symlink(&outside, dir.path().join(ASSETS_DIR).join("app-linked")).unwrap();
    assert!(matches!(
        store.put("linked", &b"data"[..]),
        Err(AppAssetError::SymlinkRefused)
    ));
    assert!(matches!(
        store.remove_app("linked"),
        Err(AppAssetError::SymlinkRefused)
    ));

    // 2. Symlinked blob file inside a legitimate app.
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
        store.delete("real-app", &meta.sha256),
        Err(AppAssetError::SymlinkRefused)
    ));
    assert!(matches!(
        store.gc("real-app", &BTreeSet::new()),
        Err(AppAssetError::SymlinkRefused)
    ));
    assert_eq!(fs::read(&secret).unwrap(), b"do-not-read");

    // 3. Symlinked store root itself.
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
}
