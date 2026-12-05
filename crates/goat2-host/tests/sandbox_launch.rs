//! The sandboxed launch handoff in `goat2_host::sandbox`: the policy and the launcher status reach
//! only the launcher (fds 3 and 4 through /bin/sh), and a launcher that stops before exec'ing the
//! program is a failed start. Fake launchers stand in for goat2-sandbox-exec, whose side is tested
//! in goat2-sandbox's tests/sandbox_exec.rs.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use goat2_host::sandbox::{
    HostSandboxConfig, HostSandboxError, SandboxExecutionMode, build_workspace_policy,
    prepare_sandboxed_std_command, prepare_sandboxed_tokio_command, wait_for_launch,
};
use goat2_sandbox::{NetworkPolicy, SandboxPolicy};
// Links the testkit's pre-main git isolation (goat2-host-testkit tests/links.rs).
use goat2_host_testkit as _;

/// Writes an executable fake launcher script.
#[cfg(unix)]
fn fake_launcher(dir: &Path, name: &str, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let path = dir.join(name);
    std::fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    path
}

/// Shell words for a fake launcher that print the policy it got on fd 3. macOS: read(2) fails on
/// the POSIX shm object goat2-host hands over there (the real launcher maps it), so this test
/// binary reads it with goat2_sandbox::read_policy_from_fd (`fd3_policy_reader`). Elsewhere: cat.
#[cfg(unix)]
fn print_policy_from_fd_3(dir: &Path) -> String {
    #[cfg(target_os = "macos")]
    {
        let out = dir.join("fd3-policy.json");
        let exe = std::env::current_exe().unwrap();
        format!(
            "GOAT2_TEST_POLICY_OUT='{o}' '{e}' --exact fd3_policy_reader --ignored -q >/dev/null 2>&1; cat '{o}'",
            o = out.display(),
            e = exe.display()
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = dir;
        "cat <&3".to_owned()
    }
}

/// Run by the fake launchers on macOS (`print_policy_from_fd_3`): reads the policy on fd 3 as
/// goat2-sandbox-exec does and writes it as JSON to `GOAT2_TEST_POLICY_OUT`.
#[cfg(target_os = "macos")]
#[test]
#[ignore = "run by the fake launchers on macOS: reads the policy on fd 3"]
fn fd3_policy_reader() {
    let out = std::env::var_os("GOAT2_TEST_POLICY_OUT").expect("GOAT2_TEST_POLICY_OUT");
    let policy = goat2_sandbox::read_policy_from_fd(3).unwrap();
    std::fs::write(out, serde_json::to_vec(&policy).unwrap()).unwrap();
}

#[cfg(unix)]
#[test]
fn prepare_sandboxed_command_delivers_policy_on_fd_3_and_scrubs_dangerous_env() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("ws");
    std::fs::create_dir(&workspace).unwrap();

    // Missing launcher fails closed.
    let cfg = HostSandboxConfig {
        mode: SandboxExecutionMode::Enforce,
        ..Default::default()
    };
    let policy = build_workspace_policy(&workspace, &[], &[], &cfg).unwrap();
    let missing = dir.path().join("does-not-exist-launcher");
    assert!(matches!(
        prepare_sandboxed_std_command(
            Path::new("/bin/echo"),
            ["hi"],
            &workspace,
            &[],
            &policy,
            Some(&missing),
        ),
        Err(HostSandboxError::LauncherNotFound(_))
    ));

    // Fake launcher records its args, env, stdio and the policy on fd 3, then reports exec on fd 4.
    let report = dir.path().join("report");
    let launcher = fake_launcher(
        dir.path(),
        "fake-sandbox-exec",
        &format!(
            "set -eu\nn=\n[ -c /dev/fd/0 ] && [ -c /dev/fd/1 ] && n=NULL-STDIO\n{{ printf 'ARGS=%s\\n' \"$*\"\n\
             printf 'SAFE=%s\\n' \"${{SAFE_TEST_VAR:-}}\"\n\
             printf 'DANGEROUS=%s\\n' \"${{LD_PRELOAD:-}}\"\n\
             echo \"$n\"\n\
             {}; }} > '{}'\nprintf 'exec\\n' >&4\n",
            print_policy_from_fd_3(dir.path()),
            report.display()
        ),
    );
    let env_overrides = vec![
        ("SAFE_TEST_VAR".to_owned(), "allowed-value".to_owned()),
        ("LD_PRELOAD".to_owned(), "/tmp/evil.so".to_owned()),
        ("GOAT2_SANDBOX_BYPASS".to_owned(), "1".to_owned()),
    ];
    let mut prepared = prepare_sandboxed_std_command(
        Path::new("/bin/echo"),
        ["hello-sandbox"],
        &workspace,
        &env_overrides,
        &policy,
        Some(&launcher),
    )
    .unwrap();
    let mut child = prepared.command_mut().spawn().unwrap();
    prepared
        .into_launch_status()
        .wait(Duration::from_secs(10))
        .unwrap();
    assert!(child.wait().unwrap().success());
    let text = std::fs::read_to_string(&report).unwrap();
    let mut lines = text.lines();
    assert_eq!(
        lines.next().unwrap(),
        "ARGS=--policy-fd 3 --status-fd 4 -- /bin/echo hello-sandbox"
    );
    assert_eq!(lines.next().unwrap(), "SAFE=allowed-value");
    assert_eq!(lines.next().unwrap(), "DANGEROUS=");
    assert_eq!(lines.next().unwrap(), "NULL-STDIO");
    let policy_json: String = lines.collect::<Vec<_>>().join("\n");
    assert_eq!(
        SandboxPolicy::from_json_slice(policy_json.as_bytes()).unwrap(),
        policy
    );
}

