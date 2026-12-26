//! Upgrades of a host that already runs (Stage 5b of [super::prepare_host_with_config]), against a
//! scripted transport whose activation and health steps can run the real remote shell locally, with a
//! scratch HOME and a fake goat2-host, uname and flock (nothing connects; nothing touches this machine's
//! own GOAT install).

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{SshHostPrepareStage, SshHostPrepareStatus};

use super::{
    SshExecOutput, SshHostPrepareConfig, SshHostPrepareRequest, SshTransport, SshTransportError,
    prepare_host_with_config,
};

type Responder = Box<dyn Fn(&str) -> Result<SshExecOutput, SshTransportError> + Send>;

#[derive(Default)]
struct Remote {
    calls: Mutex<Vec<String>>,
    queue: Mutex<VecDeque<Responder>>,
}

impl Remote {
    fn with(&self, f: impl Fn(&str) -> Result<SshExecOutput, SshTransportError> + Send + 'static) {
        self.queue.lock().unwrap().push_back(Box::new(f));
    }
    fn answer(&self, exit_code: i32, stdout: &str, stderr: &str) {
        let (stdout, stderr) = (stdout.to_owned(), stderr.to_owned());
        self.with(move |_| {
            Ok(SshExecOutput {
                exit_code,
                stdout: stdout.clone(),
                stderr: stderr.clone(),
            })
        });
    }
    fn ok(&self, stdout: &str) {
        self.answer(0, stdout, "");
    }
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

#[async_trait]
impl SshTransport for Arc<Remote> {
    async fn exec(
        &self,
        _host: &str,
        remote_cmd: &str,
        _timeout: Duration,
    ) -> Result<SshExecOutput, SshTransportError> {
        self.calls.lock().unwrap().push(remote_cmd.to_owned());
        let responder = self
            .queue
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or_else(|| panic!("unexpected exec call: {remote_cmd}"));
        responder(remote_cmd)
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

fn config() -> SshHostPrepareConfig {
    SshHostPrepareConfig {
        command_timeout: Duration::from_secs(5),
        transfer_timeout: Duration::from_secs(5),
        install_timeout: Duration::from_secs(5),
        health_wait_timeout: Duration::from_secs(5),
        health_poll_interval: Duration::from_millis(1),
        install_script_source: Some("#!/bin/sh\nexit 0\n".into()),
        release_feed_tag: crate::ssh::host_prepare::no_release_feed_in_tests,
    }
}

fn request(host: &str) -> SshHostPrepareRequest {
    SshHostPrepareRequest {
        host: host.into(),
        base_url: Some("https://releases.example.com/goat2".into()),
        version: Some("0.5.0".into()),
        force_upgrade: true,
        ..Default::default()
    }
}

const DIAG: &str = "PROVIDER\tcodex\t0\t\t0\tnot installed\n";
const PEN_DROP: &str = "goat2-pen pipe: closed 1006; Connection to goat2-pen-lidge closed by remote host. client_loop: send disconnect: Broken pipe";

fn probe(os: &str) -> String {
    let arch = if os == "Darwin" { "arm64" } else { "x86_64" };
    format!(
        "OS={os}\nARCH={arch}\nBIN=/home/u/.local/bin/goat2-host\nVERSION={{\"version\":\"0.4.0\"}}\nHEALTHY=yes\nWRITABLE=yes\n"
    )
}

/// Probe, staging folder and a successful installer (its files only).
fn installed(remote: &Remote, os: &str) {
    remote.ok(&probe(os));
    remote.ok("/tmp/goat2-prepare.upg01234\n");
    remote.ok("Installed 0.5.0 at ~/.local/share/goat2-host/versions/0.5.0.\nService installation skipped.\n");
    remote.ok(""); // staging cleanup
}

fn healthy(running: &str, installed: &str) -> String {
    format!(
        "HTTP_STATUS=200\nHEALTH_BODY={{\"ok\":true,\"version\":\"{running}\",\"owner\":\"service\"}}\nVERSION={{\"version\":\"{installed}\"}}\n"
    )
}

/// A remote machine emulated in a scratch folder: HOME, a fake goat2-host whose `running` file is the
/// version the service runs (absent: none runs), and a fake uname and flock on PATH.
struct Machine {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
}

const FAKE_HOST: &str = r#"#!/bin/sh
root=$FAKE_ROOT
printf '%s\n' "$*" >> "$root/calls"
case $1 in
 version) printf '{"version":"%s"}\n' "$(cat "$root/installed")";;
 status) if [ -f "$root/running" ]; then printf '{"running":true}\n'; else printf '{"running":false}\n'; exit 1; fi;;
 stop) rm -f "$root/running"; printf '{"stopped":true}\n';;
 service)
  case $2 in
   status)
    if [ -f "$root/no-manager" ]; then printf '{"installed":null,"running":false,"problems":["user-manager-unavailable"]}\n'
    elif [ -f "$root/not-installed" ]; then printf '{"installed":false,"running":false}\n'
    else printf '{"installed":true,"running":true}\n'; fi;;
   activate|install|restart)
    # A launcher from before service activate refuses the verb as main.rs does for any unknown one.
    if [ "$2" = activate ] && [ -f "$root/old-launcher" ]; then
     printf 'goat2-host: unknown service command activate\n' >&2; exit 2
    fi
    if [ -f "$root/no-manager" ]; then
     printf 'goat2-host service: cannot reach the systemd user manager to find the folder it loads units from; log in once or run sudo loginctl enable-linger <user>, then try again\n' >&2; exit 1
    fi
    # A restart that ends the SSH session: signal activation started, wait until the session's shell was hung up.
    if [ -f "$root/hold-until-hangup" ]; then
     printf 'ready\n' > "$root/activating.fifo"
     read _ < "$root/hung-up.fifo"
    fi
    # install registers (and on launchd swaps in) the launcher's version; restart restarts what runs.
    if [ "$2" != restart ]; then cp "$root/installed" "$root/running"; fi
    if [ -f "$root/hold-until-hangup" ]; then
     printf 'done\n' > "$root/done.fifo"
    fi
    printf '{"running":true}\n';;
  esac;;
