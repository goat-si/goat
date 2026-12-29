//! Helper-backed frame capture source speaking service-mode JSON lines (`method: "frames"`) with
//! `GOAT Computer Use.app` (`apps/desktop/native/computer-use-helper/Frames.swift` and
//! `apps/desktop/src/cua/frameFollower.ts:24-137` @ `916b5ccc1b2`).

use std::collections::HashMap;
use std::sync::PoisonError;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::PreviewFrameNoPicture;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{Notify, mpsc, oneshot};

use super::super::driver::{HelperApp, ProcessGroup};
use super::super::helper::{
    HELPER_PROTOCOL_VERSION, finish_stderr_drain, helper_command, spawn_stderr_drain,
};
use super::super::private_mode::PRIVATE_MODE_ENV;
use super::{CaptureTarget, FrameCaptureSource, HelperFrameMessage, parse_no_picture_reason};

/// Max helper stdout JSON line length (1 MiB, matches `helper.rs` & `main.swift`).
const MAX_HELPER_LINE_BYTES: usize = 1 << 20;
/// Timeout for helper startup greeting and `frames` RPC acknowledgement.
const HELPER_RPC_TIMEOUT: Duration = Duration::from_secs(5);

enum RpcReply {
    Ok,
    HelperError(String),
    Closed,
}

/// Helper-backed capture source speaking service-mode JSON lines (`method: "frames"`) with
/// `GOAT Computer Use.app` (`apps/desktop/native/computer-use-helper/Frames.swift`).
pub struct HelperFrameSource {
    resolve_helper:
        Arc<dyn Fn() -> futures_util::future::BoxFuture<'static, Option<HelperApp>> + Send + Sync>,
    session: Arc<tokio::sync::Mutex<Option<RunningHelperFrames>>>,
    next_rpc_id: AtomicU64,
    next_session_id: AtomicU64,
    cancel_gen: Arc<AtomicU64>,
    cancel_notify: Arc<Notify>,
    supports_frames: bool,
}

struct RunningHelperFrames {
    supports_owner_view: bool,
    session_id: u64,
    stdin: tokio::process::ChildStdin,
    child: tokio::process::Child,
    _group: Option<ProcessGroup>,
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<RpcReply>>>>,
    sink: Arc<Mutex<Option<mpsc::UnboundedSender<HelperFrameMessage>>>>,
    in_force_frames_id: Arc<Mutex<Option<u64>>>,
    intentional_stop: Arc<AtomicBool>,
    reader_task: tokio::task::JoinHandle<()>,
    stderr_task: tokio::task::JoinHandle<Option<String>>,
}

async fn cleanup_failed_start(
    stdin: Option<tokio::process::ChildStdin>,
    mut child: tokio::process::Child,
    stderr_task: tokio::task::JoinHandle<Option<String>>,
) {
    drop(stdin);
    let _ = child.kill().await;
    let _ = child.wait().await;
    let _ = finish_stderr_drain(stderr_task).await;
}

/// Reads one `\n`-delimited line from `reader` into `buf` without ever growing `buf` past
/// `max_bytes + 1`. Returns:
/// - `Ok(Some(true))` when a line fitting within `max_bytes` was placed in `buf` (without `\r\n`),
/// - `Ok(Some(false))` when the line exceeded `max_bytes` (its remainder through `\n` was drained),
/// - `Ok(None)` on EOF.
async fn read_bounded_line<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    buf: &mut Vec<u8>,
    max_bytes: usize,
) -> std::io::Result<Option<bool>> {
    buf.clear();
    let mut oversized = false;
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if buf.is_empty() && !oversized {
                return Ok(None);
            }
            if !oversized && buf.last() == Some(&b'\r') {
                buf.pop();
            }
            return Ok(Some(!oversized));
        }
        let newline_pos = available.iter().position(|&b| b == b'\n');
        let chunk = match newline_pos {
            Some(idx) => &available[..idx],
            None => available,
        };
        if !oversized {
            let trimmed_chunk = if newline_pos.is_some() && chunk.last() == Some(&b'\r') {
                &chunk[..chunk.len() - 1]
            } else {
                chunk
            };
            // Allow one extra byte when `\r` sits at the boundary before a `\n` in the next read.
            let limit = if newline_pos.is_some() {
                max_bytes
            } else {
                max_bytes.saturating_add(1)
            };
            if buf.len().saturating_add(trimmed_chunk.len()) > limit {
                oversized = true;
                buf.clear();
            } else {
                buf.extend_from_slice(trimmed_chunk);
            }
        }
        let chunk_empty = chunk.is_empty();
        let consume = match newline_pos {
            Some(idx) => idx + 1,
            None => available.len(),
        };
        reader.consume(consume);
        if newline_pos.is_some() {
            if !oversized {
                if buf.last() == Some(&b'\r') && chunk_empty {
                    buf.pop();
                }
                if buf.len() > max_bytes {
                    oversized = true;
                    buf.clear();
                }
            }
            return Ok(Some(!oversized));
        }
    }
}

