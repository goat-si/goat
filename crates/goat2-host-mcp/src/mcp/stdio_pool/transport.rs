//! Subprocess spawn, dedicated stdin writer, bounded stdout line reader, and reaping tasks for
//! [`super::SharedMcpStdioPool`].

use std::io;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use goat2_engine_api::spawn_guard::{NoConsoleWindow, spawn_locked};
use goat2_host_secrets::mcp_env_ref::McpEnvSecretResolver;
use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{Mutex as AsyncMutex, mpsc};

use super::secret_env::resolve_spawn_secret_env;
use super::spec::{StdioPoolError, StdioServerSpec};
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
) -> Result<(Child, ChildStdin, ChildStdout), StdioPoolError> {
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
        .stderr(Stdio::null())
        .kill_on_drop(true);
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

    let spawn_result = spawn_locked(|| cmd.spawn());
    // Wipe temporary ZeroizingString buffers immediately after spawn; `cmd` drops at function exit.
    drop(secret_env_pairs);
    let mut child = spawn_result.map_err(|err| StdioPoolError::SpawnFailed {
        server_name: spec.server_name.clone(),
        message: err.kind().to_string(),
    })?;
    let Some(stdin) = child.stdin.take() else {
        let _ = child.start_kill();
        return Err(StdioPoolError::SpawnFailed {
            server_name: spec.server_name.clone(),
            message: "child stdin pipe unavailable".to_owned(),
        });
    };
    let Some(stdout) = child.stdout.take() else {
        let _ = child.start_kill();
        return Err(StdioPoolError::SpawnFailed {
            server_name: spec.server_name.clone(),
            message: "child stdout pipe unavailable".to_owned(),
        });
    };
    Ok((child, stdin, stdout))
}

pub(super) fn spawn_writer_task(
    pool: SharedMcpStdioPool,
    slot: Arc<PooledServerSlot>,
    mut stdin: ChildStdin,
    mut rx: mpsc::Receiver<Vec<u8>>,
    handle: &tokio::runtime::Handle,
) {
    let shutdown_grace = pool.shutdown_grace();
    handle.spawn(async move {
        while let Some(frame) = rx.recv().await {
            if let Err(err) = stdin.write_all(&frame).await {
                let reason = format!("stdin write error: {}", err.kind());
                let child_opt = slot.mark_dead(&reason).await;
                pool.evict_slot(&slot, &reason, true);
                if let Some(child_arc) = child_opt {
                    reap_child(&child_arc, shutdown_grace).await;
                }
                break;
            }
            if let Err(err) = stdin.flush().await {
                let reason = format!("stdin flush error: {}", err.kind());
                let child_opt = slot.mark_dead(&reason).await;
                pool.evict_slot(&slot, &reason, true);
                if let Some(child_arc) = child_opt {
                    reap_child(&child_arc, shutdown_grace).await;
                }
                break;
            }
        }
        let _ = stdin.shutdown().await;
    });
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
    pool: SharedMcpStdioPool,
    slot: Arc<PooledServerSlot>,
    stdout: ChildStdout,
    child_arc: Arc<AsyncMutex<Option<Child>>>,
    max_line_bytes: usize,
    handle: &tokio::runtime::Handle,
) {
    let shutdown_grace = pool.shutdown_grace();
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

        let was_active = pool.slot_is_active(slot.slot_id);
        let _ = slot.mark_dead(&exit_reason).await;
        if was_active {
            pool.evict_slot(&slot, &exit_reason, true);
        }
        reap_child(&child_arc, shutdown_grace).await;
    });
}

pub(super) async fn reap_child(child_arc: &Arc<AsyncMutex<Option<Child>>>, grace: Duration) {
    let mut guard = child_arc.lock().await;
    if let Some(mut child) = guard.take()
        && tokio::time::timeout(grace, child.wait()).await.is_err()
    {
        let _ = child.kill().await;
        let _ = child.wait().await;
    }
}