esac
"#;

impl Machine {
    fn new(uname: &str) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        let home = root.join("home");
        let launcher = home.join(".local/bin");
        std::fs::create_dir_all(&launcher).unwrap();
        std::fs::create_dir_all(root.join("bin")).unwrap();
        write_exe(&launcher.join("goat2-host"), FAKE_HOST);
        write_exe(
            &root.join("bin/uname"),
            &format!("#!/bin/sh\nprintf '%s\\n' {uname}\n"),
        );
        write_exe(
            &root.join("bin/flock"),
            "#!/bin/sh\nif [ -f \"$FAKE_ROOT/keepalive-held\" ]; then exit 1; fi\nexit 0\n",
        );
        // With the hangup-on-sleep marker, the first sleep waits until the detached activation
        // reaches service activate (so nohup/setsid is active), releases it to finish, and hangs up
        // the session's process group as sshd does on disconnect.
        write_exe(
            &root.join("bin/sleep"),
            "#!/bin/sh\nif [ -f \"$FAKE_ROOT/hangup-on-sleep\" ]; then rm -f \"$FAKE_ROOT/hangup-on-sleep\"; read _ < \"$FAKE_ROOT/activating.fifo\"; printf 'hung-up\\n' > \"$FAKE_ROOT/hung-up.fifo\"; kill -HUP 0; fi\nexec /bin/sleep \"$@\"\n",
        );
        std::fs::write(root.join("installed"), "0.5.0").unwrap();
        std::fs::write(root.join("running"), "0.4.0").unwrap();
        Self {
            _tmp: tmp,
            root,
            home,
        }
    }
    fn touch(&self, name: &str) {
        std::fs::write(self.root.join(name), "").unwrap();
    }
    fn mkfifo(&self, name: &str) {
        let path = self.root.join(name);
        let status = std::process::Command::new("mkfifo")
            .arg(&path)
            .status()
            .unwrap();
        assert!(status.success(), "mkfifo failed for {}", path.display());
    }
    /// The fake tools, then the system's.
    fn path(&self) -> std::ffi::OsString {
        format!("{}:/usr/bin:/bin", self.root.join("bin").display()).into()
    }
    /// The run folder of one activation.
    fn activation(&self, run_id: &str) -> PathBuf {
        self.home
            .join(".local/share/goat2-host/activation")
            .join(run_id)
    }
    fn running(&self) -> Option<String> {
        std::fs::read_to_string(self.root.join("running")).ok()
    }
    fn host_calls(&self) -> String {
        std::fs::read_to_string(self.root.join("calls")).unwrap_or_default()
    }
    /// A keepalive (install-goat2-server.sh start_keepalive) holds its lock for this data folder.
    fn keepalive(&self, data: &str) {
        let prefix = self.home.join(".local/share/goat2-host");
        std::fs::create_dir_all(&prefix).unwrap();
        std::fs::write(
            prefix.join("keepalive.sh"),
            format!("#!/bin/sh\nprefix='{}'\ndata='{data}'\n", prefix.display()),
        )
        .unwrap();
        self.touch("keepalive-held");
    }
    fn run(&self, cmd: &str) -> SshExecOutput {
        use std::os::unix::process::CommandExt;
        let mut command = std::process::Command::new("/bin/sh");
        command
            .arg("-c")
            .arg(cmd)
            .process_group(0)
            .env_clear()
            .env("HOME", &self.home)
            .env("FAKE_ROOT", &self.root)
            .env("PATH", self.path());
        // Ensure SIGHUP has its default disposition even when the test runner itself inherited
        // SIG_IGN (e.g. under nohup or a daemonized CI/agent harness), so `kill -HUP 0` actually
        // hangs up the session shell while `nohup`/`setsid` protects the detached activation.
        unsafe {
            command.pre_exec(|| {
                libc::signal(libc::SIGHUP, libc::SIG_DFL);
                Ok(())
            });
        }
        let out = command.output().unwrap();
        SshExecOutput {
            exit_code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }
    /// The health check of this machine: the running version from /health, the launcher's from
    /// `goat2-host version`. A keepalive starts the launcher's version when none runs.
    fn health(&self) -> String {
        if self.running().is_none() && self.root.join("keepalive-held").exists() {
            std::fs::copy(self.root.join("installed"), self.root.join("running")).unwrap();
        }
        match self.running() {
            Some(v) => healthy(&v, "0.5.0"),
            None => "HTTP_STATUS=000\n".into(),
        }
    }
}