impl RunningHelperFrames {
    async fn shutdown(mut self, stop_frames_id: u64) {
        self.intentional_stop.store(true, Ordering::Release);
        *self
            .in_force_frames_id
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        let stop_req = json!({
            "id": "stop",
            "method": "frames",
            "params": {
                "framesId": stop_frames_id,
                "ownerView": true,
                "privateMode": !self.supports_owner_view,
                "targets": [],
            }
        });
        let _ = tokio::time::timeout(Duration::from_millis(500), async {
            let _ = self
                .stdin
                .write_all(format!("{stop_req}\n").as_bytes())
                .await;
            let _ = self.stdin.flush().await;
        })
        .await;
        drop(self.stdin);
        if tokio::time::timeout(Duration::from_secs(1), self.child.wait())
            .await
            .is_err()
        {
            let _ = self.child.kill().await;
            let _ = self.child.wait().await;
        }
        self.reader_task.abort();
        let _ = finish_stderr_drain(self.stderr_task).await;
    }

    async fn reap_after_exit(mut self) {
        self.intentional_stop.store(true, Ordering::Release);
        *self
            .in_force_frames_id
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = None;
        drop(self.stdin);
        if tokio::time::timeout(Duration::from_secs(1), self.child.wait())
            .await
            .is_err()
        {
            let _ = self.child.kill().await;
            let _ = self.child.wait().await;
        }
        self.reader_task.abort();
        let _ = finish_stderr_drain(self.stderr_task).await;
    }
}

impl HelperFrameSource {
    /// Creates a helper frame source backed by an async resolver returning the verified `HelperApp`.
    pub fn new<F, Fut>(resolve_helper: F) -> Self
    where
        F: Fn() -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Option<HelperApp>> + Send + 'static,
    {
        Self {
            resolve_helper: Arc::new(move || Box::pin(resolve_helper())),
            session: Arc::new(tokio::sync::Mutex::new(None)),
            next_rpc_id: AtomicU64::new(1),
            next_session_id: AtomicU64::new(1),
            cancel_gen: Arc::new(AtomicU64::new(0)),
            cancel_notify: Arc::new(Notify::new()),
            supports_frames: cfg!(target_os = "macos"),
        }
    }

    #[cfg(all(test, unix))]
    pub(super) fn with_frames_supported(mut self, supported: bool) -> Self {
        self.supports_frames = supported;
        self
    }

