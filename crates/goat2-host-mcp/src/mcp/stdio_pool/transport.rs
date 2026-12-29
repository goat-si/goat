//! Subprocess spawn, dedicated stdin writer, bounded stdout line reader, and the task that owns the
//! subprocess and ends it, for [`super::SharedMcpStdioPool`].

use std::io;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;

use goat2_engine_api::spawn_guard::NoConsoleWindow;
use goat2_host_secrets::mcp_env_ref::McpEnvSecretResolver;
use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{ChildStdin, ChildStdout, Command};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::secret_env::resolve_spawn_secret_env;
use super::spec::{StdioPoolError, StdioServerSpec};
use super::teardown::{ServerProcess, StopHandle, StopRequests};
use super::{PooledServerSlot, SharedMcpStdioPool};

const MINIMAL_SAFE_ENV_KEYS: &[&str] = &[
    "PATH",
    "TMPDIR",
    "TEMP",
    "TMP",
    "SYSTEMROOT",
    "WINDIR",
    "LANG",
    "LC_ALL",
];

pub(super) fn spawn_stdio_child(
    spec: &StdioServerSpec,
    canon_cwd: &Path,
    secret_resolver: Option<&dyn McpEnvSecretResolver>,
    now_ms: i64,
) -> Result<(ServerProcess, ChildStdin, ChildStdout), StdioPoolError> {
    goat2_engine_api::vault_fence::refuse_unasked().map_err(|err| StdioPoolError::SpawnFailed {
        server_name: spec.server_name.clone(),
        message: err.to_string(),
    })?;
    // Resolve any bound secretRef env values strictly at spawn time (zero plaintext in spec/keys).
    let (canon_exe, secret_env_pairs) = resolve_spawn_secret_env(spec, secret_resolver, now_ms)?;
    let program = canon_exe
        .as_deref()
        .map(Path::as_os_str)
        .unwrap_or_else(|| std::ffi::OsStr::new(&spec.command));
    let mut cmd = Command::new(program);
    cmd.no_console_window();
    cmd.args(&spec.args)
        .current_dir(canon_cwd)
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if spec.inherit_minimal_env {
        for key in MINIMAL_SAFE_ENV_KEYS {
            if let Some(val) = std::env::var_os(key) {
                cmd.env(key, val);
            }
        }
    }
    for (key, value) in &spec.env {
        cmd.env(key, value);
    }
    for (key, value) in &secret_env_pairs {
        cmd.env(key, value.as_str());
    }

    // A failure below drops the process, which kills it.
    let spawn_result = ServerProcess::start(&mut cmd);
    // Wipe temporary ZeroizingString buffers immediately after spawn; `cmd` drops at function exit.
    drop(secret_env_pairs);
    let mut process = spawn_result.map_err(|err| StdioPoolError::SpawnFailed {
        server_name: spec.server_name.clone(),
        message: err,
    })?;
    let Some(stdin) = process.child.stdin.take() else {
        return Err(StdioPoolError::SpawnFailed {
            server_name: spec.server_name.clone(),
            message: "child stdin pipe unavailable".to_owned(),
        });
    };
    let Some(stdout) = process.child.stdout.take() else {
        return Err(StdioPoolError::SpawnFailed {
            server_name: spec.server_name.clone(),
            message: "child stdout pipe unavailable".to_owned(),
        });
    };
    Ok((process, stdin, stdout))
}

pub(super) fn spawn_writer_task(
    stop: StopHandle,
    mut stdin: ChildStdin,
    mut rx: mpsc::Receiver<Vec<u8>>,
    handle: &tokio::runtime::Handle,
) -> JoinHandle<()> {
    handle.spawn(async move {
        while let Some(frame) = rx.recv().await {
            if let Err(err) = stdin.write_all(&frame).await {
                stop.request(&format!("stdin write error: {}", err.kind()));
                break;
            }
            if let Err(err) = stdin.flush().await {
                stop.request(&format!("stdin flush error: {}", err.kind()));
                break;
            }
        }
    })
}

enum BoundedLine {
    Data(Vec<u8>),
    TooLong,
    Eof,
}