/// No activation receipt is left behind.
fn no_receipts(machine: &Machine) -> bool {
    std::fs::read_dir(machine.home.join(".local/share/goat2-host/activation"))
        .map(|mut d| d.next().is_none())
        .unwrap_or(true)
}

fn write_exe(path: &Path, body: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, body).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Runs the next exec on the machine (the activation, or the read of its result).
fn on(remote: &Remote, machine: &Arc<Machine>) {
    let m = machine.clone();
    remote.with(move |cmd| Ok(m.run(cmd)));
}

/// Answers the next `count` exec calls with the machine's health.
fn health_polls(remote: &Remote, machine: &Arc<Machine>, count: usize) {
    for _ in 0..count {
        let m = machine.clone();
        remote.with(move |_| {
            Ok(SshExecOutput {
                exit_code: 0,
                stdout: m.health(),
                stderr: String::new(),
            })
        });
    }
}

/// Bug 1: every macOS upgrade of a running managed host failed. The installer's --no-start
/// registration refuses to swap the stable copy under a loaded job, and `service restart` would only
/// have restarted the old copy. The upgrade installs files only and activates with `service activate`
/// (#4765: the service's saved PATH and port are kept and a failed start rolls back).
#[tokio::test]
async fn macos_upgrade_installs_files_only_then_switches_the_service_to_the_new_version() {
    let machine = Arc::new(Machine::new("Darwin"));
    let remote = Arc::new(Remote::default());
    installed(&remote, "Darwin");
    on(&remote, &machine);
    health_polls(&remote, &machine, 1);
    on(&remote, &machine); // the activation's receipt is read and removed
    remote.ok(DIAG);

    let res = prepare_host_with_config(&remote, &request("goat2-pen-mac-studio"), &config()).await;

    assert_eq!(res.status, SshHostPrepareStatus::Ready, "{:?}", res.error);
    assert_eq!(res.version.as_deref(), Some("0.5.0"));
    let calls = remote.calls();
    assert!(calls[2].contains("--no-service"), "{}", calls[2]);
    assert_eq!(machine.running().as_deref(), Some("0.5.0"));
    let host_calls = machine.host_calls();
    assert!(
        host_calls.contains("service activate --data-dir"),
        "{host_calls}"
    );
    assert!(!host_calls.contains("service install"), "{host_calls}");
    assert!(!host_calls.contains("service restart"), "{host_calls}");
    assert!(no_receipts(&machine));
}

