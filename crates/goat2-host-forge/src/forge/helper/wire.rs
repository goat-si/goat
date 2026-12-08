//! Writer and reader tasks for the JSONL pipe, plus quota, refusal and snapshot bookkeeping
//! carried by helper reports.

use super::*;

pub(super) async fn writer_task<W: AsyncWrite + Unpin>(
    generation: Arc<Generation>,
    mut stdin: W,
    mut receiver: mpsc::Receiver<Frame>,
) {
    let mut stop = generation.stop.subscribe();
    loop {
        if *stop.borrow() {
            break;
        }
        let frame = tokio::select! {
            _ = stop.changed() => break,
            frame = receiver.recv() => match frame { Some(frame) => frame, None => break },
        };
        if let Some(fence) = &frame.fence {
            // Poll the first OS write while the credential record lock is held. If the pipe is
            // not writable, release it and check the fence again on the next poll. Once a byte
            // is written the operation is in flight and completion is fenced by ForgeService.
            let first = tokio::select! {
                _ = stop.changed() => break,
                result = tokio::time::timeout_at(frame.deadline, std::future::poll_fn(|cx| {
                    match fence.run(|| {
                        let mut pending = generation.pending.lock().expect("forge pending poisoned");
                        let Some(call) = pending.calls.get_mut(&frame.id) else {
                            return std::task::Poll::Ready(Err(ForgeError::Cancelled));
                        };
                        match std::pin::Pin::new(&mut stdin).poll_write(cx, &frame.bytes) {
                            std::task::Poll::Ready(Ok(0)) | std::task::Poll::Ready(Err(_)) => std::task::Poll::Ready(Err(ForgeError::Transport)),
                            std::task::Poll::Ready(Ok(count)) => {
                                call.dispatched = true;
                                std::task::Poll::Ready(Ok(count))
                            }
                            std::task::Poll::Pending => std::task::Poll::Pending,
                        }
                    }) {
                        Ok(result) => result,
                        Err(error) => std::task::Poll::Ready(Err(error)),
                    }
                })) => result.unwrap_or(Err(ForgeError::Timeout)),
            };
            match first {
                Ok(count) => {
                    let rest = tokio::select! {
                        _ = stop.changed() => break,
                        result = tokio::time::timeout_at(frame.deadline, stdin.write_all(&frame.bytes[count..])) => result,
                    };
                    if !matches!(rest, Ok(Ok(()))) {
                        generation.retire(ForgeError::Transport);
                        break;
                    }
                }
                Err(ForgeError::Transport) => {
                    generation.retire(ForgeError::Transport);
                    break;
                }
                Err(error) => {
                    let call = generation
                        .pending
                        .lock()
                        .expect("forge pending poisoned")
                        .calls
                        .remove(&frame.id);
                    if let Some(call) = call {
                        let _ = call.answer.send(Err(error));
                    }
                }
            }
            continue;
        }
        if frame.cancellation {
            let mut pending = generation.pending.lock().expect("forge pending poisoned");
            let Some(late) = pending.late.get_mut(&frame.id) else {
                continue;
            };
            if tokio::time::Instant::now() >= frame.deadline {
                drop(pending);
                generation.retire(ForgeError::Transport);
                break;
            }
            late.dispatched = true;
        } else {
            let mut pending = generation.pending.lock().expect("forge pending poisoned");
            let Some(call) = pending.calls.get_mut(&frame.id) else {
                continue;
            };
            if tokio::time::Instant::now() >= frame.deadline {
                let call = pending.calls.remove(&frame.id).expect("call just found");
                drop(pending);
                let _ = call.answer.send(Err(ForgeError::Timeout));
                continue;
            }
            call.dispatched = true;
        }
        let result = tokio::select! {
            _ = stop.changed() => break,
            result = tokio::time::timeout_at(frame.deadline, stdin.write_all(&frame.bytes)) => result,
        };
        if !matches!(result, Ok(Ok(()))) {
            generation.retire(ForgeError::Transport);
            break;
        }
    }
}

