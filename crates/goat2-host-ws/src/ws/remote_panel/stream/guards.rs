//! RAII cleanup guards and zero-allocation lookup keys for per-connection remote panel registries
//! so `Sub::drop` task aborts never leak entries from `RemotePanelConn`.

use std::borrow::Borrow;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

use goat2_contracts::{ClientFrame, PreviewFrameSurface};
use tokio::sync::watch;

use super::{PreviewCommandTx, RemotePanelConn, TerminalCommandTx};

/// Composite key for remote terminal streams supporting zero-allocation `(&str, &str)` lookups.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct TerminalKey {
    pub(super) node_id: Arc<str>,
    pub(super) terminal_id: Arc<str>,
}

impl TerminalKey {
    pub(super) fn new(node_id: &str, terminal_id: &str) -> Self {
        Self {
            node_id: Arc::from(node_id),
            terminal_id: Arc::from(terminal_id),
        }
    }
}

pub(super) trait TerminalKeyRef {
    fn parts(&self) -> (&str, &str);
}

impl TerminalKeyRef for TerminalKey {
    fn parts(&self) -> (&str, &str) {
        (&self.node_id, &self.terminal_id)
    }
}

impl TerminalKeyRef for (&str, &str) {
    fn parts(&self) -> (&str, &str) {
        *self
    }
}

impl Hash for TerminalKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.parts().hash(state);
    }
}

impl<'a> Borrow<dyn TerminalKeyRef + 'a> for TerminalKey {
    fn borrow(&self) -> &(dyn TerminalKeyRef + 'a) {
        self
    }
}

impl PartialEq for dyn TerminalKeyRef + '_ {
    fn eq(&self, other: &Self) -> bool {
        self.parts() == other.parts()
    }
}

impl Eq for dyn TerminalKeyRef + '_ {}

impl Hash for dyn TerminalKeyRef + '_ {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.parts().hash(state);
    }
}

/// Composite key for remote preview/live-view streams supporting zero-allocation lookups.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PreviewControlKey {
    pub(super) node_id: Arc<str>,
    pub(super) thread_id: Arc<str>,
    pub(super) surface: PreviewFrameSurface,
}

impl PreviewControlKey {
    pub(super) fn new(node_id: &str, thread_id: &str, surface: PreviewFrameSurface) -> Self {
        Self {
            node_id: Arc::from(node_id),
            thread_id: Arc::from(thread_id),
            surface,
        }
    }
}

pub(super) trait PreviewControlKeyRef {
    fn parts(&self) -> (&str, &str, PreviewFrameSurface);
}

impl PreviewControlKeyRef for PreviewControlKey {
    fn parts(&self) -> (&str, &str, PreviewFrameSurface) {
        (&self.node_id, &self.thread_id, self.surface)
    }
}

impl PreviewControlKeyRef for (&str, &str, PreviewFrameSurface) {
    fn parts(&self) -> (&str, &str, PreviewFrameSurface) {
        *self
    }
}

impl Hash for PreviewControlKey {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.parts().hash(state);
    }
}

impl<'a> Borrow<dyn PreviewControlKeyRef + 'a> for PreviewControlKey {
    fn borrow(&self) -> &(dyn PreviewControlKeyRef + 'a) {
        self
    }
}

impl PartialEq for dyn PreviewControlKeyRef + '_ {
    fn eq(&self, other: &Self) -> bool {
        self.parts() == other.parts()
    }
}

impl Eq for dyn PreviewControlKeyRef + '_ {}

impl Hash for dyn PreviewControlKeyRef + '_ {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.parts().hash(state);
    }
}

pub(super) enum TerminalQueueSend {
    Sent,
    Suppressed,
    Overflowed(String),
    NoStream(Box<ClientFrame>),
}

pub(super) fn try_send_terminal_input(
    conn: &RemotePanelConn,
    node_id: &str,
    peer_frame: ClientFrame,
) -> TerminalQueueSend {
    let ClientFrame::TerminalInput {
        ref terminal_id, ..
    } = peer_frame
    else {
        return TerminalQueueSend::NoStream(Box::new(peer_frame));
    };
    let mut guard = conn
        .terminal_inputs
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let Some((_, _, entry)) =
        guard.get_mut(&(node_id, terminal_id.as_str()) as &dyn TerminalKeyRef)
    else {
        return TerminalQueueSend::NoStream(Box::new(peer_frame));
    };
    if entry.stopped {
        return TerminalQueueSend::Suppressed;
    }
    match entry.queue.try_send(peer_frame) {
        Ok(()) => TerminalQueueSend::Sent,
        Err(tokio::sync::mpsc::error::TrySendError::Full(frame)) => {
            entry.stopped = true;
            let tid = match frame {
                ClientFrame::TerminalInput { terminal_id, .. } => terminal_id,
                _ => String::new(),
            };
            TerminalQueueSend::Overflowed(tid)
        }
        Err(tokio::sync::mpsc::error::TrySendError::Closed(frame)) => {
            TerminalQueueSend::NoStream(Box::new(frame))
        }
    }
}

pub(super) fn park_terminal_resize(
    conn: &RemotePanelConn,
    node_id: &str,
    peer_frame: ClientFrame,
) -> Result<(), Box<ClientFrame>> {
    let ClientFrame::TerminalResize {
        ref terminal_id, ..
    } = peer_frame
    else {
        return Err(Box::new(peer_frame));
    };
    let guard = conn
        .terminal_inputs
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let Some((_, _, entry)) = guard.get(&(node_id, terminal_id.as_str()) as &dyn TerminalKeyRef)
    else {
        return Err(Box::new(peer_frame));
    };
    if entry.queue.is_closed() {
        return Err(Box::new(peer_frame));
    }
    *entry
        .pending_resize
        .lock()
        .unwrap_or_else(|p| p.into_inner()) = Some(peer_frame);
    entry.resize_notify.notify_one();
    Ok(())
}

pub(super) type TerminalInputMap =
    Arc<Mutex<HashMap<TerminalKey, (Arc<str>, u64, TerminalCommandTx)>>>;
pub(super) type TerminalSubKeysMap = Arc<Mutex<HashMap<Arc<str>, (u64, TerminalKey)>>>;
pub(super) type PreviewControlEntry = (Arc<str>, u64, PreviewCommandTx);
pub(super) type PreviewControlMap =
    Arc<Mutex<HashMap<PreviewControlKey, Vec<PreviewControlEntry>>>>;
pub(super) type PreviewSubKeysMap = Arc<Mutex<HashMap<Arc<str>, (u64, PreviewControlKey)>>>;
pub(super) type WorkspaceUpdateMap =
    Arc<Mutex<HashMap<Arc<str>, (Arc<str>, watch::Sender<Option<ClientFrame>>)>>>;

pub(super) struct TerminalSubGuard {
    pub(super) sub_id: Arc<str>,
    pub(super) generation: u64,
    pub(super) key: TerminalKey,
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
    pub(super) sub_id: Arc<str>,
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
    pub(super) sub_id: Arc<str>,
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
