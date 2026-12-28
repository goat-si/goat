//! Unit tests of artifact.pull / artifact.push (lane AT PR 4).

use std::io::Write;

use super::super::*;
use super::*;

#[test]
fn artifact_names_are_one_plain_component() {
    for good in ["build.log", "a b.tar.gz", "x"] {
        assert!(valid_artifact_name(good), "{good}");
    }
    for bad in [
        "",
        ".",
        "..",
        ".hidden",
        "a/b",
        "a\\b",
        "C:x",
        " lead",
        "tab\t",
        &"n".repeat(256),
    ] {
        assert!(!valid_artifact_name(bad), "{bad:?}");
    }
    assert_eq!(numbered("log.txt", 2), "log-2.txt");
    assert_eq!(numbered("archive.tar.gz", 3), "archive.tar-3.gz");
    assert_eq!(numbered("README", 2), "README-2");
}

#[test]
fn publishing_never_replaces_and_the_same_bytes_answer_the_file_there() {
    let dir = tempfile::tempdir().unwrap();
    let thread = ThreadId::new("thr_pub");
    let folder = Folder::artifacts(dir.path(), &thread).unwrap();
    let put = |part: &str, bytes: &[u8]| {
        let mut file = folder.create_new(part).unwrap();
        file.write_all(bytes).unwrap();
        let digest: String = Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        assert_eq!(
            handle_digest(&file, bytes.len() as u64).unwrap(),
            Some(digest.clone())
        );
        folder.publish(&file, part, "out.log", &digest).unwrap()
    };
    assert_eq!(put(".p1", b"one"), "out.log");
    assert_eq!(
        put(".p2", b"two"),
        "out-2.log",
        "another file under the name"
    );
    assert_eq!(put(".p3", b"one"), "out.log", "the same bytes");
    let names: Vec<String> = std::fs::read_dir(&folder.path)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        !names.iter().any(|n| n.starts_with(".p")),
        "parts removed: {names:?}"
    );
    assert_eq!(std::fs::read(folder.path.join("out.log")).unwrap(), b"one");
}

#[cfg(unix)]
#[test]
fn an_artifacts_folder_that_is_a_link_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    let own = dir.path().join("threads").join("thr_link");
    std::fs::create_dir_all(&own).unwrap();
    std::os::unix::fs::symlink(outside.path(), own.join("artifacts")).unwrap();
    assert!(Folder::artifacts(dir.path(), &ThreadId::new("thr_link")).is_err());
}

/// PR 4 review r1: a link at the thread's folder (or above) never leads a write elsewhere.
#[cfg(unix)]
#[test]
fn a_thread_folder_that_is_a_link_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("threads")).unwrap();
    std::os::unix::fs::symlink(outside.path(), dir.path().join("threads/thr_swapped")).unwrap();
    assert!(Folder::artifacts(dir.path(), &ThreadId::new("thr_swapped")).is_err());
    assert!(
        !outside.path().join("artifacts").exists(),
        "nothing made there"
    );
    let other = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(outside.path(), other.path().join("threads")).unwrap();
    assert!(Folder::artifacts(other.path(), &ThreadId::new("thr_any")).is_err());
    assert!(
        !outside.path().join("thr_any").exists(),
        "nothing made there"
    );
}

/// PR 4 review r1: the published entry is the file that was hashed; a part swapped for a link
/// (or another file) before publishing is refused and nothing is published.
#[cfg(unix)]
#[test]
fn a_part_swapped_before_publishing_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let folder = Folder::artifacts(dir.path(), &ThreadId::new("thr_swap")).unwrap();
    let mut file = folder.create_new(".part").unwrap();
    file.write_all(b"checked bytes").unwrap();
    let digest = handle_digest(&file, 13).unwrap().unwrap();
    let elsewhere = dir.path().join("secret.txt");
    std::fs::write(&elsewhere, b"other").unwrap();
    std::fs::remove_file(folder.path.join(".part")).unwrap();
    std::os::unix::fs::symlink(&elsewhere, folder.path.join(".part")).unwrap();
    assert!(folder.publish(&file, ".part", "out.log", &digest).is_err());
    assert!(
        std::fs::symlink_metadata(folder.path.join("out.log")).is_err(),
        "nothing published"
    );
    // The refusal removed the swapped entry; another plain file under the part's name is
    // refused the same way.
    assert!(std::fs::symlink_metadata(folder.path.join(".part")).is_err());
    std::fs::write(folder.path.join(".part"), b"checked bytes").unwrap();
    assert!(folder.publish(&file, ".part", "out.log", &digest).is_err());
    assert!(std::fs::symlink_metadata(folder.path.join("out.log")).is_err());
}

