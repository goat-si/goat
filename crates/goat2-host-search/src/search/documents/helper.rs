//! The host side of the document worker: starts one process per file, reads its reply within a
//! deadline, and always ends and reaps it.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::{OnceLock, mpsc};
use std::time::{Duration, Instant};

use super::worker::{Header, WORKER_FLAG};
use super::{DocumentFormat, MAX_TEXT_BYTES};

/// Time one file may take, start of the process included.
pub(super) const DEADLINE: Duration = Duration::from_secs(30);
/// How often a running read looks at the stop flag.
const STOP_CHECK: Duration = Duration::from_millis(50);
/// Longest header line.
const MAX_HEADER_BYTES: usize = 4 * 1024;
/// Added to the host's nice value, so reading files never competes with agent turns.
#[cfg(unix)]
const WORKER_NICE: i32 = 10;

/// How to start a worker process; the format is appended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkerCommand {
    pub program: PathBuf,
    pub args: Vec<OsString>,
}

static WORKER_COMMAND: OnceLock<WorkerCommand> = OnceLock::new();

/// Registers `<current exe> --document-text-worker` for this process (first call wins); `goat2-host`
/// calls it before it serves. Without one, documents wait in the index's queue unread.
pub fn install_self_exec_worker() -> bool {
    match std::env::current_exe() {
        Ok(program) => WORKER_COMMAND
            .set(WorkerCommand {
                program,
                args: vec![WORKER_FLAG.into()],
            })
            .is_ok(),
        Err(why) => {
            tracing::warn!(%why, "document search unavailable: no current executable path");
            false
        }
    }
}

/// The registered worker command, if any.
pub fn installed_worker_command() -> Option<&'static WorkerCommand> {
    WORKER_COMMAND.get()
}

/// The bytes a worker reads.
pub(super) enum Input {
    File(std::fs::File),
    Bytes(Vec<u8>),
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    Text {
        text: String,
        truncated: bool,
    },
    /// The file itself is the reason; reading it again would answer the same.
    Refused(String),
    /// The process did not answer (killed at the deadline, out of memory).
    Failed(String),
    /// Nothing was read, for a reason that is not the file: no process could start, a folder or disk
    /// does not answer.
    Unavailable(String),
    /// The host is stopping.
    Stopped,
}

/// Ends and reaps the worker however the read ends.
struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(super) fn read_document(
    command: &WorkerCommand,
    format: DocumentFormat,
    input: Input,
    deadline: Duration,
    stopped: &dyn Fn() -> bool,
) -> Outcome {
    let until = Instant::now() + deadline;
    let mut cmd = Command::new(&command.program);
    cmd.args(&command.args)
        .arg(format.as_str())
        .env_clear()
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // The worker needs no folder: the root, or on Windows the program's own.
    #[cfg(unix)]
    cmd.current_dir("/");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const BELOW_NORMAL_PRIORITY_CLASS: u32 = 0x0000_4000;
        cmd.creation_flags(CREATE_NO_WINDOW | BELOW_NORMAL_PRIORITY_CLASS);
        if let Some(dir) = command.program.parent() {
            cmd.current_dir(dir);
        }
        // Windows programs need it to load system libraries.
        if let Some(root) = std::env::var_os("SystemRoot") {
            cmd.env("SystemRoot", root);
        }
    }
    let bytes = match input {
        Input::File(file) => {
            cmd.stdin(Stdio::from(file));
            None
        }
        Input::Bytes(bytes) => {
            cmd.stdin(Stdio::piped());
            Some(bytes)
        }
    };
    // Pipes are made under the spawn lock, so no other child started meanwhile inherits them.
    let spawned = goat2_engine_api::spawn_guard::spawn_locked(|| cmd.spawn());
    // The command still holds the file.
    drop(cmd);
    let mut child = match spawned {
        Ok(child) => Running(child),
        Err(why) => return Outcome::Unavailable(format!("the worker did not start: {why}")),
    };
    #[cfg(unix)]
    if let Err(why) = goat2_engine_api::process::lower_spawned_priority(child.0.id(), WORKER_NICE) {
        tracing::debug!(%why, "document worker keeps the host's priority");
    }
    let stdin = child.0.stdin.take();
    let Some(stdout) = child.0.stdout.take() else {
        return Outcome::Failed("the worker has no output".into());
    };
    let (tx, rx) = mpsc::channel();
    let threads = std::thread::Builder::new()
        .name("document-reply".into())
        .spawn(move || {
            let mut reply = Vec::new();
            let most = (MAX_HEADER_BYTES + MAX_TEXT_BYTES + 1) as u64;
            let read = stdout.take(most).read_to_end(&mut reply);
            let _ = tx.send(read.map(|_| reply));
        })
        .and_then(|_| match (stdin, bytes) {
            (Some(mut stdin), Some(bytes)) => std::thread::Builder::new()
                .name("document-input".into())
                // A worker that refuses early closes the pipe; its reply says why.
                .spawn(move || {
                    let _ = stdin.write_all(&bytes);
                })
                .map(|_| ()),
            _ => Ok(()),
        });
    if let Err(why) = threads {
        return Outcome::Unavailable(format!("no thread for the worker's pipes: {why}"));
    }
    // Leaving this function kills the worker, which ends both threads' pipes.
    loop {
        if stopped() {
            return Outcome::Stopped;
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Outcome::Failed(format!("no answer within {deadline:?}"));
        }
        match rx.recv_timeout(left.min(STOP_CHECK)) {
            Ok(Ok(reply)) => return parse_reply(&reply),
            Ok(Err(why)) => return Outcome::Failed(format!("unreadable answer: {why}")),
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Outcome::Failed("the worker's answer was lost".into());
            }
        }
    }
}

