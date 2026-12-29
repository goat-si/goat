//! Spawning, the child's environment, the program lookup and ending the group, with real children.

use std::path::{Path, PathBuf};

use super::text_busy::{TEXT_BUSY_PAUSES, retry_text_busy};
use super::*;
use tokio::io::AsyncBufReadExt;

fn text_busy() -> io::Error {
    io::Error::from_raw_os_error(libc::ETXTBSY)
}

/// The seam replaces both the spawn and the pause, so no real fork races here.
#[test]
fn a_spawn_refused_with_text_busy_is_retried_a_bounded_number_of_times() {
    // Busy twice, then the exec goes through: the third attempt succeeds.
    let mut attempts = 0;
    let mut pauses = Vec::new();
    let result = retry_text_busy(
        || {
            attempts += 1;
            if attempts <= 2 {
                Err(text_busy())
            } else {
                Ok(attempts)
            }
        },
        |wait| pauses.push(wait),
    );
    assert_eq!(result.unwrap(), 3);
    assert_eq!(pauses, TEXT_BUSY_PAUSES);

    // Still busy after every retry: the ETXTBSY error comes back, no further attempt.
    let mut attempts = 0;
    let error = retry_text_busy(
        || -> io::Result<()> {
            attempts += 1;
            Err(text_busy())
        },
        |_| {},
    )
    .unwrap_err();
    assert_eq!(error.raw_os_error(), Some(libc::ETXTBSY));
    assert_eq!(attempts, TEXT_BUSY_PAUSES.len() + 1);

    // Any other error is final at once.
    let mut attempts = 0;
    let error = retry_text_busy(
        || -> io::Result<()> {
            attempts += 1;
            Err(io::Error::from(io::ErrorKind::NotFound))
        },
        |_| panic!("no pause for a missing program"),
    )
    .unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert_eq!(attempts, 1);
}

/// Ported from lane B's goat2-engine-codex/tests/process.rs:152-155 (80fc24dbd9): the host's
/// UI bearer token is GOAT2_, which the GOAT_ prefix rule does not catch (round 7 part 2.1).
#[tokio::test]
async fn the_host_ui_token_is_not_inherited_but_other_host_settings_are() {
    if std::env::var_os("GOAT2_ACP_SCRUB_TEST_CHILD").is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "process::tests::the_host_ui_token_is_not_inherited_but_other_host_settings_are",
                "--test-threads=1",
            ])
            .env("GOAT2_ACP_SCRUB_TEST_CHILD", "1")
            .env("GOAT2_HOST_TOKEN", "ui-secret")
            .env("GOAT2_PASSKEY_BRIDGE_TOKEN", "passkey-secret")
            .env("GOAT2_PASSKEY_BRIDGE_SOCKET", "/tmp/passkey.sock")
            .env("GOAT2_PASSKEY_HELPER", "/tmp/passkey-helper")
            .env("GOAT2_DATA_DIR", "/tmp/live-goat2-data")
            .env("GOAT2_HOST_PORT", "3874")
            .env("GOAT2_APP_OWNER_ID", "live-owner-id")
            .env("GOAT2_FORGE_HELPER_ENTRY", "/app/forge-helper.js")
            .env("ELECTRON_RUN_AS_NODE", "1")
            .env("GOAT2_ACP_PROCESS_TEST_SETTING", "/tmp/parity")
            .status()
            .unwrap();
        assert!(status.success());
        return;
    }
    let launch = Launch::new("/bin/sh")
        .arg("-c")
        .arg("echo \"[$GOAT2_HOST_TOKEN][$GOAT2_PASSKEY_BRIDGE_TOKEN][$GOAT2_PASSKEY_BRIDGE_SOCKET][$GOAT2_PASSKEY_HELPER][$GOAT2_DATA_DIR][$GOAT2_HOST_PORT][$GOAT2_APP_OWNER_ID][$GOAT2_FORGE_HELPER_ENTRY][$ELECTRON_RUN_AS_NODE][$GOAT2_ACP_PROCESS_TEST_SETTING]\"")
        .without_host_identity();
    let mut child = ChildProcess::spawn(&launch).unwrap();
    let stdout = child.take_stdout().unwrap();
    let mut line = String::new();
    tokio::io::BufReader::new(stdout)
        .read_line(&mut line)
        .await
        .unwrap();
    assert_eq!(line.trim_end(), "[][][][][][][][][][/tmp/parity]");
    child.shutdown().await;
}

