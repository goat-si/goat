//! Retiring a machine without a systemd user manager, against the real binaries: the installer's own keepalive loop
//! (its text is read from scripts/install-goat2-server.sh) keeps a real `goat2-host serve` running from a scratch
//! install, and neither `goat2-host decommission-finalize` nor `goat2 uninstall` may let it come back.
#![cfg(target_os = "linux")]

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{RequestId, SecretRequest, ThreadId};
use goat2_host::secrets::{
    FileSecretStore, LedgerError, LedgerRequest, SecretRequestLedger, SecretRequests, system_clock,
};
use goat2_host_service::keepalive;
use serde_json::{Value, json};

/// The loop looks for its host this often, so a few seconds without a host prove that nothing starts it.
const INTERVAL_SECS: u32 = 1;

/// A scratch account: its home, one install in it and the data folder that install serves.
struct Machine {
    home: tempfile::TempDir,
    keepalive: Option<Child>,
}

fn wait_for(what: &str, within: Duration, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + within;
    while !done() {
        // discipline-allow: test-wall-clock bounded poll for a real child process, whose time cannot be faked
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        // discipline-allow: test-fixed-sleep bounded poll for a real child process, whose time cannot be faked
        std::thread::sleep(Duration::from_millis(50));
    }
}

impl Machine {
    fn new() -> Self {
        let m = Self {
            home: tempfile::tempdir().unwrap(),
            keepalive: None,
        };
        let version = m.prefix().join("versions/v1");
        std::fs::create_dir_all(&version).unwrap();
        std::fs::create_dir_all(m.bin()).unwrap();
        for (name, built) in [
            ("goat2-host", env!("CARGO_BIN_EXE_goat2-host")),
            ("goat2", env!("CARGO_BIN_EXE_goat2")),
        ] {
            let to = version.join(name);
            if std::fs::hard_link(built, &to).is_err() {
                std::fs::copy(built, &to).unwrap();
            }
            std::os::unix::fs::symlink(&to, m.bin().join(name)).unwrap();
        }
        // No service manager, on a machine that has one too: a host without XDG_RUNTIME_DIR looks up /run/user/<uid>
        // itself, and would then reach the units of the account that runs this test.
        std::fs::create_dir_all(m.stubs()).unwrap();
        for name in ["systemctl", "busctl", "loginctl", "systemd-run"] {
            use std::os::unix::fs::PermissionsExt;
            let stub = m.stubs().join(name);
            std::fs::write(&stub, "#!/bin/sh\nexit 1\n").unwrap();
            std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let out = m
            .command(&m.bin().join("goat2-host"))
            .args(["service", "status", "--data-dir"])
            .arg(m.data())
            .output()
            .unwrap();
        let status = String::from_utf8_lossy(&out.stdout);
        assert!(status.contains("user-manager-unavailable"), "{status}");
        m
    }
    fn home(&self) -> &Path {
        self.home.path()
    }
    fn prefix(&self) -> PathBuf {
        self.home().join(".local/share/goat2-host")
    }
    fn bin(&self) -> PathBuf {
        self.home().join(".local/bin")
    }
    fn stubs(&self) -> PathBuf {
        self.home().join("no-service-manager")
    }
    fn data(&self) -> PathBuf {
        self.home().join(".goat2")
    }

    /// A command that sees this scratch account only: nothing of the host this test may run under.
    fn command(&self, program: &Path) -> Command {
        let mut cmd = Command::new(program);
        cmd.env_clear()
            .env("HOME", self.home())
            .env(
                "PATH",
                format!("{}:/usr/local/bin:/usr/bin:/bin", self.stubs().display()),
            )
            .env("TMPDIR", std::env::temp_dir())
            .env("GOAT2_ENGINE", "fake")
            .env("GOAT2_MANAGED_PEN", "off")
            .current_dir(self.home())
            .stdin(Stdio::null());
        cmd
    }

    fn running(&self) -> bool {
        goat2_host::server::status(&self.data())["running"] == true
    }

    /// Starts the loop for this data folder as the installer does and waits until its host answers.
    fn start_keepalive(&mut self) {
        let script = keepalive::test_support::write_script(
            &self.prefix(),
            &self.data(),
            &self.bin().join("goat2-host"),
            INTERVAL_SECS,
        );
        let child = self
            .command(&script)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap();
        self.keepalive = Some(child);
        wait_for("the keepalive's host", Duration::from_secs(60), || {
            self.running()
        });
    }

    fn keepalive_ended(&mut self) -> bool {
        self.keepalive
            .as_mut()
            .is_none_or(|child| child.try_wait().unwrap().is_some())
    }

    /// Several of the loop's intervals pass and no host answers or starts.
    fn assert_stays_down(&self) {
        let until = Instant::now() + Duration::from_secs(5);
        while Instant::now() < until {
            assert!(
                !self.running(),
                "a host came back on the retired data folder"
            );
            assert_eq!(
                keepalive::starting_hosts(&self.data()),
                Vec::<u32>::new(),
                "something starts a host on the retired data folder"
            );
            // discipline-allow: test-fixed-sleep the absence of a restart by a real loop can only be watched for several of its intervals
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        // This test's own loop first, then its host, so a failed test leaves neither behind.
        if let Some(mut child) = self.keepalive.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            let _ = goat2_host::server::request_stop(&self.data());
            if keepalive::starting_hosts(&self.data()).is_empty() {
                break;
            }
            // discipline-allow: test-fixed-sleep bounded poll while the real host ends
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

fn finalize(m: &Machine, wipe: Value) -> Value {
    let plan = m.home().join("plan.json");
    let receipt = m.home().join("receipt.json");
    let text = json!({
        "deviceId": "scratch", "dataDir": m.data(), "home": m.home(), "uninstall": true,
        "wipe": wipe, "notBeforeMs": 0, "receiptPath": receipt,
    })
    .to_string();
    std::fs::write(&plan, &text).unwrap();
    let out = m
        .command(&m.bin().join("goat2-host"))
        .args(["decommission-finalize", "--plan"])
        .arg(&plan)
        .arg("--sha256")
        .arg(goat2_host_service::decommission::plan_digest(
            text.as_bytes(),
        ))
        .output()
        .unwrap();
    let receipt = std::fs::read(&receipt).unwrap_or_else(|_| {
        panic!("no receipt: {}", String::from_utf8_lossy(&out.stderr));
    });
    serde_json::from_slice(&receipt).unwrap()
}

#[test]
fn a_decommissioned_container_host_never_comes_back() {
    let mut m = Machine::new();
    m.start_keepalive();
    // The loop does its work: a stopped host is back at once.
    goat2_host::server::request_stop(&m.data()).unwrap();
    wait_for(
        "the host the loop starts again",
        Duration::from_secs(60),
        || m.running(),
    );
    let receipt = finalize(&m, json!([]));
    assert_eq!(receipt["uninstall"]["status"], "done", "{receipt}");
    m.assert_stays_down();
    wait_for("the loop's end", Duration::from_secs(5), || {
        m.keepalive_ended()
    });
    assert!(!m.prefix().join("keepalive.sh").exists());
}

#[test]
fn a_wiped_data_folder_is_not_made_again() {
    let mut m = Machine::new();
    m.start_keepalive();
    let receipt = finalize(&m, json!([{"category": "goatData", "path": m.data()}]));
    assert_eq!(receipt["wipe"][0]["outcome"], "removed", "{receipt}");
    m.assert_stays_down();
    assert!(!m.data().exists(), "the data folder is back");
}

fn uninstall(m: &Machine, args: &[&str]) -> (i32, Value) {
    let out = m
        .command(&m.bin().join("goat2"))
        .args(["uninstall", "--json"])
        .args(args)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let value = serde_json::from_str(&stdout).unwrap_or_else(|e| {
        panic!("{e}: {stdout}{}", String::from_utf8_lossy(&out.stderr));
    });
    (out.status.code().unwrap(), value)
}

fn listed(value: &Value, key: &str, kind: &str) -> usize {
    value[key]
        .as_array()
        .map_or(0, |all| all.iter().filter(|e| e["kind"] == kind).count())
}

#[test]
fn an_uninstall_previews_then_removes_the_server_and_keeps_the_data() {
    let mut m = Machine::new();
    m.start_keepalive();
    let (code, preview) = uninstall(&m, &["--dry-run"]);
    assert_eq!(code, 0, "{preview}");
    assert_eq!(preview["blockers"], json!([]), "{preview}");
    for (kind, count) in [
        ("keepalive", 1),
        ("host", 1),
        ("launcher", 2),
        ("version", 1),
    ] {
        assert_eq!(listed(&preview, "remove", kind), count, "{kind}: {preview}");
    }
    assert_eq!(listed(&preview, "kept", "data"), 1, "{preview}");
    // Nobody can answer a question here, so it only says what it would do.
    let (code, asked) = uninstall(&m, &[]);
    assert_eq!((code, &asked["status"]), (2, &json!("needs_approval")));
    assert!(m.running() && !m.keepalive_ended() && m.bin().join("goat2").exists());

    let (code, done) = uninstall(&m, &["--yes"]);
    assert_eq!(code, 0, "{done}");
    assert_eq!(done["failed"], json!([]), "{done}");
    m.assert_stays_down();
    assert!(!m.prefix().exists(), "{done}");
    assert!(std::fs::symlink_metadata(m.bin().join("goat2")).is_err());
    assert!(
        m.data().join("generation").is_file(),
        "the data folder stays"
    );
}

#[test]
fn an_uninstall_with_purge_data_deletes_the_data_folder_for_good() {
    let mut m = Machine::new();
    m.start_keepalive();
    let (code, done) = uninstall(&m, &["--yes", "--purge-data"]);
    assert_eq!(code, 0, "{done}");
    assert_eq!(listed(&done, "removed", "data"), 1, "{done}");
    m.assert_stays_down();
    assert!(!m.data().exists());
}

#[test]
fn an_uninstall_leaves_another_data_folders_server_running() {
    let mut m = Machine::new();
    m.start_keepalive();
    // The same install, asked to go for a data folder it does not serve.
    let other = m.home().join(".goat2-dev");
    let (code, done) = uninstall(&m, &["--yes", "--data-dir", other.to_str().unwrap()]);
    assert_eq!(code, 0, "{done}");
    assert_eq!(done["removed"], json!([]), "{done}");
    assert_eq!(listed(&done, "skipped", "keepalive"), 1, "{done}");
    assert_eq!(listed(&done, "skipped", "version"), 1, "{done}");
    assert!(m.running() && !m.keepalive_ended());
    assert!(m.bin().join("goat2").exists());
}

/// No request is open: the ledger of a host nobody asked for a secret.
struct NoRequests;

#[async_trait::async_trait]
impl SecretRequestLedger for NoRequests {
    async fn load(
        &self,
        _: &ThreadId,
        _: &RequestId,
    ) -> Result<Option<LedgerRequest>, LedgerError> {
        Ok(None)
    }
    async fn scope(&self, _: &ThreadId) -> Result<String, LedgerError> {
        Ok("scratch".into())
    }
    async fn record(&self, _: &ThreadId, _: &SecretRequest) -> Result<(), LedgerError> {
        Ok(())
    }
}

/// Uses the features that make a folder of their own on first use, through the code a host runs for them.
fn use_what_makes_folders(data: &Path) {
    // An MCP server that starts on demand (keys/).
    goat2_host::mcp_servers::lazy::load_or_create_cache_key(data).unwrap();
    // A saved appearance setting (settings/).
    goat2_host::appearance::AppearanceStore::open(data)
        .update_client(|s| s.theme_mode = "dark".into())
        .unwrap();
    // A secret delivered as a file (secret-files/).
    let store = FileSecretStore::open(data.join("secrets")).unwrap();
    SecretRequests::new(Arc::new(store), Arc::new(NoRequests), None, system_clock())
        .unwrap()
        .ensure_turn_files_dir(&ThreadId::from("thr_a"))
        .unwrap();
    // A person pausing the AI of artifacts (artifact-ai/).
    goat2_host_assets::artifact_ai::gate::ArtifactAiGate::open(
        &data.join("artifact-ai/ai.json"),
        Arc::new(|| 0),
    )
    .set_paused(true)
    .unwrap();
    for name in ["artifact-ai", "keys", "secret-files", "settings"] {
        assert!(data.join(name).is_dir(), "{name}");
    }
}

#[test]
fn a_purge_of_a_folder_with_a_persons_files_is_refused_before_anything_stops() {
    let mut m = Machine::new();
    let data = m.home().join("projects");
    std::fs::create_dir_all(data.join("my-app")).unwrap();
    let mut serve = m
        .command(&m.bin().join("goat2-host"))
        .args(["serve", "--data-dir"])
        .arg(&data)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let running = || goat2_host::server::status(&data)["running"] == true;
    wait_for("the host", Duration::from_secs(60), running);
    use_what_makes_folders(&data);
    let args = [
        "--yes",
        "--purge-data",
        "--data-dir",
        data.to_str().unwrap(),
    ];
    // Written once a person allows or refuses Google Workspace data for an AI account.
    std::fs::write(data.join("connector-google-ai-transfer.json"), "{}").unwrap();
    let (code, refused) = uninstall(&m, &args);
    let still = running();
    // A folder that holds only what a host writes is purged: the list of its names is complete.
    std::fs::remove_dir(data.join("my-app")).unwrap();
    let reaper = std::thread::spawn(move || serve.wait());
    let (purged, done) = uninstall(&m, &args);
    let _ = goat2_host::server::request_stop(&data);
    let _ = reaper.join();
    assert_eq!(
        (code, &refused["code"]),
        (1, &json!("uninstall_blocked")),
        "{refused}"
    );
    // The person's folder is the only name the uninstall does not know.
    let why = refused["blockers"][0].as_str().unwrap();
    assert!(why.contains("(my-app)"), "{why}");
    assert!(still, "the refused uninstall stopped the host");
    assert_eq!(purged, 0, "{done}");
    assert!(!data.exists());
    assert!(
        !m.data().exists(),
        "the uninstall made a data folder of its own"
    );
    m.keepalive = None;
}
