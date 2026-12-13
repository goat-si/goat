use super::*;

#[test]
fn dedup_requires_commit_after_delivery_and_detects_unchanged_and_changed_content() {
    let mut tracker = ThreadFileReadTracker::default();
    let body_v1 = b"fn main() { println!(\"v1\"); }\n";

    // Uncommitted check must NOT mark the file as already read (e.g., aborted turn).
    let first = tracker.check(1, "src/main.rs", body_v1);
    let hash_v1 = match first {
        FileMentionDedupDecision::Read {
            content_hash,
            context_generation,
            ..
        } => {
            assert_eq!(context_generation, 1);
            assert_eq!(content_hash.len(), 64);
            content_hash
        }
        other => panic!("expected Read, got {other:?}"),
    };
    assert!(matches!(
        tracker.check(1, "src/main.rs", body_v1),
        FileMentionDedupDecision::Read { .. }
    ));

    // After delivery commit, repeated unchanged mention returns AlreadyRead.
    tracker.commit_delivered(1, "src/main.rs", &hash_v1);
    match tracker.check(1, "src/main.rs", body_v1) {
        FileMentionDedupDecision::AlreadyRead {
            path,
            content_hash,
            marker,
        } => {
            assert_eq!(path, "src/main.rs");
            assert_eq!(content_hash, hash_v1);
            assert!(marker.contains("<already_read_file "));
            assert!(marker.contains(&hash_v1));
        }
        other => panic!("expected AlreadyRead, got {other:?}"),
    }

    // Content change forces a fresh Read.
    let body_v2 = b"fn main() { println!(\"v2\"); }\n";
    assert!(matches!(
        tracker.check(1, "src/main.rs", body_v2),
        FileMentionDedupDecision::Read { .. }
    ));
}

#[test]
fn context_generation_invalidation_and_out_of_order_commits() {
    let mut tracker = ThreadFileReadTracker::default();
    let body = b"content";
    let hash = content_sha256_hex(body);

    tracker.commit_delivered(1, "a.rs", &hash);
    assert!(matches!(
        tracker.check(1, "a.rs", body),
        FileMentionDedupDecision::AlreadyRead { .. }
    ));

    // Compaction / rollback / engine switch bumps generation -> forces re-read.
    assert!(matches!(
        tracker.check(2, "a.rs", body),
        FileMentionDedupDecision::Read {
            context_generation: 2,
            ..
        }
    ));

    // Committing generation 2 clears gen 1; stale commit for gen 1 is ignored.
    tracker.commit_delivered(2, "b.rs", &hash);
    assert_eq!(tracker.current_generation(), 2);
    assert!(matches!(
        tracker.check(2, "a.rs", body),
        FileMentionDedupDecision::Read { .. }
    ));
    tracker.commit_delivered(1, "a.rs", &hash);
    assert!(matches!(
        tracker.check(2, "a.rs", body),
        FileMentionDedupDecision::Read { .. }
    ));
}

#[test]
fn escapes_xml_attributes_and_isolates_threads_with_lru_eviction() {
    let marker = format_already_read_file_marker("a\"b<c>&d.rs", "0123");
    assert!(marker.contains("&quot;"));
    assert!(marker.contains("&lt;"));
    assert!(marker.contains("&gt;"));
    assert!(marker.contains("&amp;"));

    let mut reg = ThreadFileReadRegistry::new(2, 2);
    let body = b"hello";
    let hash = content_sha256_hex(body);
    reg.commit_delivered("t1", 1, "f1", &hash);
    // Thread isolation: t2 has NOT read f1.
    assert!(matches!(
        reg.check("t2", 1, "f1", body),
        FileMentionDedupDecision::Read { .. }
    ));
    assert!(matches!(
        reg.check("t1", 1, "f1", body),
        FileMentionDedupDecision::AlreadyRead { .. }
    ));

    // Bounded LRU thread eviction (max_threads = 2).
    reg.commit_delivered("t2", 1, "f1", &hash);
    reg.commit_delivered("t3", 1, "f1", &hash);
    assert_eq!(reg.thread_count(), 2);
    assert!(matches!(
        reg.check("t1", 1, "f1", body),
        FileMentionDedupDecision::Read { .. }
    ));

    assert!(reg.remove_thread("t2"));
    assert_eq!(reg.thread_count(), 1);
}

#[cfg(unix)]
#[test]
fn canonicalizes_in_root_paths_and_symlinks_while_rejecting_escapes() {
    use std::fs;
    use std::os::unix::fs::symlink;

    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path().join("ws");
    let outside = tmp.path().join("outside");
    fs::create_dir_all(ws.join("src")).unwrap();
    fs::create_dir_all(&outside).unwrap();
    let real = ws.join("src/lib.rs");
    let body = b"pub fn hi() {}\n";
    fs::write(&real, body).unwrap();
    symlink("src/lib.rs", ws.join("alias.rs")).unwrap();
    fs::write(outside.join("secret.txt"), b"SECRET").unwrap();
    symlink(outside.join("secret.txt"), ws.join("escape.txt")).unwrap();

    let mut tracker = ThreadFileReadTracker::default();
    let first = tracker
        .check_in_workspace(1, &ws, Path::new("./src/lib.rs"), body)
        .unwrap();
    let hash = match first {
        FileMentionDedupDecision::Read { content_hash, .. } => content_hash,
        other => panic!("expected Read, got {other:?}"),
    };
    assert!(tracker.commit_delivered_in_workspace(1, &ws, Path::new("src/lib.rs"), &hash));

    // In-root symlink to the same file deduplicates to AlreadyRead!
    assert!(matches!(
        tracker.check_in_workspace(1, &ws, Path::new("alias.rs"), body),
        Some(FileMentionDedupDecision::AlreadyRead { .. })
    ));

    // Escaping symlink is rejected fail-closed.
    assert_eq!(
        tracker.check_in_workspace(1, &ws, Path::new("escape.txt"), b"SECRET"),
        None
    );
    assert!(!tracker.commit_delivered_in_workspace(1, &ws, Path::new("escape.txt"), &hash));
}