async fn read_bounded_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    max_bytes: usize,
) -> io::Result<BoundedLine> {
    let mut buf = Vec::new();
    let mut too_long = false;
    let mut saw_any = false;
    loop {
        let avail = reader.fill_buf().await?;
        if avail.is_empty() {
            return Ok(if too_long {
                BoundedLine::TooLong
            } else if saw_any {
                BoundedLine::Data(buf)
            } else {
                BoundedLine::Eof
            });
        }
        saw_any = true;
        let (chunk, consumed, finished) = match avail.iter().position(|b| *b == b'\n') {
            Some(pos) => (&avail[..pos], pos + 1, true),
            None => (avail, avail.len(), false),
        };
        if !too_long {
            if buf.len().saturating_add(chunk.len()) > max_bytes {
                too_long = true;
                buf.clear();
            } else {
                buf.extend_from_slice(chunk);
            }
        }
        reader.consume(consumed);
        if finished {
            if !too_long && buf.last() == Some(&b'\r') {
                buf.pop();
            }
            return Ok(if too_long {
                BoundedLine::TooLong
            } else {
                BoundedLine::Data(buf)
            });
        }
    }
}

pub(super) fn spawn_reader_task(
    slot: Arc<PooledServerSlot>,
    stop: StopHandle,
    stdout: ChildStdout,
    max_line_bytes: usize,
    handle: &tokio::runtime::Handle,
) -> JoinHandle<()> {
    handle.spawn(async move {
        let mut reader = BufReader::new(stdout);
        let exit_reason = loop {
            match read_bounded_line(&mut reader, max_line_bytes).await {
                Ok(BoundedLine::Eof) => break "subprocess closed stdout".to_owned(),
                Ok(BoundedLine::TooLong) => {
                    tracing::warn!(
                        server = %slot.server_name,
                        "discarding oversized stdout frame from pooled stdio MCP server"
                    );
                    continue;
                }
                Ok(BoundedLine::Data(line)) => {
                    if line.is_empty() {
                        continue;
                    }
                    let Ok(msg) = serde_json::from_slice::<Value>(&line) else {
                        continue;
                    };
                    let Some(wire_id) = msg.get("id").and_then(Value::as_str) else {
                        // Ignore server-to-client notifications without wire ID.
                        continue;
                    };
                    let sender = {
                        let mut pending = slot.pending.lock().unwrap_or_else(|e| e.into_inner());
                        pending.requests.remove(wire_id)
                    };
                    if let Some(tx) = sender {
                        let _ = tx.send(Ok(msg));
                    }
                }
                Err(err) => break format!("stdout read error: {}", err.kind()),
            }
        };
        stop.request(&exit_reason);
    })
}

/// Owns the server until it and its helpers have ended, whatever ends it: a stop request, its own exit, or this task
/// being dropped with the runtime.
pub(super) fn spawn_owner_task(
    pool: SharedMcpStdioPool,
    slot: Arc<PooledServerSlot>,
    mut process: ServerProcess,
    mut stop: StopRequests,
    writer: JoinHandle<()>,
    mut reader: JoinHandle<()>,
    handle: &tokio::runtime::Handle,
) {
    let grace = pool.shutdown_grace();
    handle.spawn(async move {
        let reason = tokio::select! {
            biased;
            reason = stop.requested() => reason,
            () = process.exited() => "subprocess exited".to_owned(),
        };
        // From here on calls go to a new server. False: the pool itself is stopping this one.
        let unexpected = pool.retire_slot(&slot, true);
        // Closes stdin, on Unix also when a write is stuck because the server does not read. On Windows such a write keeps
        // it open until the job is killed.
        writer.abort();
        let fail_open_calls = async {
            if unexpected {
                // Replies written before the end are still in the pipe. The limit is for a process that left the group
                // and holds stdout open.
                let _ = tokio::time::timeout(grace, &mut reader).await;
            }
            slot.mark_dead(&reason).await;
        };
        let (killed, ()) = tokio::join!(process.stop(grace), fail_open_calls);
        if killed {
            tracing::warn!(
                server = %slot.server_name,
                "killed a pooled stdio MCP server that did not stop when asked"
            );
        }
        // A process that left the group can still hold stdout.
        reader.abort();
        pool.forget_process(slot.slot_id);
        drop(stop);
    });
}
