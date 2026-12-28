//! Subprocess integration tests for `goat2-sandbox-exec` and real OS sandbox enforcement.

#![cfg(unix)]

use std::collections::BTreeMap;
use std::io::{Seek, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Output};

use goat2_sandbox::{MAX_POLICY_BYTES, NetworkPolicy, SandboxPolicy};

#[cfg(target_os = "linux")]
#[path = "support/userns.rs"]
mod userns;

fn sandbox_exec_bin() -> &'static str {
    env!("CARGO_BIN_EXE_goat2-sandbox-exec")
}

/// The current user's home from the passwd database (`getpwuid_r`): the home the launcher still protects once
/// `HOME` is gone. It can differ from `$HOME` (the lidge CI slots set `HOME` to a per-slot folder).
fn passwd_home() -> PathBuf {
    use std::os::unix::ffi::OsStrExt;

    let mut buf = vec![0 as libc::c_char; 64 * 1024];
    // SAFETY: a zeroed `passwd` is a valid out-parameter for `getpwuid_r`.
    let mut pwd: libc::passwd = unsafe { std::mem::zeroed() };
    let mut result: *mut libc::passwd = std::ptr::null_mut();
    // SAFETY: `pwd`, `buf` (of `buf.len()` bytes) and `result` are valid and writable for the whole call.
    let rc = unsafe {
        libc::getpwuid_r(
            libc::getuid(),
            &mut pwd,
            buf.as_mut_ptr(),
            buf.len(),
            &mut result,
        )
    };
    assert!(
        rc == 0 && !result.is_null() && !pwd.pw_dir.is_null(),
        "the current uid needs a passwd entry with a home (rc={rc})"
    );
    // SAFETY: `pw_dir` points at a NUL-terminated string inside `buf`, which is still alive.
    let dir = unsafe { std::ffi::CStr::from_ptr(pwd.pw_dir) };
    let home = PathBuf::from(std::ffi::OsStr::from_bytes(dir.to_bytes()));
    assert!(home.is_absolute(), "passwd home must be absolute: {home:?}");
    home
}

