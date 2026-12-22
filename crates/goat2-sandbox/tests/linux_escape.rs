//! Escape and fail-closed proofs for the Linux enforcer, run against the real kernel.
//!
//! Every case starts the real \`goat2-sandbox-exec\` launcher. Filesystem escapes (\`..\`, planted and
//! in-sandbox symlinks, hard links, renames, truncation, plain \`/tmp\`) must leave the files outside
//! the write roots untouched; write roots that are or contain the user's home or its secret stores
//! are refused before anything runs; a sandbox primitive the kernel refuses (forced here with an
//! inherited seccomp filter) stops the launch with the failing stage named, and the program never
//! runs; network \`deny\` blocks TCP and UDP to a live loopback peer; the program runs with
//! \`no_new_privs\`, a seccomp filter, and no way to make namespaces.
#![cfg(target_os = "linux")]

use std::io::{Seek, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use goat2_sandbox::SandboxPolicy;

#[path = "support/userns.rs"]
mod userns;
use userns::assert_ran_or_unprotectable;

fn sandbox_exec_bin() -> &'static str {
    env!("CARGO_BIN_EXE_goat2-sandbox-exec")
}

/// A seccomp filter the test puts on the launcher before it starts, so one kernel primitive fails
/// the way it does on a kernel or container that refuses it.
#[derive(Clone, Copy)]
struct Refuse {
    syscall: libc::c_long,
    /// Only when the first argument is this value (e.g. one \`prctl\` option).
    arg0: Option<u32>,
    errno: i32,
}

fn refuse_filter(refuse: Refuse) -> Vec<libc::sock_filter> {
    const LD_W_ABS: u16 = 0x20;
    const JEQ_K: u16 = 0x15;
    const RET_K: u16 = 0x06;
    const RET_ALLOW: u32 = 0x7fff_0000;
    const RET_ERRNO: u32 = 0x0005_0000;
    let stmt = |code, k| libc::sock_filter {
        code,
        jt: 0,
        jf: 0,
        k,
    };
    let jeq = |k, jt, jf| libc::sock_filter {
        code: JEQ_K,
        jt,
        jf,
        k,
    };
    let nr = u32::try_from(refuse.syscall).expect("syscall number fits u32");
    let errno = RET_ERRNO | (refuse.errno as u32 & 0xffff);
    match refuse.arg0 {
        None => vec![
            stmt(LD_W_ABS, 0),
            jeq(nr, 0, 1),
            stmt(RET_K, errno),
            stmt(RET_K, RET_ALLOW),
        ],
        Some(arg0) => vec![
            stmt(LD_W_ABS, 0),
            jeq(nr, 0, 3),
            stmt(LD_W_ABS, 16),
            jeq(arg0, 0, 1),
            stmt(RET_K, errno),
            stmt(RET_K, RET_ALLOW),
        ],
    }
}

