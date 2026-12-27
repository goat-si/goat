/// join starts the node's daemon, and an older goat2-pen on the remote writes ~/.ssh/goat2-pen whatever its folder is:
/// a node outside ~/.goat2 is given its own ssh folder, the default one (also through a symlink) keeps the user's. The
/// command runs in a real sh with a fake goat2-pen that prints what it was given.
#[cfg(unix)]
#[test]
fn pen_join_gives_a_custom_node_its_own_ssh_folder() {
    use std::os::unix::fs::PermissionsExt as _;
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("ho me");
    let bin = home.join(".local/bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(home.join(".goat2")).unwrap();
    let custom = root.path().join("goat2 data");
    std::fs::create_dir_all(&custom).unwrap();
    let link = root.path().join("link");
    std::os::unix::fs::symlink(home.join(".goat2"), &link).unwrap();
    let pen = bin.join("goat2-pen");
    std::fs::write(
        &pen,
        r#"#!/bin/sh
if [ "$1" = identity ]; then echo 'usage: goat2-pen identity [--json]' >&2; exit 2; fi
printf '%s|%s' "$GOAT2_PEN_HOME" "${GOAT2_PEN_SSH_DIR-unset}"
"#,
    )
    .unwrap();
    std::fs::set_permissions(&pen, std::fs::Permissions::from_mode(0o755)).unwrap();
    let run = |data: &str| {
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(super::build_pen_join_command("code", data))
            .env("HOME", &home)
            .env_remove("GOAT2_PEN_SSH_DIR")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    let (home, custom, link) = (home.display(), custom.display(), link.display());
    for (data, dir) in [
        ("~/.goat2".to_owned(), format!("{home}/.goat2")),
        (format!("{home}/.goat2/"), format!("{home}/.goat2")),
        (link.to_string(), link.to_string()),
    ] {
        assert_eq!(run(&data), format!("{dir}/pen|unset"), "{data}");
    }
    for (data, dir) in [
        (custom.to_string(), custom.to_string()),
        ("~/other".to_owned(), format!("{home}/other")),
    ] {
        assert_eq!(run(&data), format!("{dir}/pen|{dir}/pen/ssh"), "{data}");
    }
}

/// The join of an already-installed host targets the Pen node goat2-host supervises (<data dir>/pen), as the
/// installer does, so a non-default data dir never joins ~/.goat2/pen.
#[test]
fn pen_join_uses_the_data_dirs_pen_home() {
    let cmd = super::build_pen_join_command("code", "/srv/goat2 data");
    assert!(
        cmd.contains(r#"GOAT2_PEN_HOME='/srv/goat2 data/pen' "$pen" join 'code'"#),
        "{cmd}"
    );
    let cmd = super::build_pen_join_command("code", "~/.goat2");
    assert!(
        cmd.contains(r#"GOAT2_PEN_HOME="$HOME"/'.goat2/pen' "$pen" join"#),
        "{cmd}"
    );
}
use super::*;
use std::collections::VecDeque;
use std::sync::Mutex;

#[derive(Debug, Clone)]
struct RecordedUpload {
    host: String,
    remote_path: String,
    bytes: Vec<u8>,
}

type ExecResponder = Box<dyn Fn(&str, &str) -> Result<SshExecOutput, SshTransportError> + Send>;

struct MockTransport {
    exec_calls: Mutex<Vec<(String, String)>>,
    uploads: Mutex<Vec<RecordedUpload>>,
    /// Those of files that GOAT made for this.
    own_uploads: Mutex<Vec<String>>,
    exec_queue: Mutex<VecDeque<ExecResponder>>,
}

impl MockTransport {
    fn new() -> Self {
        Self {
            exec_calls: Mutex::new(Vec::new()),
            uploads: Mutex::new(Vec::new()),
            own_uploads: Mutex::default(),
            exec_queue: Mutex::new(VecDeque::new()),
        }
    }

    fn push_exec_ok(&self, stdout: impl Into<String>) {
        let stdout = stdout.into();
        self.push_exec(move |_, _| {
            Ok(SshExecOutput {
                exit_code: 0,
                stdout: stdout.clone(),
                stderr: String::new(),
            })
        });
    }

    fn push_exec_output(
        &self,
        exit_code: i32,
        stdout: impl Into<String>,
        stderr: impl Into<String>,
    ) {
        let stdout = stdout.into();
        let stderr = stderr.into();
        self.push_exec(move |_, _| {
            Ok(SshExecOutput {
                exit_code,
                stdout: stdout.clone(),
                stderr: stderr.clone(),
            })
        });
    }

    fn push_exec_err(&self, err: SshTransportError) {
        self.push_exec(move |_, _| Err(err.clone()));
    }

    fn push_exec<F>(&self, f: F)
    where
        F: Fn(&str, &str) -> Result<SshExecOutput, SshTransportError> + Send + 'static,
    {
        self.exec_queue.lock().unwrap().push_back(Box::new(f));
    }

    fn exec_commands(&self) -> Vec<String> {
        self.exec_calls
            .lock()
            .unwrap()
            .iter()
            .map(|(_, cmd)| cmd.clone())
            .collect()
    }

    fn uploaded(&self) -> Vec<RecordedUpload> {
        self.uploads.lock().unwrap().clone()
    }
}

#[async_trait]
impl SshTransport for MockTransport {
    async fn exec(
        &self,
        host: &str,
        remote_cmd: &str,
        _timeout_duration: Duration,
    ) -> Result<SshExecOutput, SshTransportError> {
        self.exec_calls
            .lock()
            .unwrap()
            .push((host.to_owned(), remote_cmd.to_owned()));
        let responder = self
            .exec_queue
            .lock()
            .unwrap()
            .pop_front()
            .expect("unexpected extra exec call in MockTransport");
        responder(host, remote_cmd)
    }

    async fn upload_file(
        &self,
        host: &str,
        local_path: &Path,
        remote_path: &str,
        _timeout_duration: Duration,
    ) -> Result<(), SshTransportError> {
        let bytes = fs::read(local_path)
            .map_err(|e| SshTransportError::Io(format!("mock read local failed: {e}")))?;
        self.uploads.lock().unwrap().push(RecordedUpload {
            host: host.to_owned(),
            remote_path: remote_path.to_owned(),
            bytes,
        });
        Ok(())
    }

    async fn upload_own_file(
        &self,
        host: &str,
        local_path: &Path,
        remote_path: &str,
        timeout_duration: Duration,
    ) -> Result<(), SshTransportError> {
        self.own_uploads
            .lock()
            .unwrap()
            .push(remote_path.to_owned());
        self.upload_file(host, local_path, remote_path, timeout_duration)
            .await
    }
}

fn sample_provider_diag_stdout() -> String {
    [
        "PROVIDER\tcodex\t1\t/usr/local/bin/codex\t1\tcodex-cli 0.12.0",
        "PROVIDER\tclaude\t1\t/home/ubuntu/.local/bin/claude\t1\t2.1.3 (Claude Code)",
        "PROVIDER\tagy\t0\t\t0\tnot installed",
        "PROVIDER\tcursor\t1\t/usr/local/bin/cursor\t0\texit 1: missing token",
        "PROVIDER\topencode\t0\t\t0\tnot installed",
        "PROVIDER\tpi\t0\t\t0\tnot installed",
        "PROVIDER\tocx\t1\t/home/ubuntu/.local/bin/ocx\t1\tocx 1.0.0",
    ]
    .join("\n")
}

fn fast_test_config() -> SshHostPrepareConfig {
    SshHostPrepareConfig {
        command_timeout: Duration::from_secs(5),
        transfer_timeout: Duration::from_secs(5),
        install_timeout: Duration::from_secs(5),
        health_wait_timeout: Duration::from_millis(200),
        health_poll_interval: Duration::from_millis(10),
        install_script_source: Some("#!/bin/sh\necho mock-installer\n".into()),
        release_feed_tag: crate::ssh::host_prepare::no_release_feed_in_tests,
    }
}

#[tokio::test]
async fn rejects_unsafe_host_aliases_and_metacharacters() {
    let bad_hosts = [
        "",
        "   ",
        "-oProxyCommand=evil",
        "user@-host",
        "-user@host",
        "host;id",
        "host|cat",
        "host&whoami",
        "host$(whoami)",
        "host`id`",
        "host(1)",
        "host>out",
        "host<in",
        "host\\name",
        "host'name",
        "host\"name",
        "host*glob",
        "host?glob",
        "host{a,b}",
        "~host",
        "host#comment",
        "host!bang",
        "host name",
        "host\nid",
        "host\n",
        "host\r",
        "host\0",
        "a@b@c",
        "@host",
        "user@",
        "[not-ipv6]",
        "host[1]",
        "..",
        ".",
    ];

    for bad in bad_hosts {
        assert!(
            validate_ssh_host_alias(bad).is_err(),
            "expected host {bad:?} to be rejected"
        );
    }

    let too_long = "a".repeat(MAX_HOST_ALIAS_BYTES + 1);
    assert!(validate_ssh_host_alias(&too_long).is_err());

    // End-to-end orchestrator fails closed at Validate with zero SSH calls.
    let transport = MockTransport::new();
    let req = SshHostPrepareRequest {
        host: "devbox;rm -rf /".into(),
        ..Default::default()
    };
    let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;
    assert_eq!(res.status, SshHostPrepareStatus::Failed);
    assert_eq!(res.stage, SshHostPrepareStage::Validate);
    assert!(!res.server_healthy);
    assert!(res.error.is_some());
    assert!(transport.exec_commands().is_empty());
    assert!(transport.uploaded().is_empty());
}

#[test]
fn accepts_valid_ssh_host_aliases() {
    let valid_cases = [
        ("devbox", "devbox"),
        ("  devbox  ", "devbox"),
        ("user@host", "user@host"),
        ("pen-cc-09", "pen-cc-09"),
        ("10.0.0.5", "10.0.0.5"),
        ("[::1]", "[::1]"),
        ("ubuntu@[2001:db8::1]", "ubuntu@[2001:db8::1]"),
        (
            "ops_1@prod-01.internal.example",
            "ops_1@prod-01.internal.example",
        ),
    ];

    for (raw, expected) in valid_cases {
        let parsed = validate_ssh_host_alias(raw)
            .unwrap_or_else(|e| panic!("expected {raw:?} to be accepted, got err: {e}"));
        assert_eq!(parsed, expected);
    }
}

#[tokio::test]
async fn already_ready_host_skips_install_and_diagnoses_providers() {
    let transport = MockTransport::new();
    // 1. Probe reports installed, healthy, matching version
    transport.push_exec_ok(
        "OS=Linux\nARCH=x86_64\nBIN=/home/ubuntu/.local/bin/goat2-host\nVERSION={\"version\":\"0.4.0\"}\nHEALTHY=yes\nWRITABLE=yes\n",
    );
    // 2. Provider diagnosis runs directly (no mktemp/install/service/health wait)
    transport.push_exec_ok(sample_provider_diag_stdout());

    let req = SshHostPrepareRequest {
        host: "devbox".into(),
        version: Some("0.4.0".into()),
        ..Default::default()
    };
    let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;

    assert_eq!(res.status, SshHostPrepareStatus::Ready);
    assert_eq!(res.stage, SshHostPrepareStage::Complete);
    assert!(res.server_healthy);
    assert_eq!(res.os.as_deref(), Some("linux"));
    assert_eq!(res.arch.as_deref(), Some("x64"));
    assert_eq!(res.version.as_deref(), Some("0.4.0"));
    assert_eq!(res.error, None);
    assert_eq!(res.providers_diagnosed.len(), 7);
    assert!(res.providers_diagnosed[0].installed);
    assert!(res.providers_diagnosed[0].healthy);
    assert_eq!(res.providers_diagnosed[0].provider, "codex");
    assert_eq!(
        res.providers_diagnosed[0].version.as_deref(),
        Some("codex-cli 0.12.0")
    );
    assert!(res.providers_diagnosed[3].installed);
    assert!(!res.providers_diagnosed[3].healthy);
    assert!(!res.providers_diagnosed[2].installed);

    // Exactly 2 exec calls (Probe + ProviderDiagnosis) and zero uploads.
    assert_eq!(transport.exec_commands().len(), 2);
    assert!(transport.uploaded().is_empty());
}

#[tokio::test]
async fn fresh_install_from_archive_verifies_sha256_starts_service_and_waits_health() {
    let tmp = tempfile::tempdir().unwrap();
    let archive_path = tmp.path().join("goat2-host-linux-arm64.tar.gz");
    fs::write(&archive_path, b"fake-tar-gz-payload").unwrap();
    let expected_sha = compute_file_sha256(&archive_path).unwrap();

    let transport = MockTransport::new();
    // 1. Probe: fresh host
    transport.push_exec_ok("OS=Linux\nARCH=aarch64\nBIN=\nVERSION=\nHEALTHY=no\nWRITABLE=yes\n");
    // 2. mktemp -d
    transport.push_exec_ok("/tmp/goat2-prepare.abc12345\n");
    // 3. remote sha256 matches local digest
    transport.push_exec_ok(format!("{expected_sha}\n"));
    // 4. installer runs (without service confirmation so ServiceStart invokes service install)
    transport.push_exec_ok("Installed 0.5.0\n");
    // 5. cleanup remote staging dir
    transport.push_exec_ok("");
    // 6. service install
    transport.push_exec_ok("service installed\n");
    // 7. health poll #1: not ready yet
    transport.push_exec_ok("HTTP_STATUS=000\n");
    // 8. health poll #2: healthy + version
    transport.push_exec_ok("HTTP_STATUS=200\nVERSION={\"version\":\"0.5.0\"}\n");
    // 9. provider diagnosis
    transport.push_exec_ok(sample_provider_diag_stdout());

    let req = SshHostPrepareRequest {
        host: "pen-cc-09".into(),
        archive: Some(archive_path),
        sha256: Some(expected_sha.clone()),
        version: Some("0.5.0".into()),
        ..Default::default()
    };
    let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;

    assert_eq!(res.status, SshHostPrepareStatus::Ready);
    assert_eq!(res.stage, SshHostPrepareStage::Complete);
    assert!(res.server_healthy);
    assert_eq!(res.os.as_deref(), Some("linux"));
    assert_eq!(res.arch.as_deref(), Some("arm64"));
    assert_eq!(res.version.as_deref(), Some("0.5.0"));
    assert_eq!(res.error, None);
    assert_eq!(res.providers_diagnosed.len(), 7);

    let uploads = transport.uploaded();
    assert_eq!(uploads.len(), 2);
    assert_eq!(uploads[0].host, "pen-cc-09");
    assert_eq!(
        uploads[0].remote_path,
        "/tmp/goat2-prepare.abc12345/install-goat2-server.sh"
    );
    assert_eq!(
        uploads[1].remote_path,
        "/tmp/goat2-prepare.abc12345/goat2-host.tar.gz"
    );
    assert_eq!(uploads[1].bytes, b"fake-tar-gz-payload");
    // The script lies where agents see nothing, and the artifact where the person put it.
    let own = transport.own_uploads.lock().unwrap().clone();
    assert_eq!(own, [uploads[0].remote_path.clone()]);

    let cmds = transport.exec_commands();
    assert_eq!(cmds.len(), 9);
    assert!(cmds[3].contains("--archive '/tmp/goat2-prepare.abc12345/goat2-host.tar.gz'"));
    assert!(cmds[3].contains(&format!("--sha256 '{expected_sha}'")));
    assert!(cmds[3].contains("--version '0.5.0'"));
    assert!(cmds[3].contains("--yes"));
    assert!(cmds[4].contains("rm -rf -- '/tmp/goat2-prepare.abc12345'"));
    assert!(cmds[5].contains("service install --data-dir"));
}

#[tokio::test]
async fn upgrade_when_version_differs_or_force_upgrade_set() {
    // Case A: installed version differs from target version
    {
        let transport = MockTransport::new();
        transport.push_exec_ok(
            "OS=Darwin\nARCH=arm64\nBIN=/Users/dev/.local/bin/goat2-host\nVERSION={\"version\":\"0.4.0\"}\nHEALTHY=yes\nWRITABLE=yes\n",
        );
        transport.push_exec_ok("/tmp/goat2-prepare.upg01234\n");
        transport.push_exec_ok("Service was registered but not started\n");
        transport.push_exec_ok(""); // cleanup
        transport.push_exec_ok("{\"running\":true}\n"); // activation
        transport.push_exec_ok(
            "HTTP_STATUS=200\nHEALTH_BODY={\"version\":\"0.5.0\"}\nVERSION={\"version\":\"0.5.0\"}\n",
        );
        transport.push_exec_ok("ACTIVATION_CODE=0\n"); // receipt removed
        transport.push_exec_ok(sample_provider_diag_stdout());

        let req = SshHostPrepareRequest {
            host: "mac-studio".into(),
            base_url: Some("https://releases.example.com/goat2".into()),
            version: Some("0.5.0".into()),
            force_upgrade: false,
            ..Default::default()
        };
        let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;
        assert_eq!(res.status, SshHostPrepareStatus::Ready);
        assert_eq!(res.stage, SshHostPrepareStage::Complete);
        assert_eq!(res.os.as_deref(), Some("darwin"));
        assert_eq!(res.arch.as_deref(), Some("arm64"));
        assert_eq!(res.version.as_deref(), Some("0.5.0"));
        assert!(res.server_healthy);

        let cmds = transport.exec_commands();
        assert!(cmds[2].contains("--base-url 'https://releases.example.com/goat2'"));
        assert!(cmds[2].contains("--version '0.5.0'"));
        // Files only; the activation switches the service (host_prepare_upgrade.rs).
        assert!(cmds[2].contains("--no-service"));
        assert!(cmds[4].contains("service install --data-dir"));
        assert!(!cmds[4].contains("service restart"));
    }

    // Case B: same version installed, but force_upgrade = true
    {
        let transport = MockTransport::new();
        transport.push_exec_ok(
            "OS=Linux\nARCH=x86_64\nBIN=/home/ubuntu/.local/bin/goat2-host\nVERSION={\"version\":\"0.5.0\"}\nHEALTHY=yes\nWRITABLE=yes\n",
        );
        transport.push_exec_ok("/tmp/goat2-prepare.force001\n");
        transport.push_exec_ok("Installed 0.5.0\n");
        transport.push_exec_ok(""); // cleanup
        transport.push_exec_ok("{\"running\":true}\n"); // activation
        transport.push_exec_ok(
            "HTTP_STATUS=200\nHEALTH_BODY={\"version\":\"0.5.0\"}\nVERSION={\"version\":\"0.5.0\"}\n",
        );
        transport.push_exec_ok("ACTIVATION_CODE=0\n"); // receipt removed
        transport.push_exec_ok(sample_provider_diag_stdout());

        let req = SshHostPrepareRequest {
            host: "devbox".into(),
            base_url: Some("https://releases.example.com/goat2".into()),
            version: Some("0.5.0".into()),
            force_upgrade: true,
            ..Default::default()
        };
        let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;
        assert_eq!(res.status, SshHostPrepareStatus::Ready);
        assert_eq!(res.stage, SshHostPrepareStage::Complete);
        assert_eq!(res.version.as_deref(), Some("0.5.0"));
        assert!(transport.exec_commands()[4].contains("service install --data-dir"));
    }
}

#[tokio::test]
async fn sha256_mismatch_local_and_remote_fail_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let archive_path = tmp.path().join("goat2-host.tar.gz");
    fs::write(&archive_path, b"authentic-bytes").unwrap();
    let real_sha = compute_file_sha256(&archive_path).unwrap();
    let wrong_sha = "0".repeat(64);
    assert_ne!(real_sha, wrong_sha);

    // Part 1: Local SHA-256 mismatch fails closed immediately at Verify without SSH calls.
    {
        let transport = MockTransport::new();
        let req = SshHostPrepareRequest {
            host: "devbox".into(),
            archive: Some(archive_path.clone()),
            sha256: Some(wrong_sha.clone()),
            ..Default::default()
        };
        let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;
        assert_eq!(res.status, SshHostPrepareStatus::Failed);
        assert_eq!(res.stage, SshHostPrepareStage::Verify);
        assert!(!res.server_healthy);
        assert!(
            res.error
                .as_deref()
                .is_some_and(|e| e.contains("SHA-256 mismatch"))
        );
        assert!(transport.exec_commands().is_empty());
        assert!(transport.uploaded().is_empty());
    }

    // Part 2: Remote SHA-256 mismatch cleans up remote staging dir and fails closed at Verify.
    {
        let transport = MockTransport::new();
        transport.push_exec_ok("OS=Linux\nARCH=x86_64\nBIN=\nVERSION=\nHEALTHY=no\nWRITABLE=yes\n");
        transport.push_exec_ok("/tmp/goat2-prepare.badsha01\n");
        transport.push_exec_ok(format!("{wrong_sha}\n")); // corrupted remote file
        transport.push_exec_ok(""); // rm -rf cleanup

        let req = SshHostPrepareRequest {
            host: "devbox".into(),
            archive: Some(archive_path),
            sha256: Some(real_sha),
            ..Default::default()
        };
        let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;
        assert_eq!(res.status, SshHostPrepareStatus::Failed);
        assert_eq!(res.stage, SshHostPrepareStage::Verify);
        assert!(!res.server_healthy);
        assert!(
            res.error
                .as_deref()
                .is_some_and(|e| e.contains("remote SHA-256 mismatch"))
        );

        let cmds = transport.exec_commands();
        assert_eq!(cmds.len(), 4);
        assert!(cmds[3].contains("rm -rf -- '/tmp/goat2-prepare.badsha01'"));
        assert!(!cmds.iter().any(|c| c.contains("install-goat2-server.sh")));
    }
}

#[tokio::test]
async fn ssh_auth_failure_fails_closed_at_probe_without_prompting() {
    // Verify stderr classification for all non-interactive key auth failures.
    for sample in [
        "Permission denied (publickey).",
        "Authentication failed.",
        "BatchMode=yes: cannot prompt for password",
        "No more authentication methods to try.",
    ] {
        let err = classify_ssh_exec_failure(255, sample, None)
            .expect("exit 255 must classify as transport error");
        assert!(
            matches!(err, SshTransportError::AuthFailed(_)),
            "expected AuthFailed for {sample:?}, got {err:?}"
        );
    }

    let transport = MockTransport::new();
    transport.push_exec_err(SshTransportError::AuthFailed(
        "non-interactive SSH key authentication failed: Permission denied (publickey).".into(),
    ));

    let req = SshHostPrepareRequest {
        host: "devbox".into(),
        base_url: Some("https://releases.example.com/goat2".into()),
        ..Default::default()
    };
    let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;
    assert_eq!(res.status, SshHostPrepareStatus::Failed);
    assert_eq!(res.stage, SshHostPrepareStage::Probe);
    assert!(!res.server_healthy);
    assert!(
        res.error
            .as_deref()
            .is_some_and(|e| e.contains("authentication failed"))
    );
    assert_eq!(transport.exec_commands().len(), 1);
}

#[tokio::test]
async fn health_wait_timeout_fails_closed_at_health_wait() {
    let transport = MockTransport::new();
    transport.push_exec_ok("OS=Linux\nARCH=x86_64\nBIN=\nVERSION=\nHEALTHY=no\nWRITABLE=yes\n");
    transport.push_exec_ok("/tmp/goat2-prepare.hlth0001\n");
    transport.push_exec_ok(format!("{SERVICE_RUNNING_CONFIRMATION}\n"));
    transport.push_exec_ok(""); // cleanup
    // Push plenty of unhealthy poll responses until the 50ms timeout expires.
    for _ in 0..20 {
        transport.push_exec_ok("HTTP_STATUS=503\n");
    }

    let cfg = SshHostPrepareConfig {
        health_wait_timeout: Duration::from_millis(50),
        health_poll_interval: Duration::from_millis(15),
        ..fast_test_config()
    };
    let req = SshHostPrepareRequest {
        host: "devbox".into(),
        base_url: Some("https://releases.example.com/goat2".into()),
        ..Default::default()
    };
    let res = prepare_host_with_config(&transport, &req, &cfg).await;

    assert_eq!(res.status, SshHostPrepareStatus::Failed);
    assert_eq!(res.stage, SshHostPrepareStage::HealthWait);
    assert!(!res.server_healthy);
    assert!(res.providers_diagnosed.is_empty());
    assert!(
        res.error
            .as_deref()
            .is_some_and(|e| e.contains("failed to become healthy"))
    );
}

#[tokio::test]
async fn join_code_is_passed_to_installer_and_never_leaked_in_errors() {
    let secret_join = "pen-join-super-secret-987654321";

    // Debug representation must never print join_code.
    let debug_req = SshHostPrepareRequest {
        host: "devbox".into(),
        join_code: Some(secret_join.into()),
        ..Default::default()
    };
    let dbg_str = format!("{debug_req:?}");
    assert!(!dbg_str.contains(secret_join));
    assert!(dbg_str.contains(REDACTED_MARKER));

    // Invalid join_code must fail at Validate without echoing the value.
    {
        let transport = MockTransport::new();
        let bad_join = "secret with spaces";
        let req = SshHostPrepareRequest {
            host: "devbox".into(),
            join_code: Some(bad_join.into()),
            ..Default::default()
        };
        let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;
        assert_eq!(res.status, SshHostPrepareStatus::Failed);
        assert_eq!(res.stage, SshHostPrepareStage::Validate);
        assert!(!res.error.as_deref().unwrap_or_default().contains(bad_join));
    }

    // Success path: --join is passed quoted to installer and never appears in result.
    {
        let transport = MockTransport::new();
        transport.push_exec_ok("OS=Linux\nARCH=x86_64\nBIN=\nVERSION=\nHEALTHY=no\nWRITABLE=yes\n");
        transport.push_exec_ok("/tmp/goat2-prepare.joinok01\n");
        transport.push_exec_ok(format!("{SERVICE_RUNNING_CONFIRMATION}\n"));
        transport.push_exec_ok(""); // cleanup
        transport.push_exec_ok("HTTP_STATUS=200\nVERSION={\"version\":\"0.6.0\"}\n");
        transport.push_exec_ok(sample_provider_diag_stdout());

        let req = SshHostPrepareRequest {
            host: "devbox".into(),
            base_url: Some("https://releases.example.com/goat2".into()),
            join_code: Some(secret_join.into()),
            ..Default::default()
        };
        let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;
        assert_eq!(res.status, SshHostPrepareStatus::Ready);
        assert_eq!(res.stage, SshHostPrepareStage::Complete);
        assert_eq!(res.error, None);

        let cmds = transport.exec_commands();
        assert!(cmds[2].contains(&format!("--join '{secret_join}'")));
    }

    // Failure path: stderr echoes join_code, private key, and bearer token -> all scrubbed.
    {
        let transport = MockTransport::new();
        transport.push_exec_ok("OS=Linux\nARCH=x86_64\nBIN=\nVERSION=\nHEALTHY=no\nWRITABLE=yes\n");
        transport.push_exec_ok("/tmp/goat2-prepare.joinfail\n");
        transport.push_exec_output(
            1,
            "",
            format!(
                "Pen join failed for --join '{secret_join}' ({secret_join})\n\
                     Authorization: Bearer super_secret_token_value_123456\n\
                     -----BEGIN OPENSSH PRIVATE KEY-----\n\
                     b3BlbnNzaC1rZXktdjEAAAAABG5vbmU=\n\
                     -----END OPENSSH PRIVATE KEY-----"
            ),
        );
        transport.push_exec_ok(""); // cleanup

        let req = SshHostPrepareRequest {
            host: "devbox".into(),
            base_url: Some("https://releases.example.com/goat2".into()),
            join_code: Some(secret_join.into()),
            ..Default::default()
        };
        let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;
        assert_eq!(res.status, SshHostPrepareStatus::Failed);
        assert_eq!(res.stage, SshHostPrepareStage::Install);

        let err = res.error.as_deref().expect("error must be present");
        assert!(
            !err.contains(secret_join),
            "join_code leaked in error: {err}"
        );
        assert!(
            !err.contains("b3BlbnNzaC1rZXktdjEAAAAABG5vbmU="),
            "private key leaked in error: {err}"
        );
        assert!(
            !err.contains("super_secret_token_value_123456"),
            "bearer token leaked in error: {err}"
        );
        assert!(err.contains(REDACTED_MARKER));
    }
}

#[tokio::test]
async fn join_code_runs_on_already_ready_host_and_redacts_errors() {
    let secret_join = "pen2-ready-host-secret-9999";
    let healthy_probe = "\
OS=Linux
ARCH=x86_64
BIN=/home/ubuntu/.local/bin/goat2-host
VERSION=0.2.0
HEALTHY=yes
WRITABLE=yes";

    // 1. Healthy host with joinCode runs goat2-pen join and proceeds to Ready.
    let transport = MockTransport::new();
    transport.push_exec_ok(healthy_probe);
    transport.push_exec_ok("joined\n");
    transport.push_exec_ok(sample_provider_diag_stdout());

    let req = SshHostPrepareRequest {
        host: "devbox".into(),
        join_code: Some(secret_join.into()),
        ..Default::default()
    };
    let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;
    assert_eq!(res.status, SshHostPrepareStatus::Ready);
    assert_eq!(res.stage, SshHostPrepareStage::Complete);
    let cmds = transport.exec_commands();
    assert_eq!(cmds.len(), 3, "expected probe + pen join + diagnosis");
    assert!(cmds[1].contains("goat2-pen") && cmds[1].contains("join"));

    // 2. If Pen 2 join fails on an already-ready host, fail closed and redact joinCode.
    let fail_transport = MockTransport::new();
    fail_transport.push_exec_ok(healthy_probe);
    fail_transport.push_exec(move |_, _| {
        Ok(SshExecOutput {
            exit_code: 1,
            stdout: String::new(),
            stderr: format!("join rejected for {secret_join}"),
        })
    });

    let fail_res = prepare_host_with_config(&fail_transport, &req, &fast_test_config()).await;
    assert_eq!(fail_res.status, SshHostPrepareStatus::Failed);
    assert_eq!(fail_res.stage, SshHostPrepareStage::Install);
    let err = fail_res.error.as_deref().expect("error");
    assert!(!err.contains(secret_join), "join_code leaked: {err}");
    assert!(err.contains(REDACTED_MARKER));
}

const LEAKED_TOKEN: &str = "ghp_0123456789abcdefghijklmnopqrstuvwxyzAB";

fn noisy_output_with_token() -> String {
    format!(
        "installer: starting\nfatal: Authorization: Bearer {LEAKED_TOKEN}\n{}\nerror: done\n",
        "x".repeat(100_000)
    )
}

/// GOAT 1 #3262 (P0-01.5): remote output is redacted and bounded where the error text is
/// built, whether the remote command wrote it to stderr or only to stdout.
#[test]
fn exec_failure_text_is_redacted_and_bounded_where_it_is_built() {
    for (stdout, stderr) in [
        (noisy_output_with_token(), String::new()),
        (String::new(), noisy_output_with_token()),
    ] {
        let out = SshExecOutput {
            exit_code: 1,
            stdout,
            stderr,
        };
        let message = format_exec_failure("remote installer", &out, None);
        assert!(
            !message.contains(LEAKED_TOKEN),
            "remote output kept a token"
        );
        assert!(
            message.len() <= MAX_COMMAND_OUTPUT_DETAIL_BYTES + 64,
            "remote output kept unbounded: {} bytes",
            message.len()
        );
        assert!(message.starts_with("remote installer failed (exit 1): "));
    }
}

/// The failed result (sent to the UI and MCP callers) carries a bounded, redacted error.
#[tokio::test]
async fn failed_prepare_result_error_is_redacted_and_bounded() {
    let transport = MockTransport::new();
    transport.push_exec_output(1, String::new(), noisy_output_with_token());
    // A failed POSIX probe is asked again through PowerShell (Windows OpenSSH); a POSIX host has none.
    transport.push_exec_output(127, "", "sh: 1: powershell.exe: not found");
    let req = SshHostPrepareRequest {
        host: "devbox".into(),
        ..Default::default()
    };
    let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;
    assert_eq!(res.status, SshHostPrepareStatus::Failed);
    assert_eq!(res.stage, SshHostPrepareStage::Probe);
    let err = res.error.expect("error");
    assert!(!err.contains(LEAKED_TOKEN), "result error kept a token");
    assert!(
        err.len() <= MAX_COMMAND_OUTPUT_DETAIL_BYTES + 64,
        "result error unbounded: {} bytes",
        err.len()
    );
}

const JOIN: &str = "join-QwErTy0987654321ZxCv";

/// Output that puts [JOIN] across the place [cut_middle] cuts a long detail.
fn join_across_the_cut() -> String {
    let head = (MAX_COMMAND_OUTPUT_DETAIL_BYTES - "\n[... output cut ...]\n".len()) / 2;
    format!("{}{JOIN}{}", "a".repeat(head - 6), "b".repeat(10_000))
}

fn assert_no_join_fragment(text: &str) {
    for start in 0..=JOIN.len() - 6 {
        let fragment = &JOIN[start..start + 6];
        assert!(
            !text.contains(fragment),
            "join code fragment {fragment:?} kept"
        );
    }
}

struct AlwaysTransport(SshExecOutput);

#[async_trait]
impl SshTransport for AlwaysTransport {
    async fn exec(
        &self,
        _: &str,
        _: &str,
        _: Duration,
    ) -> Result<SshExecOutput, SshTransportError> {
        Ok(self.0.clone())
    }
    async fn upload_file(
        &self,
        _: &str,
        _: &Path,
        _: &str,
        _: Duration,
    ) -> Result<(), SshTransportError> {
        Ok(())
    }
}

/// Review R1 P1: the join code is redacted before any cut, so no piece of it survives.
#[tokio::test]
async fn join_code_across_the_cut_leaves_no_fragment() {
    // ssh exit 255 (transport error), then the failed result.
    let transport_err =
        classify_ssh_exec_failure(255, &join_across_the_cut(), Some(JOIN)).expect("255");
    let res = RunState::new("devbox".into(), Some(JOIN.into()))
        .fail(SshHostPrepareStage::Probe, transport_err.to_string());
    let err = res.error.expect("error");
    assert_no_join_fragment(&err);
    assert!(err.len() <= MAX_ERROR_BYTES, "{} bytes", err.len());

    // A health check that keeps failing with the join code in its output.
    let transport = AlwaysTransport(SshExecOutput {
        exit_code: 1,
        stdout: join_across_the_cut(),
        stderr: String::new(),
    });
    let reason = wait_for_remote_health(
        &transport,
        "devbox",
        "health",
        &fast_test_config(),
        Some(JOIN),
        false,
    )
    .await
    .expect_err("never healthy");
    assert_no_join_fragment(&reason);

    // The staging folder step.
    let reason =
        create_remote_staging_dir(&transport, "devbox", Duration::from_secs(5), Some(JOIN))
            .await
            .expect_err("mktemp failed");
    assert_no_join_fragment(&reason);
}

/// Review R1 P1: values a successful diagnosis keeps are redacted and bounded too.
#[test]
fn provider_paths_and_versions_from_output_are_redacted_and_bounded() {
    let long = "p".repeat(10_000);
    let stdout = format!(
        "PROVIDER\tcodex\t1\t/opt/{JOIN}/Bearer {LEAKED_TOKEN}/{long}\t1\tcodex-cli 0.12.0\n"
    );
    let parsed = parse_provider_diagnosis_output(&stdout, Some(JOIN));
    let codex = parsed
        .iter()
        .find(|p| p.provider == "codex")
        .expect("codex");
    let path = codex.path.as_deref().expect("path");
    assert!(
        !path.contains(LEAKED_TOKEN) && !path.contains(JOIN),
        "{path}"
    );
    assert!(path.len() <= MAX_COMMAND_OUTPUT_DETAIL_BYTES);

    let version =
        parse_host_version(&format!("Bearer {LEAKED_TOKEN}{long}"), None).expect("version");
    assert!(!version.contains(LEAKED_TOKEN));
    assert!(version.len() <= MAX_VERSION_BYTES);
    assert_eq!(
        parse_host_version("goat2-host 0.4.0", None).as_deref(),
        Some("0.4.0")
    );
}

#[test]
fn cut_middle_keeps_its_bound_for_any_limit() {
    let text = "\u{e9}".repeat(100);
    for max in [0, 1, 5, 21, 43, 44, 45, 100, 199, 200, 1000] {
        let cut = cut_middle(&text, max);
        assert!(cut.len() <= max, "max {max}: {} bytes", cut.len());
    }
    assert_eq!(cut_middle("", 10), "");
    assert_eq!(cut_middle("short", 10), "short");
}

/// Review R2 P1: a version a remote printed is redacted with the join code before it is kept.
#[tokio::test]
async fn probe_and_health_versions_never_keep_the_join_code() {
    let transport = MockTransport::new();
    transport.push_exec_ok(format!(
        "OS=Linux\nARCH=x86_64\nBIN=/home/ubuntu/.local/bin/goat2-host\nVERSION={{\"version\":\"{JOIN}\"}}\nHEALTHY=yes\nWRITABLE=yes\n"
    ));
    transport.push_exec_ok("joined\n");
    transport.push_exec_ok(sample_provider_diag_stdout());
    let req = SshHostPrepareRequest {
        host: "devbox".into(),
        join_code: Some(JOIN.into()),
        ..Default::default()
    };
    let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;
    let version = res.version.unwrap_or_default();
    assert_no_join_fragment(&version);
    assert!(!version.contains(JOIN), "probe version kept the join code");
}

/// Review R2 P1: an ssh exit 255 builds its transport error with the join code redacted.
#[test]
fn exit_255_transport_error_never_keeps_the_join_code() {
    let err = classify_ssh_exec_failure(255, &format!("echoed {JOIN} then failed"), Some(JOIN))
        .expect("255");
    assert!(
        !err.to_string().contains(JOIN),
        "transport error kept the join code"
    );
}

/// The local ssh client's notices: a configured key file that is missing and the post-quantum warning OpenSSH 10.1+
/// prints for an older server. They come first on every connection.
const SSH_CLIENT_NOTICES: &str = "no such identity: /Users/dev/.ssh/id_rsa: No such file or directory\r\n\
no such identity: /Users/dev/.ssh/id_ecdsa: No such file or directory\n\
** WARNING: connection is not using a post-quantum key exchange algorithm.\n\
** This session may be vulnerable to \"store now, decrypt later\" attacks.\n\
** The server may need to be upgraded. See https://openssh.com/pq.html\n\
Warning: Permanently added '10.0.0.5' (ED25519) to the list of known hosts.\n\
Pseudo-terminal will not be allocated because stdin is not a terminal.\n";

/// The installer's error names what failed on the host, never the local ssh client's notices.
#[test]
fn installer_failure_text_drops_ssh_client_notices() {
    let out = SshExecOutput {
        exit_code: 1,
        stdout: String::new(),
        stderr: format!("{SSH_CLIENT_NOTICES}goat2 install: tar is required\n"),
    };
    assert_eq!(
        format_exec_failure("remote installer", &out, None),
        "remote installer failed (exit 1): goat2 install: tar is required"
    );
}

/// When stderr holds only notices, the command's stdout is the diagnosis.
#[test]
fn notices_only_stderr_falls_back_to_stdout() {
    let out = SshExecOutput {
        exit_code: 1,
        stdout: "goat2 install: no space left on device\n".into(),
        stderr: SSH_CLIENT_NOTICES.into(),
    };
    assert_eq!(
        format_exec_failure("remote installer", &out, None),
        "remote installer failed (exit 1): goat2 install: no space left on device"
    );
}

/// A remote line that only looks like a notice further in is kept.
#[test]
fn a_remote_line_mentioning_a_notice_is_kept() {
    let out = SshExecOutput {
        exit_code: 1,
        stdout: String::new(),
        stderr: "installer: no such identity: build key\n".into(),
    };
    assert_eq!(
        format_exec_failure("remote installer", &out, None),
        "remote installer failed (exit 1): installer: no such identity: build key"
    );
}

/// An ssh exit 255 (and scp) keeps its classification, with the notices gone from the detail.
#[test]
fn transport_failures_drop_ssh_client_notices() {
    let stderr = format!("{SSH_CLIENT_NOTICES}jun@10.0.0.5: Permission denied (publickey).\n");
    let Some(SshTransportError::AuthFailed(detail)) = classify_ssh_exec_failure(255, &stderr, None)
    else {
        panic!("not an auth failure");
    };
    assert!(
        detail.ends_with(": jun@10.0.0.5: Permission denied (publickey)."),
        "{detail}"
    );
    assert!(!detail.contains("no such identity"), "{detail}");
    assert!(!detail.contains("post-quantum"), "{detail}");
    let Some(SshTransportError::Unreachable(detail)) =
        classify_ssh_exec_failure(255, SSH_CLIENT_NOTICES, None)
    else {
        panic!("not unreachable");
    };
    assert_eq!(detail, "ssh exited with status 255");
    let SshTransportError::Io(detail) = classify_scp_failure(
        1,
        &format!("{SSH_CLIENT_NOTICES}scp: /tmp/x: Disk quota exceeded\n"),
    ) else {
        panic!("not an io error");
    };
    assert_eq!(
        detail,
        "scp exited with status 1: scp: /tmp/x: Disk quota exceeded"
    );
}

/// A non-interactive SSH shell has no login PATH (macOS sshd: /usr/bin:/bin:/usr/sbin:/sbin), so the diagnosis
/// looks where provider CLIs are installed: ~/.local/bin, ~/.bun/bin, /usr/local/bin and /opt/homebrew/bin.
#[cfg(unix)]
#[test]
fn provider_diagnosis_finds_clis_outside_the_non_interactive_path() {
    use std::os::unix::fs::PermissionsExt as _;
    let cmd = build_provider_diagnosis_command();
    assert!(
        cmd.starts_with(
            "PATH=\"$HOME/.local/bin:$HOME/.bun/bin:/usr/local/bin:/opt/homebrew/bin:$PATH\"\n"
        ),
        "{cmd}"
    );
    let home = tempfile::tempdir().unwrap();
    let fake = |dir: &str, name: &str, version: &str| {
        let dir = home.path().join(dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cli = dir.join(name);
        std::fs::write(&cli, format!("#!/bin/sh\necho '{version}'\n")).unwrap();
        std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    // Every other CLI is found first in ~/.local/bin, so no real program on this machine runs.
    for name in PROVIDER_CLIS.iter().filter(|n| **n != "ocx") {
        fake(".local/bin", name, "fake 1.0.0");
    }
    fake(".bun/bin", "ocx", "ocx 9.9.9");
    let out = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(&cmd)
        .env_clear()
        .env("HOME", home.path())
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        // The fake CLIs are new files; on a loaded macOS runner their first run can exceed the 5 s probe.
        .env("GOAT2_PROVIDER_PROBE_SECS", "60")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let diagnosed = parse_provider_diagnosis_output(&String::from_utf8_lossy(&out.stdout), None);
    let ocx = diagnosed.iter().find(|d| d.provider == "ocx").unwrap();
    assert!(ocx.installed && ocx.healthy, "{ocx:?}");
    assert_eq!(ocx.version.as_deref(), Some("ocx 9.9.9"));
}

#[cfg(unix)]
#[test]
fn provider_diagnosis_marks_codex_unhealthy_when_sqlite_home_volume_is_missing() {
    use std::os::unix::fs::PermissionsExt;

    let home = tempfile::tempdir().unwrap();
    let bin = home.path().join(".local/bin");
    let codex_home = home.path().join(".codex");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::create_dir_all(&codex_home).unwrap();
    let codex_bin = bin.join("codex");
    std::fs::write(&codex_bin, "#!/bin/sh\necho 'codex-cli 0.177.3'\n").unwrap();
    let mut perms = std::fs::metadata(&codex_bin).unwrap().permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&codex_bin, perms).unwrap();
    std::fs::write(
        codex_home.join("config.toml"),
        "sqlite_home = \"/Volumes/MissingExternalSSD_5526/codex-sqlite\"\n",
    )
    .unwrap();

    let cmd = build_provider_diagnosis_command();
    let out = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(&cmd)
        .env_clear()
        .env("HOME", home.path())
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        // The fake CLIs are new files; on a loaded macOS runner their first run can exceed the 5 s probe.
        .env("GOAT2_PROVIDER_PROBE_SECS", "60")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let diagnosed = parse_provider_diagnosis_output(&String::from_utf8_lossy(&out.stdout), None);
    let codex = diagnosed.iter().find(|d| d.provider == "codex").unwrap();
    assert!(codex.installed, "{codex:?}");
    assert!(
        !codex.healthy,
        "codex must not report healthy when configured sqlite_home volume is missing: {codex:?}"
    );
    let detail = codex.detail.as_deref().unwrap_or("");
    assert!(
        detail.contains("state volume unavailable")
            && detail.contains("/Volumes/MissingExternalSSD_5526/codex-sqlite"),
        "{detail}"
    );
}

/// The Nightly host feed (this build's release source, as fleet join over SSH sends it).
const NIGHTLY_HOST_FEED: &str =
    "https://raw.githubusercontent.com/goat-si/goat2-releases/main/feeds/host-nightly.json";

/// Live Nightly report 2026-12-12 (Tailscale SSH): a fresh install from the Nightly feed without a version ran the
/// installer with --base-url https://github.com/<owner>/<repo>/releases/download and no version, so it fetched
/// <base>/latest (HTTP 404, "could not resolve latest version"). The host now reads the tag the feed names and pins it;
/// the installer still gets the releases/download base and builds every URL itself.
const NIGHTLY_TAG: &str = "goat2-v0.1.0-nightly.20261212.2";
const NIGHTLY_RELEASES: &str = "https://github.com/goat-si/goat2-releases/releases/download";

fn nightly_feed_tag(
    feed: url::Url,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send>> {
    Box::pin(async move {
        assert_eq!(feed.as_str(), NIGHTLY_HOST_FEED);
        Ok(NIGHTLY_TAG.to_owned())
    })
}

fn unreadable_feed(
    _feed: url::Url,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send>> {
    Box::pin(async { Err("HTTP 503".to_owned()) })
}

fn feed_never_read(
    _feed: url::Url,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send>> {
    Box::pin(async { panic!("the release feed must not be read here") })
}

/// A fresh Linux host: probe, staging folder, install, cleanup, health, diagnosis.
fn fresh_install_transport() -> MockTransport {
    let transport = MockTransport::new();
    transport.push_exec_ok("OS=Linux\nARCH=x86_64\nBIN=\nVERSION=\nHEALTHY=no\nWRITABLE=yes\n");
    transport.push_exec_ok("/tmp/goat2-prepare.feed0001\n");
    transport.push_exec_ok(format!("{SERVICE_RUNNING_CONFIRMATION}\n"));
    transport.push_exec_ok(""); // cleanup
    transport.push_exec_ok("HTTP_STATUS=200\n");
    transport.push_exec_ok(sample_provider_diag_stdout());
    transport
}

fn installer_command(transport: &MockTransport) -> String {
    let cmds = transport.exec_commands();
    cmds.iter()
        .find(|cmd| cmd.contains("--base-url"))
        .cloned()
        .unwrap_or_else(|| panic!("no installer run: {cmds:#?}"))
}

#[tokio::test]
async fn nightly_host_feed_without_a_version_installs_the_tag_the_feed_names() {
    for (version, reader, expect) in [
        (None, nightly_feed_tag as ReleaseFeedTagReader, NIGHTLY_TAG),
        (
            Some("latest"),
            nightly_feed_tag as ReleaseFeedTagReader,
            NIGHTLY_TAG,
        ),
        (
            Some("goat2-v0.1.0-nightly.20261211.1"),
            feed_never_read as ReleaseFeedTagReader,
            "goat2-v0.1.0-nightly.20261211.1",
        ),
    ] {
        let transport = fresh_install_transport();
        let req = SshHostPrepareRequest {
            host: "devbox".into(),
            base_url: Some(NIGHTLY_HOST_FEED.into()),
            version: version.map(str::to_owned),
            ..Default::default()
        };
        let cfg = SshHostPrepareConfig {
            release_feed_tag: reader,
            ..fast_test_config()
        };
        let res = prepare_host_with_config(&transport, &req, &cfg).await;
        assert_eq!(
            res.status,
            SshHostPrepareStatus::Ready,
            "{version:?}: {res:?}"
        );
        let install = installer_command(&transport);
        // The installer gets the repository's releases (never the unsigned feed's own URLs) and the tag to install.
        assert!(
            install.contains(&format!("--base-url '{NIGHTLY_RELEASES}'")),
            "{install}"
        );
        assert!(!install.contains(".json"), "{install}");
        assert!(
            install.contains(&format!("--version '{expect}'")),
            "{install}"
        );
    }
}

#[tokio::test]
async fn an_unreadable_release_feed_fails_before_anything_is_staged() {
    let transport = MockTransport::new();
    transport.push_exec_ok("OS=Linux\nARCH=x86_64\nBIN=\nVERSION=\nHEALTHY=no\nWRITABLE=yes\n");
    let req = SshHostPrepareRequest {
        host: "devbox".into(),
        base_url: Some(NIGHTLY_HOST_FEED.into()),
        ..Default::default()
    };
    let cfg = SshHostPrepareConfig {
        release_feed_tag: unreadable_feed,
        ..fast_test_config()
    };
    let res = prepare_host_with_config(&transport, &req, &cfg).await;
    assert_eq!(res.status, SshHostPrepareStatus::Failed);
    assert_eq!(res.stage, SshHostPrepareStage::Install);
    let error = res.error.unwrap_or_default();
    assert!(
        error.contains("could not read the release to install from the release feed"),
        "{error}"
    );
    assert!(error.contains("HTTP 503"), "{error}");
    // Only the probe ran: nothing was staged or uploaded on the remote.
    assert_eq!(transport.exec_commands().len(), 1);
    assert!(transport.uploaded().is_empty());
}

/// A feed without a version still means "install when missing": a ready host keeps the version it runs, and the feed
/// is not read.
#[tokio::test]
async fn a_ready_host_given_the_feed_without_a_version_is_left_as_it_is() {
    let transport = MockTransport::new();
    transport.push_exec_ok(
        "OS=Linux\nARCH=x86_64\nBIN=/home/dev/.local/bin/goat2-host\nVERSION={\"version\":\"0.1.0-nightly.20261201.1\"}\nHEALTHY=yes\nWRITABLE=yes\n",
    );
    transport.push_exec_ok(sample_provider_diag_stdout());
    let req = SshHostPrepareRequest {
        host: "devbox".into(),
        base_url: Some(NIGHTLY_HOST_FEED.into()),
        ..Default::default()
    };
    let cfg = SshHostPrepareConfig {
        release_feed_tag: feed_never_read,
        ..fast_test_config()
    };
    let res = prepare_host_with_config(&transport, &req, &cfg).await;
    assert_eq!(res.status, SshHostPrepareStatus::Ready, "{res:?}");
    assert!(
        transport
            .exec_commands()
            .iter()
            .all(|cmd| !cmd.contains("--base-url"))
    );
}

/// force_upgrade without a version on a healthy host: it upgrades to the tag the feed names (the installer gets it, the
/// health wait checks the running version against the installed one).
#[tokio::test]
async fn force_upgrade_from_the_feed_without_a_version_pins_the_feeds_tag() {
    let transport = MockTransport::new();
    transport.push_exec_ok(
        "OS=Linux\nARCH=x86_64\nBIN=/home/dev/.local/bin/goat2-host\nVERSION={\"version\":\"goat2-v0.1.0-nightly.20261201.1\"}\nHEALTHY=yes\nWRITABLE=yes\n",
    );
    transport.push_exec_ok("/tmp/goat2-prepare.force002\n");
    transport.push_exec_ok("installed\n");
    // The steps after the install (activation, health, diagnosis) answer nothing useful; this test reads the
    // install command only.
    for _ in 0..200 {
        transport.push_exec_ok("");
    }
    let req = SshHostPrepareRequest {
        host: "devbox".into(),
        base_url: Some(NIGHTLY_HOST_FEED.into()),
        force_upgrade: true,
        ..Default::default()
    };
    let cfg = SshHostPrepareConfig {
        release_feed_tag: nightly_feed_tag,
        ..fast_test_config()
    };
    // Only the install command matters here; what follows it (activation, health) has its own tests.
    let _ = prepare_host_with_config(&transport, &req, &cfg).await;
    let install = installer_command(&transport);
    assert!(
        install.contains(&format!("--version '{NIGHTLY_TAG}'")),
        "{install}"
    );
    assert!(install.contains("--no-service"), "{install}");
}

fn feed_naming_latest(
    _feed: url::Url,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send>> {
    Box::pin(async { Ok("latest".to_owned()) })
}

#[tokio::test]
async fn a_feed_whose_tag_is_latest_is_refused() {
    let transport = MockTransport::new();
    transport.push_exec_ok("OS=Linux\nARCH=x86_64\nBIN=\nVERSION=\nHEALTHY=no\nWRITABLE=yes\n");
    let req = SshHostPrepareRequest {
        host: "devbox".into(),
        base_url: Some(NIGHTLY_HOST_FEED.into()),
        ..Default::default()
    };
    let cfg = SshHostPrepareConfig {
        release_feed_tag: feed_naming_latest,
        ..fast_test_config()
    };
    let res = prepare_host_with_config(&transport, &req, &cfg).await;
    assert_eq!(res.status, SshHostPrepareStatus::Failed);
    assert!(
        res.error
            .as_deref()
            .is_some_and(|e| e.contains("names an unusable release")),
        "{res:?}"
    );
    assert_eq!(transport.exec_commands().len(), 1);
}

/// The same report's error opened with the local ssh client's own warnings (an IdentityFile that does not exist),
/// which say nothing about the install and pushed the installer's reason down.
#[test]
fn exec_failure_leaves_out_the_ssh_clients_own_warnings() {
    let out = SshExecOutput {
        exit_code: 1,
        stdout: String::new(),
        stderr: "no such identity: /Users/jun/.ssh/id_rsa: No such file or directory\r\nWarning: Identity file /Users/jun/.ssh/goat not accessible: No such file or directory.\nWarning: Permanently added 'devbox' (ED25519) to the list of known hosts.\r\ncurl: (56) The requested URL returned error: 404\ngoat2 install: could not resolve latest version\n".into(),
    };
    let message = format_exec_failure("remote installer", &out, None);
    assert_eq!(
        message,
        "remote installer failed (exit 1): curl: (56) The requested URL returned error: 404\ngoat2 install: could not resolve latest version"
    );
    // Only the ssh client's warnings: the installer's own output (stdout) says what happened.
    let only_noise = SshExecOutput {
        exit_code: 1,
        stdout: "goat2 install: archive download failed\n".into(),
        stderr: "no such identity: /Users/jun/.ssh/id_ed25519: No such file or directory\n".into(),
    };
    assert_eq!(
        format_exec_failure("remote installer", &only_noise, None),
        "remote installer failed (exit 1): goat2 install: archive download failed"
    );
}

// #5900: on a Linux host without a systemd user manager (a container) the installer starts its keepalive, waits for the
// host to answer and says so. Add a machine took that for a missing service, ran goat2-host service install (which
// cannot reach a user manager) and reported a failure for a host that was installed, joined and online.
#[tokio::test]
async fn a_keepalive_started_host_is_ready_without_a_service_install() {
    let transport = MockTransport::new();
    transport.push_exec_ok("OS=Linux\nARCH=x86_64\nBIN=\nVERSION=\nHEALTHY=no\nWRITABLE=yes\n");
    transport.push_exec_ok("/tmp/goat2-prepare.keep0001\n");
    transport.push_exec_ok(format!(
        "Installed goat2-v0.1.0-nightly.20261213.3\n{KEEPALIVE_RUNNING_CONFIRMATION}\nNo systemd user manager here; /home/u/.local/share/goat2-host/keepalive.sh keeps the host running (stop it: kill 1).\n"
    ));
    transport.push_exec_ok(""); // cleanup
    transport.push_exec_ok(
        "HTTP_STATUS=200\nVERSION={\"version\":\"goat2-v0.1.0-nightly.20261213.3\"}\n",
    );
    transport.push_exec_ok(sample_provider_diag_stdout());
    let req = SshHostPrepareRequest {
        host: "tsrepro2".into(),
        base_url: Some("https://releases.example.com/goat2".into()),
        ..Default::default()
    };
    let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;
    let cmds = transport.exec_commands();
    assert_eq!(res.status, SshHostPrepareStatus::Ready, "{res:?}");
    assert_eq!(res.stage, SshHostPrepareStage::Complete);
    assert!(res.server_healthy);
    assert_eq!(res.service_mode, Some(SshHostServiceMode::Keepalive));
    assert!(
        !cmds.iter().any(|c| c.contains("service install")),
        "no service install on a keepalive host: {cmds:#?}"
    );
    // The installer Add a machine uploads prints the line this run reads, after the host answered.
    let keepalive = DEFAULT_INSTALL_SCRIPT
        .split("start_keepalive() {")
        .nth(1)
        .expect("installer has start_keepalive");
    let answered = keepalive
        .find("until \"$host\" status --data-dir")
        .expect("keepalive waits for status");
    let said = keepalive
        .find(&format!("say '{KEEPALIVE_RUNNING_CONFIRMATION}'"))
        .expect("installer prints the keepalive confirmation");
    assert!(answered < said);
}

// A systemd host keeps no keepalive notice (#5900 control).
#[tokio::test]
async fn a_service_host_reports_no_keepalive_mode() {
    let transport = fresh_install_transport();
    let req = SshHostPrepareRequest {
        host: "devbox".into(),
        base_url: Some("https://releases.example.com/goat2".into()),
        version: Some("0.5.0".into()),
        ..Default::default()
    };
    let res = prepare_host_with_config(&transport, &req, &fast_test_config()).await;
    assert_eq!(res.status, SshHostPrepareStatus::Ready, "{res:?}");
    assert_eq!(res.service_mode, None);
}

/// Agents on this machine can open the file from which the script is sent. With a Vault fence the script runs over there only when it
/// arrived as GOAT wrote it.
#[tokio::test]
async fn with_a_fence_a_changed_install_script_does_not_run() {
    use goat2_engine_api::vault_fence::{FenceDecision, FixedFence, fence_for_this_thread};
    let _fence = fence_for_this_thread(FixedFence::new(FenceDecision::Plain).shared());
    let probe = "OS=Linux\nARCH=x86_64\nBIN=\nVERSION=\nHEALTHY=no\nWRITABLE=yes\n";
    let request = SshHostPrepareRequest {
        host: "devbox".into(),
        base_url: Some("https://releases.example.com/goat2".into()),
        version: Some("0.5.0".into()),
        ..Default::default()
    };
    let config = fast_test_config();
    let sent = config.install_script_source.clone().unwrap();
    let digest = format!(
        "{:x}",
        <sha2::Sha256 as sha2::Digest>::digest(sent.as_bytes())
    );

    for (there, runs) in [("0".repeat(64), false), (digest, true)] {
        let transport = MockTransport::new();
        transport.push_exec_ok(probe);
        transport.push_exec_ok("/tmp/goat2-prepare.abc12345\n");
        transport.push_exec_ok(format!("{there}\n"));
        if runs {
            transport.push_exec(|_, _| Err(SshTransportError::Io("enough".into())));
        }
        transport.push_exec_ok(""); // cleanup
        let result = prepare_host_with_config(&transport, &request, &config).await;
        let commands = transport.exec_commands();
        assert!(commands[2].contains("sha256sum"), "{commands:?}");
        let is_install = |command: &String| command.contains("--base-url");
        assert_eq!(commands.iter().any(is_install), runs, "{commands:?}");
        assert_eq!(result.status, SshHostPrepareStatus::Failed);
        if !runs {
            assert_eq!(result.stage, SshHostPrepareStage::Verify);
        }
    }
}

#[tokio::test]
async fn create_remote_staging_dir_and_cleanup_reject_unsafe_paths() {
    for bad in [
        "/",
        "/tmp",
        "/home/ubuntu",
        "/etc",
        "/goat2-prepare.12345678",
        "/tmp/goat2-prepare.12345678/",
        "/tmp/goat2-prepare.short",
        "/tmp//goat2-prepare.12345678",
        "/tmp/./goat2-prepare.12345678",
        "/tmp/../tmp/goat2-prepare.12345678",
        "/tmp/goat2-prepare.1234$567",
        "/tmp/bad;dir/goat2-prepare.12345678",
    ] {
        let transport = MockTransport::new();
        transport.push_exec_ok(format!("{bad}\n"));
        assert!(
            create_remote_staging_dir(&transport, "devbox", Duration::from_secs(5), None)
                .await
                .is_err(),
            "create_remote_staging_dir must reject {bad:?}"
        );
        assert!(
            super::windows::Platform::Posix
                .cleanup_command(bad)
                .is_err(),
            "cleanup_command must reject {bad:?}"
        );
    }

    for good in [
        "/tmp/goat2-prepare.AbCd1234",
        "/var/folders/aa/bb/T/goat2-prepare.1234_56-7.8",
    ] {
        let transport = MockTransport::new();
        transport.push_exec_ok(format!("{good}\n"));
        let created = create_remote_staging_dir(&transport, "devbox", Duration::from_secs(5), None)
            .await
            .unwrap_or_else(|e| panic!("expected {good:?} to be accepted: {e}"));
        assert_eq!(created, good);
        let cleanup = super::windows::Platform::Posix
            .cleanup_command(good)
            .unwrap_or_else(|e| panic!("expected cleanup for {good:?}: {e}"));
        assert_eq!(cleanup, format!("rm -rf -- '{good}'"));
    }
}
