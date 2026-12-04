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
    let key = collect_host_key(&fake, destination_args(&dest), dir.path(), "devbox")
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
        vec!["-p", "2200", "--", "ops@[fe80::1]"]
    );
}