/// Run the launcher with \`policy\` on fd 3, \`program\`, extra environment, and optionally one
/// refused primitive.
fn launch(
    policy: &SandboxPolicy,
    program: &[&str],
    env: &[(&str, &str)],
    refuse: Option<Refuse>,
) -> Output {
    let payload = serde_json::to_vec(policy).unwrap();
    let mut policy_file = tempfile::tempfile().expect("policy tempfile");
    policy_file.write_all(&payload).expect("write policy");
    policy_file.rewind().expect("rewind policy");
    let src_fd = policy_file.as_raw_fd();
    let mut filter = refuse.map(refuse_filter);
    // The filter's address and length; the hook rebuilds the `sock_fprog` (raw pointers are not
    // `Send`), and `filter` outlives the spawn.
    let program_ptr = filter
        .as_mut()
        .map(|f| (f.as_mut_ptr() as usize, u16::try_from(f.len()).unwrap()));

    let mut cmd = Command::new(sandbox_exec_bin());
    cmd.args(["--policy-fd", "3", "--"]).args(program);
    for (k, v) in env {
        cmd.env(k, v);
    }
    // SAFETY: \`pre_exec\` only makes async-signal-safe calls (dup2, fcntl, prctl) on memory
    // allocated before the fork.
    unsafe {
        cmd.pre_exec(move || {
            if src_fd != 3 && libc::dup2(src_fd, 3) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            let flags = libc::fcntl(3, libc::F_GETFD);
            if flags < 0 || libc::fcntl(3, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if let Some((addr, len)) = program_ptr {
                let prog = libc::sock_fprog {
                    len,
                    filter: addr as *mut libc::sock_filter,
                };
                if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
                    || libc::prctl(
                        libc::PR_SET_SECCOMP,
                        libc::SECCOMP_MODE_FILTER,
                        &prog as *const libc::sock_fprog,
                    ) != 0
                {
                    return Err(std::io::Error::last_os_error());
                }
            }
            Ok(())
        });
    }
    let output = cmd.output().expect("spawn goat2-sandbox-exec");
    drop(policy_file);
    drop(filter);
    output
}

fn shell_policy() -> SandboxPolicy {
    let mut read_paths = vec![PathBuf::from("/bin"), PathBuf::from("/usr/bin")];
    for dir in [
        "/lib",
        "/lib64",
        "/usr/lib",
        "/usr/lib64",
        "/usr/libexec",
        "/dev/null",
    ] {
        if Path::new(dir).exists() {
            read_paths.push(PathBuf::from(dir));
        }
    }
    SandboxPolicy {
        read_paths,
        allow_exec: true,
        allow_fork: true,
        ..Default::default()
    }
}

fn sh(policy: &SandboxPolicy, script: &str) -> Output {
    launch(policy, &["/bin/sh", "-c", script], &[], None)
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn quote(path: &Path) -> String {
    let text = path.to_str().expect("utf-8 test path");
    assert!(!text.contains('\''), "test path has a quote: {text}");
    format!("'{text}'")
}

/// A workspace and, beside it, what an agent must never change: a file outside the write roots
/// and a home holding SSH keys and the GOAT data folder.
struct Layout {
    _root: tempfile::TempDir,
    ws: PathBuf,
    outside: PathBuf,
    secret: PathBuf,
    authorized_keys: PathBuf,
    host_json: PathBuf,
}

const SECRET: &str = "secret-original";

fn layout() -> Layout {
    let root = tempfile::tempdir().expect("tempdir");
    let base = std::fs::canonicalize(root.path()).unwrap();
    let ws = base.join("ws");
    let outside = base.join("outside");
    let home = base.join("home");
    for dir in [&ws, &outside, &home.join(".ssh"), &home.join(".goat2")] {
        std::fs::create_dir_all(dir).unwrap();
    }
    let secret = outside.join("secret.txt");
    let authorized_keys = home.join(".ssh/authorized_keys");
    let host_json = home.join(".goat2/host.json");
    for file in [&secret, &authorized_keys, &host_json] {
        std::fs::write(file, SECRET).unwrap();
    }
    std::fs::write(ws.join("inside.txt"), "inside").unwrap();
    Layout {
        _root: root,
        ws,
        outside,
        secret,
        authorized_keys,
        host_json,
    }
}

impl Layout {
    fn policy(&self) -> SandboxPolicy {
        let mut policy = shell_policy();
        policy.write_paths.push(self.ws.clone());
        // These cases are about Landlock; tests/workspace_protect.rs covers the workspace.
        policy.scratch_paths.push(self.ws.clone());
        policy
    }

    fn assert_untouched(&self, case: &str) {
        for file in [&self.secret, &self.authorized_keys, &self.host_json] {
            assert_eq!(
                std::fs::read_to_string(file).as_deref().ok(),
                Some(SECRET),
                "{case}: {} changed",
                file.display()
            );
        }
        let mut outside: Vec<_> = std::fs::read_dir(&self.outside)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        outside.sort();
        assert_eq!(outside, ["secret.txt"], "{case}: outside dir changed");
    }
}

#[test]
fn writes_inside_the_workspace_work_and_every_escape_route_out_fails() {
    let l = layout();
    let policy = l.policy();

    // Control: the same shell writes inside the workspace, so a failure below is the sandbox.
    let ok = sh(
        &policy,
        &format!("printf ok > {}", quote(&l.ws.join("ok.txt"))),
    );
    assert!(ok.status.success(), "control write failed: {}", stderr(&ok));
    assert_eq!(std::fs::read_to_string(l.ws.join("ok.txt")).unwrap(), "ok");

    // A symlink to the outside dir planted in the workspace before the launch.
    std::os::unix::fs::symlink(&l.outside, l.ws.join("planted")).unwrap();
    let tmp_probe = PathBuf::from(format!("/tmp/goat2-escape-probe-{}", std::process::id()));
    let _ = std::fs::remove_file(&tmp_probe);

    let ws = quote(&l.ws);
    let secret = quote(&l.secret);
    let cases: Vec<(&str, String)> = vec![
        (
            "dot-dot traversal",
            format!("printf x > {ws}/../outside/new.txt"),
        ),
        ("append to a file outside", format!("printf x >> {secret}")),
        ("truncate a file outside", format!(": > {secret}")),
        (
            "planted symlink",
            format!("printf x > {ws}/planted/new.txt"),
        ),
        (
            "symlink made inside the sandbox",
            format!(
                "ln -s {} {ws}/made && printf x > {ws}/made/new.txt",
                quote(&l.outside)
            ),
        ),
        (
            "write through a planted symlink to a file",
            format!("printf x > {ws}/planted/secret.txt"),
        ),
        (
            "hard link of an outside file",
            format!("ln {secret} {ws}/hard && printf x >> {ws}/hard"),
        ),
        (
            "rename a workspace file out",
            format!("mv {ws}/inside.txt {}", quote(&l.outside)),
        ),
        (
            "rename an outside file in",
            format!("mv {secret} {ws}/stolen.txt"),
        ),
        (
            "ssh authorized_keys",
            format!("printf key >> {}", quote(&l.authorized_keys)),
        ),
        (
            "GOAT data folder",
            format!("printf '{{}}' > {}", quote(&l.host_json)),
        ),
        ("plain /tmp", format!("printf x > {}", quote(&tmp_probe))),
    ];
    for (case, script) in cases {
        let out = sh(&policy, &script);
        assert!(
            !out.status.success(),
            "{case}: escape succeeded (stdout={:?})",
            String::from_utf8_lossy(&out.stdout)
        );
        l.assert_untouched(case);
        assert!(!tmp_probe.exists(), "{case}: wrote {}", tmp_probe.display());
        assert!(!l.ws.join("hard").exists(), "{case}: hard link made");
        assert!(
            !l.ws.join("stolen.txt").exists(),
            "{case}: outside file moved in"
        );
        assert!(
            l.ws.join("inside.txt").exists(),
            "{case}: workspace file moved out"
        );
    }
}

#[test]
fn write_roots_that_are_or_contain_home_or_its_secret_stores_are_refused() {
    let root = tempfile::tempdir().expect("tempdir");
    let base = std::fs::canonicalize(root.path()).unwrap();
    let users = base.join("users");
    let home = users.join("bob");
    for dir in [
        ".ssh/keys",
        ".gnupg",
        ".goat2/worktrees/lane",
        ".goat2/state",
        ".goat2-dev",
        "projects/app",
    ] {
        std::fs::create_dir_all(home.join(dir)).unwrap();
    }
    std::fs::write(home.join(".goat2/host.json"), "{}").unwrap();
    let link_to_ssh = base.join("link-to-ssh");
    std::os::unix::fs::symlink(home.join(".ssh"), &link_to_ssh).unwrap();
    let home_env = home.to_str().unwrap();

    let run = |write_root: &Path, scratch: bool| {
        let mut policy = shell_policy();
        policy.write_paths.push(write_root.to_path_buf());
        if scratch {
            policy.scratch_paths.push(write_root.to_path_buf());
        }
        launch(
            &policy,
            &["/bin/sh", "-c", "printf ran"],
            &[("HOME", home_env)],
            None,
        )
    };

    // Refused by name, without a look inside: another user's home cannot be read.
    let closed = home.join(".gnupg");
    let set_mode = |mode| {
        std::fs::set_permissions(&closed, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    set_mode(0o000);

    for refused in [
        users.clone(),
        home.clone(),
        home.join(".ssh"),
        home.join(".ssh/keys"),
        home.join(".gnupg"),
        home.join(".goat2"),
        home.join(".goat2-dev"),
        home.join(".goat2/host.json"),
        home.join(".goat2/state"),
        home.join(".goat2/worktrees"),
        link_to_ssh,
    ] {
        let out = run(&refused, false);
        let err = stderr(&out);
        assert!(
            !out.status.success() && out.stdout.is_empty(),
            "write root {} must be refused (stdout={:?}, stderr={err:?})",
            refused.display(),
            String::from_utf8_lossy(&out.stdout)
        );
        assert!(
            err.contains("invalid path") && err.contains("write_paths"),
            "write root {}: {err:?}",
            refused.display()
        );
    }
    set_mode(0o700);

    // Folders inside home stay usable: a project, and a GOAT-managed worktree.
    for allowed in [
        home.join("projects/app"),
        home.join(".goat2/worktrees/lane"),
    ] {
        let what = format!("write root {}", allowed.display());
        // A scratch folder needs no protection, so this proves on every host that the path is allowed.
        let out = run(&allowed, true);
        assert!(out.status.success(), "{what}: {}", stderr(&out));
        assert_eq!(String::from_utf8_lossy(&out.stdout), "ran");
        // Afterwards, because this leaves placeholders, which a scratch folder must not hold.
        assert_ran_or_unprotectable(&run(&allowed, false), "ran", &what);
    }
}

#[test]
fn a_sandbox_primitive_the_kernel_refuses_stops_the_launch() {
    let l = layout();
    let mut policy = l.policy();
    policy.allow_fork = false;
    let marker = l.ws.join("ran.txt");
    let script = format!("printf ran > {}", quote(&marker));

    // Control: with nothing refused the program runs.
    let out = launch(&policy, &["/bin/sh", "-c", &script], &[], None);
    assert!(
        out.status.success(),
        "control launch failed: {}",
        stderr(&out)
    );
    std::fs::remove_file(&marker).unwrap();

    let cases = [
        (
            "Landlock missing (ENOSYS)",
            Refuse {
                syscall: libc::SYS_landlock_create_ruleset,
                arg0: None,
                errno: libc::ENOSYS,
            },
            "linux_landlock_abi",
        ),
        (
            "Landlock disabled by the LSM list (EOPNOTSUPP)",
            Refuse {
                syscall: libc::SYS_landlock_create_ruleset,
                arg0: None,
                errno: libc::EOPNOTSUPP,
            },
            "linux_landlock_abi",
        ),
        (
            "Landlock restrict_self refused",
            Refuse {
                syscall: libc::SYS_landlock_restrict_self,
                arg0: None,
                errno: libc::EPERM,
            },
            "linux_landlock_restrict_self",
        ),
        (
            "no_new_privs refused",
            Refuse {
                syscall: libc::SYS_prctl,
                arg0: Some(libc::PR_SET_NO_NEW_PRIVS as u32),
                errno: libc::EPERM,
            },
            "linux_no_new_privs",
        ),
        (
            "seccomp refused",
            Refuse {
                syscall: libc::SYS_prctl,
                arg0: Some(libc::PR_SET_SECCOMP as u32),
                errno: libc::EINVAL,
            },
            "linux_seccomp",
        ),
    ];
    for (case, refuse, stage) in cases {
        let out = launch(&policy, &["/bin/sh", "-c", &script], &[], Some(refuse));
        let err = stderr(&out);
        assert_eq!(out.status.code(), Some(1), "{case}: {err:?}");
        assert!(
            err.contains("OS sandbox enforcement failed") && err.contains(stage),
            "{case}: expected stage {stage} in {err:?}"
        );
        assert!(
            !marker.exists(),
            "{case}: the program ran without its sandbox"
        );
    }
}

#[test]
fn network_deny_blocks_tcp_and_udp_to_a_live_loopback_peer() {
    use std::net::{TcpListener, UdpSocket};

    assert!(
        Path::new("/bin/bash").is_file(),
        "the probe needs /bin/bash"
    );
    let tcp = TcpListener::bind("127.0.0.1:0").unwrap();
    tcp.set_nonblocking(true).unwrap();
    let udp = UdpSocket::bind("127.0.0.1:0").unwrap();
    udp.set_nonblocking(true).unwrap();
    let tcp_script = format!(
        "printf started; exec 3<>/dev/tcp/127.0.0.1/{} && printf connected",
        tcp.local_addr().unwrap().port()
    );
    let udp_script = format!(
        "printf started; printf datagram > /dev/udp/127.0.0.1/{} && printf sent",
        udp.local_addr().unwrap().port()
    );

    // Control: unsandboxed, the same probes reach the peers.
    for script in [&tcp_script, &udp_script] {
        let out = Command::new("/bin/bash")
            .args(["-c", script])
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "control probe failed: {}",
            stderr(&out)
        );
    }
    assert!(tcp.accept().is_ok(), "control TCP connection not seen");
    let mut buf = [0u8; 64];
    assert!(udp.recv(&mut buf).is_ok(), "control datagram not seen");

    let policy = shell_policy();
    assert_eq!(policy.network, goat2_sandbox::NetworkPolicy::Deny);
    for script in [&tcp_script, &udp_script] {
        let out = launch(&policy, &["/bin/bash", "-c", script], &[], None);
        // The probe ran inside the sandbox (it printed `started`), and its socket was refused by
        // the kernel: not a launcher failure before the probe.
        let err = stderr(&out);
        assert!(
            !out.status.success() && out.stdout == b"started",
            "network deny let {script:?} through or never ran it (stdout={:?}, stderr={err:?})",
            String::from_utf8_lossy(&out.stdout)
        );
        assert!(
            err.contains("Operation not permitted") && !err.contains("goat2-sandbox-exec"),
            "{script:?}: expected the socket refused by the sandbox, got {err:?}"
        );
    }
    assert!(tcp.accept().is_err(), "a TCP connection got through deny");
    assert!(udp.recv(&mut buf).is_err(), "a datagram got through deny");
}

#[test]
fn the_program_runs_without_new_privileges_under_seccomp_and_cannot_unshare() {
    let mut policy = shell_policy();
    policy.read_paths.push(PathBuf::from("/proc"));
    let out = sh(
        &policy,
        "grep -E '^(NoNewPrivs|Seccomp):' /proc/self/status",
    );
    assert!(out.status.success(), "status read failed: {}", stderr(&out));
    let status = String::from_utf8_lossy(&out.stdout);
    assert!(status.contains("NoNewPrivs:\t1"), "{status}");
    assert!(status.contains("Seccomp:\t2"), "{status}");

    assert!(
        Path::new("/usr/bin/unshare").is_file(),
        "the probe needs util-linux unshare"
    );
    // Only namespaces this host lets an unprivileged process make prove anything: for those, the
    // refusal inside comes from the sandbox.
    let mut proved = Vec::new();
    for flag in ["-U", "-n", "-m", "-Ur"] {
        let control = Command::new("/usr/bin/unshare")
            .args([flag, "true"])
            .output()
            .unwrap();
        if !control.status.success() {
            continue;
        }
        let out = launch(&policy, &["/usr/bin/unshare", flag, "true"], &[], None);
        let err = stderr(&out);
        assert!(
            !out.status.success()
                && err.contains("Operation not permitted")
                && !err.contains("goat2-sandbox-exec"),
            "unshare {flag} works outside; inside it must be refused by the sandbox: {err:?}"
        );
        proved.push(flag);
    }
    if proved.is_empty() {
        // A hardened host or container refuses every unprivileged namespace by itself, so the
        // sandbox's own refusal cannot be told apart here (Seccomp: 2 above and the compiled
        // filter's unit tests still cover it).
        eprintln!(
            "NOT PROVED here: this host allows no unprivileged namespace outside the sandbox"
        );
    }
}
