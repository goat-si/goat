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
        std::fs::create_dir_all(root.join("goat2-prepare.test0001")).unwrap();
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
    remote.answer(&format!(
        "{}\n",
        remote.root.join("goat2-prepare.test0001").display()
    ));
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
    remote.answer(&format!(
        "{}\n",
        remote.root.join("goat2-prepare.test0001").display()
    ));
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
    remote.answer(&format!(
        "{}\n",
        remote.root.join("goat2-prepare.test0001").display()
    ));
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
            "/tmp/goat2-prepare.slow0001\n".to_owned(),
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

// #5677: the desktop's fleet join leaves the port unset and the Linux service host then listens on a port the OS
// picks (no --port: config.rs binds 0), so a check of /health on 3773 never passed. With the port unset the probe and
// the health wait ask the installed launcher for the host behind the data folder (`goat2-host status --data-dir`).

const PROBE_FRESH_LINUX: &str = "OS=Linux\nARCH=x86_64\nBIN=\nVERSION=\nHEALTHY=no\nWRITABLE=yes\n";
const PROVIDERS: &str = "PROVIDER\tcodex\t0\t\t0\tnot installed\n";

/// The desktop's fleet join: no port.
fn unset_port_request() -> SshHostPrepareRequest {
    SshHostPrepareRequest {
        host: "linux-vm".into(),
        base_url: Some("https://releases.example.com/goat2".into()),
        version: Some("0.6.0".into()),
        ..Default::default()
    }
}

