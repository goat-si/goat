//! Starts the real launcher with a policy written as JSON, the way the host hands it over.

use std::io::{Seek, Write};
use std::os::fd::AsRawFd;
use std::os::unix::process::CommandExt;
use std::process::{Command, Output, Stdio};

use serde_json::{Value, json};

/// The system folders a shell, curl and perl need.
pub fn base_policy(network: Value) -> Value {
    let read: Vec<&str> = [
        "/bin",
        "/usr/bin",
        "/lib",
        "/lib64",
        "/usr/lib",
        "/usr/lib64",
        "/usr/share",
        "/etc",
        "/private/etc",
        "/dev/null",
        "/dev/urandom",
    ]
    .into_iter()
    .filter(|path| std::path::Path::new(path).exists())
    .collect();
    json!({
        "read_paths": read,
        "network": network,
        "allow_fork": true,
        "env": {"allow_keys": ["PATH"]},
    })
}

/// Run the launcher with "policy" on descriptor 3 and "args" after "--policy-fd 3".
pub fn run(policy: &Value, args: &[&str]) -> Output {
    command(policy, args).output().expect("start the launcher")
}

pub fn command(policy: &Value, args: &[&str]) -> Command {
    let mut file = tempfile::tempfile().expect("policy file");
    file.write_all(policy.to_string().as_bytes()).unwrap();
    file.rewind().unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_goat2-sandbox-exec"));
    command
        .args(["--policy-fd", "3"])
        .args(args)
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null());
    // SAFETY: dup2 and fcntl only, on a descriptor the closure keeps open.
    unsafe {
        command.pre_exec(move || {
            let from = file.as_raw_fd();
            let placed = if from == 3 {
                libc::fcntl(3, libc::F_SETFD, 0)
            } else {
                libc::dup2(from, 3)
            };
            if placed < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    command
}

pub fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).trim().to_owned()
}