    async fn ensure_started(
        &self,
        guard: &mut Option<RunningHelperFrames>,
        private_mode: bool,
        sink: mpsc::UnboundedSender<HelperFrameMessage>,
    ) -> Result<bool, String> {
        if let Some(running) = guard.as_mut() {
            if running.child.try_wait().ok().flatten().is_none() {
                *running.sink.lock().unwrap_or_else(PoisonError::into_inner) = Some(sink);
                return Ok(true);
            }
            if let Some(old) = guard.take() {
                old.reap_after_exit().await;
            }
        }

        let Some(app) = (self.resolve_helper)().await else {
            return Ok(false);
        };
        let mut command = helper_command(&app.executable);
        command.env(PRIVATE_MODE_ENV, if private_mode { "1" } else { "0" });
        // Only the spawn runs under the host's spawn lock (goat2_engine_api::spawn_guard).
        let mut child = goat2_engine_api::spawn_guard::spawn_locked(|| command.spawn())
            .map_err(|e| format!("helper spawn failed: {e}"))?;
        let group = child.id().map(ProcessGroup);
        let stderr_task = spawn_stderr_drain(child.stderr.take());
        let Some(stdin) = child.stdin.take() else {
            cleanup_failed_start(None, child, stderr_task).await;
            return Err("helper stdin unavailable".into());
        };
        let Some(stdout) = child.stdout.take() else {
            cleanup_failed_start(Some(stdin), child, stderr_task).await;
            return Err("helper stdout unavailable".into());
        };

        let mut reader = BufReader::new(stdout);
        let mut line_buf = Vec::with_capacity(4096);
        let hello_ok = match tokio::time::timeout(
            HELPER_RPC_TIMEOUT,
            read_bounded_line(&mut reader, &mut line_buf, MAX_HELPER_LINE_BYTES),
        )
        .await
        {
            Ok(Ok(Some(fits))) => fits,
            Ok(Ok(None)) | Ok(Err(_)) => {
                cleanup_failed_start(Some(stdin), child, stderr_task).await;
                return Err("helper exited before hello".into());
            }
            Err(_) => {
                cleanup_failed_start(Some(stdin), child, stderr_task).await;
                return Err("helper hello timed out".into());
            }
        };
        if !hello_ok {
            cleanup_failed_start(Some(stdin), child, stderr_task).await;
            return Err("helper hello exceeded limit".into());
        }
        let Ok(hello) = serde_json::from_slice::<Value>(&line_buf) else {
            cleanup_failed_start(Some(stdin), child, stderr_task).await;
            return Err("invalid helper hello JSON".into());
        };
        if hello.get("type").and_then(Value::as_str) != Some("hello")
            || hello.get("protocol").and_then(Value::as_u64) != Some(HELPER_PROTOCOL_VERSION)
            || hello.get("bundleId").and_then(Value::as_str) != Some(app.bundle_id.as_str())
        {
            cleanup_failed_start(Some(stdin), child, stderr_task).await;
            return Err("unexpected helper greeting".into());
        }
        // Require `frames` and GOAT 2's helper features (`framesPrivacy` alongside `frames`,
        // `overlayAck`, ...): older helpers (e.g. the pinned v1 shared helper) advertise `frames`
        // without live title privacy checks, `privateMode` RPC support, or case-insensitive bundle
        // checks and must never receive capture targets; an older generation is refused here as
        // at driver start (owner 2026-12-05).
        let features = crate::cua::helper::hello_features(&hello);
        let missing = crate::cua::helper::missing_goat2_helper_features(&features);
        if !missing.is_empty() {
            tracing::warn!(
                target: "goat2_host::cua::live_frames",
                "live frames refused: the helper is older than GOAT 2 needs (missing: {})",
                missing.join(", ")
            );
        }
        let can_frame = missing.is_empty() && features.iter().any(|f| f == "frames");

        if !can_frame {
            // An older helper generation without `frames`: close cleanly without sending an
            // unsupported RPC (v1 `frameFollower.ts:91-94`).
            drop(stdin);
            if tokio::time::timeout(Duration::from_secs(1), child.wait())
                .await
                .is_err()
            {
                let _ = child.kill().await;
                let _ = child.wait().await;
            }
            let _ = finish_stderr_drain(stderr_task).await;
            return Ok(false);
        }

        let session_id = self.next_session_id.fetch_add(1, Ordering::Relaxed);
        let pending: Arc<Mutex<HashMap<String, oneshot::Sender<RpcReply>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let sink_slot: Arc<Mutex<Option<mpsc::UnboundedSender<HelperFrameMessage>>>> =
            Arc::new(Mutex::new(Some(sink)));
        let in_force_frames_id: Arc<Mutex<Option<u64>>> = Arc::new(Mutex::new(None));
        let intentional_stop = Arc::new(AtomicBool::new(false));

        let reader_pending = pending.clone();
        let reader_sink = sink_slot.clone();
        let reader_in_force = in_force_frames_id.clone();
        let reader_stop = intentional_stop.clone();
        let reader_session = self.session.clone();
        let reader_task = tokio::spawn(async move {
            while let Ok(Some(fits)) =
                read_bounded_line(&mut reader, &mut line_buf, MAX_HELPER_LINE_BYTES).await
            {
                if !fits {
                    continue;
                }
                let Ok(value) = serde_json::from_slice::<Value>(&line_buf) else {
                    continue;
                };
                if let Some(id) = value.get("id").and_then(Value::as_str) {
                    if let Some(tx) = reader_pending
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .remove(id)
                    {
                        if let Some(err) = value.get("error") {
                            let msg = err
                                .get("message")
                                .and_then(Value::as_str)
                                .unwrap_or("helper error")
                                .to_owned();
                            let _ = tx.send(RpcReply::HelperError(msg));
                        } else {
                            let _ = tx.send(RpcReply::Ok);
                        }
                    }
                    continue;
                }
                let Some(event) = parse_helper_frame_event(&value) else {
                    continue;
                };
                // Immediately drop frames from superseded or stopped requests
                // (v1 `frameFollower.ts:62-63, 113-114`).
                if *reader_in_force
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    != Some(event.frames_id())
                {
                    continue;
                }
                if let Some(tx) = reader_sink
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .as_ref()
                {
                    let _ = tx.send(event);
                }
            }
            for (_, tx) in reader_pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .drain()
            {
                let _ = tx.send(RpcReply::Closed);
            }
            if !reader_stop.load(Ordering::Acquire) {
                let exited_frames_id = reader_in_force
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .take();
                if let Some(frames_id) = exited_frames_id
                    && let Some(tx) = reader_sink
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .as_ref()
                {
                    let _ = tx.send(HelperFrameMessage::SourceExited { frames_id });
                }
                tokio::spawn(async move {
                    let dead = {
                        let mut guard = reader_session.lock().await;
                        if guard.as_ref().is_some_and(|r| r.session_id == session_id) {
                            guard.take()
                        } else {
                            None
                        }
                    };
                    if let Some(dead) = dead {
                        dead.reap_after_exit().await;
                    }
                });
            }
        });

        *guard = Some(RunningHelperFrames {
            supports_owner_view: features.iter().any(|f| f == "framesOwnerView"),
            session_id,
            stdin,
            child,
            _group: group,
            pending,
            sink: sink_slot,
            in_force_frames_id,
            intentional_stop,
            reader_task,
            stderr_task,
        });
        Ok(true)
    }
}

