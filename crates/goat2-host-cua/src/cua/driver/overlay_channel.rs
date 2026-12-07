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
    on_emergency_stop: Option<EmergencyStopCallback>,
    on_human_input: Option<HumanInputCallback>,
    overlay_acks: &PendingOverlayAcks,
) -> (
    Option<tokio::sync::mpsc::UnboundedSender<String>>,
    OverlayTaskGuard,
) {
    let Ok(tokio_stream) = tokio::net::UnixStream::from_std(host_stream) else {
        return (None, OverlayTaskGuard(Vec::new()));
    };
    attach_overlay_tokio_stream(
        tokio_stream,
        on_emergency_stop,
        on_human_input,
        overlay_acks,
    )
}

#[cfg(unix)]
pub(super) fn attach_overlay_tokio_stream(
    tokio_stream: tokio::net::UnixStream,
    on_emergency_stop: Option<EmergencyStopCallback>,
    on_human_input: Option<HumanInputCallback>,
    overlay_acks: &PendingOverlayAcks,
) -> (
    Option<tokio::sync::mpsc::UnboundedSender<String>>,
    OverlayTaskGuard,
) {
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
        let mut lines = tokio::io::BufReader::new(read_half).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                continue;
            };
            if msg.get("personStop").is_some_and(|v| !v.is_null())
                && let Some(cb) = on_emergency_stop.as_ref()
            {
                cb(crate::cua::leases::EMERGENCY_STOP_ESC_REASON.to_owned());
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
        }
        // Channel closed (EOF/error): wake every pending ack waiter immediately.
        acks_reader
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clear();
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
