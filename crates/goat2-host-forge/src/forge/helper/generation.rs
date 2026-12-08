//! One helper generation: call admission, cancellation, retirement and request encoding.

use super::*;

impl Generation {
    pub(super) async fn call(
        self: &Arc<Self>,
        method: &str,
        params: Value,
        deadline: tokio::time::Instant,
    ) -> Result<Value, ForgeError> {
        let id = next_id()?;
        let bytes = encode(id, method, params)?;
        self.call_prepared(
            PreparedFrame {
                id,
                bytes,
                fence: None,
                identity: None,
            },
            method == "shutdown",
            deadline,
        )
        .await
    }

    pub(super) async fn call_prepared(
        self: &Arc<Self>,
        frame: PreparedFrame,
        shutdown: bool,
        deadline: tokio::time::Instant,
    ) -> Result<Value, ForgeError> {
        let PreparedFrame {
            id,
            bytes,
            fence,
            identity,
        } = frame;
        let rx = {
            let mut pending = self.pending.lock().expect("forge pending poisoned");
            if self.retired.load(Ordering::SeqCst)
                || (!shutdown && self.closing.load(Ordering::SeqCst))
            {
                return Err(ForgeError::Transport);
            }
            if (shutdown && pending.calls.values().any(|call| call.shutdown))
                || (!shutdown
                    && pending.calls.values().filter(|call| !call.shutdown).count() >= MAX_PENDING)
            {
                return Err(ForgeError::Busy);
            }
            if shutdown && bytes.len() > SHUTDOWN_BYTES {
                return Err(ForgeError::Transport);
            }
            let (answer, rx) = oneshot::channel();
            pending.calls.insert(
                id,
                Pending {
                    answer,
                    dispatched: false,
                    shutdown,
                    identity,
                },
            );
            rx
        };
        let mut guard = CallGuard {
            generation: self.clone(),
            id,
            armed: true,
        };
        let (_slot, _bytes) = self.reserve(bytes.len(), shutdown).await?;
        if self
            .writer
            .send(Frame {
                id,
                bytes,
                cancellation: false,
                fence,
                deadline,
                _slot,
                _bytes,
            })
            .await
            .is_err()
        {
            self.retire(ForgeError::Transport);
            return Err(ForgeError::Transport);
        }
        let result = rx.await.unwrap_or(Err(ForgeError::Transport));
        guard.armed = false;
        result
    }

    pub(super) fn cancel(self: &Arc<Self>, id: u64) {
        let cancel = {
            let mut pending = self.pending.lock().expect("forge pending poisoned");
            let Some(call) = pending.calls.remove(&id) else {
                return;
            };
            if !call.dispatched || self.retired.load(Ordering::SeqCst) {
                return;
            }
            if pending.late.len() + 2 > MAX_LATE {
                drop(pending);
                self.retire(ForgeError::Transport);
                return;
            }
            let Ok(cancel_id) = next_id() else {
                drop(pending);
                self.retire(ForgeError::Transport);
                return;
            };
            let Ok(bytes) = encode(cancel_id, "cancel", json!({"targetId": id})) else {
                drop(pending);
                self.retire(ForgeError::Transport);
                return;
            };
            let expires = tokio::time::Instant::now() + self.timeout;
            pending.late.insert(
                id,
                Late {
                    identity: call.identity,
                    dispatched: true,
                    expires,
                    kind: LateKind::Request,
                },
            );
            pending.late.insert(
                cancel_id,
                Late {
                    identity: None,
                    dispatched: false,
                    expires,
                    kind: LateKind::Cancel,
                },
            );
            (cancel_id, bytes)
        };
        let Some((_slot, _bytes)) = self.try_reserve(cancel.1.len()) else {
            self.retire(ForgeError::Transport);
            return;
        };
        if self
            .writer
            .try_send(Frame {
                id: cancel.0,
                bytes: cancel.1,
                cancellation: true,
                fence: None,
                deadline: tokio::time::Instant::now() + self.timeout,
                _slot,
                _bytes,
            })
            .is_err()
        {
            self.retire(ForgeError::Transport);
        }
    }

    pub(super) async fn reserve(
        &self,
        bytes: usize,
        shutdown: bool,
    ) -> Result<(OwnedSemaphorePermit, OwnedSemaphorePermit), ForgeError> {
        let (slots, budget) = if shutdown {
            (&self.shutdown_slot, &self.shutdown_bytes)
        } else {
            (&self.frame_slots, &self.frame_bytes)
        };
        let mut stop = self.stop.subscribe();
        if *stop.borrow() {
            return Err(ForgeError::Transport);
        }
        let slot = tokio::select! {
            _ = stop.changed() => return Err(ForgeError::Transport),
            slot = slots.clone().acquire_owned() => slot.map_err(|_| ForgeError::Transport)?,
        };
        if *stop.borrow() {
            return Err(ForgeError::Transport);
        }
        let bytes = tokio::select! {
            _ = stop.changed() => return Err(ForgeError::Transport),
            permit = budget.clone().acquire_many_owned(bytes as u32) => permit.map_err(|_| ForgeError::Transport)?,
        };
        if *stop.borrow() {
            return Err(ForgeError::Transport);
        }
        Ok((slot, bytes))
    }

    pub(super) fn try_reserve(
        &self,
        bytes: usize,
    ) -> Option<(OwnedSemaphorePermit, OwnedSemaphorePermit)> {
        let slot = self.frame_slots.clone().try_acquire_owned().ok()?;
        let bytes = self
            .frame_bytes
            .clone()
            .try_acquire_many_owned(bytes as u32)
            .ok()?;
        Some((slot, bytes))
    }

    pub(super) fn retire(&self, error: ForgeError) {
        if self.retired.swap(true, Ordering::SeqCst) {
            return;
        }
        // Publish Stopping before waking the reaper: a fast child exit must not complete
        // retirement while this generation is still recorded as Ready/Starting.
        if let Some(owner) = self.owner.upgrade() {
            let mut machine = owner.machine.lock().expect("forge supervisor poisoned");
            match &*machine {
                Machine::Starting(g) | Machine::Ready(g) if std::ptr::eq(Arc::as_ptr(g), self) => {
                    *machine = Machine::Stopping(g.clone());
                    owner.notify();
                }
                _ => {}
            }
        }
        let calls = {
            let mut pending = self.pending.lock().expect("forge pending poisoned");
            pending.late.clear();
            std::mem::take(&mut pending.calls)
        };
        for (_, call) in calls {
            let _ = call.answer.send(Err(error));
        }
        self.status.send_replace(Status::Dead(error));
        self.stop.send_replace(true);
    }
}

struct CallGuard {
    generation: Arc<Generation>,
    id: u64,
    armed: bool,
}
impl Drop for CallGuard {
    fn drop(&mut self) {
        if self.armed {
            self.generation.cancel(self.id);
        }
    }
}
pub(super) fn encode(id: u64, method: &str, params: Value) -> Result<Vec<u8>, ForgeError> {
    let mut bytes = serde_json::to_vec(&json!({"id": id, "method": method, "params": params}))
        .map_err(|_| ForgeError::Transport)?;
    if bytes.len() > FRAME_MAX {
        return Err(ForgeError::Transport);
    }
    bytes.push(b'\n');
    Ok(bytes)
}
