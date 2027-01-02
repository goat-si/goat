//! Remote terminal input, resize, and subscription routing over `/mesh/panel_stream`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use goat2_contracts::{ClientFrame, MachineRef, ThreadId};
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinHandle;

use super::fallback;
use super::guards::{
    TerminalKey, TerminalQueueSend, TerminalSubGuard, park_terminal_resize, try_send_terminal_input,
};
use super::panel_stream::{StreamCommands, StreamKind, forward_panel_stream};
use super::{REMOTE_TERMINAL_CMD_QUEUE_CAP, RemotePanelConn};
use crate::ws::{Sub, Tx, WsHost, error};

pub(super) struct TerminalCommandTx {
    pub(super) queue: mpsc::Sender<ClientFrame>,
    /// Latched on queue overflow so trailing chunks/newlines of a large paste are dropped quietly
    /// until the client resubscribes (matching local `terminal::ws` & `PeerTerminalInputGate`).
    pub(super) stopped: bool,
    /// Latest resize frame parked out-of-band so resizes are never dropped when input is full.
    pub(super) pending_resize: Arc<Mutex<Option<ClientFrame>>>,
    pub(super) resize_notify: Arc<Notify>,
}

pub(super) fn handle_terminal_input(
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    conn: &RemotePanelConn,
    machine: MachineRef,
    terminal_id: String,
    data: String,
    thread_id: Option<ThreadId>,
) {
    let Some(thread_id) = thread_id else {
        error(
            tx,
            None,
            None,
            "terminal_error",
            format!("{terminal_id}: remote terminal input requires threadId"),
        );
        return;
    };
    let peer_frame = ClientFrame::TerminalInput {
        terminal_id,
        data,
        thread_id: Some(thread_id),
        machine: None,
    };
    match try_send_terminal_input(conn, &machine.node_id, peer_frame) {
        TerminalQueueSend::Sent | TerminalQueueSend::Suppressed => {}
        TerminalQueueSend::Overflowed(terminal_id) => {
            error(
                tx,
                None,
                None,
                "terminal_error",
                format!("{terminal_id}{}", crate::terminal::ws::INPUT_OVERFLOW),
            );
        }
        TerminalQueueSend::NoStream(rejected) => {
            if let ClientFrame::TerminalInput {
                terminal_id,
                data,
                thread_id: Some(thread_id),
                ..
            } = *rejected
            {
                fallback::enqueue_input(
                    &conn.terminal_fallback,
                    fallback::FallbackTarget {
                        host,
                        tx,
                        machine,
                        terminal_id,
                        thread_id,
                    },
                    data,
                );
            }
        }
    }
}

pub(super) fn handle_terminal_resize(
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    conn: &RemotePanelConn,
    machine: MachineRef,
    terminal_id: String,
    size: (u16, u16),
    thread_id: Option<ThreadId>,
) {
    let (cols, rows) = size;
    let Some(thread_id) = thread_id else {
        error(
            tx,
            None,
            None,
            "terminal_error",
            format!("{terminal_id}: remote terminal resize requires threadId"),
        );
        return;
    };
    let peer_frame = ClientFrame::TerminalResize {
        terminal_id,
        cols,
        rows,
        thread_id: Some(thread_id),
        machine: None,
    };
    if let Err(rejected) = park_terminal_resize(conn, &machine.node_id, peer_frame)
        && let ClientFrame::TerminalResize {
            terminal_id,
            cols,
            rows,
            thread_id: Some(thread_id),
            ..
        } = *rejected
    {
        fallback::enqueue_resize(
            &conn.terminal_fallback,
            fallback::FallbackTarget {
                host,
                tx,
                machine,
                terminal_id,
                thread_id,
            },
            cols,
            rows,
        );
    }
}

pub(super) struct SubscribeTerminalArgs {
    pub(super) sub_id: String,
    pub(super) terminal_id: String,
    pub(super) after: Option<goat2_contracts::TerminalCursor>,
    pub(super) cols: u16,
    pub(super) rows: u16,
    pub(super) thread_id: Option<ThreadId>,
    pub(super) resize_notifications: Option<bool>,
}

pub(super) fn subscribe_terminal(
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    conn: &mut RemotePanelConn,
    subs: &mut HashMap<String, Sub>,
    machine: MachineRef,
    args: SubscribeTerminalArgs,
) {
    let SubscribeTerminalArgs {
        sub_id,
        terminal_id,
        after,
        cols,
        rows,
        thread_id,
        resize_notifications,
    } = args;
    let Some(thread_id) = thread_id else {
        error(
            tx,
            Some(sub_id),
            None,
            "bad_frame",
            "remote subscribe_terminal requires threadId",
        );
        return;
    };
    conn.unsubscribe(&sub_id);
    subs.remove(&sub_id);
    let (cmd_tx, cmd_rx) = mpsc::channel(REMOTE_TERMINAL_CMD_QUEUE_CAP);
    let pending_resize = Arc::new(Mutex::new(None));
    let resize_notify = Arc::new(Notify::new());
    let key = TerminalKey::new(&machine.node_id, &terminal_id);
    fallback::clear_for_terminal(&conn.terminal_fallback, &machine.node_id, &terminal_id);
    let generation = conn.alloc_generation();
    let sub_id_key: Arc<str> = Arc::from(sub_id.as_str());
    conn.terminal_sub_keys
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(Arc::clone(&sub_id_key), (generation, key.clone()));
    conn.terminal_inputs
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .insert(
            key.clone(),
            (
                Arc::clone(&sub_id_key),
                generation,
                TerminalCommandTx {
                    queue: cmd_tx,
                    stopped: false,
                    pending_resize: Arc::clone(&pending_resize),
                    resize_notify: Arc::clone(&resize_notify),
                },
            ),
        );
    let sub_tx = tx.for_subscription();
    let live = sub_tx.live.clone();
    let initial = ClientFrame::SubscribeTerminal {
        sub_id: sub_id.clone(),
        terminal_id,
        after,
        cols,
        rows,
        thread_id: Some(thread_id),
        machine: None,
        resize_notifications,
    };
    let cleanup_guard = TerminalSubGuard {
        sub_id: sub_id_key,
        generation,
        key,
        inputs: Arc::clone(&conn.terminal_inputs),
        sub_keys: Arc::clone(&conn.terminal_sub_keys),
    };
    let host = Arc::clone(host);
    let handle: JoinHandle<()> = goat2_host_mesh::caller_authority::spawn(async move {
        let _guard = cleanup_guard;
        forward_panel_stream(
            host,
            sub_tx,
            machine,
            initial,
            Some(StreamCommands::Terminal {
                queue: cmd_rx,
                pending_resize,
                resize_notify,
            }),
            StreamKind::Terminal,
        )
        .await;
    });
    subs.insert(sub_id, Sub::new(handle, None, live));
}
