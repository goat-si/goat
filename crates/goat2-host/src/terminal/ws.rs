//! WebSocket glue for the terminal frames (contracts `terminal_*`, `subscribe_terminal`): commands
//! answered with `command_result`, output streams, and one serialized input queue per connection so
//! keystrokes and resizes reach the core in the order they were typed.

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::{
    ClientFrame, CommandValue, HostFrame, TerminalCursor as WireCursor, TerminalExitReason,
    TerminalSummary, ThreadId,
};
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};
use tokio::task::JoinHandle;

use super::service::{TerminalCursor, TerminalError, TerminalEvent, TerminalInfo, TerminalService};
use crate::api::{CommandError, Reason, WsHost, command_error};

pub(crate) type Tx = mpsc::UnboundedSender<Value>;

/// Bytes per `terminal_output` frame while replaying the buffer.
const REPLAY_CHUNK: usize = 64 << 10;
/// Keystroke and resize frames waiting for the core, per connection.
const INPUT_QUEUE: usize = 1024;
/// How long a stream waits for a kept terminal's new shell before it looks again.
const RESTART_WAIT: Duration = Duration::from_secs(30);

enum Input {
    Write(String, Vec<u8>),
    Resize(String, u16, u16),
}

/// Per-connection terminal state.
#[derive(Default)]
pub(crate) struct Conn {
    input: Option<mpsc::Sender<Input>>,
}

fn send(tx: &Tx, frame: HostFrame) {
    if let Ok(value) = serde_json::to_value(frame) {
        let _ = tx.send(value);
    }
}

fn error(tx: &Tx, sub_id: Option<String>, terminal_id: &str, message: impl std::fmt::Display) {
    send(
        tx,
        HostFrame::Error {
            sub_id,
            req_id: None,
            code: "terminal_error".into(),
            message: format!("{terminal_id}: {message}"),
        },
    );
}

fn summary(info: TerminalInfo) -> TerminalSummary {
    TerminalSummary {
        terminal_id: info.address,
        thread_id: ThreadId::from(info.thread_id),
        cwd: info.cwd,
        argv: info.argv,
        title: info.title,
        cols: info.cols,
        rows: info.rows,
        live: info.live,
    }
}

fn command_err(e: TerminalError) -> CommandError {
    let reason = match &e {
        TerminalError::NotOwned(_) => Reason::NotAllowed,
        TerminalError::IdempotencyConflict => Reason::IdempotencyConflict,
        TerminalError::BadAddress(_) | TerminalError::NotAttached(_) | TerminalError::Ended(_) => {
            Reason::InvalidRequest
        }
        TerminalError::Core(super::HcError::Unavailable(_) | super::HcError::Closed) => {
            Reason::NotAvailable
        }
        TerminalError::Core(super::HcError::Rpc { kind, .. }) if kind == "not_found" => {
            Reason::InvalidRequest
        }
        TerminalError::Core(_) => Reason::Internal,
    };
    command_error(reason, e.to_string())
}

