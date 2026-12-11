//! Thin `<10 ms` stdio Native Messaging shim (`goat2-host --chrome-native-host`).
//!
//! Invariants:
//! - `stdout` carries ONLY 4-byte little-endian length-prefixed UTF-8 JSON Native Messaging
//!   frames. No banner, no `println!`, and no tracing output ever touches `stdout`.
//! - `stderr` receives only non-PII operational diagnostics (zero URLs, cookies, page content, or
//!   bridge secrets).
//! - Validates Chrome's trailing extension origin argument strictly against
//!   `/^chrome-extension:\/\/[a-p]{32}\/$/`.
//! - When `goat2-host` is not running, emits `{"v":1,"t":"host_status","running":false}` and
//!   retries with capped exponential backoff (`500 ms -> 1 s -> 2 s -> 5 s -> 15 s`), exiting
//!   cleanly within `< 50 ms` on `stdin` EOF.

use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;
use tokio::sync::mpsc;

use super::auth::{ShimAuthPreamble, parse_extension_origin, read_bridge_secret};
use super::framing::{
    FramingError, read_frame_async, read_frame_sync, write_frame_async, write_frame_sync,
};
use super::ipc::connect_ipc;
use super::{MAX_CLIENT_FRAME_BYTES, MAX_HOST_FRAME_BYTES, PROTOCOL_VERSION};

/// Exponential reconnect backoff schedule (milliseconds) when the local host daemon is down.
pub const RECONNECT_BACKOFF_MS: &[u64] = &[500, 1_000, 2_000, 5_000, 15_000];

/// Parsed CLI options for `--chrome-native-host`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShimArgs {
    pub extension_origin: String,
    pub extension_id: String,
    pub data_dir: PathBuf,
}

/// Parse arguments following `--chrome-native-host`.
///
/// Chrome passes the calling extension origin (`chrome-extension://<32-[a-p]>/`) as a positional
/// argument, and on Windows may also pass `--parent-window=<hwnd>`. An optional `--data-dir <dir>`
/// is accepted for tests and custom installs.
pub fn parse_shim_args<I>(args: I) -> Result<ShimArgs, &'static str>
where
    I: IntoIterator<Item = OsString>,
{
    let mut iter = args.into_iter();
    let mut origin: Option<String> = None;
    let mut data_dir: Option<PathBuf> = None;

    while let Some(arg) = iter.next() {
        let Some(text) = arg.to_str() else {
            return Err("non-UTF-8 argument to --chrome-native-host");
        };
        if text == "--data-dir" {
            let Some(val) = iter.next() else {
                return Err("missing value for --data-dir");
            };
            data_dir = Some(PathBuf::from(val));
        } else if let Some(val) = text.strip_prefix("--data-dir=") {
            if val.is_empty() {
                return Err("empty value for --data-dir");
            }
            data_dir = Some(PathBuf::from(val));
        } else if text.starts_with("--parent-window=") {
            // Chrome on Windows appends `--parent-window=<hwnd>`; ignore safely.
            continue;
        } else if text.starts_with("chrome-extension://") {
            if origin.is_some() {
                return Err("multiple extension origins provided");
            }
            origin = Some(text.to_owned());
        }
    }

    let extension_origin = origin.ok_or("missing chrome-extension://<id>/ origin argument")?;
    let extension_id = parse_extension_origin(&extension_origin)
        .ok_or("invalid extension origin format")?
        .to_owned();
    let resolved_data_dir = match data_dir {
        Some(dir) => dir,
        None => default_data_dir()?,
    };
    Ok(ShimArgs {
        extension_origin,
        extension_id,
        data_dir: resolved_data_dir,
    })
}

fn default_data_dir() -> Result<PathBuf, &'static str> {
    if let Some(dir) = std::env::var_os("GOAT2_DATA_DIR")
        && !dir.is_empty()
    {
        return Ok(PathBuf::from(dir));
    }
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
        && !home.is_empty()
    {
        return Ok(PathBuf::from(home).join(".goat2"));
    }
    Err("could not determine GOAT2 data directory")
}

/// Entry point called directly from `goat2-host/src/main.rs` when `argv[1] == "--chrome-native-host"`.
pub fn run_from_args<I>(args: I) -> i32
where
    I: IntoIterator<Item = OsString>,
{
    let parsed = match parse_shim_args(args) {
        Ok(p) => p,
        Err(reason) => {
            let _ = writeln!(io::stderr(), "goat2-chrome-native-host: {reason}");
            return 2;
        }
    };
    let runtime = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(_) => {
            let _ = writeln!(
                io::stderr(),
                "goat2-chrome-native-host: failed to initialize async runtime"
            );
            return 1;
        }
    };
    runtime.block_on(run_shim_stdio(&parsed))
}

