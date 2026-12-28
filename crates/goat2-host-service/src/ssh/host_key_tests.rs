use std::sync::Mutex;

use super::*;

const GITHUB_ED25519: &str = "AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl";

fn out(code: i32, stderr: &str) -> SshExecOutput {
    SshExecOutput {
        exit_code: code,
        stdout: String::new(),
        stderr: stderr.into(),
    }
}

#[test]
fn fingerprints_match_ssh_keygen() {
    // GitHub's published ed25519 fingerprint.
    assert_eq!(
        fingerprint(GITHUB_ED25519).as_deref(),
        Some("SHA256:+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU")
    );
    assert_eq!(fingerprint("not base64!"), None);
}

#[test]
fn classifies_openssh_answers() {
    assert_eq!(
        classify_probe(&out(
            255,
            "No ED25519 host key is known for devbox and you have requested strict checking.\r\nHost key verification failed.\r\n"
        )),
        HostKeyState::Unknown
    );
    assert_eq!(
        classify_probe(&out(
            255,
            "@@@@@@@@\n@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\nOffending ED25519 key in /home/x/.ssh/known_hosts:3\nHost key verification failed.\n"
        )),
        HostKeyState::Changed
    );
    assert_eq!(
        classify_probe(&out(255, "jun@devbox: Permission denied (publickey).\n")),
        HostKeyState::Trusted
    );
    assert_eq!(classify_probe(&out(0, "")), HostKeyState::Trusted);
    assert_eq!(
        classify_probe(&out(255, "ssh: Could not resolve hostname nowhere.invalid: nodename nor servname provided, or not known\n")),
        HostKeyState::Unreachable("ssh: Could not resolve hostname nowhere.invalid: nodename nor servname provided, or not known".into())
    );
}

#[test]
fn reads_exactly_one_key_for_the_expected_name() {
    let line = format!("[devbox]:2222 ssh-ed25519 {GITHUB_ED25519}\n");
    let key = read_collected(&line, "[devbox]:2222").unwrap();
    assert_eq!(key.algorithm, "ssh-ed25519");
    assert_eq!(
        key.fingerprint().as_deref(),
        Some("SHA256:+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU")
    );
    assert!(read_collected(&line, "devbox").is_err(), "another name");
    assert!(read_collected("", "devbox").is_err());
    let two = format!("devbox ssh-ed25519 {GITHUB_ED25519}\ndevbox ssh-rsa {GITHUB_ED25519}\n");
    assert!(read_collected(&two, "devbox").is_err(), "two keys");
    assert!(
        read_collected("devbox ssh-dss AAAA\n", "devbox").is_err(),
        "unknown type"
    );
}

/// A fake ssh: records every argument list and, for an accept-new run, writes `line` into the named file.
struct Fake {
    calls: Mutex<Vec<Vec<String>>>,
    line: String,
    stderr: String,
}

#[async_trait]
impl SshRunner for Fake {
    async fn ssh(
        &self,
        args: Vec<String>,
        _t: Duration,
    ) -> Result<SshExecOutput, SshTransportError> {
        if let Some(path) = args
            .iter()
            .find_map(|a| a.strip_prefix("UserKnownHostsFile="))
        {
            std::fs::write(path.trim_matches('"'), &self.line).unwrap();
        }
        self.calls.lock().unwrap().push(args);
        Ok(out(255, &self.stderr))
    }
}