/// P2-B fix round 3: the environment a sign-in run checks is the one the child gets.
#[test]
fn the_child_environment_is_the_inherited_one_with_removals_and_settings() {
    let host_path = std::env::var("PATH").expect("tests run with a PATH");
    let mut launch = Launch::new("/bin/sh");
    launch.env_set = vec![("MOCK_API_KEY".into(), "set-value".into())];
    let env = launch.child_environment();
    assert!(env.contains(&("PATH".to_owned(), host_path.clone())));
    assert!(env.contains(&("MOCK_API_KEY".to_owned(), "set-value".to_owned())));
    launch.remove_env(["PATH".to_owned()]);
    launch.env_set.push(("MOCK_API_KEY".into(), "newer".into()));
    let env = launch.child_environment();
    assert!(!env.iter().any(|(n, _)| n == "PATH"));
    assert_eq!(
        env.iter()
            .filter(|(n, _)| n == "MOCK_API_KEY")
            .collect::<Vec<_>>(),
        [&("MOCK_API_KEY".to_owned(), "newer".to_owned())]
    );
    launch.remove_env([REMOVE_INHERITED.to_owned()]);
    assert_eq!(
        launch.child_environment(),
        [("MOCK_API_KEY".to_owned(), "newer".to_owned())]
    );
}

/// fuck-powershell env-path-vs-PATH-casing: Windows reports the inherited variable as `Path`;
/// a provider's `PATH` must replace it (one variable whatever its case), a removed `path` must
/// remove it, and the program is looked up on the PATH the child really gets.
#[test]
fn windows_child_environment_has_one_path_whatever_its_case() {
    let inherited = || {
        vec![
            (
                std::ffi::OsString::from("Path"),
                std::ffi::OsString::from(r"C:\old"),
            ),
            ("SystemRoot".into(), r"C:\Windows".into()),
        ]
        .into_iter()
    };
    let mut launch = Launch::new("gemini");
    launch.env_set.push(("PATH".into(), r"C:\provider".into()));
    let env = launch.child_environment_from(inherited(), true);
    let paths: Vec<_> = env
        .iter()
        .filter(|(n, _)| n.eq_ignore_ascii_case("path"))
        .collect();
    assert_eq!(paths, [&("PATH".to_owned(), r"C:\provider".to_owned())]);
    assert_eq!(
        launch.child_var_with("path", true, |_| Some(r"C:\old".into())),
        Some(r"C:\provider".into())
    );
    // Elsewhere names keep their case, as before.
    assert_eq!(launch.child_environment_from(inherited(), false).len(), 3);

    let mut removed = Launch::new("gemini");
    removed.remove_env(["path".to_owned()]);
    let env = removed.child_environment_from(inherited(), true);
    assert!(!env.iter().any(|(n, _)| n.eq_ignore_ascii_case("path")));
    assert_eq!(
        removed.child_var_with("PATH", true, |_| Some(r"C:\old".into())),
        None
    );
}

/// Once the leader is reaped and its group is empty, the pgid can be given to an unrelated
/// new group (another session's agent). Drop must then send nothing: before this fix a
/// stopped child's Drop sent kill(-pgid) again, which would kill whatever group the system
/// had since given that id.
#[tokio::test]
async fn a_stopped_group_is_never_signalled_again() {
    let exited = Launch::new("/bin/sh").arg("-c").arg("exit 0");
    let mut child = ChildProcess::spawn(&exited).unwrap();
    child.shutdown().await;
    assert!(
        child.group.lock().unwrap().gone,
        "an exited, reaped group must be marked gone"
    );

    let running = Launch::new("/bin/sh").arg("-c").arg("exec sleep 30");
    let mut child = ChildProcess::spawn(&running).unwrap();
    let summary = child.terminate_group().await;
    assert!(summary.signalled);
    assert!(
        child.group.lock().unwrap().gone,
        "a killed, reaped group must be marked gone"
    );
}

