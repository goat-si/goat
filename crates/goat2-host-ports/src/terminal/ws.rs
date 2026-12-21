//! WebSocket glue for the terminal frames (contracts `terminal_*`, `subscribe_terminal`): commands
//! answered with `command_result`, output streams, and one serialized input queue per connection so
//! keystrokes and resizes reach the core in the order they were typed.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use goat2_contracts::{ClientFrame, CommandValue, HostFrame, TerminalSummary, ThreadId, limits};
use tokio::sync::{Notify, mpsc};
use tokio::task::JoinHandle;

use super::service::{TerminalCursor, TerminalError, TerminalInfo, TerminalService};
use crate::api::{CommandError, Reason, WsHost, command_error};

pub mod binary;
mod output;
mod reconnect;
use output::{Out, stream};

pub type Tx = mpsc::UnboundedSender<crate::ws::Tagged>;

/// Bytes per `terminal_output` frame while replaying the buffer.
const REPLAY_CHUNK: usize = 64 << 10;
/// Keystroke and resize frames waiting for the core, per connection.
pub const INPUT_QUEUE: usize = 1024;
/// The one notice of an overflow episode, after the terminal id (web `TERMINAL_INPUT_OVERFLOW`).
pub const INPUT_OVERFLOW: &str =
    ": input dropped: the terminal core is not keeping up; type or paste it again";
/// How long a stream waits for a kept terminal's new shell before it looks again.
const RESTART_WAIT: Duration = if cfg!(any(test, feature = "test-support")) {
    Duration::from_millis(300)
} else {
    Duration::from_secs(30)
};

enum Input {
    Write(String, Vec<u8>),
    Resize(String, u16, u16),
}

/// A resize that found the input queue full, kept in its place in the input order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Parked {
    cols: u16,
    rows: u16,
    /// How many inputs the connection had queued before this resize: the input task applies it
    /// only once it has taken all of them, so it never lands ahead of earlier input.
    after: u64,
    /// Parking order, so sizes parked behind the same input keep the order they came in.
    order: u64,
}

/// The latest size per terminal that found the input queue full. A resize is never dropped like a
/// keystroke: it waits here, superseding older ones, and reaches the core right after the input
/// queued before it (or ahead of the next input for that terminal, whichever comes first).
type PendingSizes = Arc<Mutex<HashMap<String, Parked>>>;

fn sizes(pending: &PendingSizes) -> MutexGuard<'_, HashMap<String, Parked>> {
    pending.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Frames of terminal output a connection holds for its socket, across all its subscriptions.
pub const TERMINAL_FRAMES: usize = 64;

/// Per-connection terminal state.
pub struct Conn {
    input: Option<mpsc::Sender<Input>>,
    /// Terminals whose input was stopped after the queue overflowed: nothing more is typed into them
    /// (a key lost in the middle of a command line could change what it does) until a new view
    /// subscribes and the queue has drained. The overflow sent one error frame; what follows in the
    /// episode is dropped quietly.
    stopped: HashSet<String>,
    /// Stopped terminals a new view asked for while the core was still behind: their input is
    /// taken again once the queue has drained. The web client resubscribes as soon as it sees the
    /// notice, so ending the episode at once would print it again on every key of a long stall.
    resume: HashSet<String>,
    /// Sizes that did not fit in the input queue ([PendingSizes]).
    pending: PendingSizes,
    /// Wakes the input task for [Self::pending] when no queued input would.
    wake: Arc<Notify>,
    /// Inputs put into the queue so far (the input task counts the ones it took the same way).
    sent: u64,
    /// Resizes parked so far ([Parked::order]).
    parks: u64,
    /// The connection's bounded queue of terminal output frames ([TERMINAL_FRAMES]).
    frames: mpsc::Sender<crate::ws::TaggedTerminal>,
}

impl Conn {
    pub fn new(frames: mpsc::Sender<crate::ws::TaggedTerminal>) -> Self {
        Self {
            input: None,
            stopped: HashSet::new(),
            resume: HashSet::new(),
            pending: PendingSizes::default(),
            wake: Arc::new(Notify::new()),
            sent: 0,
            parks: 0,
            frames,
        }
    }

    /// Nothing waits for the core: every queued frame has been taken.
    fn drained(&self) -> bool {
        self.input
            .as_ref()
            .is_none_or(|sender| sender.capacity() == sender.max_capacity())
    }