/// PR 4 review r1: a keyed transfer is reserved with its arguments and the bytes it moves; a
/// retry with other arguments, or of a file that now holds other bytes, is refused.
#[tokio::test]
async fn a_transfer_key_is_reserved_with_its_arguments_and_bytes() {
    let (host, _dir) = crate::core::test_hosts::make_host().await;
    let caller = Caller {
        thread_id: ThreadId::new("thr_keys"),
        run_id: RunId::new("run-keys"),
        process_generation: 1,
        kind: ThreadKind::User,
    };
    let reason = |answer: SurfaceResult| match answer {
        SurfaceResult::Error { error } => error.reason,
        other => panic!("expected a refusal, got {other:?}"),
    };
    let sent = SentLaunch::check_in(&host, "push", &caller, Some("k"), "args-1".into())
        .unwrap()
        .unwrap();
    sent.reserve(&host).unwrap();
    sent.pin_digest(&host, &"a".repeat(64)).unwrap();
    // The first attempt failed after the reservation: the key keeps its arguments and bytes.
    drop(sent);
    let Err(other) = SentLaunch::check_in(&host, "push", &caller, Some("k"), "args-2".into())
    else {
        panic!("other arguments under the key");
    };
    assert_eq!(reason(other), "idempotency_mismatch");
    let again = SentLaunch::check_in(&host, "push", &caller, Some("k"), "args-1".into())
        .unwrap()
        .unwrap();
    again.pin_digest(&host, &"a".repeat(64)).unwrap();
    assert_eq!(
        reason(again.pin_digest(&host, &"b".repeat(64)).unwrap_err()),
        "idempotency_conflict"
    );
    // Pull keys are their own.
    assert!(SentLaunch::check_in(&host, "pull", &caller, Some("k"), "args-2".into()).is_ok());
}

#[test]
fn a_read_session_reads_its_pinned_handle_and_sessions_are_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("f.bin");
    std::fs::write(&path, b"original bytes").unwrap();
    let sessions = Sessions::default();
    let id = sessions
        .open_read("peer-a", std::fs::File::open(&path).unwrap(), 14)
        .unwrap();
    // The path now names other bytes of the same size: the session still reads the first.
    let swap = dir.path().join("swap.bin");
    std::fs::write(&swap, b"replaced bytes").unwrap();
    std::fs::rename(&swap, &path).unwrap();
    let (file, size) = sessions.read_handle("peer-a", &id).unwrap();
    assert_eq!(read_at(&file, 0, size as usize).unwrap(), b"original bytes");
    assert!(
        sessions.read_handle("peer-b", &id).is_none(),
        "another peer's session"
    );
    // Four per peer: a fifth waits; idle ones end.
    for _ in 0..3 {
        sessions
            .open_read("peer-a", std::fs::File::open(&path).unwrap(), 14)
            .unwrap();
    }
    assert!(
        sessions
            .open_read("peer-a", std::fs::File::open(&path).unwrap(), 14)
            .is_none()
    );
    assert!(
        sessions
            .open_read("peer-b", std::fs::File::open(&path).unwrap(), 14)
            .is_some()
    );
    sessions.age_for_tests(READ_IDLE + Duration::from_secs(1));
    assert!(
        sessions
            .open_read("peer-a", std::fs::File::open(&path).unwrap(), 14)
            .is_some()
    );
    assert_eq!(sessions.reads(), 1);
}

#[test]
fn an_ended_put_session_removes_its_part() {
    let dir = tempfile::tempdir().unwrap();
    let thread = ThreadId::new("thr_put");
    let sessions = Sessions::default();
    let open = |n: usize| {
        let folder = Folder::artifacts(dir.path(), &thread).unwrap();
        let part = format!("{PUT_PART_PREFIX}{n}");
        let file = folder.create_new(&part).unwrap();
        sessions.open_put(
            "peer-a",
            PutSession {
                folder,
                part,
                file,
                name: "x.bin".into(),
                size: 1,
                sha256: "0".repeat(64),
                received: 0,
                published: false,
                receipt_key: format!("peer-a:thr_put:k{n}"),
            },
        )
    };
    let first = open(1).unwrap();
    open(2).unwrap();
    assert!(open(3).is_none(), "two per peer");
    let parts = || {
        std::fs::read_dir(dir.path().join("threads/thr_put/artifacts"))
            .unwrap()
            .count()
    };
    // The refused third session's part went with it.
    assert_eq!(parts(), 2);
    sessions.end_put(&first);
    assert_eq!(parts(), 1);
    sessions.age_for_tests(PUT_IDLE + Duration::from_secs(1));
    assert!(open(4).is_some(), "an idle session made room");
    assert_eq!(sessions.puts(), 1);
    assert_eq!(parts(), 1, "the idle session's part is removed");
}

/// PR 4 review r2: a digest pin that could not be written is taken back, so a retry pins again
/// (never a pin only in memory that a restart would lose).
#[cfg(unix)]
#[tokio::test]
async fn a_pin_that_cannot_be_written_is_taken_back() {
    use std::os::unix::fs::PermissionsExt;
    let (host, dir) = crate::core::test_hosts::make_host().await;
    let caller = Caller {
        thread_id: ThreadId::new("thr_pin"),
        run_id: RunId::new("run-pin"),
        process_generation: 1,
        kind: ThreadKind::User,
    };
    let sent = SentLaunch::check_in(&host, "pull", &caller, Some("k"), "args".into())
        .unwrap()
        .unwrap();
    sent.reserve(&host).unwrap();
    let state_dir = dir.path().join("remote-dispatch");
    std::fs::create_dir_all(&state_dir).unwrap();
    std::fs::set_permissions(&state_dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let refused = sent.pin_digest(&host, &"a".repeat(64));
    std::fs::set_permissions(&state_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(refused.is_err(), "the pin was not written");
    let pinned = host
        .inner
        .mesh
        .remote_dispatch()
        .state
        .lock()
        .unwrap()
        .persisted
        .launch_receipts
        .get("pull:thr_pin:k")
        .and_then(|r| r.attachments.clone());
    assert_eq!(pinned, None, "nothing pinned in memory either");
    sent.pin_digest(&host, &"b".repeat(64)).unwrap();
}
