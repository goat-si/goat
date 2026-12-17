//! A UI connection owns its board watches and outstanding answers. Each target has one
//! transport task. Only the UI loop changes subscription state, including on link loss.
use std::collections::HashMap;
use std::sync::{Arc, atomic::Ordering};
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_contracts::{
    AgentSurfaceErrorCode, BOARD_WS_MAX_SUBSCRIPTIONS, BoardErrorBody, BoardErrorCode, BoardId,
    BoardUpdate, ClientFrame, CommandError, CommandValue, HostFrame, MachineRef,
};
use goat2_host_mesh::caller_authority;
use goat2_host_ports::board::BoardServiceError;
use tokio::sync::{OwnedSemaphorePermit, mpsc};
use tokio::time::{Instant, timeout};
use tokio_tungstenite::{WebSocketStream, tungstenite::Message};

use super::{
    Tx, WsHost, board,
    peer::{MESH_CAP_UI_REMOTE_BOARD, PEER_PANEL_STREAM_PATH, PeerIo},
    peer_open::{OpenRefusal, open_capable},
    remote_thread, send,
};

// Bound repeated replacements and pending unsubscribes too, even while a dial stalls.
const MAX_PENDING: usize = 2 * BOARD_WS_MAX_SUBSCRIPTIONS + board::BOARD_ACTIONS_IN_FLIGHT;
const IO_TIMEOUT: Duration = Duration::from_secs(10);
const SILENCE: Duration = Duration::from_secs(90);

enum Pending {
    Subscribe(BoardId),
    Unsubscribe,
    Action { _slot: OwnedSemaphorePermit },
}

struct Watch {
    req_id: String,
    ready: bool,
    tx: Tx,
}

struct Link {
    machine: MachineRef,
    requests: mpsc::Sender<(String, String)>,
    worker: tokio::task::JoinHandle<()>,
    watches: HashMap<BoardId, Watch>,
    pending: HashMap<String, Pending>,
}

impl Drop for Link {
    fn drop(&mut self) {
        self.worker.abort();
    }
}

impl Link {
    fn retire(&mut self, board: &BoardId) {
        if let Some(watch) = self.watches.remove(board)
            && let Some(live) = watch.tx.live
        {
            live.store(false, Ordering::SeqCst);
        }
    }

    fn lost(&mut self, tx: &Tx, why: OpenRefusal) {
        let name = if self.machine.name.trim().is_empty() {
            &self.machine.node_id
        } else {
            &self.machine.name
        };
        let message = format!("The board connection to {name} was lost");
        for (id, request) in self.pending.drain() {
            let answer = match request {
                Pending::Unsubscribe => HostFrame::command_ok(id, CommandValue::default()),
                _ if why == OpenRefusal::Outdated => HostFrame::command_err(
                    id,
                    CommandError {
                        code: AgentSurfaceErrorCode::FailedPrecondition,
                        reason: "remote_outdated".into(),
                        message: format!("Update {name} to see its board"),
                        retryable: false,
                        details: None,
                    },
                ),
                _ => HostFrame::command_err(
                    id,
                    crate::api::command_error(crate::api::Reason::NotAvailable, message.clone()),
                ),
            };
            send(tx, answer);
        }
        for (board_id, watch) in self.watches.drain() {
            // A failed subscribe has its own answer. Only confirmed watches need a restart.
            if watch.ready {
                send(
                    tx,
                    HostFrame::BoardUpdate {
                        machine: Some(self.machine.clone()),
                        board_id: board_id.clone(),
                        update: BoardUpdate::Resync {
                            board_id,
                            error: BoardErrorBody::new(
                                BoardErrorCode::CursorExpired,
                                message.clone(),
                            ),
                        },
                    },
                );
            }
        }
    }

    fn relay(&mut self, tx: &Tx, mut frame: HostFrame) -> bool {
        match &mut frame {
            HostFrame::CommandResult {
                req_id, ok, value, ..
            } => {
                let Some(request) = self.pending.remove(req_id) else {
                    return false;
                };
                match request {
                    Pending::Subscribe(board) => {
                        if *ok
                            && value
                                .as_ref()
                                .and_then(|v| v.board_subscription.as_ref())
                                .is_none_or(|s| s.board_id != board)
                        {
                            self.pending
                                .insert(req_id.clone(), Pending::Subscribe(board));
                            return false;
                        }
                        if let Some(watch) = self.watches.get_mut(&board)
                            && watch.req_id == *req_id
                        {
                            if *ok {
                                watch.ready = true;
                            } else {
                                self.retire(&board);
                            }
                        }
                    }
                    Pending::Unsubscribe => {
                        send(
                            tx,
                            HostFrame::command_ok(req_id.clone(), CommandValue::default()),
                        );
                        return *ok;
                    }
                    Pending::Action { .. } => {}
                }
                send(tx, frame);
                true
            }
            HostFrame::BoardUpdate {
                machine,
                board_id,
                update,
            } if machine.is_none() => {
                // An update already in transit can race replacement or unsubscribe.
                let Some(watch) = self.watches.get(board_id).filter(|w| w.ready) else {
                    return true;
                };
                *machine = Some(self.machine.clone());
                if matches!(update, BoardUpdate::Resync { .. }) {
                    self.watches.remove(board_id);
                    send(tx, frame);
                    true
                } else {
                    send(&watch.tx, frame);
                    !watch.tx.behind()
                }
            }
            _ => false,
        }
    }
}