/// The health wait of an upgrade accepts only the installed version running: the old binary still
/// answering /health, or a /health or launcher that names no version, is not a finished upgrade.
#[tokio::test]
async fn upgrade_health_waits_until_the_installed_version_runs() {
    let remote = Arc::new(Remote::default());
    installed(&remote, "Darwin");
    remote.ok("{\"running\":true}\n"); // activation
    remote.ok(&healthy("0.4.0", "0.5.0"));
    remote.ok("HTTP_STATUS=200\nHEALTH_BODY={}\nVERSION={\"version\":\"0.5.0\"}\n");
    remote.ok("HTTP_STATUS=200\nHEALTH_BODY={\"version\":\"0.5.0\"}\n");
    remote.ok(&healthy("0.5.0", "0.5.0"));
    remote.ok("ACTIVATION_CODE=0\n");
    remote.ok(DIAG);
    let res = prepare_host_with_config(&remote, &request("mac-studio"), &config()).await;
    assert_eq!(res.status, SshHostPrepareStatus::Ready, "{:?}", res.error);
    assert_eq!(res.version.as_deref(), Some("0.5.0"));
    assert!(remote.queue.lock().unwrap().is_empty());

    let remote = Arc::new(Remote::default());
    installed(&remote, "Darwin");
    remote.ok("{\"running\":true}\n");
    for _ in 0..10_000 {
        remote.ok(&healthy("0.4.0", "0.5.0"));
    }
    let mut cfg = config();
    cfg.health_wait_timeout = Duration::from_millis(200);
    let res = prepare_host_with_config(&remote, &request("mac-studio"), &cfg).await;
    assert_eq!(res.status, SshHostPrepareStatus::Failed);
    assert_eq!(res.stage, SshHostPrepareStage::HealthWait);
    let error = res.error.unwrap();
    assert!(error.contains("still runs 0.4.0"), "{error}");
    assert!(!res.server_healthy);

    // A legacy /health without a version never finishes an upgrade.
    let remote = Arc::new(Remote::default());
    installed(&remote, "Darwin");
    remote.ok("{\"running\":true}\n");
    for _ in 0..10_000 {
        remote.ok("HTTP_STATUS=200\nHEALTH_BODY={}\nVERSION={\"version\":\"0.5.0\"}\n");
    }
    let res = prepare_host_with_config(&remote, &request("mac-studio"), &cfg).await;
    assert_eq!(res.stage, SshHostPrepareStage::HealthWait);
    let error = res.error.unwrap();
    assert!(
        error.contains("does not report the version it runs"),
        "{error}"
    );
}

/// Bug 2: restarting goat2-host ends the Pen 2 route the SSH session uses. Here the session's shell
/// is hung up while the activation is mid-restart; the detached activation finishes, keeps its
/// receipt, and the update proves success from it after the health wait.
#[tokio::test]
async fn pen_route_closing_during_activation_waits_for_the_new_version() {
    let machine = Arc::new(Machine::new("Linux"));
    machine.mkfifo("activating.fifo");
    machine.mkfifo("hung-up.fifo");
    machine.mkfifo("done.fifo");
    machine.touch("hold-until-hangup");
    machine.touch("hangup-on-sleep");
    let remote = Arc::new(Remote::default());
    installed(&remote, "Linux");
    let m = machine.clone();
    remote.with(move |cmd| {
        let out = m.run(cmd);
        assert_ne!(
            out.exit_code, 0,
            "the session's shell must have been hung up: {out:?}"
        );
        Err(SshTransportError::Unreachable(PEN_DROP.into()))
    });
    let m = machine.clone();
    remote.with(move |_| {
        // The detached activation finishes on its own after the hangup and signals done.fifo.
        let done = std::fs::read_to_string(m.root.join("done.fifo")).unwrap();
        assert_eq!(done.trim(), "done");
        Ok(SshExecOutput {
            exit_code: 0,
            stdout: m.health(),
            stderr: String::new(),
        })
    });
    on(&remote, &machine); // the activation's result
    remote.ok(DIAG);

    let res = prepare_host_with_config(&remote, &request("goat2-pen-lidge"), &config()).await;

    assert_eq!(res.status, SshHostPrepareStatus::Ready, "{:?}", res.error);
    assert_eq!(res.version.as_deref(), Some("0.5.0"));
    assert_eq!(machine.running().as_deref(), Some("0.5.0"));
    assert!(no_receipts(&machine));
}

/// After a closed session only a recorded exit code 0 proves the activation: no receipt (it never
/// started), one still running, or one that cannot be read fails the update, even with a healthy host.
#[tokio::test]
async fn closed_session_without_a_proved_activation_fails() {
    for (answer, expect) in [
        ("ACTIVATION_CODE=gone\n", "left no result"),
        ("ACTIVATION_CODE=running\n", "has not finished"),
        ("garbage\n", "could not be read"),
    ] {
        let remote = Arc::new(Remote::default());
        installed(&remote, "Linux");
        remote.with(|_| Err(SshTransportError::TimedOut("ssh timed out".into())));
        remote.ok(&healthy("0.5.0", "0.5.0"));
        remote.ok(answer);
        remote.ok(answer);
        let res = prepare_host_with_config(&remote, &request("goat2-pen-lidge"), &config()).await;
        assert_eq!(res.status, SshHostPrepareStatus::Failed, "{answer}");
        assert_eq!(res.stage, SshHostPrepareStage::ServiceStart, "{answer}");
        let error = res.error.unwrap();
        assert!(error.contains(expect), "{answer}: {error}");
        assert!(!res.server_healthy);
    }
}

