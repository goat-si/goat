//! Shared Go login oracle support for P2-G integration tests.
#![allow(dead_code)]

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{OnceLock, mpsc};
use std::time::Duration;

fn build(package: &str, name: &str) -> PathBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("p2g-go-oracles");
    let work = dir.join("work");
    let cache = dir.join("cache");
    let bin = dir.join("bin");
    for d in [&work, &cache, &bin] {
        std::fs::create_dir_all(d).unwrap();
    }
    // One fixed output folder, reused by every run: separate test binaries (run at once by cargo) build one at a time
    // under an exclusive lock, into a staging name renamed over the binary (a running copy keeps its file). Go's build
    // cache makes an unchanged build a relink; the build's HOME is a scratch folder removed on return.
    let lock = std::fs::File::create(dir.join("build.lock")).unwrap();
    lock.lock().unwrap(); // released when `lock` closes
    let output = bin.join(name);
    let staging = bin.join(format!(".{name}.building"));
    let home = scratch_home();
    let mut command = Command::new("go");
    command
        .env("HOME", home.path())
        .env("TMPDIR", work)
        .env("GOCACHE", cache);
    if let Some(gopath) = std::env::var_os("GOPATH") {
        command.env("GOPATH", gopath);
    } else if let Some(home) = std::env::var_os("HOME") {
        command.env("GOPATH", PathBuf::from(home).join("go"));
    }
    command.env("GOTOOLCHAIN", "local");
    goat2_engine_api::process::scrub_host_runtime_env(&mut command);
    let status = command
        .current_dir(root.join("pen"))
        .args(["build", "-o"])
        .arg(&staging)
        .arg(package)
        .status()
        .expect("Go is required for the account oracle");
    assert!(status.success(), "failed to build {package}");
    std::fs::rename(&staging, &output).unwrap();
    drop(lock);
    output
}

/// Build the repository's login oracle once per test process.
pub fn build_logintest() -> PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| build("./internal/logintest/cmd/logintest", "logintest"))
        .clone()
}

/// Build the repository's Go Pen oracle once per test process.
pub fn build_go_pen() -> PathBuf {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| build(".", "goat2-pen")).clone()
}

/// A private, automatically removed home for an oracle child or account state.
pub fn scratch_home() -> tempfile::TempDir {
    // Every P2-G test that makes a home also refuses the production login service in this process.
    goat2_pen_node::account::client::forbid_default_url_for_tests();
    tempfile::Builder::new()
        .prefix("p2g-home-")
        .tempdir()
        .unwrap()
}

/// A login service child. Dropping it kills and reaps the process.
pub struct LoginTest {
    child: Child,
    pub url: String,
    _home: tempfile::TempDir,
}

impl LoginTest {
    /// Start the service and wait for its `url` readiness line before returning.
    pub fn start(bin: &Path, approve: Option<&str>) -> Self {
        let home = scratch_home();
        let mut command = Command::new(bin);
        command.env_clear().env("HOME", home.path());
        // Go's Windows runtime cannot load Winsock without SystemRoot ("socket: The requested service provider could
        // not be loaded or initialized"), so the cleared environment keeps it.
        #[cfg(windows)]
        if let Some(root) = std::env::var_os("SystemRoot") {
            command.env("SystemRoot", root);
        }
        goat2_engine_api::process::scrub_host_runtime_env(&mut command);
        command.args(["--listen", "127.0.0.1:0"]);
        if let Some(account) = approve {
            command.args(["--approve", account]);
        }
        let mut child = command
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdout = child.stdout.take().unwrap();
        let mut service = Self {
            child,
            url: String::new(),
            _home: home,
        };
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut line = String::new();
            let result = BufReader::new(stdout).read_line(&mut line).map(|_| line);
            let _ = tx.send(result);
        });
        let line = rx
            .recv_timeout(Duration::from_secs(60))
            .expect("login oracle did not become ready")
            .expect("read login oracle readiness");
        service.url = line
            .trim_end()
            .strip_prefix("url ")
            .expect("bad login oracle readiness line")
            .to_owned();
        assert!(!service.url.is_empty(), "empty login oracle URL");
        service
    }
}

impl Drop for LoginTest {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