pub(super) struct Event {
    node: String,
    worker: tokio::task::Id,
    result: Result<Box<HostFrame>, OpenRefusal>,
}
pub(super) struct RemoteBoardConn {
    links: HashMap<String, Link>,
    events: mpsc::Sender<Event>,
}
impl RemoteBoardConn {
    pub(super) fn new() -> (Self, mpsc::Receiver<Event>) {
        let (events, rx) = mpsc::channel(1);
        (
            Self {
                links: HashMap::new(),
                events,
            },
            rx,
        )
    }

    pub(super) fn count(&self) -> usize {
        self.links.values().map(|l| l.watches.len()).sum()
    }

    pub(super) fn receive(&mut self, tx: &Tx, event: Event) {
        let Some(link) = self.links.get_mut(&event.node) else {
            return;
        };
        if event.worker != link.worker.id() {
            return;
        }
        match event.result {
            Ok(frame) => {
                if !link.relay(tx, *frame) {
                    link.lost(tx, OpenRefusal::Unreachable);
                }
            }
            Err(why) => link.lost(tx, why),
        }
        if link.pending.is_empty() && link.watches.is_empty() {
            self.links.remove(&event.node);
        }
    }

    pub(super) fn route(
        &mut self,
        mut frame: ClientFrame,
        host: &Arc<dyn WsHost>,
        tx: &Tx,
        local: &mut board::BoardConn,
    ) -> Option<ClientFrame> {
        let (target, req_id) = match &mut frame {
            ClientFrame::SubscribeBoard {
                machine, req_id, ..
            }
            | ClientFrame::UnsubscribeBoard {
                machine, req_id, ..
            }
            | ClientFrame::BoardAction {
                machine, req_id, ..
            } => (machine.take(), req_id.clone()),
            _ => return Some(frame),
        };
        let Some(machine) = remote_thread::remote_machine(host.as_ref(), target) else {
            return Some(frame);
        };
        let node = machine.node_id.clone();
        let existing = self.links.get(&node);
        let refuse = |code, msg| {
            send(
                tx,
                HostFrame::command_err(
                    req_id.clone(),
                    board::command_error(&BoardServiceError::new(code, msg)),
                ),
            )
        };
        let full = self.links.values().map(|l| l.pending.len()).sum::<usize>() >= MAX_PENDING
            || existing.is_some_and(|l| l.pending.contains_key(&req_id));
        let request = match &frame {
            ClientFrame::UnsubscribeBoard { board_id, .. } => {
                if existing.is_none() || full {
                    if full && let Some(mut link) = self.links.remove(&node) {
                        link.retire(board_id);
                        link.lost(tx, OpenRefusal::Unreachable);
                    }
                    send(tx, HostFrame::command_ok(req_id, CommandValue::default()));
                    return None;
                }
                Pending::Unsubscribe
            }
            _ if full => {
                refuse(
                    BoardErrorCode::Busy,
                    "too many pending board requests or duplicate request id",
                );
                return None;
            }
            ClientFrame::SubscribeBoard { board_id, .. } => {
                if !existing.is_some_and(|l| l.watches.contains_key(board_id))
                    && local.count() + self.count() >= BOARD_WS_MAX_SUBSCRIPTIONS
                {
                    refuse(
                        BoardErrorCode::RateLimited,
                        "too many board subscriptions on this connection",
                    );
                    return None;
                }
                Pending::Subscribe(board_id.clone())
            }
            ClientFrame::BoardAction { .. } => {
                let Some(slot) = local.action_slot() else {
                    refuse(
                        BoardErrorCode::Busy,
                        "too many board actions on this connection",
                    );
                    return None;
                };
                Pending::Action { _slot: slot }
            }
            _ => return Some(frame),
        };
        let Ok(text) = serde_json::to_string(&frame) else {
            refuse(
                BoardErrorCode::InvalidInput,
                "could not encode the board request",
            );
            return None;
        };
        let link = self.links.entry(node.clone()).or_insert_with(|| {
            let (requests, rx) = mpsc::channel(MAX_PENDING);
            let worker = caller_authority::spawn(run(
                host.clone(),
                machine.clone(),
                tx.clone(),
                rx,
                self.events.clone(),
            ));
            Link {
                machine,
                requests,
                worker,
                watches: HashMap::new(),
                pending: HashMap::new(),
            }
        });
        match &frame {
            ClientFrame::SubscribeBoard { board_id, .. } => {
                link.retire(board_id);
                link.watches.insert(
                    board_id.clone(),
                    Watch {
                        req_id: req_id.clone(),
                        ready: false,
                        tx: tx.for_subscription(),
                    },
                );
            }
            ClientFrame::UnsubscribeBoard { board_id, .. } => link.retire(board_id),
            _ => {}
        }
        link.pending.insert(req_id.clone(), request);
        if link.requests.try_send((req_id, text)).is_err() {
            link.lost(tx, OpenRefusal::Unreachable);
            self.links.remove(&node);
        }
        None
    }
}

