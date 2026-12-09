//! Writer, reader and child supervision tasks for one helper generation.

use super::*;

pub(super) async fn writer_task<W: AsyncWrite + Unpin>(
    generation: Arc<Generation>,
    mut stdin: W,
    mut receiver: mpsc::Receiver<OutboundFrame>,
    mut cancel_rx: mpsc::UnboundedReceiver<CancelNotice>,
) {
    enum NextWrite {
        Cancel(CancelNotice),
        Frame(OutboundFrame),
    }

    let mut stop = generation.stop.subscribe();
    loop {
        if *stop.borrow() {
            break;
        }
        let next = tokio::select! {
            biased;
            _ = stop.changed() => break,
            Some(cancel) = cancel_rx.recv() => NextWrite::Cancel(cancel),
            frame = receiver.recv() => match frame {
                Some(frame) => NextWrite::Frame(frame),
                None => break,
            },
        };
        match next {
            NextWrite::Cancel(cancel) => {
                let Ok(bytes) = encode_cancel(&cancel) else {
                    continue;
                };
                let write_result = tokio::select! {
                    _ = stop.changed() => break,
                    res = tokio::time::timeout(SHUTDOWN_TIMEOUT, async {
                        stdin.write_all(&bytes).await?;
                        stdin.flush().await
                    }) => res,
                };
                if !matches!(write_result, Ok(Ok(()))) {
                    generation.retire();
                    break;
                }
            }
            NextWrite::Frame(frame) => {
                let bytes = {
                    let mut pending = generation.pending.lock().unwrap_or_else(|e| e.into_inner());
                    let Some(call) = pending.get(&frame.wire_id) else {
                        continue;
                    };
                    let now = Instant::now();
                    if now >= call.deadline {
                        if let Some(call) = pending.remove(&frame.wire_id) {
                            let _ = call.answer.send(PendingReply::NotSent);
                        }
                        continue;
                    }
                    let Ok(encoded) =
                        encode_outbound(frame.wire_id, &frame.payload, now, call.deadline)
                    else {
                        if let Some(call) = pending.remove(&frame.wire_id) {
                            let _ = call.answer.send(PendingReply::NotSent);
                        }
                        continue;
                    };
                    if let Some(call) = pending.get_mut(&frame.wire_id) {
                        call.written = true;
                    }
                    encoded
                };
                let write_result = tokio::select! {
                    _ = stop.changed() => break,
                    res = tokio::time::timeout_at(frame.deadline, async {
                        stdin.write_all(&bytes).await?;
                        stdin.flush().await
                    }) => res,
                };
                if !matches!(write_result, Ok(Ok(()))) {
                    generation.retire();
                    break;
                }
            }
        }
    }
}

pub(super) async fn reader_task<R: AsyncRead + Unpin>(generation: Arc<Generation>, mut stdout: R) {
    let mut line = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        let count = match stdout.read(&mut chunk).await {
            Ok(n) => n,
            Err(_) => {
                generation.retire();
                return;
            }
        };
        if count == 0 {
            if !line.is_empty() && !receive_frame(&generation, &line) {
                generation.retire();
            }
            generation.retire();
            return;
        }
        for &byte in &chunk[..count] {
            if byte == b'\n' {
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                if !line.is_empty() && !receive_frame(&generation, &line) {
                    generation.retire();
                    return;
                }
                line.clear();
            } else {
                line.push(byte);
                if line.len() > FRAME_MAX_BYTES {
                    generation.retire();
                    return;
                }
            }
        }
    }
}