pub(super) async fn late_cleanup(generation: Arc<Generation>) {
    let mut stop = generation.stop.subscribe();
    let period = generation
        .timeout
        .min(Duration::from_secs(1))
        .max(Duration::from_millis(10));
    loop {
        if *stop.borrow() {
            return;
        }
        tokio::select! {
            _ = stop.changed() => return,
            _ = tokio::time::sleep(period) => {
                let failed = {
                    let mut pending = generation.pending.lock().expect("forge pending poisoned");
                    let now = tokio::time::Instant::now();
                    let failed = pending.late.values().any(|entry| !entry.dispatched && entry.expires <= now);
                    pending.late.retain(|_, entry| entry.expires > now);
                    failed
                };
                if failed { generation.retire(ForgeError::Transport); return; }
            }
        }
    }
}

pub(super) async fn reader_task<R: AsyncRead + Unpin>(generation: Arc<Generation>, mut stdout: R) {
    let mut frame = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut oversized = false;
    loop {
        let count = match stdout.read(&mut chunk).await {
            Ok(n) => n,
            Err(_) => {
                generation.retire(ForgeError::Transport);
                return;
            }
        };
        if count == 0 {
            if !frame.is_empty() && !receive_drained_frame(&generation, &frame) {
                generation.retire(ForgeError::Transport);
            }
            generation.retire(ForgeError::Transport);
            return;
        }
        for &byte in &chunk[..count] {
            if byte == b'\n' {
                if oversized {
                    oversized = false;
                    frame.clear();
                    continue;
                }
                if frame.last() == Some(&b'\r') {
                    frame.pop();
                }
                if !receive_drained_frame(&generation, &frame) {
                    generation.retire(ForgeError::Transport);
                }
                frame.clear();
            } else if !oversized {
                frame.push(byte);
                if frame.len() > FRAME_MAX {
                    generation.retire(ForgeError::Transport);
                    frame.clear();
                    oversized = true;
                }
            }
        }
    }
}

fn receive_drained_frame(generation: &Generation, bytes: &[u8]) -> bool {
    if generation.retired.load(Ordering::SeqCst)
        && let Ok(value) = serde_json::from_slice::<Value>(bytes)
        && value.is_object()
    {
        return true;
    }
    receive_frame(generation, bytes)
}

#[cfg(any(target_os = "macos", target_os = "ios"))]
pub(super) unsafe fn errno_location() -> *mut libc::c_int {
    unsafe { libc::__error() }
}

#[cfg(all(unix, not(any(target_os = "macos", target_os = "ios"))))]
pub(super) unsafe fn errno_location() -> *mut libc::c_int {
    unsafe { libc::__errno_location() }
}

/// The helper's value-free quota report: at most one entry per GitHub bucket, plain numbers only.
pub(super) fn parse_quota(value: &Value) -> Option<Vec<QuotaBucket>> {
    let items = value.as_array().filter(|items| items.len() <= 4)?;
    let mut buckets: Vec<QuotaBucket> = Vec::new();
    for item in items {
        let item = item.as_object().filter(|item| item.len() == 5)?;
        let resource = item
            .get("resource")
            .and_then(Value::as_str)
            .filter(|resource| {
                matches!(*resource, "core" | "graphql" | "search" | "code_search")
            })?;
        if buckets.iter().any(|bucket| bucket.resource == resource) {
            return None;
        }
        let number = |key: &str| {
            item.get(key)
                .and_then(Value::as_u64)
                .filter(|n| *n <= MAX_ID)
        };
        buckets.push(QuotaBucket {
            resource: resource.to_owned(),
            limit: number("limit")?,
            remaining: number("remaining")?,
            reset_at_ms: number("resetAtMs")?,
            restored: item.get("restored").and_then(Value::as_bool)?,
        });
    }
    Some(buckets)
}