/// `sh` starting a background `sleep` that keeps the stdout pipe open, then `leader`;
/// returns once the descendant runs. Its stdout ends only when every member is dead.
async fn group_with_descendant(leader: &str) -> (ChildProcess, tokio::io::BufReader<ChildStdout>) {
    let script = format!("sleep 1000 & echo ready; {leader}");
    let mut child = ChildProcess::spawn(&Launch::new("/bin/sh").arg("-c").arg(script)).unwrap();
    let mut stdout = tokio::io::BufReader::new(child.take_stdout().unwrap());
    let mut line = String::new();
    stdout.read_line(&mut line).await.unwrap();
    assert_eq!(line, "ready\n");
    (child, stdout)
}

/// Whether every member of the group closed its stdout (is dead) within a bound.
async fn group_dies(mut stdout: tokio::io::BufReader<ChildStdout>) -> bool {
    let mut rest = Vec::new();
    let ended = tokio::io::AsyncReadExt::read_to_end(&mut stdout, &mut rest);
    tokio::time::timeout(Duration::from_secs(5), ended)
        .await
        .is_ok()
}

/// Pool review of 1500c128bc (P2, finding 2): a kill asked while a wait was in flight, with
/// the leader already exited, was dropped when that wait reaped the leader, and the
/// descendants survived. The `exit_observed` seam fixes the order (lane-cc-01 review of
/// 002fa79609, P2: the earlier version of this test did not): the leader has exited, the
/// wait has seen it, then the kill is asked, then the wait reaps. The descendant must die.
#[tokio::test]
async fn a_kill_while_the_leader_exits_still_kills_the_group() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let (mut child, stdout) = group_with_descendant("read _; exit 0").await;
    let pid = child.pid();
    let killer = child.killer();
    let (killed, unreaped) = (
        Arc::new(AtomicBool::new(false)),
        Arc::new(AtomicBool::new(false)),
    );
    let (seen, zombie) = (Arc::clone(&killed), Arc::clone(&unreaped));
    child.exit_observed = Some(Box::new(move || {
        // SAFETY: a zeroed siginfo is a valid output buffer; WNOWAIT leaves the leader
        // unreaped, WNOHANG only reads its state.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        let options = libc::WEXITED | libc::WNOWAIT | libc::WNOHANG;
        let rc = unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, options) };
        // SAFETY: waitid filled `info` when it returned 0.
        zombie.store(
            rc == 0 && unsafe { info.si_pid() } as u32 == pid,
            Ordering::SeqCst,
        );
        killer.kill();
        seen.store(true, Ordering::SeqCst);
    }));
    drop(child.take_stdin()); // the leader's read ends: it exits
    assert!(child.wait().await.unwrap().success());
    assert!(killed.load(Ordering::SeqCst), "the seam did not run");
    assert!(group_dies(stdout).await, "the descendant survived the kill");
    assert!(
        unreaped.load(Ordering::SeqCst),
        "the leader had exited and was not reaped yet when the kill came"
    );
}

/// Pool review of 1500c128bc (P2, finding 3): a cancelled wait left the group marked as
/// being reaped, so a later kill only recorded itself for a wait that no longer existed.
#[tokio::test]
async fn a_kill_after_a_cancelled_wait_kills_the_group() {
    let (mut child, stdout) = group_with_descendant("wait").await;
    tokio::select! {
        biased;
        _ = child.wait() => panic!("the leader still runs"),
        () = std::future::ready(()) => {} // the pending wait is dropped here
    }
    child.killer().kill();
    assert!(group_dies(stdout).await, "the group survived the kill");
    assert!(!child.wait().await.unwrap().success());
}