async fn run_shim_stdio(args: &ShimArgs) -> i32 {
    let (stdin_tx, stdin_rx) = mpsc::channel::<Vec<u8>>(64);
    let (eof_tx, eof_rx) = tokio::sync::watch::channel(false);

    // Blocking stdin reader thread guarantees immediate EOF detection even during reconnect waits.
    std::thread::spawn(move || {
        let stdin = io::stdin();
        let mut locked = stdin.lock();
        loop {
            match read_frame_sync(&mut locked, MAX_CLIENT_FRAME_BYTES) {
                Ok(frame) => {
                    if stdin_tx.blocking_send(frame).is_err() {
                        break;
                    }
                }
                Err(FramingError::Eof) => {
                    let _ = eof_tx.send(true);
                    break;
                }
                Err(_) => {
                    let _ = writeln!(
                        io::stderr(),
                        "goat2-chrome-native-host: invalid inbound native messaging frame"
                    );
                    let _ = eof_tx.send(true);
                    break;
                }
            }
        }
    });

    let stdout_writer = Arc::new(Mutex::new(io::stdout()));
    run_shim_loop(
        &args.data_dir,
        &args.extension_origin,
        stdin_rx,
        eof_rx,
        move |frame| {
            let mut out = stdout_writer
                .lock()
                .map_err(|_| io::Error::other("stdout lock poisoned"))?;
            write_frame_sync(&mut *out, frame, MAX_HOST_FRAME_BYTES)
                .map_err(|e| io::Error::other(e.to_string()))
        },
    )
    .await;
    0
}

/// Core testable shim reconnect and bidirectional frame pump loop.
pub async fn run_shim_loop<F>(
    data_dir: &Path,
    extension_origin: &str,
    mut stdin_rx: mpsc::Receiver<Vec<u8>>,
    mut eof_rx: tokio::sync::watch::Receiver<bool>,
    emit_stdout: F,
) where
    F: Fn(&[u8]) -> io::Result<()> + Send + Sync + 'static,
{
    let mut backoff_idx = 0usize;
    let mut pending_first_frame: Option<Vec<u8>> = None;

    loop {
        if *eof_rx.borrow() {
            return;
        }

        match connect_and_auth_ipc(data_dir, extension_origin).await {
            Ok(stream) => {
                backoff_idx = 0;
                let status_frame = json!({
                    "v": PROTOCOL_VERSION,
                    "t": "host_status",
                    "running": true
                });
                if let Ok(bytes) = serde_json::to_vec(&status_frame)
                    && emit_stdout(&bytes).is_err()
                {
                    return;
                }

                let (mut ipc_read, mut ipc_write) = tokio::io::split(stream);

                if let Some(first) = pending_first_frame.take()
                    && write_frame_async(&mut ipc_write, &first, MAX_CLIENT_FRAME_BYTES)
                        .await
                        .is_err()
                {
                    pending_first_frame = Some(first);
                    continue;
                }

                let broken = loop {
                    tokio::select! {
                        biased;
                        changed = eof_rx.changed() => {
                            if changed.is_err() || *eof_rx.borrow() {
                                return;
                            }
                        }
                        maybe_in = stdin_rx.recv() => {
                            match maybe_in {
                                Some(frame) => {
                                    if write_frame_async(&mut ipc_write, &frame, MAX_CLIENT_FRAME_BYTES).await.is_err() {
                                        pending_first_frame = Some(frame);
                                        break true;
                                    }
                                }
                                None => return,
                            }
                        }
                        from_host = read_frame_async(&mut ipc_read, MAX_HOST_FRAME_BYTES) => {
                            match from_host {
                                Ok(frame) => {
                                    if emit_stdout(&frame).is_err() {
                                        return;
                                    }
                                }
                                Err(_) => break true,
                            }
                        }
                    }
                };

                if !broken {
                    return;
                }
            }
            Err(_) => {
                let retry_ms = RECONNECT_BACKOFF_MS[backoff_idx];
                backoff_idx = (backoff_idx + 1).min(RECONNECT_BACKOFF_MS.len() - 1);
                let status_frame = json!({
                    "v": PROTOCOL_VERSION,
                    "t": "host_status",
                    "running": false,
                    "retryAfterMs": retry_ms
                });
                if let Ok(bytes) = serde_json::to_vec(&status_frame)
                    && emit_stdout(&bytes).is_err()
                {
                    return;
                }

                // Wait for backoff duration while still reacting immediately to stdin EOF or frames.
                let sleep = tokio::time::sleep(Duration::from_millis(retry_ms));
                tokio::pin!(sleep);
                loop {
                    tokio::select! {
                        biased;
                        changed = eof_rx.changed() => {
                            if changed.is_err() || *eof_rx.borrow() {
                                return;
                            }
                        }
                        maybe_in = stdin_rx.recv() => {
                            match maybe_in {
                                Some(frame) => {
                                    // Retain latest inbound hello/message until host reconnects.
                                    pending_first_frame = Some(frame);
                                }
                                None => return,
                            }
                        }
                        _ = &mut sleep => break,
                    }
                }
            }
        }
    }
}

async fn connect_and_auth_ipc(
    data_dir: &Path,
    extension_origin: &str,
) -> Result<super::ipc::IpcStream, &'static str> {
    let secret = read_bridge_secret(data_dir).map_err(|_| "bridge secret unavailable")?;
    let preamble =
        ShimAuthPreamble::build(&secret, extension_origin).map_err(|_| "shim auth build failed")?;
    let preamble_bytes = serde_json::to_vec(&preamble).map_err(|_| "shim auth serialize failed")?;
    let mut stream = connect_ipc(data_dir)
        .await
        .map_err(|_| "local host IPC unavailable")?;
    write_frame_async(
        &mut stream,
        &preamble_bytes,
        super::MAX_PRE_AUTH_FRAME_BYTES,
    )
    .await
    .map_err(|_| "failed to send shim auth preamble")?;
    Ok(stream)
}

/// Read raw bytes from a reader until EOF (helper exported for tests).
pub fn drain_reader<R: Read>(mut reader: R) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    reader.read_to_end(&mut out)?;
    Ok(out)
}