/// Spawn `goat2-sandbox-exec` with `payload` delivered on inherited fd `policy_fd`
/// using a rewound anonymous temp file (so arbitrarily large payloads never deadlock
/// a pipe buffer).
fn run_with_payload_fd(
    policy_fd: i32,
    payload: &[u8],
    extra_args: &[&str],
    extra_env: &[(&str, &str)],
    keep_extra_fd: Option<i32>,
) -> Output {
    let mut policy_file = tempfile::tempfile().expect("create policy tempfile");
    policy_file.write_all(payload).expect("write policy bytes");
    policy_file.rewind().expect("rewind policy tempfile");
    let src_fd = policy_file.as_raw_fd();

    let extra_file = keep_extra_fd.map(|_| tempfile::tempfile().expect("create extra tempfile"));
    let extra_src_fd = extra_file.as_ref().map(AsRawFd::as_raw_fd);

    let mut cmd = Command::new(sandbox_exec_bin());
    cmd.args(extra_args);
    for (k, v) in extra_env {
        cmd.env(k, v);
    }

    // SAFETY: `pre_exec` only calls async-signal-safe `dup2` / `fcntl` to place
    // the policy descriptor at `policy_fd` with `FD_CLOEXEC` cleared.
    unsafe {
        cmd.pre_exec(move || {
            if src_fd != policy_fd && libc::dup2(src_fd, policy_fd) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            let flags = libc::fcntl(policy_fd, libc::F_GETFD);
            if flags < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::fcntl(policy_fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                return Err(std::io::Error::last_os_error());
            }

            if let (Some(target_extra), Some(extra_src)) = (keep_extra_fd, extra_src_fd) {
                if extra_src != target_extra && libc::dup2(extra_src, target_extra) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                let eflags = libc::fcntl(target_extra, libc::F_GETFD);
                if eflags < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                if libc::fcntl(target_extra, libc::F_SETFD, eflags & !libc::FD_CLOEXEC) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }

    let output = cmd.output().expect("spawn goat2-sandbox-exec");
    drop(policy_file);
    drop(extra_file);
    output
}

fn base_shell_policy() -> SandboxPolicy {
    #[allow(unused_mut)]
    let mut read_paths = vec![PathBuf::from("/bin"), PathBuf::from("/usr/bin")];
    #[cfg(target_os = "linux")]
    {
        for dir in [
            "/lib",
            "/lib64",
            "/usr/lib",
            "/usr/lib64",
            "/usr/libexec",
            "/dev/null",
        ] {
            let p = PathBuf::from(dir);
            if p.exists() {
                read_paths.push(p);
            }
        }
    }
    SandboxPolicy {
        read_paths,
        allow_exec: true,
        allow_fork: false,
        ..Default::default()
    }
}

/// The host (goat2-host `sandbox.rs`) hands the policy over without a pre_exec hook: an inherited
/// copy at whatever number F_DUPFD gives (>= 3), named by `--policy-fd`, and the launcher reads it
/// there from offset 0 even when another holder of that copy moved the shared offset (closing extra
/// descriptors is covered by `closes_extra_inherited_file_descriptors`).
#[test]
fn policy_on_an_inherited_descriptor_of_any_number() {
    let payload = serde_json::to_vec(&base_shell_policy()).unwrap();
    let mut policy_file = tempfile::tempfile().expect("create policy tempfile");
    policy_file.write_all(&payload).expect("write policy bytes");
    // The offset stays at the end, as if a stray holder had read the file.
    // SAFETY: F_DUPFD makes a new descriptor (>= 10 here, so never 3) owned by this test.
    let fd = unsafe { libc::fcntl(policy_file.as_raw_fd(), libc::F_DUPFD, 10) };
    assert!(fd >= 10, "{}", std::io::Error::last_os_error());
    let out = Command::new(sandbox_exec_bin())
        .args([
            "--policy-fd",
            &fd.to_string(),
            "--",
            "/bin/sh",
            "-c",
            "printf ok",
        ])
        .output()
        .expect("spawn goat2-sandbox-exec");
    // SAFETY: closes the descriptor made above, once.
    unsafe { libc::close(fd) };
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "ok");
}

#[test]
fn exec_scrubs_environment_and_passes_allowlisted_vars() {
    let mut policy = base_shell_policy();
    policy.env.scrub_all = true;
    policy.env.allow_keys = vec!["SAFE_VAR".to_string()];
    policy.env.set = BTreeMap::from([("EXPLICIT_VAR".to_string(), "from_policy".to_string())]);

    let payload = serde_json::to_vec(&policy).unwrap();
    let out = run_with_payload_fd(
        3,
        &payload,
        &[
            "--policy-fd",
            "3",
            "--",
            "/bin/sh",
            "-c",
            r#"printf "SAFE=%s EXPLICIT=%s SECRET=%s" "${SAFE_VAR:-}" "${EXPLICIT_VAR:-}" "${SECRET_VAR:-}""#,
        ],
        &[("SAFE_VAR", "allowed_val"), ("SECRET_VAR", "must_not_leak")],
        None,
    );

    assert!(
        out.status.success(),
        "expected success, got status {:?}, stderr={}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "SAFE=allowed_val EXPLICIT=from_policy SECRET="
    );
}

#[test]
fn sandbox_allows_write_in_write_paths_and_blocks_outside() {
    let allowed_dir = tempfile::tempdir().expect("allowed tempdir");
    let denied_dir = tempfile::tempdir().expect("denied tempdir");

    let secret_file = denied_dir.path().join("secret.txt");
    std::fs::write(&secret_file, "classified").expect("write secret fixture");

    let allowed_target = allowed_dir.path().join("written.txt");
    let denied_target = denied_dir.path().join("blocked.txt");

    // 1. Write inside `write_paths` must succeed.
    let mut allow_policy = base_shell_policy();
    allow_policy
        .write_paths
        .push(allowed_dir.path().to_path_buf());
    allow_policy.scratch_paths = allow_policy.write_paths.clone();
    allow_policy.env.set.insert(
        "TARGET_PATH".to_string(),
        allowed_target.to_string_lossy().into_owned(),
    );
    let payload = serde_json::to_vec(&allow_policy).unwrap();

    let out = run_with_payload_fd(
        3,
        &payload,
        &[
            "--policy-fd",
            "3",
            "--",
            "/bin/sh",
            "-c",
            r#"printf "ok" > "$TARGET_PATH""#,
        ],
        &[],
        None,
    );
    assert!(
        out.status.success(),
        "write inside write_paths failed: status={:?}, stderr={}",
        out.status,
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(std::fs::read_to_string(&allowed_target).unwrap(), "ok");

    // 2. Write outside `write_paths` must fail closed.
    let mut deny_write_policy = base_shell_policy();
    deny_write_policy
        .write_paths
        .push(allowed_dir.path().to_path_buf());
    deny_write_policy.scratch_paths = deny_write_policy.write_paths.clone();
    deny_write_policy.env.set.insert(
        "TARGET_PATH".to_string(),
        denied_target.to_string_lossy().into_owned(),
    );
    let payload = serde_json::to_vec(&deny_write_policy).unwrap();

    let out = run_with_payload_fd(
        3,
        &payload,
        &[
            "--policy-fd",
            "3",
            "--",
            "/bin/sh",
            "-c",
            r#"printf "nope" > "$TARGET_PATH""#,
        ],
        &[],
        None,
    );
    assert!(
        !out.status.success(),
        "write outside write_paths unexpectedly succeeded"
    );
    assert!(
        !denied_target.exists(),
        "file outside write_paths must not be created"
    );

    // 3. Read outside `read_paths` must also fail closed.
    let mut deny_read_policy = base_shell_policy();
    deny_read_policy
        .write_paths
        .push(allowed_dir.path().to_path_buf());
    deny_read_policy.scratch_paths = deny_read_policy.write_paths.clone();
    deny_read_policy.env.set.insert(
        "SECRET_PATH".to_string(),
        secret_file.to_string_lossy().into_owned(),
    );
    let payload = serde_json::to_vec(&deny_read_policy).unwrap();

    let out = run_with_payload_fd(
        3,
        &payload,
        &[
            "--policy-fd",
            "3",
            "--",
            "/bin/sh",
            "-c",
            r#"read -r line < "$SECRET_PATH" && printf "%s" "$line""#,
        ],
        &[],
        None,
    );
    assert!(
        !out.status.success(),
        "read outside read_paths unexpectedly succeeded (stdout={})",
        String::from_utf8_lossy(&out.stdout)
    );
    assert!(out.stdout.is_empty());
}

#[test]
fn closes_extra_inherited_file_descriptors() {
    let policy = base_shell_policy();
    let payload = serde_json::to_vec(&policy).unwrap();

    let out = run_with_payload_fd(
        3,
        &payload,
        &[
            "--policy-fd",
            "3",
            "--",
            "/bin/sh",
            "-c",
            "printf leaked >&4",
        ],
        &[],
        Some(4),
    );

    assert!(
        !out.status.success(),
        "writing to inherited fd 4 should fail because extra fds are closed"
    );
}

#[test]
fn applies_working_dir_and_check_only_mode() {
    let work_dir = tempfile::tempdir().expect("work tempdir");
    let canonical = std::fs::canonicalize(work_dir.path()).expect("canonicalize tempdir");

    let mut policy = base_shell_policy();
    policy.read_paths.push(work_dir.path().to_path_buf());
    policy.working_dir = Some(work_dir.path().to_path_buf());
    let payload = serde_json::to_vec(&policy).unwrap();

    // --check-only exits 0 without executing a command.
    let check_out = run_with_payload_fd(
        3,
        &payload,
        &["--policy-fd", "3", "--check-only"],
        &[],
        None,
    );
    assert!(
        check_out.status.success(),
        "check-only failed: {}",
        String::from_utf8_lossy(&check_out.stderr)
    );

    // Real execution enters working_dir.
    let exec_out = run_with_payload_fd(
        3,
        &payload,
        &["--policy-fd", "3", "--", "/bin/sh", "-c", "pwd -P"],
        &[],
        None,
    );
    assert!(
        exec_out.status.success(),
        "pwd failed: {}",
        String::from_utf8_lossy(&exec_out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&exec_out.stdout).trim(),
        canonical.to_string_lossy()
    );
}

#[test]
fn network_policy_refuses_unreachable_hosts_and_enforces_loopback_boundary() {
    // 1. A host list that names an address nobody may reach is refused (tests/egress_broker.rs has the rest).
    let mut allowlist_policy = base_shell_policy();
    allowlist_policy.network = NetworkPolicy::Allowlist {
        hosts: vec!["169.254.169.254".to_string()],
        ports: vec![443],
    };
    let payload = serde_json::to_vec(&allowlist_policy).unwrap();
    let out = run_with_payload_fd(
        3,
        &payload,
        &["--policy-fd", "3", "--", "/bin/sh", "-c", "printf ok"],
        &[],
        None,
    );
    assert!(
        !out.status.success(),
        "a listed metadata address must not start anything"
    );

    // 2. On macOS, prove live Seatbelt enforcement of `loopback_only` vs `deny`.
    #[cfg(target_os = "macos")]
    {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback listener");
        let port = listener.local_addr().unwrap().port();
        let port_str = port.to_string();
        let accept_thread = std::thread::spawn(move || {
            let _ = listener.accept();
        });

        // 2a. `loopback_only` permits outbound connection to local loopback listener.
        let mut lb_policy = base_shell_policy();
        lb_policy.network = NetworkPolicy::LoopbackOnly {
            allow_local_ports: Vec::new(),
        };
        let lb_payload = serde_json::to_vec(&lb_policy).unwrap();
        let lb_ok = run_with_payload_fd(
            3,
            &lb_payload,
            &[
                "--policy-fd",
                "3",
                "--",
                "/usr/bin/nc",
                "-z",
                "-G",
                "2",
                "127.0.0.1",
                &port_str,
            ],
            &[],
            None,
        );
        let _ = accept_thread.join();
        assert!(
            lb_ok.status.success(),
            "loopback_only should allow loopback connect, stderr={}",
            String::from_utf8_lossy(&lb_ok.stderr)
        );

        // 2b. `loopback_only` MUST block non-loopback/public IP egress (P1-1 regression test).
        let lb_blocked = run_with_payload_fd(
            3,
            &lb_payload,
            &[
                "--policy-fd",
                "3",
                "--",
                "/usr/bin/nc",
                "-z",
                "-G",
                "2",
                "1.1.1.1",
                "443",
            ],
            &[],
            None,
        );
        assert!(
            !lb_blocked.status.success(),
            "loopback_only MUST block public IP egress (stdout={}, stderr={})",
            String::from_utf8_lossy(&lb_blocked.stdout),
            String::from_utf8_lossy(&lb_blocked.stderr)
        );

        // 2c. `deny` blocks even loopback connections.
        let listener2 =
            std::net::TcpListener::bind("127.0.0.1:0").expect("bind loopback listener 2");
        let port2 = listener2.local_addr().unwrap().port().to_string();
        let deny_policy = base_shell_policy();
        let deny_payload = serde_json::to_vec(&deny_policy).unwrap();
        let deny_blocked = run_with_payload_fd(
            3,
            &deny_payload,
            &[
                "--policy-fd",
                "3",
                "--",
                "/usr/bin/nc",
                "-z",
                "-G",
                "2",
                "127.0.0.1",
                &port2,
            ],
            &[],
            None,
        );
        drop(listener2);
        assert!(
            !deny_blocked.status.success(),
            "deny mode must block loopback connections too"
        );
    }

    // 3. On Linux, `loopback_only` fails closed without a loopback-only network namespace.
    #[cfg(target_os = "linux")]
    {
        let mut lb_policy = base_shell_policy();
        lb_policy.network = NetworkPolicy::LoopbackOnly {
            allow_local_ports: Vec::new(),
        };
        let lb_payload = serde_json::to_vec(&lb_policy).unwrap();
        let out = run_with_payload_fd(
            3,
            &lb_payload,
            &["--policy-fd", "3", "--", "/bin/sh", "-c", "printf ok"],
            &[],
            None,
        );
        assert!(
            !out.status.success(),
            "loopback_only must fail closed on Linux without a dedicated network namespace"
        );
    }
}

#[test]
fn fails_closed_on_bad_cli_and_bad_policy_payloads() {
    // Missing --policy-fd
    let missing = Command::new(sandbox_exec_bin())
        .args(["--", "/bin/sh", "-c", "true"])
        .output()
        .unwrap();
    assert!(!missing.status.success());

    // --policy-fd 0 and --policy-fd 2 rejected
    for fd_str in ["0", "2"] {
        let bad_fd = Command::new(sandbox_exec_bin())
            .args(["--policy-fd", fd_str, "--", "/bin/sh", "-c", "true"])
            .output()
            .unwrap();
        assert!(!bad_fd.status.success());
    }

    // Invalid JSON
    let out = run_with_payload_fd(
        3,
        b"{not valid json",
        &["--policy-fd", "3", "--", "/bin/sh", "-c", "true"],
        &[],
        None,
    );
    assert!(!out.status.success());

    // Unknown field
    let out = run_with_payload_fd(
        3,
        br#"{"version": 1, "allow_everything": true}"#,
        &["--policy-fd", "3", "--", "/bin/sh", "-c", "true"],
        &[],
        None,
    );
    assert!(!out.status.success());

    // Dangerous env key in policy
    let out = run_with_payload_fd(
        3,
        br#"{"version": 1, "env": {"allow_keys": ["LD_PRELOAD"]}}"#,
        &["--policy-fd", "3", "--", "/bin/sh", "-c", "true"],
        &[],
        None,
    );
    assert!(!out.status.success());

    // Oversized payload
    let oversized = vec![b' '; MAX_POLICY_BYTES + 64];
    let out = run_with_payload_fd(
        3,
        &oversized,
        &["--policy-fd", "3", "--", "/bin/sh", "-c", "true"],
        &[],
        None,
    );
    assert!(!out.status.success());
}

#[test]
fn fork_policy_and_rlimits_are_enforced_by_kernel() {
    // 1. With allow_fork = false, spawning a child binary from /bin/sh must fail.
    let mut no_fork = base_shell_policy();
    no_fork.allow_fork = false;
    let payload = serde_json::to_vec(&no_fork).unwrap();
    let out = run_with_payload_fd(
        3,
        &payload,
        &[
            "--policy-fd",
            "3",
            "--",
            "/bin/sh",
            "-c",
            "/bin/echo spawned && printf after",
        ],
        &[],
        None,
    );
    assert!(
        !out.status.success(),
        "forking a child process should fail when allow_fork is false"
    );

    // 2. With allow_fork = true, spawning a child binary succeeds, and rlimits apply.
    let mut with_fork = base_shell_policy();
    with_fork.allow_fork = true;
    with_fork.limits.disable_core_dumps = true;
    with_fork.limits.max_open_files = Some(64);
    let payload = serde_json::to_vec(&with_fork).unwrap();
    let out = run_with_payload_fd(
        3,
        &payload,
        &[
            "--policy-fd",
            "3",
            "--",
            "/bin/sh",
            "-c",
            r#"printf "core=%s nofile=%s sub=%s" "$(ulimit -c)" "$(ulimit -n)" "$(/bin/echo ok)""#,
        ],
        &[],
        None,
    );
    assert!(
        out.status.success(),
        "expected success with allow_fork=true, stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        "core=0 nofile=64 sub=ok"
    );
}

/// `--status-fd`: the launcher says `exec` just before it runs the program (then the descriptor
/// closes on exec), and its error text when it stops first (goat2-host LaunchStatus reads this).
#[test]
fn status_fd_reports_exec_or_the_failure() {
    use std::io::Read;
    for (payload, expected) in [
        (serde_json::to_vec(&base_shell_policy()).unwrap(), "exec\n"),
        (
            b"{not json".to_vec(),
            "goat2-sandbox-exec: policy load failed",
        ),
    ] {
        let mut policy_file = tempfile::tempfile().expect("create policy tempfile");
        policy_file.write_all(&payload).unwrap();
        let (mut status, writer) = std::io::pipe().unwrap();
        // SAFETY: F_DUPFD makes new inheritable descriptors (>= 10) owned by this test.
        let (policy_fd, status_fd) = unsafe {
            (
                libc::fcntl(policy_file.as_raw_fd(), libc::F_DUPFD, 10),
                libc::fcntl(writer.as_raw_fd(), libc::F_DUPFD, 10),
            )
        };
        let mut child = Command::new(sandbox_exec_bin())
            .args([
                "--policy-fd",
                &policy_fd.to_string(),
                "--status-fd",
                &status_fd.to_string(),
            ])
            .args(["--", "/bin/sh", "-c", "printf ok"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn goat2-sandbox-exec");
        // SAFETY: closes the descriptors made above, once each.
        unsafe {
            libc::close(policy_fd);
            libc::close(status_fd);
        }
        drop(writer);
        let mut said = String::new();
        status.read_to_string(&mut said).unwrap();
        child.wait().unwrap();
        assert!(said.starts_with(expected), "{said:?}");
        if expected == "exec\n" {
            assert_eq!(said, "exec\n");
        }
    }
}

/// The host's reading of `--status-fd` (goat2_sandbox::LaunchStatus) with the real launcher: a
/// program that cannot be exec'd is a failed launch even though the launcher said `exec` first, and
/// a program that runs is a started one.
#[test]
fn launch_status_sees_an_exec_failure_after_the_exec_line() {
    for (program, started) in [
        ("/nonexistent/goat2-no-such-program", false),
        ("/bin/sh", true),
    ] {
        let mut policy_file = tempfile::tempfile().expect("create policy tempfile");
        policy_file
            .write_all(&serde_json::to_vec(&base_shell_policy()).unwrap())
            .unwrap();
        let (status, writer) = std::io::pipe().unwrap();
        // SAFETY: F_DUPFD makes new inheritable descriptors (>= 10) owned by this test.
        let (policy_fd, status_fd) = unsafe {
            (
                libc::fcntl(policy_file.as_raw_fd(), libc::F_DUPFD, 10),
                libc::fcntl(writer.as_raw_fd(), libc::F_DUPFD, 10),
            )
        };
        let mut child = Command::new(sandbox_exec_bin())
            .args([
                "--policy-fd",
                &policy_fd.to_string(),
                "--status-fd",
                &status_fd.to_string(),
            ])
            .args(["--", program, "-c", "exit 0"])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .expect("spawn goat2-sandbox-exec");
        // SAFETY: closes the descriptors made above, once each.
        unsafe {
            libc::close(policy_fd);
            libc::close(status_fd);
        }
        drop(writer);
        let answer =
            goat2_sandbox::LaunchStatus::new(Some(status)).wait(std::time::Duration::from_secs(10));
        child.wait().unwrap();
        assert_eq!(answer.is_ok(), started, "{program}: {answer:?}");
        if !started {
            assert!(answer.unwrap_err().contains("exec failed"));
        }
    }
}

/// After the `exec` line nothing is taken as success but the descriptor closing on exec: a launcher
/// that stalls longer than any guessed grace and then fails its exec is a failed start.
#[test]
fn a_stalled_exec_that_then_fails_is_a_failed_start() {
    let (status, writer) = std::io::pipe().unwrap();
    let mut writer_file = std::fs::File::from(std::os::fd::OwnedFd::from(writer));
    let stalled = std::thread::spawn(move || {
        writer_file.write_all(b"exec\n").unwrap();
        std::thread::sleep(std::time::Duration::from_secs(3));
        writer_file
            .write_all(b"goat2-sandbox-exec: exec failed: stalled\n")
            .unwrap();
    });
    let answer =
        goat2_sandbox::LaunchStatus::new(Some(status)).wait(std::time::Duration::from_secs(10));
    stalled.join().unwrap();
    assert!(answer.unwrap_err().contains("exec failed: stalled"));
}

#[test]
fn rejects_home_dir_and_symlink_to_home_in_write_paths_even_without_home_env() {
    use std::os::unix::fs::symlink;

    let home_dir = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.exists())
        .expect("HOME env var must be set to an existing absolute directory in test environment");
    // With HOME unset the launcher only knows the passwd home, so the HOME-unset cases target that one.
    let pw_home = passwd_home();

    let temp = tempfile::tempdir().expect("tempdir");
    let link_to_home = temp.path().join("link_to_home");
    symlink(&pw_home, &link_to_home).expect("create symlink to the passwd home");

    let custom_home = temp.path().join("custom_home");
    std::fs::create_dir(&custom_home).expect("create custom_home");

    let run_exec =
        |write_path: PathBuf, home_override: Option<&str>, remove_home: bool| -> Output {
            let mut policy = base_shell_policy();
            policy.write_paths.push(write_path);
            let payload = serde_json::to_vec(&policy).unwrap();

            let mut policy_file = tempfile::tempfile().expect("create policy tempfile");
            policy_file.write_all(&payload).expect("write policy bytes");
            policy_file.rewind().expect("rewind policy tempfile");
            let src_fd = policy_file.as_raw_fd();

            let mut cmd = Command::new(sandbox_exec_bin());
            cmd.args(["--policy-fd", "3", "--", "/bin/sh", "-c", "printf ok"]);
            if remove_home {
                cmd.env_remove("HOME");
            }
            if let Some(val) = home_override {
                cmd.env("HOME", val);
            }
            // SAFETY: `pre_exec` only calls async-signal-safe `dup2`/`fcntl` to place
            // the policy descriptor at fd 3 without `FD_CLOEXEC`.
            unsafe {
                cmd.pre_exec(move || {
                    if src_fd != 3 && libc::dup2(src_fd, 3) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    let flags = libc::fcntl(3, libc::F_GETFD);
                    if flags < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    if libc::fcntl(3, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                    Ok(())
                });
            }
            let output = cmd.output().expect("spawn goat2-sandbox-exec");
            drop(policy_file);
            output
        };

    // 1. Direct $HOME in write_paths with normal env (launcher clears env before apply_os_sandbox).
    let out_direct = run_exec(home_dir.clone(), None, false);
    let stderr_direct = String::from_utf8_lossy(&out_direct.stderr);
    assert!(
        !out_direct.status.success(),
        "goat2-sandbox-exec must reject $HOME in write_paths at runtime (stdout={:?}, stderr={stderr_direct:?})",
        String::from_utf8_lossy(&out_direct.stdout)
    );
    assert!(
        stderr_direct.contains("invalid path") && stderr_direct.contains("write_paths"),
        "expected InvalidPath for write_paths in stderr, got: {stderr_direct:?}"
    );

    // 2. The passwd home in write_paths with HOME removed from launcher env (tests getpwuid_r fallback).
    let out_no_home = run_exec(pw_home.clone(), None, true);
    let stderr_no_home = String::from_utf8_lossy(&out_no_home.stderr);
    assert!(
        !out_no_home.status.success(),
        "goat2-sandbox-exec must reject user home even with HOME unset (stdout={:?}, stderr={stderr_no_home:?})",
        String::from_utf8_lossy(&out_no_home.stdout)
    );
    assert!(
        stderr_no_home.contains("invalid path") && stderr_no_home.contains("write_paths"),
        "expected InvalidPath for write_paths in stderr, got: {stderr_no_home:?}"
    );

    // 3. Symlink pointing to the passwd home with HOME removed from launcher env.
    let out_symlink = run_exec(link_to_home, None, true);
    let stderr_symlink = String::from_utf8_lossy(&out_symlink.stderr);
    assert!(
        !out_symlink.status.success(),
        "goat2-sandbox-exec must reject a symlink to the passwd home even with HOME unset (stdout={:?}, stderr={stderr_symlink:?})",
        String::from_utf8_lossy(&out_symlink.stdout)
    );
    assert!(
        stderr_symlink.contains("invalid path") && stderr_symlink.contains("write_paths"),
        "expected InvalidPath for write_paths in stderr, got: {stderr_symlink:?}"
    );

    // 4. Custom HOME env override distinct from passwd home must also be rejected pre-clear.
    let custom_home_str = custom_home.to_string_lossy().into_owned();
    let out_custom = run_exec(custom_home, Some(&custom_home_str), false);
    let stderr_custom = String::from_utf8_lossy(&out_custom.stderr);
    assert!(
        !out_custom.status.success(),
        "goat2-sandbox-exec must reject custom $HOME in write_paths before env clear (stdout={:?}, stderr={stderr_custom:?})",
        String::from_utf8_lossy(&out_custom.stdout)
    );
    assert!(
        stderr_custom.contains("invalid path") && stderr_custom.contains("write_paths"),
        "expected InvalidPath for write_paths in stderr, got: {stderr_custom:?}"
    );

    // 5. The passwd home stays protected while HOME names another folder (as on the lidge CI slots).
    let out_pw_other_home = run_exec(pw_home, Some(&custom_home_str), false);
    let stderr_pw_other_home = String::from_utf8_lossy(&out_pw_other_home.stderr);
    assert!(
        !out_pw_other_home.status.success(),
        "goat2-sandbox-exec must reject the passwd home while HOME points elsewhere (stdout={:?}, stderr={stderr_pw_other_home:?})",
        String::from_utf8_lossy(&out_pw_other_home.stdout)
    );
    assert!(
        stderr_pw_other_home.contains("invalid path")
            && stderr_pw_other_home.contains("write_paths"),
        "expected InvalidPath for write_paths in stderr, got: {stderr_pw_other_home:?}"
    );

    // 6. A subdirectory inside $HOME remains writable as intended.
    let home_subdir = temp.path().join("allowed_subdir");
    std::fs::create_dir(&home_subdir).expect("create allowed_subdir");
    let out_ok = run_exec(home_subdir, None, true);
    #[cfg(target_os = "linux")]
    userns::assert_ran_or_unprotectable(&out_ok, "ok", "a folder inside home");
    #[cfg(not(target_os = "linux"))]
    assert!(
        out_ok.status.success(),
        "non-root writable directory must still succeed when HOME is unset: stderr={:?}",
        String::from_utf8_lossy(&out_ok.stderr)
    );
    #[cfg(not(target_os = "linux"))]
    assert_eq!(String::from_utf8_lossy(&out_ok.stdout), "ok");
}

/// The profile has rules for the names of credential files, so it holds for files at any depth, for files made after the
/// launch and for every way to a file.
#[cfg(target_os = "macos")]
#[test]
fn credential_names_in_a_home_stay_closed_at_any_depth_and_after_the_launch() {
    let dir = tempfile::tempdir().unwrap();
    let base = std::fs::canonicalize(dir.path()).unwrap();
    let home = base.join("home");
    let disk = base.join("disk");
    let deep = "Documents/project/a/b/c/d/e/f";
    for folder in [home.join(deep), home.join("Library/한글"), disk.clone()] {
        std::fs::create_dir_all(folder).unwrap();
    }
    std::os::unix::fs::symlink(&disk, home.join("Downloads")).unwrap();
    let closed = [
        format!("{deep}/service.macaroon"),
        "Documents/project/.npmrc".into(),
        "Documents/project/svc-firebase-adminsdk-1.json".into(),
        "Documents/account-recovery-codes.txt".into(),
        "Library/한글/비밀.psafe3".into(),
        "Downloads/login.keychain-db".into(),
        "work.npmrc".into(),
        "_netrc".into(),
    ];
    let open = [
        "Documents/project/notes.txt",
        "Documents/project/my-npmrc",
        "Downloads/readme",
        "Library/plain",
    ];
    let files = closed.iter().map(String::as_str).chain(open);
    for file in files {
        std::fs::write(home.join(file), "content").unwrap();
    }
    std::os::unix::fs::symlink(
        home.join("Documents/project/.npmrc"),
        home.join("Documents/project/alias"),
    )
    .unwrap();

    let mut policy = base_shell_policy();
    policy.allow_fork = true;
    policy.read_paths.push(home.clone());
    policy.write_paths = vec![home.join("Documents/project"), disk.clone()];
    policy
        .env
        .set
        .insert("HOME".into(), home.to_str().unwrap().into());
    let run = |script: String| {
        let payload = serde_json::to_vec(&policy).unwrap();
        let args = ["--policy-fd", "9", "--", "/bin/sh", "-c", &script];
        let output = run_with_payload_fd(9, &payload, &args, &[], None);
        (
            output.status.success(),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    };
    let at = |file: &str| format!("'{}'", home.join(file).display());
    for file in open {
        let (ok, stderr) = run(format!("/bin/cat {}", at(file)));
        assert!(ok, "{file}: {stderr}");
    }
    let mut refused: Vec<String> = closed
        .iter()
        .map(|file| format!("/bin/cat {}", at(file)))
        .collect();
    refused.extend([
        format!("/bin/cat {}", at("Documents/project/alias")),
        format!("/bin/cat {}", at("Documents/project/.NPMRC")),
        format!("/bin/cat '{}/login.keychain-db'", disk.display()),
        format!("echo x > {}", at("Documents/project/new.macaroon")),
        format!("echo x > '{}/new.macaroon'", disk.display()),
        format!(
            "/bin/mv {} {}",
            at("Documents/project/.npmrc"),
            at("Documents/project/plain")
        ),
        format!(
            "/bin/ln {} {}",
            at("Documents/project/.npmrc"),
            at("Documents/project/plain")
        ),
    ]);
    for script in refused {
        let (ok, stderr) = run(script.clone());
        assert!(!ok, "allowed: {script}");
        assert!(
            stderr.contains("Operation not permitted"),
            "{script}: {stderr}"
        );
    }
    // Writing next to them still works.
    let (ok, stderr) = run(format!("echo x > {}", at("Documents/project/new.txt")));
    assert!(ok, "{stderr}");
}