#[cfg(unix)]
#[tokio::test]
async fn prepare_sandboxed_tokio_command_runs_async_child_with_policy_fd() {
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("ws");
    std::fs::create_dir(&workspace).unwrap();
    let report = dir.path().join("policy");
    let launcher = fake_launcher(
        dir.path(),
        "fake-sandbox-exec-async",
        &format!(
            "{{ {}; }} > '{}'\nprintf 'exec\\n' >&4\n",
            print_policy_from_fd_3(dir.path()),
            report.display()
        ),
    );
    let cfg = HostSandboxConfig {
        mode: SandboxExecutionMode::Enforce,
        ..Default::default()
    };
    let policy = build_workspace_policy(&workspace, &[], &[], &cfg).unwrap();
    let mut prepared = prepare_sandboxed_tokio_command(
        Path::new("/bin/true"),
        Vec::<String>::new(),
        &workspace,
        &[],
        &policy,
        Some(&launcher),
    )
    .unwrap();
    let mut child = prepared.command_mut().spawn().unwrap();
    prepared
        .into_launch_status()
        .wait(Duration::from_secs(10))
        .unwrap();
    assert!(child.wait().await.unwrap().success());
    let parsed = SandboxPolicy::from_json_slice(&std::fs::read(&report).unwrap()).unwrap();
    assert_eq!(parsed.network, NetworkPolicy::Deny);
}

/// A launcher that stops before exec'ing the program is a failed start for the caller, with its
/// own words when it has any.
#[cfg(unix)]
#[test]
fn a_launcher_that_fails_before_exec_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = HostSandboxConfig {
        mode: SandboxExecutionMode::Enforce,
        ..Default::default()
    };
    let policy = build_workspace_policy(dir.path(), &[], &[], &cfg).unwrap();
    for (body, expected) in [
        (
            "echo 'goat2-sandbox-exec: policy load failed: bad' >&4\nexit 1\n",
            "policy load failed: bad",
        ),
        ("exit 2\n", "exited before starting the program"),
    ] {
        let launcher = fake_launcher(dir.path(), "failing", body);
        let mut prepared = prepare_sandboxed_std_command(
            Path::new("/bin/true"),
            Vec::<String>::new(),
            dir.path(),
            &[],
            &policy,
            Some(&launcher),
        )
        .unwrap();
        let mut child = prepared.command_mut().spawn().unwrap();
        let error = prepared
            .into_launch_status()
            .wait(Duration::from_secs(10))
            .unwrap_err();
        assert!(error.contains(expected), "{error}");
        assert!(!child.wait().unwrap().success());
    }
}