/// A closed session never hides a failed activation: its recorded exit code fails the update.
#[tokio::test]
async fn activation_failure_recorded_after_the_session_closed_fails_the_update() {
    let remote = Arc::new(Remote::default());
    installed(&remote, "Linux");
    remote.with(|_| Err(SshTransportError::Unreachable(PEN_DROP.into())));
    remote.ok(&healthy("0.5.0", "0.5.0"));
    remote.answer(
        0,
        "ACTIVATION_CODE=1\n",
        "goat2-host service: verification failed\n",
    );
    let res = prepare_host_with_config(&remote, &request("goat2-pen-lidge"), &config()).await;
    assert_eq!(res.status, SshHostPrepareStatus::Failed);
    assert_eq!(res.stage, SshHostPrepareStage::ServiceStart);
    let error = res.error.unwrap();
    assert!(error.contains("exit 1"), "{error}");
    assert!(error.contains("verification failed"), "{error}");
}

/// A genuine non-zero exit of the activation fails at once, with its message.
#[tokio::test]
async fn activation_exit_code_fails_without_waiting_for_health() {
    let remote = Arc::new(Remote::default());
    installed(&remote, "Darwin");
    remote.answer(
        1,
        "",
        "goat2-host service: loaded service would change; refusing --no-start replacement\n",
    );
    let res = prepare_host_with_config(&remote, &request("mac-studio"), &config()).await;
    assert_eq!(res.status, SshHostPrepareStatus::Failed);
    assert_eq!(res.stage, SshHostPrepareStage::ServiceStart);
    assert!(
        res.error
            .unwrap()
            .contains("refusing --no-start replacement")
    );
    assert_eq!(remote.calls().len(), 5);
}

/// Bug 3: Linux without a systemd user manager runs the host through the installer's keepalive.
/// The upgrade stops the old host so the keepalive starts the new launcher.
#[tokio::test]
async fn linux_keepalive_upgrade_restarts_through_the_keepalive() {
    let machine = Arc::new(Machine::new("Linux"));
    machine.touch("no-manager");
    machine.keepalive(&format!("{}/.goat2", machine.home.display()));
    let remote = Arc::new(Remote::default());
    installed(&remote, "Linux");
    on(&remote, &machine);
    health_polls(&remote, &machine, 1);
    on(&remote, &machine);
    remote.ok(DIAG);

    let res = prepare_host_with_config(&remote, &request("goat2-pen-cc-03"), &config()).await;

    assert_eq!(res.status, SshHostPrepareStatus::Ready, "{:?}", res.error);
    assert_eq!(machine.running().as_deref(), Some("0.5.0"));
    assert!(machine.host_calls().contains("stop --data-dir"));
}

/// Neither a user manager nor a keepalive: the update says what to do.
#[tokio::test]
async fn linux_without_manager_or_keepalive_fails_with_what_to_do() {
    let machine = Arc::new(Machine::new("Linux"));
    machine.touch("no-manager");
    let remote = Arc::new(Remote::default());
    installed(&remote, "Linux");
    on(&remote, &machine);
    let res = prepare_host_with_config(&remote, &request("goat2-pen-cc-03"), &config()).await;
    assert_eq!(res.status, SshHostPrepareStatus::Failed);
    assert_eq!(res.stage, SshHostPrepareStage::ServiceStart);
    let error = res.error.unwrap();
    assert!(error.contains("no keepalive runs"), "{error}");
    assert!(error.contains("install-goat2-server.sh"), "{error}");
    assert_eq!(machine.running().as_deref(), Some("0.4.0"));
}

/// A keepalive kept for another data folder is not stopped behind its back.
#[tokio::test]
async fn linux_keepalive_for_another_data_folder_is_refused() {
    let machine = Arc::new(Machine::new("Linux"));
    machine.touch("no-manager");
    machine.keepalive("/srv/other");
    let remote = Arc::new(Remote::default());
    installed(&remote, "Linux");
    on(&remote, &machine);
    let res = prepare_host_with_config(&remote, &request("cc-03"), &config()).await;
    assert_eq!(res.status, SshHostPrepareStatus::Failed);
    assert!(res.error.unwrap().contains("another data folder"));
    assert!(!machine.host_calls().contains("stop"));
}

/// The health check reads the running server's version from its /health body (a real local HTTP
/// answer through the machine's curl, wget or python3) beside the launcher's.
#[test]
fn health_check_reports_the_running_and_the_installed_version() {
    use std::io::{Read, Write};
    let machine = Machine::new("Linux");
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0u8; 2048];
        let _ = stream.read(&mut buf).unwrap();
        let body = r#"{"ok":true,"version":"0.4.0","controlPlane":{"version":"x"}}"#;
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
    });
    let out = machine.run(&super::build_health_check_command(port));
    server.join().unwrap();
    assert_eq!(out.exit_code, 0, "{out:?}");
    let reading = super::parse_health_output(&out.stdout, None);
    assert!(reading.healthy, "{}", out.stdout);
    assert_eq!(reading.running.as_deref(), Some("0.4.0"), "{}", out.stdout);
    assert_eq!(
        reading.installed.as_deref(),
        Some("0.5.0"),
        "{}",
        out.stdout
    );
}