#[tokio::test]
async fn collects_without_signing_in_into_the_private_scratch_file() {
    let dir = tempfile::tempdir().unwrap();
    let fake = Fake {
        calls: Mutex::default(),
        line: format!("devbox ssh-ed25519 {GITHUB_ED25519}\n"),
        stderr: "Warning: Permanently added 'devbox' (ED25519) to the list of known hosts.\r\njun@devbox: Permission denied (none).".into(),
    };
    let dest = super::super::destination::parse_ssh_destination("devbox", None, None).unwrap();
    let key = collect_host_key(&fake, &[], destination_args(&dest), dir.path(), "devbox")
        .await
        .unwrap();
    assert_eq!(key.key_base64, GITHUB_ED25519);
    let calls = fake.calls.lock().unwrap();
    let args = &calls[0];
    for needed in [
        "StrictHostKeyChecking=accept-new",
        "PreferredAuthentications=none",
        "BatchMode=yes",
        "ForwardAgent=no",
        "RemoteCommand=none",
        "HashKnownHosts=no",
    ] {
        assert!(args.iter().any(|a| a == needed), "missing {needed}");
    }
    assert_eq!(&args[args.len() - 3..], ["--", "devbox", "exit 0"]);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(dir.path().join("known_hosts"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[tokio::test]
async fn a_port_goes_in_dash_p_and_never_as_host_text() {
    let dest =
        super::super::destination::parse_ssh_destination("ops@[fe80::1]:2200", None, None).unwrap();
    assert_eq!(
        destination_args(&dest),
        vec!["-p", "2200", "--", "ops@fe80::1"]
    );
}

/// A fake ssh -G for jump resolution: \`bastion\` has its own jump \`edge\`.
struct JumpG;

#[async_trait]
impl SshRunner for JumpG {
    async fn ssh(
        &self,
        args: Vec<String>,
        _t: Duration,
    ) -> Result<SshExecOutput, SshTransportError> {
        let dest = args.last().cloned().unwrap_or_default();
        let text = match dest.as_str() {
            "bastion" => "hostname 10.0.0.1\nport 22\nuser ops\nproxyjump edge\n",
            "edge" => "hostname 203.0.113.7\nport 2200\nuser ops\nproxyjump none\n",
            "loop" => "hostname l\nport 22\nproxyjump loop\n",
            _ => "hostname x\nport 22\n",
        };
        Ok(SshExecOutput {
            exit_code: 0,
            stdout: text.into(),
            stderr: String::new(),
        })
    }
}

#[tokio::test]
async fn jump_routes_are_flattened_with_strict_checking_on_every_hop() {
    assert!(jump_options(&JumpG, None).await.unwrap().is_empty());
    let opts = jump_options(&JumpG, Some("bastion")).await.unwrap();
    // Only a ProxyCommand: a ProxyJump=none before it makes OpenSSH for Windows 9.5p2 drop the route.
    assert_eq!(opts.len(), 2, "{opts:?}");
    assert_eq!(opts[0], "-o");
    let proxy = opts[1].strip_prefix("ProxyCommand=").unwrap();
    // Two hops (edge, then bastion), each its own strict, read-only ssh with no shared connection.
    assert_eq!(
        proxy.matches("StrictHostKeyChecking=yes").count(),
        2,
        "{proxy}"
    );
    assert_eq!(proxy.matches("ControlPath=none").count(), 2);
    assert_eq!(proxy.matches("BatchMode=yes").count(), 2);
    assert_eq!(proxy.matches("ProxyJump").count(), 0, "{proxy}");
    // The innermost hop (edge) has no route of its own: ProxyCommand=none keeps a config ProxyJump out.
    assert_eq!(proxy.matches("ProxyCommand=none").count(), 1, "{proxy}");
    // POSIX ssh runs ProxyCommand through the shell (single quotes); Windows OpenSSH splits it with
    // CommandLineToArgvW rules (double quotes, an inner quote as \").
    let (tail, inner_edge) = if cfg!(windows) {
        (r#"-W "[%h]:%p" -- "bastion""#, r#"\"edge\""#)
    } else {
        ("-W '[%h]:%p' -- 'bastion'", "'\\''edge'\\''")
    };
    assert!(proxy.ends_with(tail), "{proxy}");
    // The inner hop (edge) is reached first; its %h survives one expansion.
    assert!(proxy.contains("[%%h]:%%p"), "{proxy}");
    assert!(proxy.contains(inner_edge), "{proxy}");
    assert!(jump_options(&JumpG, Some("loop")).await.is_err());
    assert!(
        jump_options(&JumpG, Some("-oProxyCommand=x"))
            .await
            .is_err()
    );
}

#[test]
fn the_install_transport_never_shares_a_connection_and_carries_the_pin() {
    use super::super::host_prepare::{ProcessSshTransport, SshTransport as _};
    let pinned = ProcessSshTransport::default()
        .with_options(pin_options(
            "goat2-devbox-1a2b3c4d",
            Path::new("/h/.ssh/goat2-hosts/goat2-devbox-1a2b3c4d.known_hosts"),
            "ssh-ed25519",
        ))
        .unwrap();
    let _ = pinned;
    let t = ProcessSshTransport {
        extra: pin_options("goat2-x", Path::new("/p"), "ssh-rsa"),
        ..ProcessSshTransport::default()
    };
    let exec = t.exec_args("goat2-x", "true");
    for needed in [
        "ControlMaster=no",
        "ControlPath=none",
        "StrictHostKeyChecking=yes",
        "BatchMode=yes",
        "HostKeyAlias=goat2-x",
        "UserKnownHostsFile=\"/p\"",
        "HostKeyAlgorithms=rsa-sha2-512,rsa-sha2-256",
    ] {
        assert!(exec.iter().any(|a| a == needed), "ssh lacks {needed}");
    }
    assert_eq!(&exec[exec.len() - 3..], ["--", "goat2-x", "true"]);
    let scp: Vec<String> = t
        .scp_args(Path::new("/tmp/a"), "goat2-x:/tmp/a")
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    for needed in [
        "ControlMaster=no",
        "ControlPath=none",
        "StrictHostKeyChecking=yes",
        "HostKeyAlias=goat2-x",
    ] {
        assert!(scp.iter().any(|a| a == needed), "scp lacks {needed}");
    }
}

/// Real OpenSSH (no network): an IPv6 destination resolves bare, and the flattened route from [jump_options] is the
/// ProxyCommand ssh uses even when the config file names its own ProxyJump for every host (on OpenSSH for Windows
/// 9.5p2 a ProxyJump=none before the ProxyCommand dropped the route).
#[tokio::test]
async fn real_openssh_reads_ipv6_and_the_flattened_route() {
    if std::process::Command::new(super::super::host_key::openssh_program("ssh").unwrap())
        .arg("-V")
        .output()
        .is_err()
    {
        return;
    }
    struct NoRoute;
    #[async_trait]
    impl SshRunner for NoRoute {
        async fn ssh(
            &self,
            _args: Vec<String>,
            _t: Duration,
        ) -> Result<SshExecOutput, SshTransportError> {
            Ok(SshExecOutput {
                exit_code: 0,
                stdout: "hostname b\nport 22\nproxyjump none\n".into(),
                stderr: String::new(),
            })
        }
    }
    let opts = jump_options(&NoRoute, Some("b")).await.unwrap();
    let config_dir = tempfile::tempdir().unwrap();
    let config = config_dir.path().join("config");
    std::fs::write(&config, "Host *\n  ProxyJump userjump\n").unwrap();
    let dest =
        super::super::destination::parse_ssh_destination("ops@[::1]:2200", None, None).unwrap();
    let mut args = vec![
        "-F".to_owned(),
        config.to_string_lossy().into_owned(),
        "-G".to_owned(),
    ];
    args.extend(opts.iter().cloned());
    args.extend(destination_args(&dest));
    let out = std::process::Command::new(super::super::host_key::openssh_program("ssh").unwrap())
        .args(&args)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "ssh -G failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let r = super::super::config_hosts::parse_ssh_g(&String::from_utf8_lossy(&out.stdout));
    assert_eq!(r.hostname, "::1");
    assert_eq!(r.port, 2200);
    assert_eq!(r.user, "ops");
    assert_eq!(r.proxy_jump, None);
    let command = r.proxy_command.expect("ssh -G shows the flattened route");
    assert!(command.contains("-W"), "{command}");
    assert!(command.ends_with(&quote_proxy_arg("b")), "{command}");
}

#[test]
fn private_files_are_written_through_fresh_temp_files_only() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("pin");
    write_private(&target, "a\n").unwrap();
    write_private(&target, "b\n").unwrap();
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "b\n");
    // No temp file left behind.
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

/// Windows takes ssh and scp only from <system folder>\OpenSSH, never from PATH; without them it fails closed with a
/// typed error that says how to install Windows' OpenSSH Client (review R1 P1-2). The rule is checked on every platform.
#[test]
fn the_windows_rule_takes_only_system_openssh_and_fails_closed_without_it() {
    let system = tempfile::tempdir().unwrap();
    for name in ["ssh", "scp"] {
        match windows_openssh_program(Some(system.path()), name) {
            Err(SshTransportError::ClientMissing(message)) => {
                assert!(message.contains("OpenSSH Client"), "{message}");
                assert!(
                    message.contains("Settings > System > Optional features"),
                    "{message}"
                );
                assert!(
                    message
                        .contains("Add-WindowsCapability -Online -Name OpenSSH.Client~~~~0.0.1.0"),
                    "{message}"
                );
            }
            other => panic!("{name} without Windows OpenSSH must fail closed, got {other:?}"),
        }
        assert!(matches!(
            windows_openssh_program(None, name),
            Err(SshTransportError::ClientMissing(_))
        ));
    }
    let openssh = system.path().join("OpenSSH");
    std::fs::create_dir_all(&openssh).unwrap();
    for name in ["ssh.exe", "scp.exe"] {
        std::fs::write(openssh.join(name), "").unwrap();
    }
    assert_eq!(
        windows_openssh_program(Some(system.path()), "ssh"),
        Ok(openssh.join("ssh.exe"))
    );
    assert_eq!(
        windows_openssh_program(Some(system.path()), "scp"),
        Ok(openssh.join("scp.exe"))
    );
}

/// Without Windows OpenSSH every way GOAT starts ssh fails closed with the typed error: the probe runner, the install
/// transport's exec and scp upload, and the flattened jump route. A PATH ssh is never started (review R1 P1-2).
#[tokio::test]
async fn every_ssh_start_fails_closed_without_windows_openssh() {
    use super::super::host_prepare::{ProcessSshTransport, SshTransport as _};
    let system = tempfile::tempdir().unwrap();
    let client = OpenSshClient::WindowsSystemDir(system.path().to_path_buf());
    let runner = ProcessSshRunner {
        client: client.clone(),
        home: Some(system.path().to_path_buf()),
        ..ProcessSshRunner::default()
    };
    assert!(
        matches!(
            runner.ssh(vec!["-V".into()], PROBE_TIMEOUT).await,
            Err(SshTransportError::ClientMissing(_))
        ),
        "probe runner"
    );
    let transport = ProcessSshTransport {
        client: client.clone(),
        home: Some(system.path().to_path_buf()),
        ..ProcessSshTransport::default()
    };
    assert!(
        matches!(
            transport.exec("devbox", "true", PROBE_TIMEOUT).await,
            Err(SshTransportError::ClientMissing(_))
        ),
        "exec"
    );
    let file = system.path().join("payload");
    std::fs::write(&file, "x").unwrap();
    assert!(
        matches!(
            transport
                .upload_file("devbox", &file, "/tmp/payload", PROBE_TIMEOUT)
                .await,
            Err(SshTransportError::ClientMissing(_))
        ),
        "scp upload"
    );
    let pinned = transport
        .with_options(vec!["-o".into(), "x=y".into()])
        .unwrap();
    assert!(
        matches!(
            pinned.exec("devbox", "true", PROBE_TIMEOUT).await,
            Err(SshTransportError::ClientMissing(_))
        ),
        "a pinned copy keeps the client"
    );

    /// The jump fake's -G answers with the production runner's program choice.
    struct JumpWith(OpenSshClient);
    #[async_trait]
    impl SshRunner for JumpWith {
        async fn ssh(
            &self,
            args: Vec<String>,
            t: Duration,
        ) -> Result<SshExecOutput, SshTransportError> {
            JumpG.ssh(args, t).await
        }
        fn ssh_program(&self) -> Result<PathBuf, SshTransportError> {
            self.0.program("ssh")
        }
    }
    let missing = windows_openssh_program(Some(system.path()), "ssh")
        .err()
        .map(|e| e.to_string());
    let route = jump_options(&JumpWith(client), Some("bastion")).await;
    assert!(
        route.is_err(),
        "jump route without Windows OpenSSH: {route:?}"
    );
    assert_eq!(route.err(), missing);
}

/// The Windows system folder comes from the OS, never from the environment: a launcher that points SystemRoot, windir
/// and PATH at a folder holding a fake ssh.exe still gets <real system folder>\OpenSSH\ssh.exe (review R1 P1-1). Runs
/// this test binary again as a child with the hostile environment.
#[cfg(windows)]
#[test]
fn a_hostile_system_root_or_path_never_chooses_the_ssh() {
    const CHILD: &str = "GOAT2_TEST_OPENSSH_RESOLVE_OUT";
    if let Some(out) = std::env::var_os(CHILD) {
        let resolved = match openssh_program("ssh") {
            Ok(p) => p.display().to_string(),
            Err(e) => format!("ERR {e}"),
        };
        std::fs::write(out, resolved).unwrap();
        return;
    }
    // This test's own environment is the runner's, untouched: the real system folder.
    let real = PathBuf::from(std::env::var_os("SystemRoot").expect("SystemRoot"))
        .join("System32")
        .join("OpenSSH")
        .join("ssh.exe");
    assert!(real.is_file(), "the probe machine has Windows OpenSSH");
    let hostile = tempfile::tempdir().unwrap();
    let fake_dir = hostile.path().join("System32").join("OpenSSH");
    std::fs::create_dir_all(&fake_dir).unwrap();
    std::fs::copy(&real, fake_dir.join("ssh.exe")).unwrap();
    std::fs::copy(&real, hostile.path().join("ssh.exe")).unwrap();
    let out = hostile.path().join("resolved.txt");
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "ssh::host_key::tests::a_hostile_system_root_or_path_never_chooses_the_ssh",
            "--test-threads=1",
        ])
        .env("SystemRoot", hostile.path())
        .env("windir", hostile.path())
        .env("PATH", hostile.path())
        .env(CHILD, &out)
        .status()
        .unwrap();
    assert!(status.success());
    let resolved = std::fs::read_to_string(&out).expect("the child wrote its choice");
    assert!(
        resolved.eq_ignore_ascii_case(&real.display().to_string()),
        "resolved {resolved}, expected {}",
        real.display()
    );
}

/// Real OpenSSH runs a flattened two-hop jump route whose hop program sits at a path with spaces (review R1 P2). The
/// first hop dials a local listener that answers with an SSH banner: an OpenSSH banner arriving there can only come
/// from the inner hop having started inside the outer hop's ProxyCommand with its quoted program path, options, -p and
/// destination intact (POSIX: through the shell; Windows OpenSSH: CommandLineToArgvW rules). The listener is no SSH
/// server, so this proves the quoting and nesting run, not a host key check on a live hop.
#[tokio::test]
async fn real_openssh_runs_a_nested_jump_route_from_a_path_with_spaces() {
    let Ok(program) = openssh_program("ssh") else {
        eprintln!("no Windows OpenSSH; skipped");
        return;
    };
    let source = if program.is_absolute() {
        Some(program.clone())
    } else {
        std::env::var_os("PATH").and_then(|paths| {
            std::env::split_paths(&paths)
                .map(|d| d.join(&program))
                .find(|p| p.is_file())
        })
    };
    let Some(source) = source else {
        eprintln!("no ssh on PATH; skipped");
        return;
    };
    let dir = tempfile::tempdir().unwrap();
    let spaced = dir.path().join("hop dir with spaces");
    std::fs::create_dir_all(&spaced).unwrap();
    let hop_program = spaced.join(source.file_name().unwrap());
    // POSIX: a symlink, since macOS kills a copy of /usr/bin/ssh (launch constraints pin platform binaries to their
    // path). Windows OpenSSH may load DLLs from its own folder: copy the folder's files with it.
    #[cfg(unix)]
    std::os::unix::fs::symlink(&source, &hop_program).unwrap();
    #[cfg(windows)]
    for f in std::fs::read_dir(source.parent().unwrap()).unwrap() {
        let f = f.unwrap().path();
        if f.is_file() {
            std::fs::copy(&f, spaced.join(f.file_name().unwrap())).unwrap();
        }
    }
    let runs = std::process::Command::new(&hop_program)
        .arg("-V")
        .stdin(std::process::Stdio::null())
        .output()
        .unwrap();
    assert!(
        runs.status.success(),
        "the hop program does not run from {}: {:?}",
        hop_program.display(),
        runs.status
    );

    struct Hops(PathBuf);
    #[async_trait]
    impl SshRunner for Hops {
        async fn ssh(
            &self,
            _args: Vec<String>,
            _t: Duration,
        ) -> Result<SshExecOutput, SshTransportError> {
            Ok(SshExecOutput {
                exit_code: 0,
                stdout: "hostname x\nport 22\nproxyjump none\n".into(),
                stderr: String::new(),
            })
        }
        fn ssh_program(&self) -> Result<PathBuf, SshTransportError> {
            Ok(self.0.clone())
        }
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    listener.set_nonblocking(true).unwrap();
    // Set once ssh has ended: by then any dial by a hop is already queued, so one last accept settles it.
    let ssh_ended = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let ended = ssh_ended.clone();
    let heard = std::thread::spawn(move || {
        use std::io::{Read as _, Write as _};
        let started = std::time::Instant::now();
        while started.elapsed() < Duration::from_secs(90) {
            let last = ended.load(std::sync::atomic::Ordering::SeqCst);
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false).unwrap();
                    stream
                        .set_read_timeout(Some(Duration::from_secs(20)))
                        .unwrap();
                    let _ = stream.write_all(b"SSH-2.0-goat2-test\r\n");
                    let mut buf = [0u8; 255];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    return Some(String::from_utf8_lossy(&buf[..n]).into_owned());
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && !last => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                Err(_) => return None,
            }
        }
        None
    });
    let opts = jump_options(
        &Hops(hop_program.clone()),
        Some(&format!("ops@127.0.0.1:{port},ops@hop2.invalid:2")),
    )
    .await
    .unwrap();
    let proxy = opts[1].strip_prefix("ProxyCommand=").unwrap();
    assert_eq!(
        proxy.matches(&*hop_program.to_string_lossy()).count(),
        2,
        "{proxy}"
    );
    let mut cmd = tokio::process::Command::new(&program);
    cmd.args([
        "-F",
        "none",
        "-o",
        "BatchMode=yes",
        "-o",
        "StrictHostKeyChecking=yes",
        "-o",
        "ConnectTimeout=5",
    ])
    .args(&opts)
    .args(["--", "final.invalid", "true"])
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::piped())
    .kill_on_drop(true);
    let out = tokio::time::timeout(Duration::from_secs(60), cmd.output())
        .await
        .expect("ssh ended")
        .unwrap();
    ssh_ended.store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(!out.status.success());
    let banner = heard.join().unwrap();
    assert!(
        banner.as_deref().is_some_and(|b| b.starts_with("SSH-2.0-")),
        "the inner hop never dialed the listener ({banner:?}): {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// OpenSSH's "no such identity" notice (a configured key file that is missing) is never the reason shown.
#[test]
fn an_ssh_client_notice_is_not_the_reason() {
    assert_eq!(
        classify_probe(&out(
            255,
            "no such identity: /home/dev/.ssh/id_rsa: No such file or directory\n** WARNING: connection is not using a post-quantum key exchange algorithm.\nConnection closed by 10.0.0.5 port 22\n"
        )),
        HostKeyState::Unreachable("Connection closed by 10.0.0.5 port 22".into())
    );
}

#[test]
fn default_auth_mode_is_batch_only_and_from_env_fails_closed() {
    assert_eq!(SshAuthMode::default(), SshAuthMode::BatchOnly);
    assert_eq!(
        ProcessSshRunner::default().auth_mode(),
        SshAuthMode::BatchOnly
    );
    assert_eq!(
        SshAuthMode::from_env_lookup(|_| None),
        SshAuthMode::BatchOnly
    );

    // Explicit opt-out via SSH_ASKPASS_REQUIRE=never always forces BatchOnly even when SSH_ASKPASS is set.
    let disabled = SshAuthMode::from_env_lookup(|k| match k {
        "SSH_ASKPASS" => Some("/usr/bin/ssh-askpass".into()),
        "SSH_ASKPASS_REQUIRE" => Some("NEVER".into()),
        _ => None,
    });
    assert_eq!(disabled, SshAuthMode::BatchOnly);

    // Valid SSH_ASKPASS with spaces (e.g. Windows Program Files) + optional FIDO2 -sk provider.
    let enabled = SshAuthMode::from_env_lookup(|k| match k {
        "SSH_ASKPASS" => Some(r"C:\Program Files\OpenSSH\ssh-askpass.exe".into()),
        "SSH_SK_PROVIDER" => Some(r"C:\Program Files\Yubico\libsk-libfido2.dll".into()),
        _ => None,
    });
    match enabled {
        SshAuthMode::Askpass(cfg) => {
            assert_eq!(
                cfg.program(),
                Path::new(r"C:\Program Files\OpenSSH\ssh-askpass.exe")
            );
            assert_eq!(
                cfg.security_key_provider(),
                Some(Path::new(r"C:\Program Files\Yubico\libsk-libfido2.dll"))
            );
            assert_eq!(
                cfg.security_key_provider_option().as_deref(),
                Some(r#"SecurityKeyProvider="C:\Program Files\Yubico\libsk-libfido2.dll""#)
            );
        }
        SshAuthMode::BatchOnly => panic!("expected Askpass mode"),
    }

    // Malformed SSH_SK_PROVIDER fails closed to BatchOnly instead of passing unsafe option text.
    let unsafe_provider = SshAuthMode::from_env_lookup(|k| match k {
        "SSH_ASKPASS" => Some("/usr/bin/ssh-askpass".into()),
        "SSH_SK_PROVIDER" => Some("/opt/sk\" -oProxyCommand=evil".into()),
        _ => None,
    });
    assert_eq!(unsafe_provider, SshAuthMode::BatchOnly);
}

#[test]
fn askpass_and_sk_provider_reject_injection_and_control_characters() {
    for bad in [
        "",
        "   ",
        "-oProxyCommand=evil",
        " -v",
        "/usr/bin/askpass\0extra",
        "/usr/bin/askpass\nProxyCommand=evil",
        "/usr/bin/askpass\r",
        "/usr/bin/askpass\tflag",
    ] {
        assert!(
            SshAuthMode::askpass(bad).is_err(),
            "expected askpass rejection for {bad:?}"
        );
    }

    for bad_provider in [
        "",
        "   ",
        "-oProxyCommand=evil",
        "/lib/sk\"quoted.so",
        "/lib/sk%h.so",
        r"C:\trailing\backslash\",
        "/lib/sk\nnewline.so",
        "/lib/sk\0nul.so",
    ] {
        assert!(
            SshAuthMode::askpass_with_sk_provider("/usr/bin/ssh-askpass", bad_provider).is_err(),
            "expected SecurityKeyProvider rejection for {bad_provider:?}"
        );
    }

    // Valid paths with spaces succeed.
    assert!(
        SshAuthMode::askpass_with_sk_provider(
            "/Applications/SSH Askpass.app/Contents/MacOS/askpass",
            "/Library/Application Support/FIDO2/libsk.dylib",
        )
        .is_ok()
    );
}

#[test]
fn should_use_askpass_env_guards_probes_and_allows_jump_hops() {
    let askpass = SshAuthMode::askpass("/usr/bin/ssh-askpass").unwrap();
    let sign_in_args = probe_floor_args(&askpass);
    assert!(should_use_askpass_env(&askpass, &sign_in_args));
    assert!(!should_use_askpass_env(
        &SshAuthMode::BatchOnly,
        &sign_in_args
    ));

    // Config-only ssh -G always scrubs SSH_ASKPASS.
    let resolve_args = vec!["-G".to_owned(), "--".to_owned(), "devbox".to_owned()];
    assert!(!should_use_askpass_env(&askpass, &resolve_args));

    // Direct non-auth host-key probe scrubs SSH_ASKPASS.
    let direct_probe = with_floor(
        &["StrictHostKeyChecking=yes", "PreferredAuthentications=none"],
        &[],
        vec!["--".into(), "devbox".into()],
    );
    assert!(!should_use_askpass_env(&askpass, &direct_probe));

    // ProxyCommand=none is still a direct probe and scrubs SSH_ASKPASS.
    let none_proxy_probe = with_floor(
        &["StrictHostKeyChecking=yes", "PreferredAuthentications=none"],
        &["-o".into(), "ProxyCommand=none".into()],
        vec!["--".into(), "devbox".into()],
    );
    assert!(!should_use_askpass_env(&askpass, &none_proxy_probe));

    // Host-key probe traversing a jump host keeps SSH_ASKPASS so the bastion hop can authenticate
    // while the final hop remains locked down with BatchMode=yes + PreferredAuthentications=none.
    let jump_probe = with_floor(
        &["StrictHostKeyChecking=yes", "PreferredAuthentications=none"],
        &[
            "-o".into(),
            "ProxyCommand=ssh -W '[%h]:%p' -- 'bastion'".into(),
        ],
        vec!["--".into(), "devbox".into()],
    );
    assert!(should_use_askpass_env(&askpass, &jump_probe));

    // Remote command tokens after `--` must never be misclassified as SSH `-o` options.
    let mut remote_cmd_args = probe_floor_args(&askpass);
    remote_cmd_args.extend([
        "--".into(),
        "devbox".into(),
        "BatchMode=yes".into(),
        "PreferredAuthentications=none".into(),
    ]);
    assert!(should_use_askpass_env(&askpass, &remote_cmd_args));
}

#[tokio::test]
async fn askpass_mode_enables_sk_signin_and_jump_hops_while_keeping_host_key_probes_batch_only() {
    struct AskpassFake {
        auth_mode: SshAuthMode,
        calls: Mutex<Vec<Vec<String>>>,
    }

    #[async_trait]
    impl SshRunner for AskpassFake {
        async fn ssh(
            &self,
            args: Vec<String>,
            _t: Duration,
        ) -> Result<SshExecOutput, SshTransportError> {
            self.calls.lock().unwrap().push(args.clone());
            if args.first().map(String::as_str) == Some("-G") {
                return Ok(SshExecOutput {
                    exit_code: 0,
                    stdout: "hostname 10.0.0.1\nport 22\nuser ops\nproxyjump none\n".into(),
                    stderr: String::new(),
                });
            }
            Ok(SshExecOutput {
                exit_code: 0,
                stdout: String::new(),
                stderr: String::new(),
            })
        }

        fn auth_mode(&self) -> SshAuthMode {
            self.auth_mode.clone()
        }
    }

    let auth_mode = SshAuthMode::askpass_with_sk_provider(
        "/usr/bin/ssh-askpass",
        "/Library/Application Support/Yubico/libsk.dylib",
    )
    .unwrap();
    let fake = AskpassFake {
        auth_mode: auth_mode.clone(),
        calls: Mutex::default(),
    };

    // 1. probe_host_key stays strictly BatchMode=yes + PreferredAuthentications=none.
    let state = probe_host_key(&fake, &[], vec!["--".into(), "devbox".into()]).await;
    assert_eq!(state, HostKeyState::Trusted);
    {
        let calls = fake.calls.lock().unwrap();
        let probe_args = &calls[0];
        assert!(probe_args.iter().any(|a| a == "BatchMode=yes"));
        assert!(!probe_args.iter().any(|a| a == "BatchMode=no"));
        assert!(probe_args.iter().any(|a| a == "StrictHostKeyChecking=yes"));
        assert!(
            probe_args
                .iter()
                .any(|a| a == "PreferredAuthentications=none")
        );
    }

    // 2. check_sign_in uses BatchMode=no + PasswordAuthentication=no + KbdInteractiveAuthentication=no
    //    + NumberOfPasswordPrompts=0 + quoted SecurityKeyProvider while preserving StrictHostKeyChecking=yes.
    let sign_in = check_sign_in(&fake, &[], "devbox").await;
    assert_eq!(sign_in, SignIn::Ok);
    {
        let calls = fake.calls.lock().unwrap();
        let sign_args = &calls[1];
        for needed in [
            "BatchMode=no",
            "PasswordAuthentication=no",
            "KbdInteractiveAuthentication=no",
            "NumberOfPasswordPrompts=0",
            "StrictHostKeyChecking=yes",
            "ControlMaster=no",
            "ControlPath=none",
            "PermitLocalCommand=no",
            "RemoteCommand=none",
            "ClearAllForwardings=yes",
            "ForwardAgent=no",
            "ForwardX11=no",
            r#"SecurityKeyProvider="/Library/Application Support/Yubico/libsk.dylib""#,
        ] {
            assert!(
                sign_args.iter().any(|a| a == needed),
                "sign-in args missing {needed}: {sign_args:?}"
            );
        }
        assert!(!sign_args.iter().any(|a| a == "BatchMode=yes"));
    }

    // 3. jump_options in Askpass mode propagates BatchMode=no, no-password guards, and safely quoted
    //    SecurityKeyProvider into the flattened ProxyCommand while preserving StrictHostKeyChecking=yes.
    let jump = jump_options(&fake, Some("bastion")).await.unwrap();
    assert_eq!(jump.len(), 2);
    let proxy = jump[1].strip_prefix("ProxyCommand=").unwrap();
    assert!(proxy.contains("BatchMode=no"), "{proxy}");
    assert!(!proxy.contains("BatchMode=yes"), "{proxy}");
    assert!(proxy.contains("PasswordAuthentication=no"), "{proxy}");
    assert!(proxy.contains("KbdInteractiveAuthentication=no"), "{proxy}");
    assert!(proxy.contains("NumberOfPasswordPrompts=0"), "{proxy}");
    assert!(proxy.contains("StrictHostKeyChecking=yes"), "{proxy}");
    assert!(proxy.contains("SecurityKeyProvider="), "{proxy}");
    assert!(proxy.contains("Application Support"), "{proxy}");
}

#[test]
fn process_ssh_transport_supports_askpass_and_preserves_security_floor() {
    use super::super::host_prepare::{ProcessSshTransport, SshTransport as _};

    let auth_mode =
        SshAuthMode::askpass_with_sk_provider("/usr/bin/ssh-askpass", "/opt/sk/libsk.so").unwrap();
    let transport = ProcessSshTransport {
        auth_mode: auth_mode.clone(),
        ..ProcessSshTransport::default()
    };

    // with_options preserves auth_mode.
    let wrapped = transport
        .with_options(vec!["-o".into(), "HostKeyAlias=devbox".into()])
        .unwrap();
    let _ = wrapped;

    let exec = transport.exec_args("devbox", "true");
    for needed in [
        "BatchMode=no",
        "NumberOfPasswordPrompts=0",
        "PasswordAuthentication=no",
        "KbdInteractiveAuthentication=no",
        "StrictHostKeyChecking=yes",
        "ControlMaster=no",
        "ControlPath=none",
        r#"SecurityKeyProvider="/opt/sk/libsk.so""#,
    ] {
        assert!(
            exec.iter().any(|a| a == needed),
            "exec missing {needed}: {exec:?}"
        );
    }
    assert!(!exec.iter().any(|a| a == "BatchMode=yes"));

    let scp: Vec<String> = transport
        .scp_args(Path::new("/tmp/a"), "devbox:/tmp/a")
        .iter()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    for needed in [
        "BatchMode=no",
        "NumberOfPasswordPrompts=0",
        "PasswordAuthentication=no",
        "KbdInteractiveAuthentication=no",
        "StrictHostKeyChecking=yes",
        "ControlMaster=no",
        "ControlPath=none",
        r#"SecurityKeyProvider="/opt/sk/libsk.so""#,
    ] {
        assert!(
            scp.iter().any(|a| a == needed),
            "scp missing {needed}: {scp:?}"
        );
    }
    assert!(!scp.iter().any(|a| a == "-B"));
    assert!(!scp.iter().any(|a| a == "BatchMode=yes"));
}

/// goat2-releases#3: the host-key probe and the sign-in check sent `true`, which neither cmd.exe nor PowerShell (the
/// shells of Windows OpenSSH) knows, so a Windows host that had accepted the key read as unreachable.
#[tokio::test]
async fn probes_and_the_sign_in_check_send_a_command_every_default_shell_knows() {
    let fake = Fake {
        calls: Mutex::default(),
        line: String::new(),
        stderr: String::new(),
    };
    let _ = probe_host_key(&fake, &[], vec!["--".into(), "winbox".into()]).await;
    let _ = check_sign_in(&fake, &[], "winbox").await;
    let calls = fake.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 2);
    for args in &calls {
        let command = args.last().unwrap();
        #[cfg(windows)]
        {
            // As Windows OpenSSH starts them, with only the Windows folders on PATH (Git or MSYS may add a true.exe).
            let system32 =
                std::path::Path::new(&std::env::var_os("SystemRoot").unwrap()).join("System32");
            let powershell = system32.join(r"WindowsPowerShell\v1.0\powershell.exe");
            for (shell, flag) in [(system32.join("cmd.exe"), "/c"), (powershell, "-c")] {
                let run = std::process::Command::new(&shell)
                    .args([flag, command])
                    .env("PATH", &system32)
                    .output()
                    .unwrap();
                assert!(run.status.success(), "{shell:?} {command}: {run:?}");
            }
        }
        #[cfg(unix)]
        assert!(
            std::process::Command::new("sh")
                .args(["-c", command])
                .status()
                .unwrap()
                .success(),
            "{command}"
        );
        assert_eq!(command, "exit 0");
    }
}