/// execvp's search: a file this process may not execute is skipped, a later runnable one
/// wins, and when nothing runs the error is EACCES, not ENOENT (final review 9 finding 1).
#[cfg(unix)]
#[test]
fn a_program_that_cannot_run_is_skipped_and_reported_as_denied() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (first, second) = (dir.path().join("a"), dir.path().join("b"));
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&second).unwrap();
    let blocked = first.join("fx");
    std::fs::write(&blocked, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&blocked, std::fs::Permissions::from_mode(0o644)).unwrap();
    let only_first = std::env::join_paths([&first]).unwrap();
    let error = resolve_program(Path::new("fx"), Some(&only_first), None).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    let runs = second.join("fx");
    std::fs::write(&runs, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&runs, std::fs::Permissions::from_mode(0o755)).unwrap();
    let both = std::env::join_paths([&first, &second]).unwrap();
    assert_eq!(
        resolve_program(Path::new("fx"), Some(&both), None).unwrap(),
        runs
    );
    let none = std::env::join_paths([dir.path().join("c")]).unwrap();
    let error = resolve_program(Path::new("fx"), Some(&none), None).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::NotFound);
}

/// A relative cwd is anchored at the host's once, and the result is absolute, for a program
/// with a separator and for a relative PATH entry (ported from ES, 55fe96de6c8).
#[test]
fn resolve_relative_cwd_and_program() {
    use std::os::unix::fs::PermissionsExt;
    let cwd = PathBuf::from(format!(
        "../../target/resolve-relative-acp-{}",
        std::process::id()
    ));
    let root = std::env::current_dir().unwrap().join(&cwd);
    std::fs::create_dir_all(root.join("bin")).unwrap();
    let agent = root.join("bin/agent");
    std::fs::write(&agent, b"#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&agent, std::fs::Permissions::from_mode(0o755)).unwrap();
    let searched = resolve_program(Path::new("agent"), Some("bin".as_ref()), Some(&cwd));
    let explicit = resolve_program(Path::new("./bin/agent"), None, Some(&cwd));
    // An empty PATH entry is the child's cwd, here the relative `<cwd>/bin`.
    let empty_entry = resolve_program(
        Path::new("agent"),
        Some(":".as_ref()),
        Some(&cwd.join("bin")),
    );
    std::fs::remove_dir_all(&root).unwrap();
    assert_eq!(searched.unwrap(), agent);
    assert_eq!(explicit.unwrap(), root.join("./bin/agent"));
    assert_eq!(empty_entry.unwrap(), agent);
}

/// A search directory this process cannot search is EACCES, as execvp reports it.
#[test]
fn resolve_denied_search_directory() {
    use std::os::unix::fs::PermissionsExt;
    // SAFETY: geteuid has no arguments and no side effects.
    if unsafe { libc::geteuid() } == 0 {
        return; // root searches any directory
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .join(format!("resolve-permission-acp-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("agent"), b"#!/bin/sh\n").unwrap();
    std::fs::set_permissions(root.join("agent"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o000)).unwrap();
    let result = resolve_program(Path::new("agent"), Some(root.as_os_str()), None);
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::remove_dir_all(&root).unwrap();
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
}

#[test]
fn resolve_search_skips_denied_and_reports_missing() {
    use std::os::unix::fs::PermissionsExt;
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .join(format!("resolve-acp-{}", std::process::id()));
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
    let both = std::env::join_paths([&first, &second]).unwrap();
    let denied_result = resolve_program(Path::new("agent"), Some(&denied), None);
    let both_result = resolve_program(Path::new("agent"), Some(&both), None);
    let missing_result = resolve_program(Path::new("missing"), Some(&both), None);
    std::fs::remove_dir_all(root).unwrap();
    assert_eq!(
        denied_result.unwrap_err().kind(),
        io::ErrorKind::PermissionDenied
    );
    assert_eq!(both_result.unwrap(), runs);
    assert_eq!(missing_result.unwrap_err().kind(), io::ErrorKind::NotFound);
}

/// The agent still runs `nice` lower than the host after the priority moved out of
/// `pre_exec` (which forced fork+exec; see the module docs).
#[cfg(unix)]
#[tokio::test]
async fn the_agent_runs_at_the_lowered_priority() {
    let launch = Launch::new("/bin/sh").arg("-c").arg("exec sleep 30");
    let mut child = ChildProcess::spawn(&launch).unwrap();
    let expected = unix::target_priority(launch.nice);
    // SAFETY: plain syscall reading our own child's priority.
    let got = unsafe { libc::getpriority(libc::PRIO_PROCESS, child.pid() as libc::id_t) };
    child.terminate_group().await;
    assert_eq!(got, expected);
    assert!(expected > 0 || launch.nice == 0);
}