/// Parses one unsolicited stdout event line from `Frames.swift` (`frame` or `frameUnavailable`).
pub fn parse_helper_frame_event(value: &Value) -> Option<HelperFrameMessage> {
    let kind = value.get("type").and_then(Value::as_str)?;
    let frames_id = value.get("framesId").and_then(Value::as_u64)?;
    let key = value.get("key").and_then(Value::as_str)?.to_owned();
    if key.is_empty() {
        return None;
    }
    match kind {
        "frame" => {
            let width = u32::try_from(value.get("width").and_then(Value::as_u64)?).ok()?;
            let height = u32::try_from(value.get("height").and_then(Value::as_u64)?).ok()?;
            let data = value.get("data").and_then(Value::as_str)?.to_owned();
            let captured_at = value.get("capturedAt").and_then(Value::as_u64);
            Some(HelperFrameMessage::Frame {
                frames_id,
                key,
                width,
                height,
                data,
                captured_at,
            })
        }
        "frameUnavailable" => {
            let reason = parse_no_picture_reason(value.get("reason").and_then(Value::as_str)?);
            Some(HelperFrameMessage::Unavailable {
                frames_id,
                key,
                reason,
            })
        }
        _ => None,
    }
}

async fn wait_cancelled(generation: &AtomicU64, notify: &Notify, expected: u64) {
    loop {
        let notified = notify.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if generation.load(Ordering::Acquire) != expected {
            return;
        }
        notified.await;
    }
}