    /// A new view of the terminal: input to it is taken again, at once if the queue has drained,
    /// otherwise once it has.
    fn resume_input(&mut self, terminal_id: &str) {
        if !self.stopped.contains(terminal_id) {
            return;
        }
        if self.drained() {
            self.stopped.remove(terminal_id);
            self.resume.remove(terminal_id);
        } else {
            self.resume.insert(terminal_id.to_owned());
        }
    }
}

fn send(tx: &Tx, frame: HostFrame) {
    if let Ok(value) = serde_json::to_value(frame) {
        let _ = tx.send((value, None));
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

/// v1's grid bounds; `None` when the size is acceptable.
pub fn grid_problem(cols: u16, rows: u16) -> Option<&'static str> {
    if cols == 0 || rows == 0 {
        Some("cols and rows must be at least 1")
    } else if cols > limits::TERMINAL_COLS_MAX || rows > limits::TERMINAL_ROWS_MAX {
        Some("cols must be at most 1000 and rows at most 500")
    } else {
        None
    }
}

/// v1's input bounds, counted in UTF-16 units like a JavaScript string. The message never
/// repeats the data: it may be a password.
pub fn input_problem(data: &str) -> Option<&'static str> {
    if data.is_empty() {
        Some("terminal input is empty")
    } else if data.len() > limits::TERMINAL_INPUT_MAX_UTF16
        && data.encode_utf16().count() > limits::TERMINAL_INPUT_MAX_UTF16
    {
        Some("terminal input is longer than 65536 characters; send it in parts")
    } else {
        None
    }
}