pub(super) fn record_refusals(
    generation: &Generation,
    identity: &CredentialIdentity,
    report: &Value,
) -> bool {
    let Some(items) = report.as_array().filter(|items| items.len() <= 32) else {
        return false;
    };
    let mut parsed = Vec::<Refusal>::new();
    for item in items {
        let Ok(event) = serde_json::from_value::<Refusal>(item.clone()) else {
            return false;
        };
        if event.sequence == 0
            || event.sequence > MAX_ID
            || event.until == 0
            || event.until > MAX_ID
            || event.status > 599
            || event.attempt == 0
            || event.attempt > 64
            || event.operation.is_empty()
            || event.operation.len() > 64
            || !event.operation.bytes().enumerate().all(|(i, c)| {
                c.is_ascii_alphabetic() || (i > 0 && (c.is_ascii_digit() || c == b'_' || c == b'.'))
            })
            || !matches!(
                event.resource.as_str(),
                "core" | "graphql" | "search" | "code_search" | "unknown"
            )
            || !matches!(event.kind.as_str(), "primary" | "secondary")
            || parsed
                .last()
                .is_some_and(|previous| previous.sequence >= event.sequence)
        {
            return false;
        }
        parsed.push(event);
    }
    if !parsed.is_empty() {
        let Some(owner) = generation.owner.upgrade() else {
            return false;
        };
        let mut sequences = generation
            .refusal_sequences
            .lock()
            .expect("forge refusal sequences poisoned");
        if sequences.len() >= 64 && !sequences.contains_key(identity) {
            sequences.clear();
        }
        let last = sequences.get(identity).copied().unwrap_or(0);
        let mut stored = owner.refusals.lock().expect("forge refusals poisoned");
        if stored.len() >= 64 && !stored.contains_key(identity) {
            stored.clear();
        }
        let events = stored.entry(identity.clone()).or_default();
        for event in parsed.iter().filter(|event| event.sequence > last) {
            tracing::warn!(operation = %event.operation, status = event.status, resource = %event.resource, has_retry_after = event.has_retry_after, has_reset = event.has_reset, kind = %event.kind, attempt = event.attempt, until = event.until, "GitHub rate limit refusal");
            events.push(event.clone());
        }
        if events.len() > 32 {
            events.drain(..events.len() - 32);
        }
        if let Some(event) = parsed.last() {
            sequences.insert(identity.clone(), last.max(event.sequence));
        }
    }
    true
}

/// Validate the generation-local revision. Legacy replies are accepted only until this
/// credential has sent a versioned snapshot in the current helper generation.
pub(super) fn snapshot_order(
    generation: &Generation,
    identity: &CredentialIdentity,
    object: &serde_json::Map<String, Value>,
) -> Option<(bool, Option<u64>)> {
    let revision = match object.get("snapshotRevision") {
        None => None,
        Some(value) => Some(
            value
                .as_u64()
                .filter(|value| *value > 0 && *value <= MAX_ID)?,
        ),
    };
    let revisions = generation
        .snapshot_revisions
        .lock()
        .expect("forge snapshot revisions poisoned");
    let previous = revisions.get(identity).copied();
    Some((
        revision.map_or(previous.is_none(), |value| {
            previous.is_none_or(|last| value > last)
        }),
        revision,
    ))
}
pub(super) fn commit_snapshot_revision(
    generation: &Generation,
    identity: &CredentialIdentity,
    revision: Option<u64>,
    pending: &PendingState,
) -> bool {
    if let Some(revision) = revision {
        let mut revisions = generation
            .snapshot_revisions
            .lock()
            .expect("forge snapshot revisions poisoned");
        if revisions.len() >= MAX_PENDING + MAX_LATE && !revisions.contains_key(identity) {
            // Retain every credential with an outstanding normal or late reply.
            revisions.retain(|key, _| {
                pending
                    .calls
                    .values()
                    .any(|call| call.identity.as_ref() == Some(key))
                    || pending
                        .late
                        .values()
                        .any(|late| late.identity.as_ref() == Some(key))
            });
        }
        if revisions.len() >= MAX_PENDING + MAX_LATE && !revisions.contains_key(identity) {
            return false;
        }
        revisions.insert(identity.clone(), revision);
    }
    true
}