fn parse_reply(reply: &[u8]) -> Outcome {
    let died = || Outcome::Failed("the worker ended without a complete answer".into());
    let Some(end) = reply.iter().position(|b| *b == b'\n') else {
        return died();
    };
    let Ok(header) = serde_json::from_slice::<Header>(&reply[..end]) else {
        return died();
    };
    if let Some(why) = header.refused {
        return Outcome::Refused(why);
    }
    let text = &reply[end + 1..];
    if text.len() != header.bytes || text.len() > MAX_TEXT_BYTES {
        return died();
    }
    match std::str::from_utf8(text) {
        Ok(text) => Outcome::Text {
            text: text.to_owned(),
            truncated: header.truncated,
        },
        Err(_) => died(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reply_is_taken_only_whole() {
        assert_eq!(
            parse_reply(b"{\"bytes\":2}\nhi"),
            Outcome::Text {
                text: "hi".into(),
                truncated: false
            }
        );
        assert_eq!(
            parse_reply(b"{\"bytes\":0,\"refused\":\"no\"}\n"),
            Outcome::Refused("no".into())
        );
        for bad in [&b""[..], b"{\"bytes\":2}", b"{\"bytes\":3}\nhi", b"x\nhi"] {
            assert!(matches!(parse_reply(bad), Outcome::Failed(_)), "{bad:?}");
        }
    }

    #[cfg(unix)]
    fn shell(script: &str) -> WorkerCommand {
        WorkerCommand {
            program: "/bin/sh".into(),
            args: vec!["-c".into(), format!("PATH=/usr/bin:/bin; {script}").into()],
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_worker_without_an_answer_is_ended_at_the_deadline() {
        let started = Instant::now();
        let outcome = read_document(
            &shell("exec sleep 600"),
            DocumentFormat::Pdf,
            Input::Bytes(vec![0; 1024 * 1024]),
            Duration::from_millis(400),
            &|| false,
        );
        assert!(matches!(outcome, Outcome::Failed(why) if why.contains("no answer")));
        assert!(started.elapsed() < Duration::from_secs(20));
    }

    #[cfg(unix)]
    #[test]
    fn a_worker_that_dies_or_floods_gives_no_text() {
        for script in ["exit 0", "kill -9 $$", "yes"] {
            let outcome = read_document(
                &shell(script),
                DocumentFormat::Pdf,
                Input::Bytes(Vec::new()),
                Duration::from_secs(20),
                &|| false,
            );
            assert!(matches!(outcome, Outcome::Failed(_)), "{script}");
        }
    }

    #[test]
    fn a_worker_that_cannot_start_says_nothing_about_the_file() {
        let outcome = read_document(
            &WorkerCommand {
                program: "/no/such/program".into(),
                args: Vec::new(),
            },
            DocumentFormat::Pdf,
            Input::Bytes(Vec::new()),
            Duration::from_secs(20),
            &|| false,
        );
        assert!(matches!(outcome, Outcome::Unavailable(_)));
    }

    #[cfg(unix)]
    #[test]
    fn a_worker_sees_nothing_of_the_hosts_environment() {
        let outcome = read_document(
            &shell(
                "n=$(env | grep -c CARGO); printf '{\"bytes\":0,\"refused\":\"%s %s\"}\n' $n $(pwd)",
            ),
            DocumentFormat::Pdf,
            Input::Bytes(Vec::new()),
            Duration::from_secs(20),
            &|| false,
        );
        assert_eq!(outcome, Outcome::Refused("0 /".into()));
    }
}
