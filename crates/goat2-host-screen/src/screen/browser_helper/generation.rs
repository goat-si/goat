//! Per-generation call bookkeeping and JSONL frame encoding.

use super::*;

impl Generation {
    pub(super) fn next_wire_id(&self) -> Option<u64> {
        self.next_wire_id
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| {
                (id <= MAX_WIRE_ID).then_some(id + 1)
            })
            .ok()
    }

    pub(super) async fn call_payload(
        self: &Arc<Self>,
        payload: OutboundPayload,
        deadline: Instant,
        is_shutdown: bool,
    ) -> CallOutcome {
        if Instant::now() >= deadline {
            return CallOutcome::NotSent;
        }
        let Some(wire_id) = self.next_wire_id() else {
            return CallOutcome::NotSent;
        };
        let request_id = match &payload {
            OutboundPayload::TabRequest { request_id, .. } => Some(request_id.clone()),
            OutboundPayload::Raw { .. } => None,
        };
        let mut rx = {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            if self.retired.load(Ordering::SeqCst)
                || (!is_shutdown && self.closing.load(Ordering::SeqCst))
            {
                return CallOutcome::NotSent;
            }
            if is_shutdown {
                if pending.values().any(|c| c.is_shutdown) {
                    return CallOutcome::NotSent;
                }
            } else if pending.values().filter(|c| !c.is_shutdown).count() >= MAX_PENDING {
                return CallOutcome::NotSent;
            }
            let (tx, rx) = oneshot::channel();
            pending.insert(
                wire_id,
                PendingCall {
                    answer: tx,
                    deadline,
                    written: false,
                    is_shutdown,
                    request_id,
                },
            );
            rx
        };
        let guard = PendingGuard {
            generation: self,
            wire_id,
        };
        let frame = OutboundFrame {
            wire_id,
            deadline,
            payload,
        };
        let enqueue = tokio::time::timeout_at(deadline, self.writer.send(frame)).await;
        if !matches!(enqueue, Ok(Ok(()))) {
            return match guard.take_with_cancel(true) {
                Some(false) => CallOutcome::NotSent,
                Some(true) => CallOutcome::NoAnswer,
                None => match rx.try_recv() {
                    Ok(PendingReply::NotSent) => CallOutcome::NotSent,
                    Ok(PendingReply::Rpc(Ok(v))) => CallOutcome::Answered(v),
                    Ok(PendingReply::Rpc(Err(RpcError::BrowserNotInstalled))) => {
                        CallOutcome::BrowserNotInstalled
                    }
                    Ok(PendingReply::Rpc(Err(RpcError::Remote))) | Err(_) => CallOutcome::NoAnswer,
                },
            };
        }
        match tokio::time::timeout_at(deadline, &mut rx).await {
            Ok(Ok(PendingReply::NotSent)) => {
                let _ = guard.take_with_cancel(false);
                CallOutcome::NotSent
            }
            Ok(Ok(PendingReply::Rpc(Ok(value)))) => {
                let _ = guard.take_with_cancel(false);
                CallOutcome::Answered(value)
            }
            Ok(Ok(PendingReply::Rpc(Err(RpcError::BrowserNotInstalled)))) => {
                let _ = guard.take_with_cancel(false);
                CallOutcome::BrowserNotInstalled
            }
            Ok(Ok(PendingReply::Rpc(Err(RpcError::Remote)))) | Ok(Err(_)) => {
                let _ = guard.take_with_cancel(false);
                CallOutcome::NoAnswer
            }
            Err(_) => match guard.take_with_cancel(true) {
                Some(false) => CallOutcome::NotSent,
                Some(true) => CallOutcome::NoAnswer,
                None => match rx.try_recv() {
                    Ok(PendingReply::NotSent) => CallOutcome::NotSent,
                    Ok(PendingReply::Rpc(Ok(v))) => CallOutcome::Answered(v),
                    Ok(PendingReply::Rpc(Err(RpcError::BrowserNotInstalled))) => {
                        CallOutcome::BrowserNotInstalled
                    }
                    Ok(PendingReply::Rpc(Err(RpcError::Remote))) | Err(_) => CallOutcome::NoAnswer,
                },
            },
        }
    }

    pub(super) fn retire(&self) {
        if self.retired.swap(true, Ordering::SeqCst) {
            return;
        }
        // Publish Stopping before waking child_task so a fast exit never completes retirement
        // while this generation is still recorded as Starting or Ready.
        if let Some(owner) = self.owner.upgrade() {
            let mut machine = owner.machine.lock().unwrap_or_else(|e| e.into_inner());
            match &*machine {
                Machine::Starting(g) if std::ptr::eq(Arc::as_ptr(g), self) => {
                    if !self.closing.load(Ordering::SeqCst) && !owner.closed.load(Ordering::SeqCst)
                    {
                        owner.record_init_failure();
                    }
                    *machine = Machine::Stopping(g.clone());
                    owner.notify();
                }
                Machine::Ready(g) if std::ptr::eq(Arc::as_ptr(g), self) => {
                    *machine = Machine::Stopping(g.clone());
                    owner.notify();
                }
                _ => {}
            }
        }
        let calls = {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            std::mem::take(&mut *pending)
        };
        for (_, call) in calls {
            if !call.written {
                let _ = call.answer.send(PendingReply::NotSent);
            }
            // Calls already written have their oneshot sender dropped, signalling NoAnswer.
        }
        let _ = self.status.send_replace(GenStatus::Dead);
        let _ = self.stop.send_replace(true);
    }
}

