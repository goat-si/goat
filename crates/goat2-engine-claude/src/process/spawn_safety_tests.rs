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
    let elapsed = started.elapsed();
    drop(writer);
    assert_eq!(error.raw_os_error(), Some(libc::ETXTBSY));
    assert!(elapsed >= Duration::from_millis(5));
}

/// A launch's Debug output shows variable names, never values, arguments or paths.
#[test]
fn launch_debug_never_prints_values() {
    let mut launch = Launch::new("/private/home/bin/agent").arg("--token=SECRET-ARG");
    launch.cwd = Some("/private/home/cwd".into());
    launch
        .env_set
        .push(("PROVIDER_API_KEY".into(), "SECRET-VALUE".into()));
    launch.detached_marker = Some("SECRET-MARKER".into());
    let shown = format!("{launch:?}");
    assert!(shown.contains("PROVIDER_API_KEY"), "{shown}");
    for secret in ["SECRET", "/private/home"] {
        assert!(!shown.contains(secret), "{shown}");
    }
}

#[test]
fn resolve_relative_cwd_and_program() {
    let cwd = PathBuf::from(format!(
        "../../target/resolve-relative-claude-{}",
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
        .join(format!("resolve-permission-claude-{}", std::process::id()));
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
        .join(format!("resolve-claude-{}", std::process::id()));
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

/// `#49350` parity: a job the CLI detached into a new session (`setsid`) leaves the CLI's
/// process group, so `kill(-pgid)` alone misses it. Tagging the launch with a unique marker
/// sweeps the detached child when the CLI shuts down or exits.
#[tokio::test]
async fn shutdown_sweeps_detached_background_jobs_carrying_cli_marker() {
    struct PidCleanup(Option<i32>);
    impl Drop for PidCleanup {
        fn drop(&mut self) {
            if let Some(pid) = self.0 {
                // SAFETY: best-effort test cleanup of a child we spawned.
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
        }
    }

    let dir = std::env::temp_dir().join(format!(
        "goat2-claude-detached-{}-{}",
        std::process::id(),
        crate::util::uuid()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let pid_file = dir.join("detached.pid");
    let ready_file = dir.join("detached.ready");
    // Spawn a non-SIP user executable (`sys.executable`) in a detached session (`setsid`);
    // macOS SIP hides environment blocks of `/bin/*` system binaries from non-root `ps`,
    // whereas real agent background jobs (`node`/`python3`/user tools) expose their launch env.
    let child_code = format!(
        "import os, time\n\
         open({pid:?}, 'w').write(str(os.getpid()))\n\
         open({ready:?}, 'w').write('ready')\n\
         time.sleep(60)\n", // discipline-allow: test-fixed-sleep the fake child idles until the test kills it (moved unchanged from process.rs)
        pid = pid_file.to_string_lossy(),
        ready = ready_file.to_string_lossy(),
    );
    let script = format!(
        "import subprocess, sys\n\
         subprocess.Popen([sys.executable, '-c', {child_code:?}], start_new_session=True, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)\n\
         sys.exit(0)\n",
    );
    let marker = format!("detached-test-{}", crate::util::uuid());
    let launch = Launch::new("/usr/bin/env")
        .arg("python3")
        .arg("-c")
        .arg(script)
        .with_detached_marker(marker);
    let mut child = ChildProcess::spawn(&launch).unwrap();

    // Bounded wait for the detached child's pid file before arming assertions (AGENTS.md).
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !ready_file.exists() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await; // discipline-allow: test-fixed-sleep bounded poll interval inside a deadline loop (moved unchanged from process.rs)
    }
    assert!(ready_file.exists(), "detached helper did not signal ready");
    let detached_pid: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let mut guard = PidCleanup(Some(detached_pid));

    // Wait for the parent CLI script to exit on its own while the detached child still runs.
    let _ = child.wait().await;
    // SAFETY: signal 0 checks liveness of our spawned detached child.
    assert_eq!(
        unsafe { libc::kill(detached_pid, 0) },
        0,
        "detached child should still be alive after parent exits"
    );

    // `shutdown()` (called by `reap()`) must sweep the detached job by its marker.
    child.shutdown().await;

    let gone_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut alive = true;
    while tokio::time::Instant::now() < gone_deadline {
        // SAFETY: signal 0 checks liveness.
        if unsafe { libc::kill(detached_pid, 0) } != 0 {
            alive = false;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await; // discipline-allow: test-fixed-sleep bounded poll interval inside a deadline loop (moved unchanged from process.rs)
    }
    if !alive {
        guard.0 = None;
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        !alive,
        "detached job pid {detached_pid} must be terminated on shutdown"
    );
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

#[tokio::test]
async fn drop_without_shutdown_sweeps_detached_background_jobs_carrying_cli_marker() {
    struct PidCleanup(Option<i32>);
    impl Drop for PidCleanup {
        fn drop(&mut self) {
            if let Some(pid) = self.0 {
                // SAFETY: best-effort test cleanup of a child we spawned.
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
        }
    }

    let dir = std::env::temp_dir().join(format!(
        "goat2-claude-drop-detached-{}-{}",
        std::process::id(),
        crate::util::uuid()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let pid_file = dir.join("detached.pid");
    let ready_file = dir.join("detached.ready");
    let child_code = format!(
        "import os, time\n\
         open({pid:?}, 'w').write(str(os.getpid()))\n\
         open({ready:?}, 'w').write('ready')\n\
         time.sleep(60)\n", // discipline-allow: test-fixed-sleep the fake child idles until the test kills it (moved unchanged from process.rs)
        pid = pid_file.to_string_lossy(),
        ready = ready_file.to_string_lossy(),
    );
    let script = format!(
        "import subprocess, sys\n\
         subprocess.Popen([sys.executable, '-c', {child_code:?}], start_new_session=True, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)\n\
         sys.exit(0)\n",
    );
    let marker = format!("drop-detached-test-{}", crate::util::uuid());
    let launch = Launch::new("/usr/bin/env")
        .arg("python3")
        .arg("-c")
        .arg(script)
        .with_detached_marker(marker);
    let child = ChildProcess::spawn(&launch).unwrap();

    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !ready_file.exists() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(20)).await; // discipline-allow: test-fixed-sleep bounded poll interval inside a deadline loop (moved unchanged from process.rs)
    }
    assert!(ready_file.exists(), "detached helper did not signal ready");
    let detached_pid: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    let mut guard = PidCleanup(Some(detached_pid));

    // Drop ChildProcess directly without calling shutdown() or terminate_group().
    drop(child);

    let gone_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    let mut alive = true;
    while tokio::time::Instant::now() < gone_deadline {
        // SAFETY: signal 0 checks liveness.
        if unsafe { libc::kill(detached_pid, 0) } != 0 {
            alive = false;
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await; // discipline-allow: test-fixed-sleep bounded poll interval inside a deadline loop (moved unchanged from process.rs)
    }
    if !alive {
        guard.0 = None;
    }
    let _ = std::fs::remove_dir_all(&dir);
    assert!(
        !alive,
        "detached job pid {detached_pid} must be terminated when ChildProcess is dropped"
    );
}