#[async_trait]
impl FrameCaptureSource for HelperFrameSource {
    fn supports_frames(&self) -> bool {
        self.supports_frames
    }

    fn cancel_pending(&self) {
        self.cancel_gen.fetch_add(1, Ordering::AcqRel);
        self.cancel_notify.notify_waiters();
    }

    async fn set_targets(
        &self,
        frames_id: u64,
        targets: Vec<CaptureTarget>,
        private_mode: bool,
        sink: mpsc::UnboundedSender<HelperFrameMessage>,
    ) -> Result<(), String> {
        let my_cancel_gen = self.cancel_gen.load(Ordering::Acquire);
        let mut guard = self.session.lock().await;
        if targets.is_empty() {
            if let Some(running) = guard.take() {
                running.shutdown(frames_id).await;
            }
            return Ok(());
        }
        // Supersede any prior request immediately so its in-flight frames drop before the new write.
        if let Some(running) = guard.as_ref() {
            *running
                .in_force_frames_id
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = None;
        }
        let can_frame = self
            .ensure_started(&mut guard, private_mode, sink.clone())
            .await?;
        if !can_frame {
            for target in &targets {
                let _ = sink.send(HelperFrameMessage::Unavailable {
                    frames_id,
                    key: target.key.clone(),
                    reason: PreviewFrameNoPicture::Unsupported,
                });
            }
            return Ok(());
        }
        let (write_result, rpc_id, ack_rx, in_force, pending) = {
            let running = guard
                .as_mut()
                .ok_or_else(|| "helper frames session missing".to_owned())?;
            let in_force = running.in_force_frames_id.clone();
            let pending = running.pending.clone();
            *in_force.lock().unwrap_or_else(PoisonError::into_inner) = Some(frames_id);
            let rpc_id = format!("f-{}", self.next_rpc_id.fetch_add(1, Ordering::Relaxed));
            let (ack_tx, ack_rx) = oneshot::channel();
            pending
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(rpc_id.clone(), ack_tx);
            let req = json!({
                "id": rpc_id,
                "method": "frames",
                "params": {
                    "framesId": frames_id,
                    // Older GOAT 2 helpers ignore ownerView. Keep their title check as well
                    // as their existing secure-input/blocked-app refusals until upgraded.
                    "ownerView": true,
                    "privateMode": !running.supports_owner_view,
                    "targets": targets,
                }
            });
            let payload = format!("{req}\n");
            let write_fut = async {
                running
                    .stdin
                    .write_all(payload.as_bytes())
                    .await
                    .map_err(|e| format!("helper stdin write failed: {e}"))?;
                running
                    .stdin
                    .flush()
                    .await
                    .map_err(|e| format!("helper stdin flush failed: {e}"))
            };
            let write_result = tokio::select! {
                biased;
                _ = wait_cancelled(&self.cancel_gen, &self.cancel_notify, my_cancel_gen) => {
                    Err("helper frames write superseded".to_owned())
                }
                res = tokio::time::timeout(HELPER_RPC_TIMEOUT, write_fut) => {
                    match res {
                        Ok(inner) => inner,
                        Err(_) => Err("helper stdin write timed out".to_owned()),
                    }
                }
            };
            (write_result, rpc_id, ack_rx, in_force, pending)
        };
        if let Err(err) = write_result {
            if let Some(old) = guard.take() {
                old.reap_after_exit().await;
            }
            return Err(err);
        }
        tokio::select! {
            biased;
            _ = wait_cancelled(&self.cancel_gen, &self.cancel_notify, my_cancel_gen) => {
                // Request superseded while waiting for helper ack: drop pending waiter and clear
                // in_force immediately without tearing down the clean pipe so the replacement or
                // stop request runs without waiting for HELPER_RPC_TIMEOUT.
                pending.lock().unwrap_or_else(PoisonError::into_inner).remove(&rpc_id);
                *in_force.lock().unwrap_or_else(PoisonError::into_inner) = None;
                Err("helper frames request superseded".into())
            }
            res = tokio::time::timeout(HELPER_RPC_TIMEOUT, ack_rx) => {
                match res {
                    Ok(Ok(RpcReply::Ok)) => Ok(()),
                    Ok(Ok(RpcReply::HelperError(err))) => {
                        *in_force.lock().unwrap_or_else(PoisonError::into_inner) = None;
                        Err(err)
                    }
                    Ok(Ok(RpcReply::Closed)) => {
                        if let Some(old) = guard.take() {
                            old.reap_after_exit().await;
                        }
                        Err("helper stdout closed".into())
                    }
                    Ok(Err(_)) | Err(_) => {
                        if let Some(old) = guard.take() {
                            old.shutdown(0).await;
                        }
                        Err("helper frames request did not finish".into())
                    }
                }
            }
        }
    }

