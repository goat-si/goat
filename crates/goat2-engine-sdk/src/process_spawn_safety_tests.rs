use super::*;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

/// Linux refuses to run a file someone holds open for writing. The refusal comes only after the
/// retries of spawn_retrying_text_busy, whose last pause is 5 ms.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_busy_program_is_tried_again_before_it_is_refused() {
    let program = std::env::temp_dir().join(format!("goat2-busy-sdk-{}", uuid::Uuid::new_v4()));
    let writer = std::fs::File::create(&program).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let started = std::time::Instant::now();
    let error = ChildProcess::spawn(&Launch::new(&program)).err().unwrap();
    let elapsed = started.elapsed();
    drop(writer);
    std::fs::remove_file(&program).unwrap();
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
    let shown = format!("{launch:?}");
    assert!(shown.contains("PROVIDER_API_KEY"), "{shown}");
    for secret in ["SECRET", "/private/home"] {
        assert!(!shown.contains(secret), "{shown}");
    }
}

#[test]
fn resolve_relative_cwd_and_program() {
    let cwd = PathBuf::from(format!(
        "../../target/resolve-relative-sdk-{}",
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
        .join(format!("resolve-permission-sdk-{}", std::process::id()));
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
        .join(format!("resolve-sdk-{}", std::process::id()));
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

/// PERF-P1-07: a child that opts in (an agent session) is moved into its own memory-limited scope
/// where this host supports it; a child that does not opt in stays where the host is. Off Linux,
/// or where the machine cannot do it, neither gets a scope and both start as before.
#[tokio::test]
async fn only_an_agent_session_moves_into_a_memory_scope() {
    use goat2_engine_api::agent_memory_limit::{self, LimitState, MemoryLimit};
    let cgroup =
        |pid: u32| std::fs::read_to_string(format!("/proc/{pid}/cgroup")).unwrap_or_default();
    let mut plain =
        ChildProcess::spawn(&Launch::new("/bin/sh").arg("-c").arg("exec sleep 30")).unwrap();
    let mut launch = Launch::new("/bin/sh").arg("-c").arg("exec sleep 30");
    launch.memory_limit = MemoryLimit::Own;
    let mut agent = ChildProcess::spawn(&launch).unwrap();
    // Placing runs in the background; the spawn returned before it.
    let scope = agent.memory_placement().wait().await;
    let plain_scope = plain.memory_placement().wait().await;
    let status = agent_memory_limit::status();
    let plain_cgroup = cgroup(plain.pid());
    let agent_cgroup = cgroup(agent.pid());
    agent.terminate_group().await;
    plain.terminate_group().await;

    assert_eq!(plain_scope, None);
    if status.state == LimitState::Available {
        let scope = scope.expect("an available host moves the agent");
        assert!(
            agent_cgroup
                .trim_end()
                .ends_with(&format!("/{}", scope.unit())),
            "{agent_cgroup}"
        );
        assert!(!plain_cgroup.contains("goat2-agent-"), "{plain_cgroup}");
    } else {
        assert_eq!(scope, None, "{status:?}");
        assert!(status.reason.is_some(), "{status:?}");
    }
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
async fn without_host_identity_scrubs_host_runtime_env_vars() {
    use tokio::io::AsyncBufReadExt;

    if std::env::var_os("GOAT2_SDK_SCRUB_TEST_CHILD").is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "process::spawn_safety_tests::without_host_identity_scrubs_host_runtime_env_vars",
                "--test-threads=1",
            ])
            .env("GOAT2_SDK_SCRUB_TEST_CHILD", "1")
            .env("GOAT2_DATA_DIR", "/tmp/live-goat2-data")
            .env("GOAT2_HOST_PORT", "3874")
            .env("GOAT2_HOST_OWNER", "app")
            .env("GOAT2_APP_OWNER_ID", "live-owner-id")
            .env("GOAT2_FORGE_HELPER_ENTRY", "/app/forge-helper.js")
            .env("ELECTRON_RUN_AS_NODE", "1")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let launch = Launch::new("/bin/sh")
        .arg("-c")
        .arg("echo \"[$GOAT2_DATA_DIR][$GOAT2_HOST_PORT][$GOAT2_HOST_OWNER][$GOAT2_APP_OWNER_ID][$GOAT2_FORGE_HELPER_ENTRY][$ELECTRON_RUN_AS_NODE]\"")
        .without_host_identity();
    let mut child = ChildProcess::spawn(&launch).unwrap();
    let stdout = child.take_stdout().unwrap();
    let mut line = String::new();
    tokio::io::BufReader::new(stdout)
        .read_line(&mut line)
        .await
        .unwrap();
    assert_eq!(line.trim_end(), "[][][][][][]");
    child.shutdown().await;
}

#[tokio::test]
async fn end_group_marks_group_gone_after_clean_reap_to_prevent_pgid_reuse_sigkill() {
    let launch = Launch::new("/bin/sh").arg("-c").arg("exit 0");
    let mut child = ChildProcess::spawn(&launch).unwrap();
    let summary = child.shutdown().await;
    assert!(summary.status.is_some_and(|s| s.success()));
    assert!(!summary.signalled);
    assert!(
        child.group_gone,
        "reaped empty process group must set group_gone so Drop cannot SIGKILL a reused pgid"
    );
}

#[tokio::test]
async fn wait_marks_group_gone_only_when_group_is_empty() {
    let launch = Launch::new("/bin/sh").arg("-c").arg("exit 0");
    let mut clean = ChildProcess::spawn(&launch).unwrap();
    assert!(clean.wait().await.unwrap().success());
    assert!(clean.group_gone);

    // A leader that exits while a descendant stays alive must keep group_gone == false
    // until the group is terminated.
    let launch = Launch::new("/bin/sh")
        .arg("-c")
        .arg("sleep 30 >/dev/null 2>&1 & exit 0");
    let mut lingering = ChildProcess::spawn(&launch).unwrap();
    assert!(lingering.wait().await.unwrap().success());
    assert!(!lingering.group_gone);
    lingering.terminate_group().await;
    assert!(lingering.group_gone);
    assert!(!group_exists(lingering.pid()));
}