/// A /health body without a version (an older build) names no running version; the launcher's stands.
#[test]
fn health_body_without_a_version_names_no_running_version() {
    let reading = super::parse_health_output(
        "HTTP_STATUS=200\nHEALTH_BODY={\"ok\":true}\nVERSION={\"version\":\"0.5.0\"}\n",
        None,
    );
    assert!(reading.healthy);
    assert_eq!(reading.running, None);
    assert_eq!(reading.installed.as_deref(), Some("0.5.0"));
    let reading = super::parse_health_output("HTTP_STATUS=200\nHEALTH_BODY=not json\n", None);
    assert_eq!(reading.running, None);
}

/// The result of a detached activation is read once, with its output, and its folder removed.
#[test]
fn activation_result_is_read_and_removed() {
    let machine = Machine::new("Linux");
    let id = "0123456789abcdef0123456789abcdef";
    let cmd = super::upgrade::build_activation_result_command(id, 1).unwrap();
    let out = machine.run(&cmd);
    assert_eq!(
        super::upgrade::parse_activation_result(&out.stdout),
        Some(super::upgrade::ActivationResult::Gone)
    );

    let run = machine
        .home
        .join(".local/share/goat2-host/activation")
        .join(id);
    std::fs::create_dir_all(&run).unwrap();
    std::fs::write(run.join("out"), "goat2-host service: verification failed\n").unwrap();
    let out = machine.run(&cmd);
    assert_eq!(
        super::upgrade::parse_activation_result(&out.stdout),
        Some(super::upgrade::ActivationResult::Running)
    );
    assert!(run.exists());

    std::fs::write(run.join("code"), "1\n").unwrap();
    let out = machine.run(&cmd);
    assert_eq!(
        super::upgrade::parse_activation_result(&out.stdout),
        Some(super::upgrade::ActivationResult::Exited(1))
    );
    assert!(out.stderr.contains("verification failed"), "{out:?}");
    assert!(!run.exists());
    assert!(super::upgrade::build_activation_result_command("../x", 1).is_err());
    assert!(super::upgrade::build_activation_command("~/.goat2", "a b").is_err());
}

/// #4765: a launcher from before `service activate` may only register a service where none is
/// installed; an installed service is never re-registered with the SSH shell's PATH and port 0.
#[tokio::test]
async fn an_older_launcher_never_reinstalls_an_installed_service() {
    let machine = Arc::new(Machine::new("Linux"));
    machine.touch("old-launcher");
    let remote = Arc::new(Remote::default());
    installed(&remote, "Linux");
    on(&remote, &machine);
    on(&remote, &machine);
    remote.ok(DIAG);
    let res = prepare_host_with_config(&remote, &request("lidge"), &config()).await;
    assert_eq!(res.status, SshHostPrepareStatus::Failed, "{res:?}");
    assert_eq!(res.stage, SshHostPrepareStage::ServiceStart);
    assert!(
        res.error
            .unwrap()
            .contains("cannot switch an installed service")
    );
    assert_eq!(machine.running().as_deref(), Some("0.4.0"));
    assert!(!machine.host_calls().contains("service install"));

    let machine = Arc::new(Machine::new("Linux"));
    machine.touch("old-launcher");
    machine.touch("not-installed");
    let remote = Arc::new(Remote::default());
    installed(&remote, "Linux");
    on(&remote, &machine);
    health_polls(&remote, &machine, 1);
    on(&remote, &machine);
    remote.ok(DIAG);
    let res = prepare_host_with_config(&remote, &request("lidge"), &config()).await;
    assert_eq!(res.status, SshHostPrepareStatus::Ready, "{:?}", res.error);
    assert!(machine.host_calls().contains("service install --data-dir"));
}

/// Audit #9 P1-8: detached `goat2-activate` shell scripts must enforce a bounded wall-clock
/// timeout and clean up their process group / children via traps so they cannot hang for days.
#[test]
fn activation_script_includes_bounded_timeout_and_trap_cleanup() {
    let cmd = super::upgrade::build_activation_command("~/.goat2", "0123456789abcdef").unwrap();
    assert!(
        cmd.contains("trap "),
        "detached goat2-activate script must install cleanup traps: {cmd}"
    );
    assert!(
        cmd.contains("timed_out") && cmd.contains("124"),
        "detached goat2-activate script must enforce bounded wall-clock timeout: {cmd}"
    );
    assert!(
        cmd.contains("own_pgid") || cmd.contains("pgid"),
        "detached goat2-activate script must track and clean up its process group: {cmd}"
    );
}

