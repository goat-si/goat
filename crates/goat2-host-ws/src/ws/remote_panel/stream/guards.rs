//! RAII cleanup guards for per-connection remote panel subscription registries so `Sub::drop`
//! task aborts never leak entries from `RemotePanelConn`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use goat2_contracts::{ClientFrame, PreviewFrameSurface};
use tokio::sync::watch;

use super::{PreviewCommandTx, RemotePanelConn, TerminalCommandTx};

pub(super) enum TerminalQueueSend {
    Sent,
    Suppressed,
    Overflowed,
    NoStream,
}

pub(super) fn try_send_terminal_input(
    conn: &RemotePanelConn,
    key: &(String, String),
    peer_frame: ClientFrame,
) -> TerminalQueueSend {
    let mut guard = conn
        .terminal_inputs
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let Some((_, _, entry)) = guard.get_mut(key) else {
        return TerminalQueueSend::NoStream;
    };
    if entry.stopped {
        return TerminalQueueSend::Suppressed;
    }
    match entry.queue.try_send(peer_frame) {
        Ok(()) => TerminalQueueSend::Sent,
        Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
            entry.stopped = true;
            TerminalQueueSend::Overflowed
        }
        Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => TerminalQueueSend::NoStream,
    }
}

pub(super) fn park_terminal_resize(
    conn: &RemotePanelConn,
    key: &(String, String),
    peer_frame: ClientFrame,
) -> bool {
    let guard = conn
        .terminal_inputs
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let Some((_, _, entry)) = guard.get(key) else {
        return false;
    };
    if entry.queue.is_closed() {
        return false;
    }
    *entry
        .pending_resize
        .lock()
        .unwrap_or_else(|p| p.into_inner()) = Some(peer_frame);
    entry.resize_notify.notify_one();
    true
}

pub(super) type TerminalInputMap =
    Arc<Mutex<HashMap<(String, String), (String, u64, TerminalCommandTx)>>>;
pub(super) type TerminalSubKeysMap = Arc<Mutex<HashMap<String, (u64, (String, String))>>>;
pub(super) type PreviewControlKey = (String, String, PreviewFrameSurface);
pub(super) type PreviewControlEntry = (String, u64, PreviewCommandTx);
pub(super) type PreviewControlMap =
    Arc<Mutex<HashMap<PreviewControlKey, Vec<PreviewControlEntry>>>>;
pub(super) type PreviewSubKeysMap = Arc<Mutex<HashMap<String, (u64, PreviewControlKey)>>>;
pub(super) type WorkspaceUpdateMap =
    Arc<Mutex<HashMap<String, (String, watch::Sender<Option<ClientFrame>>)>>>;

pub(super) struct TerminalSubGuard {
    pub(super) sub_id: String,
    pub(super) generation: u64,
    pub(super) key: (String, String),
    pub(super) inputs: TerminalInputMap,
    pub(super) sub_keys: TerminalSubKeysMap,
}
impl Drop for TerminalSubGuard {
    fn drop(&mut self) {
        let mut keys = self.sub_keys.lock().unwrap_or_else(|p| p.into_inner());
        if keys
            .get(&self.sub_id)
            .is_some_and(|(gen_id, _)| *gen_id == self.generation)
        {
            keys.remove(&self.sub_id);
        }
        drop(keys);
        let mut guard = self.inputs.lock().unwrap_or_else(|p| p.into_inner());
        if guard
            .get(&self.key)
            .is_some_and(|(id, gen_id, _)| id == &self.sub_id && *gen_id == self.generation)
        {
            guard.remove(&self.key);
        }
    }
}

pub(super) struct PreviewSubGuard {
    pub(super) sub_id: String,
    pub(super) generation: u64,
    pub(super) key: PreviewControlKey,
    pub(super) controls: PreviewControlMap,
    pub(super) sub_keys: PreviewSubKeysMap,
}
impl Drop for PreviewSubGuard {
    fn drop(&mut self) {
        let mut keys = self.sub_keys.lock().unwrap_or_else(|p| p.into_inner());
        if keys
            .get(&self.sub_id)
            .is_some_and(|(gen_id, _)| *gen_id == self.generation)
        {
            keys.remove(&self.sub_id);
        }
        drop(keys);
        let mut guard = self.controls.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(entries) = guard.get_mut(&self.key) {
            entries.retain(|(id, gen_id, _)| !(id == &self.sub_id && *gen_id == self.generation));
            if entries.is_empty() {
                guard.remove(&self.key);
            }
        }
    }
}

pub(super) struct WorkspaceSubGuard {
    pub(super) sub_id: String,
    pub(super) sender: watch::Sender<Option<ClientFrame>>,
    pub(super) updates: WorkspaceUpdateMap,
}
impl Drop for WorkspaceSubGuard {
    fn drop(&mut self) {
        let mut guard = self.updates.lock().unwrap_or_else(|p| p.into_inner());
        if guard
            .get(&self.sub_id)
            .is_some_and(|(_, tx)| tx.same_channel(&self.sender))
        {
            guard.remove(&self.sub_id);
        }
    }
}