async fn write(socket: &mut WebSocketStream<PeerIo>, msg: Message) -> bool {
    caller_authority::still_allowed()
        && matches!(timeout(IO_TIMEOUT, socket.send(msg)).await, Ok(Ok(())))
}

async fn run(
    host: Arc<dyn WsHost>,
    machine: MachineRef,
    tx: Tx,
    mut rx: mpsc::Receiver<(String, String)>,
    events: mpsc::Sender<Event>,
) {
    let event = |result| Event {
        node: machine.node_id.clone(),
        worker: tokio::task::id(),
        result,
    };
    let opened = async {
        let dialer = host.peer_dialer().ok_or(OpenRefusal::Unreachable)?;
        open_capable(
            &*dialer,
            &machine,
            PEER_PANEL_STREAM_PATH,
            MESH_CAP_UI_REMOTE_BOARD,
        )
        .await
    };
    let (mut socket, peer_v2) = match timeout(IO_TIMEOUT, opened)
        .await
        .unwrap_or(Err(OpenRefusal::Unreachable))
    {
        Ok(opened) => {
            let peer_v2 = opened
                .hello
                .hello
                .capabilities
                .iter()
                .any(|c| c == goat2_host_peer::peer::MESH_CAP_BOARD_V2);
            (opened.socket, peer_v2)
        }
        Err(why) => {
            let _ = events.send(event(Err(why))).await;
            return;
        }
    };
    // Pings prove liveness, but must not keep an unanswered action or unsubscribe forever.
    let mut answers = HashMap::<String, Instant>::new();
    let mut silent_at = Instant::now() + SILENCE;
    loop {
        let deadline = answers
            .values()
            .copied()
            .min()
            .unwrap_or(silent_at)
            .min(silent_at);
        let message = tokio::select! {
            next = rx.recv() => {
                let Some((req_id, mut text)) = next else { return };
                if !peer_v2
                    && let Ok(mut parsed) = serde_json::from_str::<ClientFrame>(&text)
                {
                    match &mut parsed {
                        ClientFrame::SubscribeBoard { v2, .. } if *v2 => {
                            *v2 = false;
                            if let Ok(downgraded) = serde_json::to_string(&parsed) {
                                text = downgraded;
                            }
                        }
                        ClientFrame::BoardAction {
                            action: goat2_contracts::BoardWsAction::Channel { .. },
                            ..
                        } => {
                            let err = HostFrame::command_err(
                                req_id,
                                CommandError {
                                    code: AgentSurfaceErrorCode::FailedPrecondition,
                                    reason: "remote_outdated".into(),
                                    message: "Update the remote machine to use board channels".into(),
                                    retryable: false,
                                    details: None,
                                },
                            );
                            if events.send(event(Ok(Box::new(err)))).await.is_err() {
                                return;
                            }
                            continue;
                        }
                        _ => {}
                    }
                }
                if !write(&mut socket, Message::Text(text.into())).await {
                    break;
                }
                answers.insert(req_id, Instant::now() + SILENCE);
                continue;
            }
            next = tokio::time::timeout_at(deadline, socket.next()) => {
                let Ok(Some(Ok(message))) = next else { break };
                message
            }
        };
        if !caller_authority::still_allowed() {
            break;
        }
        silent_at = Instant::now() + SILENCE;
        let pong = match message {
            Message::Ping(data) => Message::Pong(data),
            Message::Text(text) => match serde_json::from_str::<HostFrame>(&text) {
                Ok(HostFrame::Ping { at }) => {
                    Message::text(serde_json::json!({"type":"pong", "at":at}).to_string())
                }
                Ok(frame @ (HostFrame::BoardUpdate { .. } | HostFrame::CommandResult { .. })) => {
                    if let HostFrame::CommandResult { req_id, .. } = &frame
                        && answers.remove(req_id).is_none()
                    {
                        break;
                    }
                    // The connection loop drains the UI queue. Never block that loop on itself.
                    tx.wait_drained().await;
                    if events.send(event(Ok(Box::new(frame)))).await.is_err() {
                        return;
                    }
                    continue;
                }
                _ => break,
            },
            _ => break,
        };
        if !write(&mut socket, pong).await {
            break;
        }
    }
    let _ = events.send(event(Err(OpenRefusal::Unreachable))).await;
}