pub fn summary(info: TerminalInfo) -> TerminalSummary {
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

pub fn command_err(e: TerminalError) -> CommandError {
    command_error(reason(&e), e.to_string())
}

fn reason(e: &TerminalError) -> Reason {
    match e {
        TerminalError::NotOwned(_)
        | TerminalError::NotRestartable(_)
        | TerminalError::NotLeaseHolder { .. } => Reason::NotAllowed,
        TerminalError::IdempotencyConflict => Reason::IdempotencyConflict,
        TerminalError::BadAddress(_) | TerminalError::NotAttached(_) | TerminalError::Ended(_) => {
            Reason::InvalidRequest
        }
        TerminalError::Cwd(_) => Reason::InvalidRequest,
        TerminalError::Core(super::HcError::PermissionDenied(_)) => Reason::NotAllowed,
        TerminalError::Core(super::HcError::Unavailable(_) | super::HcError::Closed) => {
            Reason::NotAvailable
        }
        TerminalError::Core(super::HcError::Rpc { kind, .. }) if kind == "not_found" => {
            Reason::InvalidRequest
        }
        TerminalError::Core(_) | TerminalError::Tui(_) => Reason::Internal,
        // Only an MCP call of the Pool's main bot carries a brain deadline.
        TerminalError::BrainDeadline => Reason::NotAllowed,
        // The rerun's own reason; the message says the old terminal is gone.
        TerminalError::RestartFailed(_, cause) => reason(cause),
    }
}

/// Handles a terminal frame; any other frame comes back untouched.
pub fn handle(
    frame: ClientFrame,
    host: &Arc<dyn WsHost>,
    tx: &Tx,
    conn: &mut Conn,
    spawn_sub: &mut dyn FnMut(String, JoinHandle<()>, Option<Arc<AtomicBool>>),
) -> Option<ClientFrame> {
    let is_terminal = matches!(
        frame,
        ClientFrame::TerminalOpen { .. }
            | ClientFrame::TerminalList { .. }
            | ClientFrame::TerminalClose { .. }
            | ClientFrame::TerminalClear { .. }
            | ClientFrame::TerminalRestart { .. }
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
            ..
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
        } => accept(tx, req_id, async move { service.close(&terminal_id).await }),
        ClientFrame::TerminalClear {
            req_id,
            terminal_id,
            ..
        } => accept(tx, req_id, async move { service.clear(&terminal_id).await }),
        ClientFrame::TerminalRestart {
            req_id,
            client_request_id,
            terminal_id,
            cols,
            rows,
            ..
        } => {
            let (host, tx) = (host.clone(), tx.clone());
            tokio::spawn(async move {
                let reply = restart(
                    &*host,
                    &service,
                    &client_request_id,
                    &terminal_id,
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
        ClientFrame::SubscribeTerminal {
            sub_id,
            terminal_id,
            after,
            cols,
            rows,
            resize_notifications,
            ..
        } => {
            if let Some(problem) = grid_problem(cols, rows) {
                error(tx, Some(sub_id), &terminal_id, problem);
                return None;
            }
            // A new view may type again into a terminal whose input was stopped.
            conn.resume_input(&terminal_id);
            let after = after.map(|c| TerminalCursor {
                epoch: c.epoch,
                position: c.position,
            });
            let live = Arc::new(AtomicBool::new(true));
            let out = Out {
                frames: conn.frames.clone(),
                live: live.clone(),
                sub_id: sub_id.clone(),
                terminal_id,
                resizes: resize_notifications == Some(true),
            };
            let handle = tokio::spawn(stream(service, out, after, cols, rows));
            spawn_sub(sub_id, handle, Some(live));
        }
        ClientFrame::TerminalInput {
            terminal_id, data, ..
        } => {
            if let Some(problem) = input_problem(&data) {
                error(tx, None, &terminal_id, problem);
                return None;
            }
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
            ..
        } => {
            if let Some(problem) = grid_problem(cols, rows) {
                error(tx, None, &terminal_id, problem);
                return None;
            }
            queue(conn, &service, tx, Input::Resize(terminal_id, cols, rows));
        }
        _ => unreachable!("checked above"),
    }
    None
}

/// Answers `accepted` once `done` succeeds.
fn accept(
    tx: &Tx,
    req_id: String,
    done: impl std::future::Future<Output = Result<(), TerminalError>> + Send + 'static,
) {
    let tx = tx.clone();
    tokio::spawn(async move {
        send(
            &tx,
            match done.await {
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

fn frame_req_id(frame: &ClientFrame) -> Option<String> {
    match frame {
        ClientFrame::TerminalOpen { req_id, .. }
        | ClientFrame::TerminalList { req_id, .. }
        | ClientFrame::TerminalClose { req_id, .. }
        | ClientFrame::TerminalClear { req_id, .. }
        | ClientFrame::TerminalRestart { req_id, .. } => Some(req_id.clone()),
        _ => None,
    }
}

/// `terminal_restart`: the checks of `terminal_open`, then the restarted terminal (a new id) with
/// the environment `terminal_open` gives its thread.
pub async fn restart(
    host: &dyn WsHost,
    service: &TerminalService,
    client_request_id: &str,
    terminal_id: &str,
    cols: u16,
    rows: u16,
) -> Result<CommandValue, CommandError> {
    restart_in_cwd(
        host,
        service,
        client_request_id,
        terminal_id,
        cols,
        rows,
        None,
    )
    .await
}

pub async fn restart_in_cwd(
    host: &dyn WsHost,
    service: &TerminalService,
    client_request_id: &str,
    terminal_id: &str,
    cols: u16,
    rows: u16,
    cwd_override: Option<&str>,
) -> Result<CommandValue, CommandError> {
    if client_request_id.is_empty() {
        return Err(command_error(
            Reason::InvalidRequest,
            "clientRequestId is empty",
        ));
    }
    if let Some(problem) = grid_problem(cols, rows) {
        return Err(command_error(Reason::InvalidRequest, problem));
    }
    let (info, deduped) = service
        .restart_once_in_cwd(
            client_request_id,
            terminal_id,
            cols,
            rows,
            cwd_override,
            |thread_id| {
                let card = host.store().card(&ThreadId::from(thread_id));
                workspace_env_for_data_dir(card.and_then(|card| card.workspace), service.data_dir())
            },
        )
        .await
        .map_err(command_err)?;
    Ok(CommandValue {
        thread_id: Some(ThreadId::from(info.thread_id.clone())),
        terminal: Some(Box::new(summary(info))),
        deduped: deduped.then_some(true),
        ..Default::default()
    })
}

/// v1 projectScriptRuntimeEnv plus `GOAT_SCRATCH` on every drawer terminal
/// (`useThreadTerminalActions.ts:110`), from the thread's workspace: root is v1's
/// `project.workspaceRoot`, `worktreePath` v1's `worktreePath`, and `GOAT_SCRATCH` is resolved
/// consistently with `worktree/directory.rs`. Empty for a thread without a workspace.
pub fn workspace_env_with_options(
    workspace: Option<goat2_contracts::ThreadWorkspace>,
    home: Option<&std::path::Path>,
    data_dir: &std::path::Path,
) -> std::collections::BTreeMap<String, String> {
    let Some(w) = workspace else {
        return std::collections::BTreeMap::new();
    };
    let mut env: std::collections::BTreeMap<String, String> =
        crate::worktree::setup_script::project_script_runtime_env(
            std::path::Path::new(&w.root),
            w.worktree_path.as_deref().map(std::path::Path::new),
        )
        .into_iter()
        .collect();
    let scratch_target = w
        .worktree_path
        .as_deref()
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .unwrap_or(&w.root);
    if !scratch_target.trim().is_empty()
        && let Ok(scratch_dir) = crate::worktree::directory::resolve_worktree_scratch_dir(
            home,
            &data_dir.join("worktrees"),
            std::path::Path::new(scratch_target),
        )
    {
        let _ = std::fs::create_dir_all(&scratch_dir);
        env.insert(
            "GOAT_SCRATCH".to_owned(),
            scratch_dir.to_string_lossy().into_owned(),
        );
    }
    env
}

fn workspace_env_for_data_dir(
    workspace: Option<goat2_contracts::ThreadWorkspace>,
    data_dir: &std::path::Path,
) -> std::collections::BTreeMap<String, String> {
    let home = goat2_engine_api::home::home_dir();
    workspace_env_with_options(workspace, home.as_deref(), data_dir)
}

pub fn workspace_env(
    workspace: Option<goat2_contracts::ThreadWorkspace>,
    data_dir: &std::path::Path,
) -> std::collections::BTreeMap<String, String> {
    workspace_env_for_data_dir(workspace, data_dir)
}

#[allow(clippy::too_many_arguments)]
pub async fn open(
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
    if let Some(problem) = grid_problem(cols, rows) {
        return Err(command_error(Reason::InvalidRequest, problem));
    }
    let card = host
        .store()
        .card(thread_id)
        .ok_or_else(|| command_error(Reason::ThreadNotFound, "thread not found"))?;
    let resolved_cwd = crate::worktree::wiring::resolve_thread_cwd(&card)
        .await
        .map_err(crate::ws::remote_panel::validate::thread_cwd_error)?;
    let cwd = cwd.unwrap_or(resolved_cwd);
    let env = workspace_env_for_data_dir(card.workspace, service.data_dir());
    let (info, deduped) = service
        .open_once(
            client_request_id,
            thread_id.as_str(),
            &cwd,
            shell.unwrap_or_default(),
            env,
            cols,
            rows,
        )
        .await
        .map_err(command_err)?;
    Ok(CommandValue {
        thread_id: Some(thread_id.clone()),
        terminal: Some(Box::new(summary(info))),
        deduped: deduped.then_some(true),
        ..Default::default()
    })
}

fn queue(conn: &mut Conn, service: &Arc<TerminalService>, tx: &Tx, input: Input) {
    let id = match &input {
        Input::Write(id, _) | Input::Resize(id, ..) => id.clone(),
    };
    // Only keystrokes stop in an overflow episode (a lost key can change a command line); a resize
    // only sets the grid, so it always goes through.
    if matches!(input, Input::Write(..)) && conn.stopped.contains(&id) {
        if !(conn.resume.contains(&id) && conn.drained()) {
            return;
        }
        conn.stopped.remove(&id);
        conn.resume.remove(&id);
    }
    let (pending, wake) = (conn.pending.clone(), conn.wake.clone());
    let sender = conn.input.get_or_insert_with(|| {
        let (sender, mut rx) = mpsc::channel::<Input>(INPUT_QUEUE);
        let (service, tx, pending, wake) =
            (service.clone(), tx.clone(), pending.clone(), wake.clone());
        tokio::spawn(async move {
            run_input(&mut rx, &pending, &wake, |input| {
                let (service, tx) = (service.clone(), tx.clone());
                async move {
                    match input {
                        Input::Write(id, bytes) => {
                            // Preserve strict FIFO ordering across user input and DEC 9001 DECRPM
                            // responses; a lease refusal on user data must not drop subsequent
                            // lease-exempt DEC 9001 responses in the same frame.
                            for segment in super::partition_dec9001_input_segments(&bytes) {
                                let res = match segment {
                                    super::Dec9001InputSegment::AutomaticDec9001Response(seg) => {
                                        service.write_automatic_input(&id, seg).await
                                    }
                                    super::Dec9001InputSegment::UserData(seg) => {
                                        service.write(&id, seg).await
                                    }
                                };
                                match res {
                                    Ok(()) => {}
                                    // v1 Manager.ts:2701-2702 (write): an exited terminal takes no
                                    // input and says nothing; the drawer already shows it ended.
                                    Err(TerminalError::Ended(_)) => break,
                                    Err(e @ TerminalError::NotLeaseHolder { .. }) => {
                                        error(&tx, None, &id, e);
                                    }
                                    Err(e) => {
                                        error(&tx, None, &id, e);
                                        break;
                                    }
                                }
                            }
                        }
                        Input::Resize(id, cols, rows) => {
                            match service.resize(&id, cols, rows).await {
                                // v1 Manager.ts:2748-2755 (resize): an exited terminal takes no resize.
                                Ok(()) | Err(TerminalError::Ended(_)) => {}
                                Err(e) => error(&tx, None, &id, e),
                            }
                        }
                    }
                }
            })
            .await;
        });
        sender
    });
    // A size still parked for this terminal goes first, so later input never passes it; a newer
    // size replaces it. If it still does not fit, a keystroke behind it does not go either.
    let waiting = sizes(&pending).remove(&id);
    let mut blocked = false;
    if let Some(parked) = waiting
        && matches!(input, Input::Write(..))
    {
        match sender.try_send(Input::Resize(id.clone(), parked.cols, parked.rows)) {
            Ok(()) => conn.sent += 1,
            Err(mpsc::error::TrySendError::Full(_)) => {
                sizes(&pending).insert(id.clone(), parked);
                blocked = true;
            }
            // The input task is gone with its connection.
            Err(mpsc::error::TrySendError::Closed(_)) => return,
        }
    }
    if let Input::Resize(_, cols, rows) = input {
        match sender.try_send(input) {
            Ok(()) => conn.sent += 1,
            Err(mpsc::error::TrySendError::Full(_)) => {
                let order = conn.parks;
                conn.parks += 1;
                let after = conn.sent;
                sizes(&pending).insert(
                    id,
                    Parked {
                        cols,
                        rows,
                        after,
                        order,
                    },
                );
                // The input task may have taken everything since: make sure it looks again.
                wake.notify_one();
            }
            Err(mpsc::error::TrySendError::Closed(_)) => {}
        }
        return;
    }
    let full = blocked
        || match sender.try_send(input) {
            Ok(()) => {
                conn.sent += 1;
                false
            }
            Err(mpsc::error::TrySendError::Full(_)) => true,
            Err(mpsc::error::TrySendError::Closed(_)) => false,
        };
    if full {
        conn.stopped.insert(id.clone());
        send(
            tx,
            HostFrame::Error {
                sub_id: None,
                req_id: None,
                code: "terminal_error".into(),
                message: format!("{id}{INPUT_OVERFLOW}"),
            },
        );
    }
}

/// The connection's input task: queued input in order, each parked size ([PendingSizes]) right
/// after the last input that was queued before it.
async fn run_input<F, Fut>(
    rx: &mut mpsc::Receiver<Input>,
    pending: &PendingSizes,
    wake: &Notify,
    mut apply: F,
) where
    F: FnMut(Input) -> Fut,
    Fut: Future<Output = ()>,
{
    let mut taken: u64 = 0;
    loop {
        tokio::select! {
            biased;
            input = rx.recv() => match input {
                Some(input) => {
                    apply(input).await;
                    taken += 1;
                }
                None => return,
            },
            () = wake.notified() => {}
        }
        let mut due: Vec<(String, Parked)> = {
            let mut parked = sizes(pending);
            let ids: Vec<String> = parked
                .iter()
                .filter(|(_, p)| p.after <= taken)
                .map(|(id, _)| id.clone())
                .collect();
            ids.into_iter()
                .filter_map(|id| parked.remove(&id).map(|p| (id, p)))
                .collect()
        };
        due.sort_by_key(|(_, p)| p.order);
        for (id, p) in due {
            apply(Input::Resize(id, p.cols, p.rows)).await;
        }
    }
}

#[cfg(all(test, unix))]
mod tests;

#[cfg(test)]
mod windows_env_tests;
