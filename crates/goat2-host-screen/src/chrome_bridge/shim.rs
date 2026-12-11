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

/// Executable file stem used by the Windows stable Native Messaging wrapper copy.
pub const WRAPPER_BINARY_STEM: &str = "goat2-chrome-native-host";

/// Sidecar filename next to the Windows wrapper recording a non-default `--data-dir`.
pub const WRAPPER_DATA_DIR_SIDECAR: &str = "goat2-chrome-native-host.data-dir";

/// Returns `true` when `argv0` names the standalone Windows Native Messaging wrapper binary.
pub fn is_wrapper_binary_name(argv0: &Path) -> bool {
    argv0
        .file_stem()
        .and_then(|s| s.to_str())
        .is_some_and(|stem| stem.eq_ignore_ascii_case(WRAPPER_BINARY_STEM))
}

/// Early-exit dispatcher for `goat2-host/src/main.rs`.
///
/// Enters shim mode either when `argv[1] == "--chrome-native-host"` (POSIX wrapper or direct
/// invocation) OR when `argv[0]` is `goat2-chrome-native-host` / `goat2-chrome-native-host.exe`
/// (Windows Native Messaging manifest execution where Chrome cannot pass CLI flags).
pub fn maybe_run_from_args() -> Option<i32> {
    let mut args = std::env::args_os();
    let argv0 = args.next()?;
    if is_wrapper_binary_name(Path::new(&argv0)) {
        return Some(run_from_args(args));
    }
    let first = args.next()?;
    if first == std::ffi::OsStr::new(super::NATIVE_HOST_FLAG) {
        return Some(run_from_args(args));
    }
    None
}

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
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = read_sidecar_data_dir(&exe)
    {
        return Ok(dir);
    }
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))
        && !home.is_empty()
    {
        return Ok(PathBuf::from(home).join(".goat2"));
    }
    Err("could not determine GOAT2 data directory")
}

/// Read an optional sidecar `goat2-chrome-native-host.data-dir` placed beside the wrapper binary.
pub fn read_sidecar_data_dir(exe_path: &Path) -> Option<PathBuf> {
    let sidecar = exe_path.parent()?.join(WRAPPER_DATA_DIR_SIDECAR);
    let raw = std::fs::read_to_string(sidecar).ok()?;
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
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

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn is_hello_frame(frame: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(frame)
        .ok()
        .and_then(|v| v.get("t").and_then(|t| t.as_str()).map(|s| s == "hello"))
        .unwrap_or(false)
}

fn is_host_error_frame(frame: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(frame)
        .ok()
        .and_then(|v| {
            v.get("t")
                .and_then(|t| t.as_str())
                .map(|s| s == "auth.error" || s == "error")
        })
        .unwrap_or(false)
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
    let mut pending_hello_frame: Option<Vec<u8>> = None;

    loop {
        if *eof_rx.borrow() {
            return;
        }

        let need_backoff = match connect_and_auth_ipc(data_dir, extension_origin).await {
            Ok(stream) => {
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
                // Dedicated reader task ensures `read_frame_async` is never cancelled mid-frame by `select!`.
                let (ipc_tx, mut ipc_rx) = mpsc::channel::<Result<Vec<u8>, FramingError>>(32);
                let _reader_guard = AbortOnDrop(tokio::spawn(async move {
                    loop {
                        let res = read_frame_async(&mut ipc_read, MAX_HOST_FRAME_BYTES).await;
                        let is_err = res.is_err();
                        if ipc_tx.send(res).await.is_err() || is_err {
                            break;
                        }
                    }
                }));

                if let Some(first) = pending_hello_frame.take()
                    && write_frame_async(&mut ipc_write, &first, MAX_CLIENT_FRAME_BYTES)
                        .await
                        .is_err()
                {
                    pending_hello_frame = Some(first);
                    true
                } else {
                    let mut received_healthy_frame = false;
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
                                            if is_hello_frame(&frame) {
                                                pending_hello_frame = Some(frame);
                                            }
                                            break true;
                                        }
                                    }
                                    None => return,
                                }
                            }
                            maybe_host = ipc_rx.recv() => {
                                match maybe_host {
                                    Some(Ok(frame)) => {
                                        if !is_host_error_frame(&frame) {
                                            received_healthy_frame = true;
                                            backoff_idx = 0;
                                        }
                                        if emit_stdout(&frame).is_err() {
                                            return;
                                        }
                                    }
                                    Some(Err(_)) | None => break true,
                                }
                            }
                        }
                    };
                    if !broken {
                        return;
                    }
                    // Always back off after an immediate or error-driven disconnect to prevent spin loops.
                    let _ = received_healthy_frame;
                    true
                }
            }
            Err(_) => {
                let retry_ms = RECONNECT_BACKOFF_MS[backoff_idx];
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
                true
            }
        };

        if need_backoff {
            let retry_ms = RECONNECT_BACKOFF_MS[backoff_idx];
            backoff_idx = (backoff_idx + 1).min(RECONNECT_BACKOFF_MS.len() - 1);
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
                                // Only retain `hello` frames for replay on reconnect; never replay stale RPC/pong frames.
                                if is_hello_frame(&frame) {
                                    pending_hello_frame = Some(frame);
                                }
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