/// Handles a terminal frame; any other frame comes back untouched.
pub(crate) fn handle(
    frame: ClientFrame,
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    conn: &mut Conn,
    spawn_sub: &mut dyn FnMut(String, JoinHandle<()>),
) -> Option<ClientFrame> {
    let is_terminal = matches!(
        frame,
        ClientFrame::TerminalOpen { .. }
            | ClientFrame::TerminalList { .. }
            | ClientFrame::TerminalClose { .. }
            | ClientFrame::SubscribeTerminal { .. }
            | ClientFrame::TerminalInput { .. }
            | ClientFrame::TerminalResize { .. }
    );
    if !is_terminal {
        return Some(frame);
    }
    let Some(service) = host.terminals() else {
        if let Some(req_id) = frame_req_id(&frame) {
            send(
                tx,
                HostFrame::command_err(
                    req_id,
                    command_error(
                        Reason::NotAvailable,
                        "terminals are not available in this host",
                    ),
                ),
            );
        } else {
            error(
                tx,
                None,
                "terminal",
                "terminals are not available in this host",
            );
        }
        return None;
    };
    match frame {
        ClientFrame::TerminalOpen {
            req_id,
            client_request_id,
            thread_id,
            cwd,
            shell,
            cols,
            rows,
        } => {
            let (host, tx) = (host.clone(), tx.clone());
            tokio::spawn(async move {
                let reply = open(
                    &*host,
                    &service,
                    &client_request_id,
                    &thread_id,
                    cwd,
                    shell,
                    cols,
                    rows,
                )
                .await;
                send(
                    &tx,
                    match reply {
                        Ok(value) => HostFrame::command_ok(req_id, value),
                        Err(e) => HostFrame::command_err(req_id, e),
                    },
                );
            });
        }
        ClientFrame::TerminalList {
            req_id, thread_id, ..
        } => {
            let tx = tx.clone();
            tokio::spawn(async move {
                send(
                    &tx,
                    match service.list(thread_id.as_str()).await {
                        Ok(list) => HostFrame::command_ok(
                            req_id,
                            CommandValue {
                                thread_id: Some(thread_id),
                                terminals: Some(list.into_iter().map(summary).collect()),
                                ..Default::default()
                            },
                        ),
                        Err(e) => HostFrame::command_err(req_id, command_err(e)),
                    },
                );
            });
        }
        ClientFrame::TerminalClose {
            req_id,
            terminal_id,
            ..
        } => {
            let tx = tx.clone();
            tokio::spawn(async move {
                send(
                    &tx,
                    match service.close(&terminal_id).await {
                        Ok(()) => HostFrame::command_ok(
                            req_id,
                            CommandValue {
                                accepted: Some(true),
                                ..Default::default()
                            },
                        ),
                        Err(e) => HostFrame::command_err(req_id, command_err(e)),
                    },
                );
            });
        }
        ClientFrame::SubscribeTerminal {
            sub_id,
            terminal_id,
            after,
            cols,
            rows,
        } => {
            let after = after.map(|c| TerminalCursor {
                epoch: c.epoch,
                position: c.position,
            });
            let handle = tokio::spawn(stream(
                service,
                tx.clone(),
                sub_id.clone(),
                terminal_id,
                after,
                cols,
                rows,
            ));
            spawn_sub(sub_id, handle);
        }
        ClientFrame::TerminalInput { terminal_id, data } => {
            queue(
                conn,
                &service,
                tx,
                Input::Write(terminal_id, data.into_bytes()),
            );
        }
        ClientFrame::TerminalResize {
            terminal_id,
            cols,
            rows,
        } => {
            queue(conn, &service, tx, Input::Resize(terminal_id, cols, rows));
        }
        _ => unreachable!("checked above"),
    }
    None
}

