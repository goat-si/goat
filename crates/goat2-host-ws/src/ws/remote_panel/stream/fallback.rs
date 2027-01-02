//! Bounded, serialized, coalescing fallback worker for standalone remote `TerminalInput` and
//! `TerminalResize` frames when no `/mesh/panel_stream` is open for `(node_id, terminal_id)`.
//!
//! Prevents per-keystroke `/mesh/rpc` dial storms and out-of-order delivery while preserving
//! standalone fallback semantics and stop-on-overflow safety.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use goat2_contracts::{ClientFrame, MachineRef, ThreadId};

use super::guards::{TerminalKey, TerminalKeyRef};
use crate::ws::{Tx, WsHost, error};

/// Maximum concurrent standalone remote terminal fallback workers per UI connection.
const MAX_FALLBACK_TERMINAL_WORKERS: usize = 32;
/// Maximum buffered standalone input bytes while one `/mesh/rpc` call is in flight.
const MAX_FALLBACK_INPUT_BYTES: usize = 64 * 1024;

#[derive(Default)]
struct FallbackTerminalState {
    pending_input: Option<(ThreadId, String)>,
    pending_resize: Option<(ThreadId, u16, u16)>,
    stopped: bool,
    running: bool,
}

pub(super) struct FallbackTerminalEntry {
    state: Arc<Mutex<FallbackTerminalState>>,
    abort: Option<tokio::task::AbortHandle>,
}

pub(super) type FallbackTerminalMap = Arc<Mutex<HashMap<TerminalKey, FallbackTerminalEntry>>>;

struct WorkerCleanupGuard {
    worker_id: tokio::task::Id,
    map: FallbackTerminalMap,
    key: TerminalKey,
}

impl Drop for WorkerCleanupGuard {
    fn drop(&mut self) {
        // Lock order is always map -> state.
        let mut guard = self.map.lock().unwrap_or_else(|p| p.into_inner());
        let remove = guard.get(&self.key).is_some_and(|entry| {
            if entry.abort.as_ref().map(tokio::task::AbortHandle::id) != Some(self.worker_id) {
                return false;
            }
            let mut st = entry.state.lock().unwrap_or_else(|p| p.into_inner());
            st.running = false;
            !st.stopped
        });
        if remove {
            guard.remove(&self.key);
        }
    }
}

pub(super) fn clear_for_terminal(map: &FallbackTerminalMap, node_id: &str, terminal_id: &str) {
    let mut guard = map.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(entry) = guard.remove(&(node_id, terminal_id) as &dyn TerminalKeyRef)
        && let Some(abort) = entry.abort
    {
        abort.abort();
    }
}

pub(super) fn abort_all(map: &FallbackTerminalMap) {
    let mut guard = map.lock().unwrap_or_else(|p| p.into_inner());
    for (_, entry) in guard.drain() {
        if let Some(abort) = entry.abort {
            abort.abort();
        }
    }
}

pub(super) struct FallbackTarget<'a> {
    pub(super) host: &'a Arc<dyn WsHost>,
    pub(super) tx: &'a Tx,
    pub(super) machine: MachineRef,
    pub(super) terminal_id: String,
    pub(super) thread_id: ThreadId,
}

struct WorkerSpec {
    map: FallbackTerminalMap,
    key: TerminalKey,
    state: Arc<Mutex<FallbackTerminalState>>,
    host: Arc<dyn WsHost>,
    tx: Tx,
    machine: MachineRef,
    terminal_id: String,
}

pub(super) fn enqueue_input(map: &FallbackTerminalMap, target: FallbackTarget<'_>, data: String) {
    let FallbackTarget {
        host,
        tx,
        machine,
        terminal_id,
        thread_id,
    } = target;
    // Lock order is always map -> state.
    let mut guard = map.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(entry) =
        guard.get(&(machine.node_id.as_str(), terminal_id.as_str()) as &dyn TerminalKeyRef)
    {
        let mut state = entry.state.lock().unwrap_or_else(|p| p.into_inner());
        if state.stopped {
            return;
        }
        let next_len = state
            .pending_input
            .as_ref()
            .map_or(0, |(_, buf)| buf.len())
            .saturating_add(data.len());
        let same_thread = state
            .pending_input
            .as_ref()
            .is_none_or(|(tid, _)| tid == &thread_id);
        if next_len > MAX_FALLBACK_INPUT_BYTES || !same_thread {
            state.stopped = true;
            state.pending_input = None;
            drop(state);
            drop(guard);
            error(
                tx,
                None,
                None,
                "terminal_error",
                format!("{terminal_id}{}", crate::terminal::ws::INPUT_OVERFLOW),
            );
            return;
        }
        match &mut state.pending_input {
            Some((_, buf)) => buf.push_str(&data),
            None => state.pending_input = Some((thread_id, data)),
        }
        return;
    }

    if data.len() > MAX_FALLBACK_INPUT_BYTES {
        if guard.len() < MAX_FALLBACK_TERMINAL_WORKERS {
            let key = TerminalKey::new(&machine.node_id, &terminal_id);
            guard.insert(
                key,
                FallbackTerminalEntry {
                    state: Arc::new(Mutex::new(FallbackTerminalState {
                        pending_input: None,
                        pending_resize: None,
                        stopped: true,
                        running: false,
                    })),
                    abort: None,
                },
            );
        }
        drop(guard);
        error(
            tx,
            None,
            None,
            "terminal_error",
            format!("{terminal_id}{}", crate::terminal::ws::INPUT_OVERFLOW),
        );
        return;
    }
    if guard.len() >= MAX_FALLBACK_TERMINAL_WORKERS {
        drop(guard);
        error(
            tx,
            None,
            None,
            "terminal_error",
            format!("{terminal_id}: too many standalone remote terminal inputs in flight"),
        );
        return;
    }

    let key = TerminalKey::new(&machine.node_id, &terminal_id);
    let state = Arc::new(Mutex::new(FallbackTerminalState {
        pending_input: Some((thread_id, data)),
        pending_resize: None,
        stopped: false,
        running: true,
    }));
    let abort = spawn_worker(WorkerSpec {
        map: Arc::clone(map),
        key: key.clone(),
        state: Arc::clone(&state),
        host: Arc::clone(host),
        tx: tx.clone(),
        machine,
        terminal_id,
    });
    guard.insert(
        key,
        FallbackTerminalEntry {
            state,
            abort: Some(abort),
        },
    );
}

