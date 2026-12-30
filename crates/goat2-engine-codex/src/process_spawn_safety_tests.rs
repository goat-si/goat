//! Starting, resolving, lowering and ending a real child (process.rs).

use super::*;
use std::os::unix::fs::PermissionsExt;

/// Linux refuses to run a file someone holds open for writing. The refusal comes only after the
/// retries of spawn_retrying_text_busy, whose last pause is 5 ms.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_busy_program_is_tried_again_before_it_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let program = dir.path().join("agent");
    let writer = std::fs::File::create(&program).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let started = std::time::Instant::now();
    let error = ChildProcess::spawn(&Launch::new(&program)).err().unwrap();
    assert_eq!(error.raw_os_error(), Some(libc::ETXTBSY));
    assert!(started.elapsed() >= Duration::from_millis(5));
    drop(writer);
}

#[test]
fn resolve_relative_cwd_and_program() {
    let cwd = PathBuf::from(format!(
        "../../target/resolve-relative-codex-{}",
        std::process::id()
    ));
    let root = std::env::current_dir().unwrap().join(&cwd);
    std::fs::create_dir_all(root.join("bin")).unwrap();
    let agent = root.join("bin/agent");
    std::fs::write(&agent, b"#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
    let searched = resolve_program(Path::new("agent"), Some("bin".as_ref()), Some(&cwd));
    let explicit = resolve_program(Path::new("./bin/agent"), None, Some(&cwd));
    std::fs::remove_dir_all(&root).unwrap();
    assert_eq!(searched.unwrap(), agent);
    assert_eq!(explicit.unwrap(), root.join("./bin/agent"));
}

#[test]
fn resolve_denied_search_directory() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .join(format!("resolve-permission-codex-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("agent"), b"#!/bin/sh\n").unwrap();
    std::fs::set_permissions(root.join("agent"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o000)).unwrap();
    let result = resolve_program(Path::new("agent"), Some(root.as_os_str()), None);
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::remove_dir_all(&root).unwrap();
    // SAFETY: geteuid has no arguments and no side effects.
    if unsafe { libc::geteuid() } != 0 {
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }
}

#[test]
fn resolve_search_skips_denied_and_reports_missing() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .join(format!("resolve-codex-{}", std::process::id()));
    let first = root.join("a");
    let second = root.join("b");
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&second).unwrap();
    let blocked = first.join("agent");
    let runs = second.join("agent");
    std::fs::write(&blocked, b"blocked").unwrap();
    std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o644)).unwrap();
    std::fs::write(&runs, b"#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&runs, std::fs::Permissions::from_mode(0o755)).unwrap();
    let denied = std::env::join_paths([&first]).unwrap();
    assert_eq!(
        resolve_program(Path::new("agent"), Some(&denied), None)
            .unwrap_err()
            .kind(),
        io::ErrorKind::PermissionDenied
    );
    let both = std::env::join_paths([&first, &second]).unwrap();
    assert_eq!(
        resolve_program(Path::new("agent"), Some(&both), None).unwrap(),
        runs
    );
    assert_eq!(
        resolve_program(Path::new("missing"), Some(&both), None)
            .unwrap_err()
            .kind(),
        io::ErrorKind::NotFound
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn the_agent_runs_at_the_lowered_priority() {
    let launch = Launch::new("/bin/sh").arg("-c").arg("exec sleep 30");
    let mut child = ChildProcess::spawn(&launch).unwrap();
    // SAFETY: reading this thread's own priority.
    let own = unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) };
    let expected = (own + launch.nice).min(19);
    // SAFETY: reading the priority of our own child.
    let got = unsafe { libc::getpriority(libc::PRIO_PROCESS, child.pid() as libc::id_t) };
    child.terminate_group().await;
    assert_eq!(got, expected);
}

#[tokio::test]
async fn wait_and_shutdown_mark_group_gone_after_reap() {
    let launch = Launch::new("/bin/sh").arg("-c").arg("exit 0");
    let mut child_wait = ChildProcess::spawn(&launch).unwrap();
    let status = child_wait.wait().await;
    assert!(status.is_some_and(|s| s.success()));
    assert!(
        child_wait.group_gone,
        "wait() must mark group_gone once leader is reaped and group is empty"
    );

    let mut child_shutdown = ChildProcess::spawn(&launch).unwrap();
    let summary = child_shutdown.shutdown().await;
    assert!(summary.status.is_some_and(|s| s.success()));
    assert!(
        child_shutdown.group_gone,
        "shutdown() must mark group_gone once leader is reaped and group is empty"
    );
}