pub(super) fn receive_frame(generation: &Generation, bytes: &[u8]) -> bool {
    let Ok(value) = serde_json::from_slice::<Value>(bytes) else {
        return false;
    };
    let Some(object) = value.as_object() else {
        return false;
    };
    if object.get("t").and_then(Value::as_str) == Some("tabFavicon") {
        if let (Some(tab_id), Some(origin), Some(data_url)) = (
            object.get("tabId").and_then(Value::as_str),
            object.get("origin").and_then(Value::as_str),
            object.get("dataUrl").and_then(Value::as_str),
        ) && !tab_id.is_empty()
            && tab_id.len() <= 256
            && data_url.len() <= goat2_contracts::screen_relay::MAX_SURFACE_FAVICON_DATA_URL_LEN
            && let Some(owner) = generation.owner.upgrade()
        {
            BrowserHelperClient::record_tab_favicon_inner(&owner, tab_id, origin, data_url);
        }
        return true;
    }
    let Some(wire_id) = object
        .get("id")
        .and_then(Value::as_u64)
        .filter(|id| *id >= 1 && *id <= MAX_WIRE_ID)
    else {
        return false;
    };
    let reply = match (object.get("result"), object.get("error")) {
        (Some(result), None) => Ok(result.clone()),
        (None, Some(error)) if error.is_object() => {
            if error.get("code").and_then(Value::as_str) == Some("browser_not_installed") {
                Err(RpcError::BrowserNotInstalled)
            } else {
                Err(RpcError::Remote)
            }
        }
        _ => return false,
    };
    let issued_limit = generation.next_wire_id.load(Ordering::Relaxed);
    let sender = {
        let mut pending = generation.pending.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(call) = pending.get(&wire_id) {
            if !call.written {
                return false;
            }
            pending.remove(&wire_id).map(|c| c.answer)
        } else if wire_id < issued_limit {
            // Late reply for a request whose caller already timed out or dropped.
            None
        } else {
            // Unsolicited id that this generation never issued.
            return false;
        }
    };
    if let Some(answer) = sender {
        let _ = answer.send(PendingReply::Rpc(reply));
    }
    true
}

#[cfg(unix)]
pub(super) fn child_exited_unreaped(pid: u32) -> std::io::Result<bool> {
    // SAFETY: zero is a valid initial value for siginfo_t; waitid fills it for our child.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    loop {
        // SAFETY: the PID is our direct child and info points to valid writable storage.
        let result = unsafe {
            libc::waitid(
                libc::P_PID,
                pid as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if result == 0 {
            break;
        }
        let error = std::io::Error::last_os_error();
        if error.kind() != std::io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
    // SAFETY: waitid initialized info; zero si_pid means no waitable exit yet.
    Ok(unsafe { info.si_pid() } != 0)
}

#[cfg(unix)]
pub(super) async fn signal_group_and_reap(child: &mut Child, pid: u32) {
    // Signal the process group while the unreaped leader still pins the numeric PGID.
    if child_exited_unreaped(pid).is_ok() {
        // SAFETY: our direct child is the leader of this helper's process group.
        unsafe {
            libc::kill(-(pid as i32), libc::SIGKILL);
        }
    }
    let _ = child.wait().await;
}

pub(super) async fn child_task(
    generation: Arc<Generation>,
    mut child: Child,
    tree: goat2_engine_api::spawn_guard::ProcessTree,
) {
    let pid = child.id();
    let mut stop = generation.stop.subscribe();
    #[cfg(unix)]
    if let Some(pid) = pid {
        while !*stop.borrow() {
            match child_exited_unreaped(pid) {
                Ok(true) | Err(_) => {
                    generation.retire();
                    break;
                }
                Ok(false) => {}
            }
            tokio::select! {
                _ = stop.changed() => {}
                _ = tokio::time::sleep(Duration::from_millis(20)) => {}
            }
        }
    }
    #[cfg(not(unix))]
    if !*stop.borrow() {
        tokio::select! {
            _ = stop.changed() => {}
            _ = child.wait() => {
                generation.retire();
            }
        }
    }

    let mut status = generation.status.subscribe();
    loop {
        if matches!(*status.borrow_and_update(), GenStatus::Dead) {
            break;
        }
        if status.changed().await.is_err() {
            return;
        }
    }

    #[cfg(unix)]
    if let Some(pid) = pid {
        if generation.closing.load(Ordering::SeqCst) {
            let grace_until = Instant::now() + GRACEFUL_EXIT_WAIT;
            while Instant::now() < grace_until {
                if matches!(child_exited_unreaped(pid), Ok(true) | Err(_)) {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        }
        signal_group_and_reap(&mut child, pid).await;
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        // The whole tree, not only the helper: its browsers are in the same job.
        tree.kill(&mut child);
        let _ = child.wait().await;
    }
    // Unix ended the group above; closing the tree (a no-op there) keeps one ending for both.
    tree.close();

    let mut reader_done = generation.reader_done.subscribe();
    let _ = tokio::time::timeout(SHUTDOWN_TIMEOUT, async {
        while !*reader_done.borrow_and_update() {
            if reader_done.changed().await.is_err() {
                break;
            }
        }
    })
    .await;

    if let Some(owner) = generation.owner.upgrade() {
        let mut machine = owner.machine.lock().unwrap_or_else(|e| e.into_inner());
        if matches!(&*machine, Machine::Stopping(g) if Arc::ptr_eq(g, &generation)) {
            *machine = Machine::Stopped;
            owner.notify();
        }
    }
}