pub(super) fn enqueue_resize(
    map: &FallbackTerminalMap,
    target: FallbackTarget<'_>,
    cols: u16,
    rows: u16,
) {
    let FallbackTarget {
        host,
        tx,
        machine,
        terminal_id,
        thread_id,
    } = target;
    // Lock order is always map -> state.
    let mut guard = map.lock().unwrap_or_else(|p| p.into_inner());
    if let Some(entry) =
        guard.get(&(machine.node_id.as_str(), terminal_id.as_str()) as &dyn TerminalKeyRef)
    {
        let mut state = entry.state.lock().unwrap_or_else(|p| p.into_inner());
        state.pending_resize = Some((thread_id, cols, rows));
        if !state.running {
            // Worker already exited leaving a stopped tombstone; respawn so resize still lands.
            state.running = true;
            let state_arc = Arc::clone(&entry.state);
            drop(state);
            let key = TerminalKey::new(&machine.node_id, &terminal_id);
            let abort = spawn_worker(WorkerSpec {
                map: Arc::clone(map),
                key: key.clone(),
                state: state_arc,
                host: Arc::clone(host),
                tx: tx.clone(),
                machine,
                terminal_id,
            });
            if let Some(e) = guard.get_mut(&key) {
                e.abort = Some(abort);
            }
            return;
        }
        return;
    }

    if guard.len() >= MAX_FALLBACK_TERMINAL_WORKERS {
        drop(guard);
        error(
            tx,
            None,
            None,
            "terminal_error",
            format!("{terminal_id}: too many standalone remote terminal resizes in flight"),
        );
        return;
    }

    let key = TerminalKey::new(&machine.node_id, &terminal_id);
    let state = Arc::new(Mutex::new(FallbackTerminalState {
        pending_input: None,
        pending_resize: Some((thread_id, cols, rows)),
        stopped: false,
        running: true,
    }));
    let abort = spawn_worker(WorkerSpec {
        map: Arc::clone(map),
        key: key.clone(),
        state: Arc::clone(&state),
        host: Arc::clone(host),
        tx: tx.clone(),
        machine,
        terminal_id,
    });
    guard.insert(
        key,
        FallbackTerminalEntry {
            state,
            abort: Some(abort),
        },
    );
}

fn spawn_worker(spec: WorkerSpec) -> tokio::task::AbortHandle {
    let WorkerSpec {
        map,
        key,
        state,
        host,
        tx,
        machine,
        terminal_id,
    } = spec;
    goat2_host_mesh::caller_authority::spawn(async move {
        let _cleanup = WorkerCleanupGuard {
            map: map.clone(),
            key: key.clone(),
            worker_id: tokio::task::id(),
        };
        loop {
            let next_frame = {
                // Lock order: map -> state so check-and-remove is atomic with enqueue.
                let mut map_guard = map.lock().unwrap_or_else(|p| p.into_inner());
                let mut st = state.lock().unwrap_or_else(|p| p.into_inner());
                if let Some((thread_id, data)) = st.pending_input.take() {
                    Some(ClientFrame::TerminalInput {
                        terminal_id: terminal_id.clone(),
                        data,
                        thread_id: Some(thread_id),
                        machine: None,
                    })
                } else if let Some((thread_id, cols, rows)) = st.pending_resize.take() {
                    Some(ClientFrame::TerminalResize {
                        terminal_id: terminal_id.clone(),
                        cols,
                        rows,
                        thread_id: Some(thread_id),
                        machine: None,
                    })
                } else {
                    st.running = false;
                    if !st.stopped
                        && map_guard
                            .get(&key)
                            .is_some_and(|e| Arc::ptr_eq(&e.state, &state))
                    {
                        map_guard.remove(&key);
                    }
                    None
                }
            };
            let Some(peer_frame) = next_frame else {
                break;
            };
            if let Err(err) = Box::pin(host.remote_panel_rpc(&machine, peer_frame)).await {
                error(
                    &tx,
                    None,
                    None,
                    "terminal_error",
                    format!("{terminal_id}: {}", err.message),
                );
            }
        }
    })
    .abort_handle()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn retiring_worker_leaves_a_restarted_resize_worker_running() {
        let map = FallbackTerminalMap::default();
        let key = TerminalKey::new("node", "terminal");
        let state = Arc::new(Mutex::new(FallbackTerminalState {
            stopped: true,
            ..Default::default()
        }));
        let successor = tokio::spawn(std::future::pending::<()>());
        state.lock().unwrap().running = true;
        map.lock().unwrap().insert(
            key.clone(),
            FallbackTerminalEntry {
                state: state.clone(),
                abort: Some(successor.abort_handle()),
            },
        );
        tokio::spawn(async move {
            drop(WorkerCleanupGuard {
                map,
                key,
                worker_id: tokio::task::id(),
            });
        })
        .await
        .unwrap();
        successor.abort();
        assert!(successor.await.unwrap_err().is_cancelled());
        assert!(state.lock().unwrap().running);
    }
}
