//! #5517 (macOS remote over Tailscale): an install that left `versions/` empty went on to a 60 s health wait whose
//! last check had a 100 ms SSH budget and reported "timed out after 0s". The install and health commands run here
//! in a real local shell against a scratch HOME (nothing connects, nothing touches this machine's GOAT).

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::*;

type Step = Box<dyn Fn(&Path, &str) -> Result<SshExecOutput, SshTransportError> + Send>;

/// A remote machine in a scratch folder: scripted answers for the steps a test does not run, the real shell for the
/// ones it does, and uploads copied to the absolute path the run names (the staging folder is in the scratch folder).
struct ScratchRemote {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    steps: Mutex<VecDeque<Step>>,
    calls: Mutex<Vec<String>>,
}

impl ScratchRemote {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let home = root.join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(root.join("stage")).unwrap();
        Self {
            _tmp: tmp,
            root,
            home,
            steps: Mutex::new(VecDeque::new()),
            calls: Mutex::new(Vec::new()),
        }
    }

    fn answer(&self, stdout: &str) {
        let stdout = stdout.to_owned();
        self.steps.lock().unwrap().push_back(Box::new(move |_, _| {
            Ok(SshExecOutput {
                exit_code: 0,
                stdout: stdout.clone(),
                stderr: String::new(),
            })
        }));
    }

    /// The next command runs in /bin/sh with HOME in the scratch folder and only the system PATH.
    fn run_next(&self) {
        self.steps
            .lock()
            .unwrap()
            .push_back(Box::new(|home, cmd| Ok(run_sh(home, cmd))));
    }

    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

