//! The driver's stderr reader and the overlay channel between the host and the helper.

use super::*;

pub(super) fn spawn_stderr_reader(
    stderr: impl tokio::io::AsyncRead + Unpin + Send + 'static,
    hello: std::sync::Arc<std::sync::Mutex<Option<HelperHello>>>,
) {
    tokio::spawn(async move {
        let mut lines = tokio::io::BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let mut seen = hello.lock().unwrap_or_else(|e| e.into_inner());
            if seen.is_none()
                && let Some(h) = HelperHello::parse(&line)
            {
                *seen = Some(h);
                continue;
            }
            drop(seen);
            tracing::debug!(target: "goat2_host::cua::driver", "{line}");
        }
    });
}

/// The Computer Use overlay channel: the host keeps the first end, the helper gets the second on fd 3.
/// Made under the spawn lock, so no guarded spawn on another thread inherits an end before both are
/// close-on-exec (macOS sets it in a second call; docs/backlog/P1.md).
#[cfg(unix)]
pub(super) fn overlay_channel_pair() -> std::io::Result<(
    std::os::unix::net::UnixStream,
    std::os::unix::net::UnixStream,
)> {
    goat2_engine_api::spawn_guard::unix_stream_pair()
}

#[cfg(unix)]
pub(super) fn attach_overlay_channel(
    host_stream: std::os::unix::net::UnixStream,
    callbacks: DriverCallbacks,
    overlay_acks: &PendingOverlayAcks,
) -> (
    Option<tokio::sync::mpsc::UnboundedSender<String>>,
    OverlayTaskGuard,
) {
    let Ok(tokio_stream) = tokio::net::UnixStream::from_std(host_stream) else {
        // No channel, so no tap the host can hear.
        if let Some(cb) = callbacks.on_escape_tap.as_ref() {
            cb(false);
        }
        return (None, OverlayTaskGuard(Vec::new()));
    };
    attach_overlay_tokio_stream(tokio_stream, callbacks, overlay_acks)
}

/// Reports the helper's Esc tap as gone when the channel reader ends however it ends: EOF, a read
/// error, or the task aborted because the driver that owned the channel was dropped.
#[cfg(unix)]
struct EscapeTapGoneOnClose(Option<EscapeTapCallback>);

#[cfg(unix)]
impl Drop for EscapeTapGoneOnClose {
    fn drop(&mut self) {
        if let Some(cb) = self.0.take() {
            cb(false);
        }
    }
}

/// The live tap state in an overlay channel frame: `{"escapeTap": true, "panicChord": true}` once
/// a chord-aware helper's listen-only panic-chord tap (`Cmd/Ctrl+Shift+Esc`) is running, or
/// `false` when it could not be made, was lost, or comes from a legacy bare-Escape helper without
/// `"panicChord": true`.
#[cfg(unix)]
pub(super) fn parse_escape_tap_frame(msg: &Value) -> Option<bool> {
    let live = msg.get("escapeTap").and_then(Value::as_bool)?;
    if !live {
        return Some(false);
    }
    Some(msg.get("panicChord").and_then(Value::as_bool) == Some(true))
}

#[cfg(unix)]
pub(super) fn attach_overlay_tokio_stream(
    tokio_stream: tokio::net::UnixStream,
    callbacks: DriverCallbacks,
    overlay_acks: &PendingOverlayAcks,
) -> (
    Option<tokio::sync::mpsc::UnboundedSender<String>>,
    OverlayTaskGuard,
) {
    let DriverCallbacks {
        on_emergency_stop,
        on_human_input,
        on_escape_tap,
    } = callbacks;
    let mut overlay_tasks: Vec<tokio::task::JoinHandle<()>> = Vec::new();
    let (read_half, mut write_half) = tokio_stream.into_split();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    overlay_tasks.push(tokio::spawn(async move {
        use tokio::io::AsyncWriteExt;
        while let Some(line) = rx.recv().await {
            if write_half.write_all(line.as_bytes()).await.is_err() {
                break;
            }
            if write_half.flush().await.is_err() {
                break;
            }
        }
    }));
    let acks_reader = overlay_acks.clone();
    overlay_tasks.push(tokio::spawn(async move {
        let escape_tap = EscapeTapGoneOnClose(on_escape_tap);
        let mut lines = tokio::io::BufReader::new(read_half).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if let Some(person_stop) = msg
                .get("personStop")
                .filter(|v| !v.is_null() && v.as_bool() != Some(false))
            {
                if person_stop.as_str() == Some("person_esc") {
                    tracing::debug!(
                        target: "goat2_host::cua::driver",
                        "ignoring legacy bare-Escape personStop from helper"
                    );
                } else if let Some(cb) = on_emergency_stop.as_ref() {
                    cb(crate::cua::leases::EMERGENCY_STOP_ESC_REASON.to_owned());
                }
            }
            if let Some(seq) = msg.get("ack").and_then(Value::as_u64) {
                let ok = msg.get("ok").and_then(Value::as_bool).unwrap_or(false);
                let reason = msg.get("reason").and_then(Value::as_str).map(str::to_owned);
                if let Some(waiter) = acks_reader
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(&seq)
                {
                    let _ = waiter.send(OverlayAck { ok, reason });
                }
            }
            if let Some((at, kind)) = parse_human_input_event(&msg, now_wall_ms())
                && let Some(cb) = on_human_input.as_ref()
            {
                cb(at, kind);
            }
            if let Some(live) = parse_escape_tap_frame(&msg)
                && let Some(cb) = escape_tap.0.as_ref()
            {
                cb(live);
            }
        }
        // Channel closed (EOF/error): wake every pending ack waiter immediately.
        acks_reader
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
        drop(escape_tap);
    }));
    (Some(tx), OverlayTaskGuard(overlay_tasks))
}

#[cfg(unix)]
pub(super) fn now_wall_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}
