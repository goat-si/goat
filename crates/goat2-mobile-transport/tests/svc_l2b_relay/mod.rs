//! The relay of the L2-B gate: this checkout's `goat2-pen-rust relay serve --plain`.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

/// One `goat2-pen relay serve --plain` process, killed on drop.
pub struct Relay {
    child: Child,
    pub addr: String,
}

impl Relay {
    pub fn spawn(v2: bool) -> Self {
        Self::spawn_at("127.0.0.1:0", v2)
    }

    pub fn spawn_at(listen: &str, v2: bool) -> Self {
        let home = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("l2b-relay-home");
        std::fs::create_dir_all(&home).expect("relay scratch home");
        let mut args = vec!["relay", "serve", "--plain", "--listen", listen];
        if v2 {
            args.push("--enable-v2-tunnel");
        }
        // A scrubbed environment: the relay never sees this process's host identity.
        let mut child = Command::new(goat2_pen_testkit::pen_binary())
            .args(&args)
            .env_clear()
            .env("PATH", std::env::var("PATH").unwrap_or_default())
            .env("HOME", &home)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn goat2-pen relay serve");
        let stdout = child.stdout.take().expect("relay stdout");
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            if reader.read_line(&mut line).is_ok() {
                let _ = tx.send(line);
            }
            let mut rest = String::new();
            while matches!(reader.read_line(&mut rest), Ok(n) if n > 0) {
                rest.clear();
            }
        });
        // The relay proves it started (its listening line) before any scenario deadline is armed.
        let line = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("relay did not report its address within 10 s");
        let addr = line
            .strip_prefix("goat2-pen relay listening on ")
            .and_then(|r| r.split_whitespace().next())
            .unwrap_or_else(|| panic!("unexpected relay line {line:?}"))
            .to_owned();
        Self { child, addr }
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }
}

impl Drop for Relay {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