fn run_sh(home: &Path, cmd: &str) -> SshExecOutput {
    let out = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(cmd)
        .env_clear()
        .env("HOME", home)
        .env("PATH", "/usr/bin:/bin")
        .output()
        .unwrap();
    SshExecOutput {
        exit_code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

#[async_trait]
impl SshTransport for ScratchRemote {
    async fn exec(
        &self,
        _host: &str,
        remote_cmd: &str,
        _timeout: Duration,
    ) -> Result<SshExecOutput, SshTransportError> {
        self.calls.lock().unwrap().push(remote_cmd.to_owned());
        let step = self
            .steps
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected remote command: {remote_cmd}"));
        step(&self.home, remote_cmd)
    }

    async fn upload_file(
        &self,
        _host: &str,
        local_path: &Path,
        remote_path: &str,
        _timeout: Duration,
    ) -> Result<(), SshTransportError> {
        std::fs::copy(local_path, remote_path)
            .map(|_| ())
            .map_err(|e| SshTransportError::Io(e.to_string()))
    }
}

fn config(installer: &str, health_wait: Duration) -> SshHostPrepareConfig {
    SshHostPrepareConfig {
        command_timeout: Duration::from_secs(5),
        transfer_timeout: Duration::from_secs(5),
        install_timeout: Duration::from_secs(5),
        health_wait_timeout: health_wait,
        health_poll_interval: Duration::from_millis(10),
        install_script_source: Some(installer.to_owned()),
        release_feed_tag: crate::ssh::host_prepare::no_release_feed_in_tests,
    }
}

/// A local port nothing listens on: /health there is refused at once (HTTP_STATUS=000).
fn closed_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn request(port: u16) -> SshHostPrepareRequest {
    SshHostPrepareRequest {
        host: "macmini".into(),
        base_url: Some("https://releases.example.com/goat2".into()),
        version: Some("0.6.0".into()),
        port: Some(port),
        ..Default::default()
    }
}

const PROBE_FRESH_MAC: &str = "OS=Darwin\nARCH=arm64\nBIN=\nVERSION=\nHEALTHY=no\nWRITABLE=yes\n";

/// The reported remote: the installer made versions/ and exited 0 without installing anything. The install step
/// fails there with the reason, before any service start or health wait.
#[tokio::test]
async fn an_installer_that_exits_0_without_installing_fails_at_install() {
    let remote = ScratchRemote::new();
    remote.answer(PROBE_FRESH_MAC);
    remote.answer(&format!("{}\n", remote.root.join("stage").display()));
    remote.run_next(); // the install command, for real
    remote.run_next(); // staging cleanup
    let installer = "#!/bin/sh\nmkdir -p \"$HOME/.local/share/goat2-host/versions\"\nprintf 'downloading\\n' >&2\nexit 0\n";

    let res = prepare_host_with_config(
        &remote,
        &request(closed_port()),
        &config(installer, Duration::from_secs(5)),
    )
    .await;

    assert_eq!(res.status, SshHostPrepareStatus::Failed, "{res:?}");
    assert_eq!(res.stage, SshHostPrepareStage::Install, "{res:?}");
    let error = res.error.as_deref().unwrap_or_default();
    assert!(
        error.contains("no goat2-host that runs is installed"),
        "{error}"
    );
    assert!(
        error.contains("downloading"),
        "the installer's own output stays: {error}"
    );
    // Probe, staging folder, install, cleanup: no service start and no health wait.
    assert_eq!(remote.calls().len(), 4, "{:#?}", remote.calls());
    assert!(
        std::fs::read_dir(remote.home.join(".local/share/goat2-host/versions"))
            .unwrap()
            .next()
            .is_none()
    );
}

/// An installer that did install passes the check: the launcher it linked answers `version`.
#[tokio::test]
async fn an_installer_that_links_a_goat2_host_passes_the_install_check() {
    let remote = ScratchRemote::new();
    remote.answer(PROBE_FRESH_MAC);
    remote.answer(&format!("{}\n", remote.root.join("stage").display()));
    remote.run_next();
    remote.run_next();
    remote.answer("HTTP_STATUS=200\nVERSION={\"version\":\"0.6.0\"}\n");
    remote.answer("PROVIDER\tcodex\t0\t\t0\tnot installed\n");
    let installer = format!(
        r#"#!/bin/sh
set -e
mkdir -p "$HOME/.local/bin"
cat > "$HOME/.local/bin/goat2-host" <<'HOST'
#!/bin/sh
printf '{{"version":"0.6.0"}}\n'
HOST
chmod 755 "$HOME/.local/bin/goat2-host"
printf '%s\n' '{SERVICE_RUNNING_CONFIRMATION}'
"#
    );

    let res = prepare_host_with_config(
        &remote,
        &request(closed_port()),
        &config(&installer, Duration::from_secs(5)),
    )
    .await;

    assert_eq!(res.status, SshHostPrepareStatus::Ready, "{res:?}");
    assert_eq!(res.version.as_deref(), Some("0.6.0"));
}

/// Nothing installed at the health wait (an installer that reported a running service and was wrong): the wait
/// stops at the first check with that reason instead of polling a host that cannot answer until it runs out.
#[tokio::test]
async fn the_health_wait_stops_at_once_when_no_goat2_host_is_installed() {
    let remote = ScratchRemote::new();
    remote.answer(PROBE_FRESH_MAC);
    remote.answer(&format!("{}\n", remote.root.join("stage").display()));
    remote.answer(&format!("{SERVICE_RUNNING_CONFIRMATION}\n")); // install, scripted: its check is skipped
    remote.answer(""); // cleanup
    for _ in 0..400 {
        remote.run_next(); // health checks, for real (no goat2-host in the scratch HOME)
    }
    let started = std::time::Instant::now();

    let res = prepare_host_with_config(
        &remote,
        &request(closed_port()),
        &config("#!/bin/sh\nexit 0\n", Duration::from_secs(3)),
    )
    .await;

    assert_eq!(res.stage, SshHostPrepareStage::HealthWait, "{res:?}");
    let error = res.error.as_deref().unwrap_or_default();
    assert!(
        error.contains("goat2-host is not installed on the host"),
        "{error}"
    );
    let health_checks = remote.calls().len() - 4;
    assert_eq!(health_checks, 1, "stopped at the first check");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "{:?}",
        started.elapsed()
    );
}

/// A transport where an SSH command needs at least a second to connect: a shorter budget times out.
struct SlowConnect {
    budgets: Mutex<Vec<Duration>>,
    scripted: Mutex<VecDeque<String>>,
}

#[async_trait]
impl SshTransport for SlowConnect {
    async fn exec(
        &self,
        host: &str,
        remote_cmd: &str,
        timeout: Duration,
    ) -> Result<SshExecOutput, SshTransportError> {
        if let Some(stdout) = self.scripted.lock().unwrap().pop_front() {
            return Ok(SshExecOutput {
                exit_code: 0,
                stdout,
                stderr: String::new(),
            });
        }
        assert!(remote_cmd.contains("HTTP_STATUS"), "{remote_cmd}");
        self.budgets.lock().unwrap().push(timeout);
        if timeout < Duration::from_secs(1) {
            return Err(SshTransportError::TimedOut(format!(
                "ssh command on '{host}' timed out after {}",
                timeout_label(timeout)
            )));
        }
        Ok(SshExecOutput {
            exit_code: 0,
            stdout: "HTTP_STATUS=000\n".into(),
            stderr: String::new(),
        })
    }

    async fn upload_file(
        &self,
        _host: &str,
        _local_path: &Path,
        _remote_path: &str,
        _timeout: Duration,
    ) -> Result<(), SshTransportError> {
        Ok(())
    }
}

/// The reported "timed out after 0s": every health check, the last one started as the wait runs out included, gets
/// an SSH budget it can connect in, so the error names what the checks saw.
#[tokio::test]
async fn every_health_check_gets_a_budget_it_can_connect_in() {
    let transport = SlowConnect {
        budgets: Mutex::new(Vec::new()),
        scripted: Mutex::new(VecDeque::from([
            PROBE_FRESH_MAC.to_owned(),
            "/tmp/goat2-prepare.slow\n".to_owned(),
            format!("{SERVICE_RUNNING_CONFIRMATION}\n"),
            String::new(),
        ])),
    };
    let res = prepare_host_with_config(
        &transport,
        &request(DEFAULT_PORT),
        &config("#!/bin/sh\nexit 0\n", Duration::from_millis(200)),
    )
    .await;

    assert_eq!(res.stage, SshHostPrepareStage::HealthWait, "{res:?}");
    let error = res.error.as_deref().unwrap_or_default();
    assert!(
        error.contains("within 200ms: health endpoint not ready (HTTP_STATUS=000)"),
        "{error}"
    );
    assert!(!error.contains("timed out"), "{error}");
    let budgets = transport.budgets.lock().unwrap().clone();
    assert!(!budgets.is_empty());
    assert!(
        budgets.iter().all(|b| *b == MIN_HEALTH_ATTEMPT),
        "{budgets:?}"
    );
}

#[test]
fn timeouts_under_a_second_read_in_milliseconds() {
    assert_eq!(timeout_label(Duration::from_millis(100)), "100ms");
    assert_eq!(timeout_label(Duration::from_secs(60)), "60s");
    assert_eq!(timeout_label(Duration::from_millis(1500)), "1s");
}
