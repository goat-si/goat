//! Real programs for [super::FakeCore], for tests of what happens to processes. Like herdr-core it ends the group of a
//! program and nothing that left it.

#![cfg(unix)]

use std::fs::File;
use std::os::unix::process::{CommandExt as _, ExitStatusExt as _};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use serde_json::{Value, json};

use super::{FakeCore, FakeState, frame};

impl FakeCore {
    /// From now on every terminal.run starts its argv.
    pub fn run_programs(&self) {
        self.locked().programs = Some(self._dir.path().to_path_buf());
    }

    /// A terminal that somebody else made.
    pub fn add_record(&self, address: &str, labels: Value) {
        self.locked()
            .terminals
            .push(super::record(address, labels, "live"));
    }

    /// The records of all terminals, live and ended.
    pub fn records(&self) -> Vec<Value> {
        self.locked().terminals.clone()
    }
}

fn log_of(dir: &std::path::Path, address: &str) -> PathBuf {
    dir.join(format!("{address}.log"))
}

pub(super) fn output(dir: &std::path::Path, address: &str) -> Value {
    let bytes = std::fs::read(log_of(dir, address)).unwrap_or_default();
    json!({"text": String::from_utf8_lossy(&bytes), "complete": true, "how": "history"})
}

/// The process id. A thread waits for the end and tells it as herdr-core does.
pub(super) fn start(
    state: &Arc<Mutex<FakeState>>,
    dir: &std::path::Path,
    address: &str,
    params: &Value,
) -> std::io::Result<u32> {
    let argv: Vec<&str> = params["argv"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let log = File::create(log_of(dir, address))?;
    let mut command = std::process::Command::new(argv.first().copied().unwrap_or("/bin/sh"));
    command
        .args(argv.iter().skip(1))
        .current_dir(params["cwd"].as_str().unwrap_or("/"))
        .stdin(std::process::Stdio::null())
        .stderr(log.try_clone()?)
        .stdout(log)
        .process_group(0);
    for (name, value) in params["env"].as_object().into_iter().flatten() {
        command.env(name, value.as_str().unwrap_or_default());
    }
    let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())?;
    let pid = child.id();
    let (state, address) = (state.clone(), address.to_owned());
    std::thread::spawn(move || {
        let status = child.wait();
        let mut st = state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(terminal) = st.terminals.iter_mut().find(|t| t["address"] == address) {
            terminal["state"] = json!("finished");
            if let Ok(status) = status {
                terminal["exit_code"] = json!(status.code());
                terminal["signal"] = json!(status.signal());
            }
        }
        let event = json!({"jsonrpc": "2.0", "method": "event",
            "params": {"seq": 3, "type": "finished", "terminal": address, "data": {}}});
        for (out, channel) in &st.event_streams {
            let _ = out.send(frame::encode(
                *channel,
                frame::DATA,
                format!("{event}\n").as_bytes(),
            ));
        }
    });
    Ok(pid)
}

pub(super) fn kill(record: &Value) {
    let pid = record["pid"]
        .as_u64()
        .and_then(|pid| libc::pid_t::try_from(pid).ok());
    if let Some(pid) = pid.filter(|pid| *pid > 1 && record["state"] == "live") {
        // SAFETY: the group this module made, whose first process was not waited for yet.
        unsafe { libc::kill(-pid, libc::SIGKILL) };
    }
}
