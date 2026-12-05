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
    assert_eq!(&args[args.len() - 3..], ["--", "devbox", "true"]);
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
    assert_eq!(opts[0..3], ["-o", "ProxyJump=none", "-o"]);
    let proxy = opts[3].strip_prefix("ProxyCommand=").unwrap();
    // Two hops (edge, then bastion), each its own strict, read-only ssh with no shared connection.
    assert_eq!(
        proxy.matches("StrictHostKeyChecking=yes").count(),
        2,
        "{proxy}"
    );
    assert_eq!(proxy.matches("ControlPath=none").count(), 2);
    assert_eq!(proxy.matches("BatchMode=yes").count(), 2);
    assert_eq!(proxy.matches("ProxyJump=none").count(), 2);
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

/// Real OpenSSH (no network): an IPv6 destination resolves bare, and the jump options turn ProxyJump off.
#[test]
fn real_openssh_reads_ipv6_and_the_flattened_route() {
    if std::process::Command::new("ssh")
        .arg("-V")
        .output()
        .is_err()
    {
        return;
    }
    let dest =
        super::super::destination::parse_ssh_destination("ops@[::1]:2200", None, None).unwrap();
    let mut args = vec!["-F".to_owned(), "/dev/null".to_owned(), "-G".to_owned()];
    args.extend([
        "-o".to_owned(),
        "ProxyJump=none".to_owned(),
        "-o".to_owned(),
        "ProxyCommand='ssh' '-W' '[%h]:%p' 'b'".to_owned(),
    ]);
    args.extend(destination_args(&dest));
    let out = std::process::Command::new("ssh")
        .args(&args)
        .output()
        .unwrap();
    assert!(out.status.success());
    let r = super::super::config_hosts::parse_ssh_g(&String::from_utf8_lossy(&out.stdout));
    assert_eq!(r.hostname, "::1");
    assert_eq!(r.port, 2200);
    assert_eq!(r.user, "ops");
    assert_eq!(r.proxy_jump, None);
    assert!(r.proxy_command.is_some());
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