    async fn stop(&self) {
        let mut guard = self.session.lock().await;
        if let Some(running) = guard.take() {
            running.shutdown(0).await;
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn helper_source_requests_owner_view_only_for_live_frames() {
        let dir = tempfile::tempdir().expect("tempdir");
        let ready_file = dir.path().join("ready");
        let env_file = dir.path().join("private_mode_env");
        let log_file = dir.path().join("requests.jsonl");
        let script = dir.path().join("fake-helper.sh");
        let body = format!(
            r#"#!/bin/sh
printf '%s' "$GOAT2_CUA_PRIVATE_MODE" > "{env_file}"
printf '%s\n' '{{"type":"hello","protocol":1,"pid":'"$$"',"bundleId":"si.goat.goat2.dev.computer-use","features":["watch","frames","framesPrivacy","framesOwnerView","captureCheck","sessions","overlayAck"]}}'
touch "{ready}"
while IFS= read -r line; do
  printf '%s\n' "$line" >> "{log}"
  id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
  fid=$(printf '%s' "$line" | sed -n 's/.*"framesId":\([0-9]*\).*/\1/p')
  printf '{{"id":"%s","result":{{"framesId":%s}}}}\n' "$id" "$fid"
done
"#,
            env_file = env_file.display(),
            ready = ready_file.display(),
            log = log_file.display(),
        );
        super::super::super::test_script::write_fake_executable(&script, body);

        let app = HelperApp {
            app: dir.path().to_path_buf(),
            executable: script,
            bundle_id: "si.goat.goat2.dev.computer-use".into(),
            source: super::super::super::helper::HelperSource::Bundled,
        };
        let source = HelperFrameSource::new(move || {
            let app = app.clone();
            async move { Some(app) }
        })
        .with_frames_supported(true);

        let (sink_tx, _sink_rx) = mpsc::unbounded_channel();
        let target = CaptureTarget {
            key: "t1\0com.apple.Notes\0Notes".into(),
            pid: 500,
            window_id: 77,
            apps: Some(vec!["com.apple.Notes".into()]),
            max_width: 480,
            interval_ms: 500,
        };

        // Start with private_mode=false -> helper env must receive explicit "0" and RPC "privateMode":false.
        source
            .set_targets(1, vec![target.clone()], false, sink_tx.clone())
            .await
            .expect("set_targets false");
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while !ready_file.exists() {
            assert!(
                tokio::time::Instant::now() < deadline,
                "timed out waiting for fake helper ready"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // The agent private-mode setting cannot change an owner-view request.
        source
            .set_targets(2, vec![target], true, sink_tx)
            .await
            .expect("set_targets true");
        source.stop().await;

        let env_val = std::fs::read_to_string(&env_file).expect("read env");
        assert_eq!(
            env_val, "0",
            "helper must receive explicit GOAT2_CUA_PRIVATE_MODE=0 when disabled"
        );
        let logged = std::fs::read_to_string(&log_file).expect("read log");
        for id in [1, 2] {
            let req = logged
                .lines()
                .map(|line| serde_json::from_str::<Value>(line).unwrap())
                .find(|v| v["params"]["framesId"] == id)
                .expect("frames request");
            assert_eq!(req["method"], "frames");
            assert_eq!(req["params"]["ownerView"], true);
            assert_eq!(req["params"]["privateMode"], false);
        }
    }
}