#[cfg(unix)]
fn pid_alive(pid: i32) -> bool {
    // SAFETY: kill(pid, 0) checks process existence without delivering a signal.
    unsafe {
        libc::kill(pid, 0) == 0
            || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
    }
}

/// Requires that killed processes are gone, after a bounded wait for the kernel to reap them.
#[cfg(unix)]
fn assert_gone(pids: &[i32]) {
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while pids.iter().any(|pid| pid_alive(*pid)) && std::time::Instant::now() < deadline {
        // discipline-allow: test-fixed-sleep bounded polling interval waiting for kernel reap
        std::thread::sleep(Duration::from_millis(50));
    }
    for pid in pids {
        assert!(!pid_alive(*pid), "activation process {pid} leaked");
    }
}

#[cfg(unix)]
const HANG_HOST_SCRIPT: &str = r#"#!/bin/sh
root=$FAKE_ROOT
if [ "$1" = service ] && [ "$2" = activate ]; then
  /bin/sleep 300 &
  grand=$!
  printf '%s\n' "$grand" > "$root/grandchild.pid.tmp" && mv "$root/grandchild.pid.tmp" "$root/grandchild.pid"
  printf '%s\n' "$$" > "$root/child.pid.tmp" && mv "$root/child.pid.tmp" "$root/child.pid"
  wait "$grand"
fi
exit 0
"#;

/// Wall-clock budget of the activations that a test ends itself, longer than any wait below.
#[cfg(unix)]
const HANG_LIMIT_SECS: u64 = 120;

/// A hanging activation whose child and grandchild run. macOS checks every new executable on its first
/// run, one at a time for the whole machine, so on a busy Mac the scripts here can start many seconds
/// late: only their pid files say that there is something to clean up.
#[cfg(unix)]
struct HangingActivation {
    session: std::process::Child,
    run_dir: PathBuf,
    detached: i32,
    child: i32,
    grandchild: i32,
}

#[cfg(unix)]
impl HangingActivation {
    fn start(machine: &Machine, path: &std::ffi::OsStr, run_id: &str) -> Self {
        use std::os::unix::process::CommandExt;
        write_exe(
            &machine.home.join(".local/bin/goat2-host"),
            HANG_HOST_SCRIPT,
        );
        let cmd = super::upgrade::build_activation_command_with_timeout(
            "~/.goat2",
            run_id,
            HANG_LIMIT_SECS,
        )
        .unwrap();
        let session = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(&cmd)
            .process_group(0)
            .env_clear()
            .env("HOME", &machine.home)
            .env("FAKE_ROOT", &machine.root)
            .env("PATH", path)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        let run_dir = machine.activation(run_id);
        let files = [
            run_dir.join("pid"),
            machine.root.join("child.pid"),
            machine.root.join("grandchild.pid"),
        ];
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while !files.iter().all(|file| file.exists()) {
            assert!(
                std::time::Instant::now() < deadline,
                "detached activation did not become ready within 60 s"
            );
            // discipline-allow: test-fixed-sleep bounded polling interval waiting for readiness files
            std::thread::sleep(Duration::from_millis(25));
        }
        let [detached, child, grandchild] = files.map(|file| {
            let text = std::fs::read_to_string(file).unwrap();
            text.split_whitespace().next().unwrap().parse().unwrap()
        });
        Self {
            session,
            run_dir,
            detached,
            child,
            grandchild,
        }
    }

    /// Signals the detached activation and requires that it reports `code` to a session that is still
    /// there, with its child and grandchild gone. Returns the session's stderr.
    fn ends_with(self, signal: i32, code: i32) -> String {
        // SAFETY: signals the detached shell this test started, which still waits for its child.
        unsafe {
            libc::kill(self.detached, signal);
        }
        let out = self.session.wait_with_output().unwrap();
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        assert_eq!(
            out.status.code(),
            Some(code),
            "status={:?} stderr={stderr}",
            out.status
        );
        let receipt = std::fs::read_to_string(self.run_dir.join("code")).unwrap();
        assert_eq!(receipt.trim(), code.to_string());
        assert_gone(&[self.child, self.grandchild]);
        stderr
    }
}