pub(super) fn encode_outbound(
    wire_id: u64,
    payload: &OutboundPayload,
    now: Instant,
    deadline: Instant,
) -> Result<Vec<u8>, ()> {
    let frame = match payload {
        OutboundPayload::Raw { method, params } => {
            json!({
                "id": wire_id,
                "method": method,
                "params": params,
            })
        }
        OutboundPayload::TabRequest {
            request_id,
            thread_key,
            request,
            allowed_upload_roots,
            browser_policy,
        } => {
            let left = deadline.saturating_duration_since(now);
            let budget_ms = u32::try_from(left.as_millis()).unwrap_or(u32::MAX).max(1);
            let deadline_at_ms = SystemTime::now()
                .checked_add(left)
                .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |at| u64::try_from(at.as_millis()).unwrap_or(u64::MAX));
            let mut params = serde_json::Map::new();
            params.insert("requestId".to_owned(), json!(request_id));
            params.insert("threadKey".to_owned(), json!(thread_key));
            params.insert("budgetMs".to_owned(), json!(budget_ms));
            params.insert("deadlineAtMs".to_owned(), json!(deadline_at_ms));
            params.insert("request".to_owned(), json!(request));
            if !allowed_upload_roots.is_empty()
                || matches!(request.as_ref(), ScreenTabRequest::Upload { .. })
            {
                params.insert("allowedUploadRoots".to_owned(), json!(allowed_upload_roots));
            }
            params.insert("browserPolicy".to_owned(), json!(browser_policy));
            json!({
                "id": wire_id,
                "method": "tab_request",
                "params": Value::Object(params),
            })
        }
    };
    let mut bytes = serde_json::to_vec(&frame).map_err(|_| ())?;
    if bytes.len() >= FRAME_MAX_BYTES {
        return Err(());
    }
    bytes.push(b'\n');
    Ok(bytes)
}

pub(super) fn encode_cancel(cancel: &CancelNotice) -> Result<Vec<u8>, ()> {
    let mut params = serde_json::Map::new();
    params.insert("wireId".to_owned(), json!(cancel.wire_id));
    if let Some(request_id) = &cancel.request_id {
        params.insert("requestId".to_owned(), json!(request_id));
    }
    let frame = json!({
        "method": "cancel",
        "params": Value::Object(params),
    });
    let mut bytes = serde_json::to_vec(&frame).map_err(|_| ())?;
    if bytes.len() >= FRAME_MAX_BYTES {
        return Err(());
    }
    bytes.push(b'\n');
    Ok(bytes)
}