fn frame_req_id(frame: &ClientFrame) -> Option<String> {
    match frame {
        ClientFrame::TerminalOpen { req_id, .. }
        | ClientFrame::TerminalList { req_id, .. }
        | ClientFrame::TerminalClose { req_id, .. } => Some(req_id.clone()),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
async fn open(
    host: &dyn WsHost,
    service: &TerminalService,
    client_request_id: &str,
    thread_id: &ThreadId,
    cwd: Option<String>,
    shell: Option<Vec<String>>,
    cols: u16,
    rows: u16,
) -> Result<CommandValue, CommandError> {
    if client_request_id.is_empty() {
        return Err(command_error(
            Reason::InvalidRequest,
            "clientRequestId is empty",
        ));
    }
    if cols == 0 || rows == 0 {
        return Err(command_error(
            Reason::InvalidRequest,
            "cols and rows must be at least 1",
        ));
    }
    let card = host
        .store()
        .card(thread_id)
        .ok_or_else(|| command_error(Reason::ThreadNotFound, "thread not found"))?;
    let cwd = cwd.unwrap_or(card.engine.cwd);
    let info = service
        .open_once(
            client_request_id,
            thread_id.as_str(),
            &cwd,
            shell.unwrap_or_default(),
            cols,
            rows,
        )
        .await
        .map_err(command_err)?;
    Ok(CommandValue {
        thread_id: Some(thread_id.clone()),
        terminal: Some(summary(info)),
        ..Default::default()
    })
}

fn queue(conn: &mut Conn, service: &Arc<TerminalService>, tx: &Tx, input: Input) {
    let sender = conn.input.get_or_insert_with(|| {
        let (sender, mut rx) = mpsc::channel::<Input>(INPUT_QUEUE);
        let (service, tx) = (service.clone(), tx.clone());
        tokio::spawn(async move {
            while let Some(input) = rx.recv().await {
                let (terminal_id, result) = match input {
                    Input::Write(id, bytes) => {
                        let r = service.write(&id, &bytes).await;
                        (id, r)
                    }
                    Input::Resize(id, cols, rows) => {
                        let r = service.resize(&id, cols, rows).await;
                        (id, r)
                    }
                };
                if let Err(e) = result {
                    error(&tx, None, &terminal_id, e);
                }
            }
        });
        sender
    });
    if let Err(mpsc::error::TrySendError::Full(input)) = sender.try_send(input) {
        let id = match input {
            Input::Write(id, _) | Input::Resize(id, ..) => id,
        };
        error(
            tx,
            None,
            &id,
            "input dropped: the terminal core is not keeping up",
        );
    }
}

fn exit_frame(sub_id: &str, terminal_id: &str, reason: &Value) -> HostFrame {
    let word = reason["reason"].as_str().unwrap_or("exited");
    HostFrame::TerminalExited {
        sub_id: sub_id.to_string(),
        terminal_id: terminal_id.to_string(),
        reason: serde_json::from_value::<TerminalExitReason>(json!(word))
            .unwrap_or_else(|_| TerminalExitReason::Unknown(word.to_string())),
        exit_code: reason["exit_code"]
            .as_i64()
            .and_then(|c| i32::try_from(c).ok()),
        signal: reason["signal"]
            .as_i64()
            .and_then(|c| i32::try_from(c).ok()),
    }
}

/// Sends buffered output from `pos` to the end of what the buffer holds.
fn catch_up(
    service: &TerminalService,
    tx: &Tx,
    sub_id: &str,
    terminal_id: &str,
    epoch: u64,
    pos: &mut u64,
) -> Result<(), TerminalError> {
    loop {
        let read = service.read(
            terminal_id,
            Some(TerminalCursor {
                epoch,
                position: *pos,
            }),
            REPLAY_CHUNK,
        )?;
        let read = read.read;
        if !read.data.is_empty() || read.gap {
            send(
                tx,
                HostFrame::TerminalOutput {
                    sub_id: sub_id.to_string(),
                    terminal_id: terminal_id.to_string(),
                    cursor: WireCursor {
                        epoch,
                        position: read.position,
                    },
                    data: String::from_utf8_lossy(&read.data).into_owned(),
                    gap: read.gap.then_some(true),
                    reset: None,
                },
            );
        }
        let moved = read.position != *pos;
        *pos = read.position;
        if read.eof || !moved {
            return Ok(());
        }
    }
}

async fn stream(
    service: Arc<TerminalService>,
    tx: Tx,
    sub_id: String,
    terminal_id: String,
    mut after: Option<TerminalCursor>,
    cols: u16,
    rows: u16,
) {
    let mut reconnects = 0;
    'attach: loop {
        let sub = match service
            .subscribe(&terminal_id, after, REPLAY_CHUNK, cols, rows)
            .await
        {
            Ok(sub) => sub,
            Err(e) => return error(&tx, Some(sub_id), &terminal_id, e),
        };
        let epoch = sub.read.epoch;
        let first = sub.read.read;
        send(
            &tx,
            HostFrame::TerminalOutput {
                sub_id: sub_id.clone(),
                terminal_id: terminal_id.clone(),
                cursor: WireCursor {
                    epoch,
                    position: first.position,
                },
                data: String::from_utf8_lossy(&first.data).into_owned(),
                gap: first.gap.then_some(true),
                reset: sub.read.reset.then_some(true),
            },
        );
        let mut pos = first.position;
        if !first.eof && catch_up(&service, &tx, &sub_id, &terminal_id, epoch, &mut pos).is_err() {
            return;
        }
        let mut events = sub.events;
        let ended = match sub.exited {
            Some(reason) => Some(reason),
            None => loop {
                match events.recv().await {
                    Ok(TerminalEvent::Output { start, end, data }) => {
                        if end <= pos {
                            continue;
                        }
                        if start == pos {
                            send(
                                &tx,
                                HostFrame::TerminalOutput {
                                    sub_id: sub_id.clone(),
                                    terminal_id: terminal_id.clone(),
                                    cursor: WireCursor {
                                        epoch,
                                        position: end,
                                    },
                                    data: String::from_utf8_lossy(&data).into_owned(),
                                    gap: None,
                                    reset: None,
                                },
                            );
                            pos = end;
                        } else if catch_up(&service, &tx, &sub_id, &terminal_id, epoch, &mut pos)
                            .is_err()
                        {
                            return;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(_)) => {
                        if catch_up(&service, &tx, &sub_id, &terminal_id, epoch, &mut pos).is_err()
                        {
                            return;
                        }
                    }
                    Ok(TerminalEvent::Exited { reason }) => break Some(reason),
                    Ok(TerminalEvent::Resized { .. } | TerminalEvent::Restarted) => {}
                    Err(broadcast::error::RecvError::Closed) => break None,
                }
            },
        };
        let Some(reason) = ended else { return };
        // The last output first, then the end.
        if catch_up(&service, &tx, &sub_id, &terminal_id, epoch, &mut pos).is_err() {
            return;
        }
        send(&tx, exit_frame(&sub_id, &terminal_id, &reason));
        after = Some(TerminalCursor {
            epoch,
            position: pos,
        });
        match reason["reason"].as_str() {
            // A kept terminal: the core starts a new shell; follow it into the new attach.
            Some("signaled") => loop {
                match tokio::time::timeout(RESTART_WAIT, events.recv()).await {
                    Ok(Ok(TerminalEvent::Restarted)) | Err(_) => continue 'attach,
                    Ok(Err(broadcast::error::RecvError::Closed)) => continue 'attach,
                    Ok(_) => {}
                }
            },
            Some("core_disconnected") if reconnects < 3 => {
                reconnects += 1;
                continue 'attach;
            }
            _ => return,
        }
    }
}