/// While a sandboxed launch is in flight, a child the host starts on another thread holds none of
/// its descriptors (Linux names the policy memfd, so its fds can be read back).
#[cfg(target_os = "linux")]
#[test]
fn a_concurrent_child_does_not_inherit_the_policy() {
    let dir = tempfile::tempdir().unwrap();
    let (ready, go) = (dir.path().join("ready"), dir.path().join("go"));
    // The fake launcher proves it started, then waits (bounded) for the test to let it go.
    let launcher = fake_launcher(
        dir.path(),
        "waiting",
        &format!(
            ": > '{r}'\ni=0\nwhile [ ! -e '{g}' ] && [ $i -lt 1000 ]; do sleep 0.01; i=$((i+1)); done\n\
             printf 'exec\\n' >&4\n",
            r = ready.display(),
            g = go.display()
        ),
    );
    let cfg = HostSandboxConfig {
        mode: SandboxExecutionMode::Enforce,
        ..Default::default()
    };
    let policy = build_workspace_policy(dir.path(), &[], &[], &cfg).unwrap();
    let mut prepared = prepare_sandboxed_std_command(
        Path::new("/bin/true"),
        Vec::<String>::new(),
        dir.path(),
        &[],
        &policy,
        Some(&launcher),
    )
    .unwrap();
    let mut child = prepared.command_mut().spawn().unwrap();
    let started = std::time::Instant::now();
    while !ready.exists() {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "fake launcher never started"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let listing = std::thread::spawn(|| {
        std::process::Command::new("/bin/sh")
            .args(["-c", "for f in /proc/self/fd/*; do readlink \"$f\"; done"])
            .output()
            .unwrap()
    })
    .join()
    .unwrap();
    std::fs::write(&go, "").unwrap();
    prepared
        .into_launch_status()
        .wait(Duration::from_secs(10))
        .unwrap();
    assert!(child.wait().unwrap().success());
    let fds = String::from_utf8_lossy(&listing.stdout);
    assert!(!fds.contains("goat2-payload"), "{fds}");
}

/// The descriptor numbers `/bin/ls /dev/fd` sees in a child the host starts on another thread.
#[cfg(target_os = "macos")]
fn concurrent_child_fds() -> String {
    let out = std::thread::spawn(|| {
        std::process::Command::new("/bin/ls")
            .arg("/dev/fd")
            .output()
            .unwrap()
    })
    .join()
    .unwrap();
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// macOS form of `a_concurrent_child_does_not_inherit_the_policy`: macOS pipes have no name to
/// read back, so a child started on another thread while the launch is in flight must hold the
/// same descriptors as one started before it.
#[cfg(target_os = "macos")]
#[test]
fn a_concurrent_child_holds_no_launch_descriptor() {
    let dir = tempfile::tempdir().unwrap();
    let (ready, go) = (dir.path().join("ready"), dir.path().join("go"));
    let launcher = fake_launcher(
        dir.path(),
        "waiting",
        &format!(
            ": > '{r}'\ni=0\nwhile [ ! -e '{g}' ] && [ $i -lt 1000 ]; do sleep 0.01; i=$((i+1)); done\n\
             printf 'exec\\n' >&4\n",
            r = ready.display(),
            g = go.display()
        ),
    );
    let cfg = HostSandboxConfig {
        mode: SandboxExecutionMode::Enforce,
        ..Default::default()
    };
    let policy = build_workspace_policy(dir.path(), &[], &[], &cfg).unwrap();
    let baseline = concurrent_child_fds();
    let mut prepared = prepare_sandboxed_std_command(
        Path::new("/bin/true"),
        Vec::<String>::new(),
        dir.path(),
        &[],
        &policy,
        Some(&launcher),
    )
    .unwrap();
    let mut child = prepared.command_mut().spawn().unwrap();
    let started = std::time::Instant::now();
    while !ready.exists() {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "fake launcher never started"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    let during = concurrent_child_fds();
    std::fs::write(&go, "").unwrap();
    prepared
        .into_launch_status()
        .wait(Duration::from_secs(10))
        .unwrap();
    assert!(child.wait().unwrap().success());
    assert_eq!(during, baseline);
}

/// A stray holder of the status pipe's write end (here a background child of the launcher; on
/// macOS any child spawned in the gap before std marks a new pipe CLOEXEC) keeps the exec from being
/// confirmed: the start fails closed. It can never make a failed exec read as started.
#[cfg(unix)]
#[test]
fn a_stray_holder_of_the_status_pipe_fails_the_start_closed() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = HostSandboxConfig {
        mode: SandboxExecutionMode::Enforce,
        ..Default::default()
    };
    let policy = build_workspace_policy(dir.path(), &[], &[], &cfg).unwrap();
    let hold = dir.path().join("hold");
    let ready = dir.path().join("ready");
    std::fs::write(&hold, "").unwrap();
    let launcher = fake_launcher(
        dir.path(),
        "straying",
        r#"set -eu
(while [ -e hold ]; do sleep 0.01; done) &
holder=$!
printf 'exec\n' >&4
exec 4>&-
: > ready
wait "$holder"
"#,
    );
    let mut prepared = prepare_sandboxed_std_command(
        Path::new("/bin/true"),
        Vec::<String>::new(),
        dir.path(),
        &[],
        &policy,
        Some(&launcher),
    )
    .unwrap();
    let mut child = prepared.command_mut().spawn().unwrap();
    let launch = prepared.into_launch_status();
    // Once ready exists, the marker is in the pipe and only the background child owns a writer.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !ready.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    let started = ready
        .exists()
        .then(|| launch.wait(Duration::from_millis(100)));
    std::fs::remove_file(hold).unwrap();
    assert!(child.wait().unwrap().success());
    let started = started.expect("fake launcher never signaled the status handoff");
    let error = started.unwrap_err();
    assert!(error.contains("not confirmed"), "{error}");
}

/// Confirming a sandboxed start whose launcher never answers does not hold the runtime thread:
/// another task on the same current-thread runtime keeps running during the wait.
#[cfg(unix)]
#[test]
fn confirming_a_silent_launch_leaves_the_runtime_free() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let dir = tempfile::tempdir().unwrap();
        let ready = dir.path().join("ready");
        let launcher = fake_launcher(
            dir.path(),
            "silent",
            &format!(": > '{}'\nsleep 10\n", ready.display()),
        );
        let cfg = HostSandboxConfig {
            mode: SandboxExecutionMode::Enforce,
            ..Default::default()
        };
        let policy = build_workspace_policy(dir.path(), &[], &[], &cfg).unwrap();
        let mut prepared = prepare_sandboxed_tokio_command(
            Path::new("/bin/true"),
            Vec::<String>::new(),
            dir.path(),
            &[],
            &policy,
            Some(&launcher),
        )
        .unwrap();
        prepared.command_mut().process_group(0).kill_on_drop(true);
        let mut child = prepared.command_mut().spawn().unwrap();
        // The fake launcher proves it started before the wait under test begins.
        let started = std::time::Instant::now();
        while !ready.exists() {
            assert!(
                started.elapsed() < Duration::from_secs(10),
                "fake launcher never started"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let ticks = Arc::new(AtomicUsize::new(0));
        let ticker = tokio::spawn({
            let ticks = ticks.clone();
            async move {
                loop {
                    tokio::time::sleep(Duration::from_millis(10)).await;
                    ticks.fetch_add(1, Ordering::SeqCst);
                }
            }
        });
        let launch = prepared.into_launch_status();
        let result = wait_for_launch(launch, Duration::from_millis(500)).await;
        ticker.abort();
        if let Some(pid) = child.id() {
            // SAFETY: signals the group of this test's own unreaped child.
            unsafe { libc::kill(-(pid as libc::pid_t), libc::SIGKILL) };
        }
        let _ = child.wait().await;
        let error = result.unwrap_err();
        assert!(
            error.contains("did not start the program in time"),
            "{error}"
        );
        let ticks = ticks.load(Ordering::SeqCst);
        assert!(
            ticks >= 10,
            "the runtime thread was held: {ticks} ticks in 500 ms"
        );
    });
}