/// A host's /health on a port the OS picked, answered until dropped. Bound before the run starts, so a check never
/// races its start.
struct OsPortHost {
    port: u16,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl OsPortHost {
    fn start() -> Self {
        Self::answering(r#"{"ok":true,"version":"0.6.0"}"#.to_owned())
    }

    /// A /health that answers `body`. Dropping it wakes the blocked accept with one connection of its own.
    fn answering(body: String) -> Self {
        use std::io::{Read, Write};
        use std::sync::atomic::Ordering;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::spawn(move || {
            for stream in listener.incoming() {
                if stopped.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(mut stream) = stream else { break };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Self {
            port,
            stop,
            thread: Some(thread),
        }
    }
}

impl Drop for OsPortHost {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        let _ = std::net::TcpStream::connect(("127.0.0.1", self.port));
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// A launcher whose `status --data-dir D` answers as goat2-host does (host_process.rs `status`, exit 0 only
/// when running): running when the host recorded for D (here: the port in D/port) answers /health.
const OS_PORT_LAUNCHER: &str = r#"#!/bin/sh
case $1 in
 version) printf '{"version":"0.6.0"}\n';;
 status)
  [ "$2" = --data-dir ] || exit 2
  port=$(cat "$3/port" 2>/dev/null) || port=0
  url="http://127.0.0.1:$port/health"
  if curl -sf --max-time 3 "$url" >/dev/null 2>&1 || python3 -c 'import sys,urllib.request; urllib.request.urlopen(sys.argv[1], timeout=3)' "$url" >/dev/null 2>&1; then
   printf '{"dataDir":"%s","pid":4242,"port":%s,"reason":"answering","running":true,"version":"0.6.0"}\n' "$3" "$port"
  else
   printf '{"dataDir":"%s","pid":4242,"port":%s,"reason":"not answering","running":false,"version":"0.6.0"}\n' "$3" "$port"
   exit 1
  fi;;
esac
"#;

/// Puts `launcher` at ~/.local/bin/goat2-host and the host's port in the default data folder.
fn install_launcher(home: &Path, launcher: &str, port: u16) {
    use std::os::unix::fs::PermissionsExt;
    let bin = home.join(".local/bin/goat2-host");
    std::fs::create_dir_all(bin.parent().unwrap()).unwrap();
    std::fs::write(&bin, launcher).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::create_dir_all(home.join(".goat2")).unwrap();
    std::fs::write(home.join(".goat2/port"), port.to_string()).unwrap();
}

/// The reported run: a fresh install whose service host listens on an OS-assigned port is admitted.
#[tokio::test]
async fn an_unset_port_admits_a_host_on_an_os_assigned_port() {
    let host = OsPortHost::start();
    let remote = ScratchRemote::new();
    std::fs::create_dir_all(remote.home.join(".goat2")).unwrap();
    std::fs::write(remote.home.join(".goat2/port"), host.port.to_string()).unwrap();
    remote.answer(PROBE_FRESH_LINUX);
    remote.answer(&format!(
        "{}\n",
        remote.root.join("goat2-prepare.test0001").display()
    ));
    remote.run_next(); // the install, for real: it links the launcher
    remote.run_next(); // staging cleanup
    remote.run_next(); // the health wait, for real
    remote.answer(PROVIDERS);
    let installer = format!(
        "#!/bin/sh\nset -e\nmkdir -p \"$HOME/.local/bin\"\ncat > \"$HOME/.local/bin/goat2-host\" <<'HOST'\n{OS_PORT_LAUNCHER}HOST\nchmod 755 \"$HOME/.local/bin/goat2-host\"\nprintf '%s\\n' '{SERVICE_RUNNING_CONFIRMATION}'\n"
    );

    let res = prepare_host_with_config(
        &remote,
        &unset_port_request(),
        &config(&installer, Duration::from_secs(3)),
    )
    .await;

    assert_eq!(res.status, SshHostPrepareStatus::Ready, "{res:?}");
    assert!(res.server_healthy);
    assert_eq!(res.version.as_deref(), Some("0.6.0"));
    let health = &remote.calls()[4];
    assert!(health.contains("status --data-dir"), "{health}");
    assert!(!health.contains("/health"), "{health}");
}

/// A host already running behind the data folder is found by the probe, so nothing is installed again.
#[tokio::test]
async fn an_unset_port_probe_finds_the_host_running_behind_the_data_folder() {
    let host = OsPortHost::start();
    let remote = ScratchRemote::new();
    install_launcher(&remote.home, OS_PORT_LAUNCHER, host.port);
    remote.run_next(); // the probe, for real
    remote.answer(PROVIDERS);

    let res = prepare_host_with_config(
        &remote,
        &unset_port_request(),
        &config("#!/bin/sh\nexit 1\n", Duration::from_secs(3)),
    )
    .await;

    assert_eq!(res.status, SshHostPrepareStatus::Ready, "{res:?}");
    assert_eq!(
        remote.calls().len(),
        2,
        "probe and providers only: {:#?}",
        remote.calls()
    );
    assert!(
        !remote.calls()[0].contains("/health"),
        "{}",
        remote.calls()[0]
    );
}

/// Readiness is keyed on the host recorded for the data folder: another server answering on its port is not that
/// host, and the error names why without the record's pid, port or folder.
#[tokio::test]
async fn another_server_on_the_port_does_not_pass_for_the_host() {
    let remote = ScratchRemote::new();
    let launcher = "#!/bin/sh\ncase $1 in\n version) printf '{\"version\":\"0.6.0\"}\\n';;\n status) printf '{\"dataDir\":\"/home/u/.goat2\",\"pid\":4242,\"port\":39259,\"reason\":\"another server answers on the port\",\"running\":false,\"version\":\"0.6.0\"}\\n'; exit 1;;\nesac\n";
    install_launcher(&remote.home, launcher, 39259);
    remote.answer(PROBE_FRESH_LINUX);
    remote.answer(&format!(
        "{}\n",
        remote.root.join("goat2-prepare.test0001").display()
    ));
    remote.answer(&format!("{SERVICE_RUNNING_CONFIRMATION}\n")); // install, scripted
    remote.answer(""); // cleanup
    for _ in 0..400 {
        remote.run_next(); // health checks, for real
    }

    let res = prepare_host_with_config(
        &remote,
        &unset_port_request(),
        &config("#!/bin/sh\nexit 0\n", Duration::from_secs(1)),
    )
    .await;

    assert_eq!(res.stage, SshHostPrepareStage::HealthWait, "{res:?}");
    let error = res.error.as_deref().unwrap_or_default();
    assert!(
        error.contains("another server answers on the port"),
        "{error}"
    );
    for private in ["39259", "4242", ".goat2"] {
        assert!(!error.contains(private), "{error}");
    }
}

/// The keyed check reads what goat2-host status itself prints (host_process.rs `status`), not a fake of it: the
/// server host.json names, answering /health as itself, is running with host.json's version; another server on that
/// port is not, and only the reason reaches the error.
#[test]
fn the_health_reading_follows_what_goat2_host_status_prints() {
    let data = tempfile::tempdir().unwrap();
    let pid = std::process::id();
    let own = OsPortHost::answering(format!(r#"{{"ok":true,"pid":{pid},"instance":"inst-1"}}"#));
    let record = |port: u16, version: &str| {
        let host = crate::host_process::HostJson {
            pid,
            port,
            instance: "inst-1".into(),
            version: version.into(),
            ..Default::default()
        };
        std::fs::write(
            data.path().join("host.json"),
            serde_json::to_vec(&host).unwrap(),
        )
        .unwrap();
        crate::host_process::status(data.path())
    };
    let read = |exit: u8, status: &serde_json::Value| {
        parse_health_output(
            &format!(
                "HOST_STATUS_EXIT={exit}\nHOST_STATUS_JSON={status}\nVERSION={{\"version\":\"0.6.0\"}}\n"
            ),
            None,
        )
    };

    let status = record(own.port, "0.6.0");
    assert_eq!(status["running"], true, "{status}");
    let reading = read(0, &status);
    assert!(reading.healthy, "{reading:?}");
    assert_eq!(reading.running.as_deref(), Some("0.6.0"));
    assert_eq!(reading.installed.as_deref(), Some("0.6.0"));
    assert_eq!(reading.not_ready, None);

    // A host.json without a version (an older host): running, naming no running version, so an upgrade waits.
    let reading = read(0, &record(own.port, ""));
    assert!(reading.healthy);
    assert_eq!(reading.running, None);

    let other = OsPortHost::start();
    let status = record(other.port, "0.6.0");
    assert_eq!(status["running"], false, "{status}");
    let reading = read(1, &status);
    assert!(!reading.healthy);
    assert_eq!(
        reading.not_ready.as_deref(),
        Some("another server answers on the port")
    );

    // Only the top-level version counts: an escaped one inside another field does not.
    let forged: serde_json::Value = serde_json::from_str(
        r#"{"dataDir":"/x\",\"version\":\"9.9.9","running":true,"version":"0.6.0"}"#,
    )
    .unwrap();
    assert_eq!(read(0, &forged).running.as_deref(), Some("0.6.0"));
    // Exit 0 without running true, or no JSON at all, is not a running host.
    let reading = read(0, &serde_json::json!({"running": false}));
    assert!(!reading.healthy);
    assert_eq!(
        reading.not_ready.as_deref(),
        Some("goat2-host status did not report a running host")
    );
    let reading = parse_health_output("HOST_STATUS_EXIT=2\nHOST_STATUS_JSON=\n", None);
    assert!(!reading.healthy);
    assert_eq!(
        reading.not_ready.as_deref(),
        Some("goat2-host status exited 2")
    );
}

/// An upgrade with no port is done only once the data folder's host runs the installed version.
#[tokio::test]
async fn an_unset_port_upgrade_waits_until_the_installed_version_runs() {
    let remote = ScratchRemote::new();
    for (exit, json) in [
        (0, r#"{"running":true,"version":"0.4.0"}"#),
        (1, r#"{"running":false,"reason":"not answering"}"#),
        (0, r#"{"running":true,"version":"0.5.0"}"#),
    ] {
        remote.answer(&format!(
            "HOST_STATUS_EXIT={exit}\nHOST_STATUS_JSON={json}\nVERSION={{\"version\":\"0.5.0\"}}\n"
        ));
    }
    let cmd = build_host_status_health_command(DEFAULT_DATA_DIR);

    let got = wait_for_remote_health(
        &remote,
        "linux-vm",
        &cmd,
        &config("", Duration::from_secs(5)),
        None,
        true,
    )
    .await;

    assert_eq!(got, Ok(Some("0.5.0".to_owned())));
    assert_eq!(remote.calls().len(), 3);
}