/// Audit #9 P1-8: a hanging `goat2-host service activate` (even with a long-lived grandchild)
/// must time out cleanly with exit code 124 and kill both the child and grandchild. USR1 is what the
/// activation's own watchdog sends when the budget ends.
#[cfg(unix)]
#[test]
fn hanging_activation_times_out_and_cleans_up_child_and_grandchild() {
    let machine = Machine::new("Darwin");
    let hanging = HangingActivation::start(&machine, &machine.path(), "deadbeef01234567");
    let stderr = hanging.ends_with(libc::SIGUSR1, 124);
    assert!(
        stderr.contains("activation timed out after 120s"),
        "{stderr}"
    );
}

/// The watchdog ends a hanging activation by itself, and repeats its signal until the shell is gone.
/// A repeat that arrives while the shell still looks for processes to stop must not kill it before
/// it wrote its exit code.
#[cfg(unix)]
#[test]
fn watchdog_repeating_its_signal_during_cleanup_keeps_the_timeout_receipt() {
    let machine = Machine::new("Darwin");
    write_exe(
        &machine.home.join(".local/bin/goat2-host"),
        HANG_HOST_SCRIPT,
    );
    let run_id = "0badf00d01234567";
    let run_dir = machine.activation(run_id);
    write_exe(
        &machine.root.join("bin/ps"),
        &format!(
            "#!/bin/sh\nrun='{}'\nif [ -f \"$run/timed_out\" ]; then\n read -r pid _ < \"$run/pid\"\n kill -USR1 \"$pid\"\n : > \"$FAKE_ROOT/repeated\"\nfi\nPATH=/usr/bin:/bin\nexec ps \"$@\"\n",
            run_dir.display()
        ),
    );
    // Their first runs, which macOS checks, must not use up the budget below.
    machine.run("ps; uname; \"$HOME/.local/bin/goat2-host\"");
    let cmd = super::upgrade::build_activation_command_with_timeout("~/.goat2", run_id, 1).unwrap();
    let out = machine.run(&cmd);
    assert!(machine.root.join("repeated").exists(), "{out:?}");
    assert_eq!(out.exit_code, 124, "{out:?}");
    assert!(
        out.stderr.contains("activation timed out after 1s"),
        "{out:?}"
    );
    let receipt = std::fs::read_to_string(run_dir.join("code")).unwrap();
    assert_eq!(receipt.trim(), "124");
    // A budget this short can end before the child has started.
    let started: Vec<i32> = ["child.pid", "grandchild.pid"]
        .iter()
        .filter_map(|file| std::fs::read_to_string(machine.root.join(file)).ok())
        .map(|pid| pid.trim().parse().unwrap())
        .collect();
    assert_gone(&started);
}

/// Audit #9 P1-8: when neither `setsid` nor `perl` exists (`nohup sh -c` fallback), a timed-out
/// activation must clean up its child without killing the outer SSH session shell.
#[cfg(unix)]
#[test]
fn fallback_without_setsid_or_perl_cleans_up_without_killing_outer_session() {
    let machine = Machine::new("Darwin");
    // Build a restricted PATH directory with standard tools EXCEPT setsid and perl, plus the
    // test machine's fake `uname` so Darwin mode runs without extra `service status` forks.
    let no_setsid_bin = machine.root.join("no-setsid-bin");
    std::fs::create_dir_all(&no_setsid_bin).unwrap();
    std::os::unix::fs::symlink(machine.root.join("bin/uname"), no_setsid_bin.join("uname"))
        .unwrap();
    for tool in [
        "sh", "nohup", "mkdir", "cat", "mv", "rm", "tr", "ps", "awk", "grep", "sed", "sleep",
        "kill", "printf", "id",
    ] {
        for dir in ["/usr/bin", "/bin"] {
            let src = Path::new(dir).join(tool);
            if src.exists() {
                let dst = no_setsid_bin.join(tool);
                if !dst.exists() {
                    std::os::unix::fs::symlink(&src, &dst).unwrap();
                }
                break;
            }
        }
    }
    let hanging = HangingActivation::start(&machine, no_setsid_bin.as_os_str(), "feedface01234567");
    let stderr = hanging.ends_with(libc::SIGUSR1, 124);
    assert!(
        stderr.contains("activation timed out after 120s"),
        "outer session must print detached stderr: {stderr}"
    );
}

/// Audit #9 P1-8 (readiness-gated teardown proof): wait until the detached activation proves both
/// child and grandchild started, then send SIGTERM to the detached activation PID and verify it
/// writes exit code 143 and cleans up both child and grandchild without relying on wall-clock races.
#[cfg(unix)]
#[test]
fn readiness_gated_sigterm_to_detached_activation_cleans_up_child_and_grandchild() {
    let machine = Machine::new("Darwin");
    let hanging = HangingActivation::start(&machine, &machine.path(), "cafebabe01234567");
    hanging.ends_with(libc::SIGTERM, 143);
}
