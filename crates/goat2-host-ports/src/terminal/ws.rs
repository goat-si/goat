//! WebSocket glue for the terminal frames (contracts `terminal_*`, `subscribe_terminal`): commands
//! answered with `command_result`, output streams, and one serialized input queue per connection so
//! keystrokes and resizes reach the core in the order they were typed.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use goat2_contracts::{
    ClientFrame, CommandValue, HostFrame, TerminalCursor as WireCursor, TerminalExitReason,
    TerminalSummary, ThreadId, limits,
};
use serde_json::{Value, json};
use tokio::sync::{Notify, broadcast, mpsc};
use tokio::task::JoinHandle;

use super::history::HistoryRead;
use super::service::{
    AttachHandle, GridChange, Subscription, TerminalCursor, TerminalError, TerminalEvent,
    TerminalInfo, TerminalService,
};
use crate::api::{CommandError, Reason, WsHost, command_error};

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
    frames: mpsc::Sender<crate::ws::Tagged>,
}

impl Conn {
    pub fn new(frames: mpsc::Sender<crate::ws::Tagged>) -> Self {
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
        TerminalError::NotOwned(_) | TerminalError::NotRestartable(_) => Reason::NotAllowed,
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
        terminal: Some(summary(info)),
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

fn home_dir_from_env_for(
    home: Option<std::ffi::OsString>,
    userprofile: Option<std::ffi::OsString>,
    windows: bool,
) -> Option<std::path::PathBuf> {
    home.filter(|s| !s.is_empty())
        .or_else(|| {
            if windows {
                userprofile.filter(|s| !s.is_empty())
            } else {
                None
            }
        })
        .map(std::path::PathBuf::from)
}

fn workspace_env_for_data_dir(
    workspace: Option<goat2_contracts::ThreadWorkspace>,
    data_dir: &std::path::Path,
) -> std::collections::BTreeMap<String, String> {
    let home = home_dir_from_env_for(
        std::env::var_os("HOME"),
        std::env::var_os("USERPROFILE"),
        cfg!(windows),
    );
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
        terminal: Some(summary(info)),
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
                    match result {
                        // v1 Manager.ts:2701-2702 (write) and :2748-2755 (resize): an exited
                        // terminal takes no input and says nothing; the drawer already shows it ended.
                        Ok(()) | Err(TerminalError::Ended(_)) => {}
                        Err(e) => error(&tx, None, &terminal_id, e),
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

/// One subscription's frames: through the connection's bounded terminal queue, so a slow client makes
/// the stream wait (and later catch up from the buffer) instead of growing host memory.
struct Out {
    frames: mpsc::Sender<crate::ws::Tagged>,
    /// This subscription is still current ([crate::ws::Sub]): it stops sending once it is not.
    live: Arc<AtomicBool>,
    sub_id: String,
    terminal_id: String,
    /// The client asked for `terminal_resized` frames (`resizeNotifications` on `subscribe_terminal`).
    resizes: bool,
}

impl Out {
    async fn send(&self, frame: HostFrame) -> bool {
        if !self.live.load(Ordering::SeqCst) {
            return false;
        }
        match serde_json::to_value(frame) {
            Ok(value) => self
                .frames
                .send((value, Some(self.live.clone())))
                .await
                .is_ok(),
            Err(_) => false,
        }
    }

    /// An error for this subscription, in order with its output.
    async fn error(&self, message: impl std::fmt::Display) {
        let _ = self
            .send(HostFrame::Error {
                sub_id: Some(self.sub_id.clone()),
                req_id: None,
                code: "terminal_error".into(),
                message: format!("{}: {message}", self.terminal_id),
            })
            .await;
    }

    async fn output(&self, epoch: u64, read: &HistoryRead, reset: bool) -> bool {
        self.send(HostFrame::TerminalOutput {
            sub_id: self.sub_id.clone(),
            terminal_id: self.terminal_id.clone(),
            cursor: WireCursor {
                epoch,
                position: read.position,
            },
            data: String::from_utf8_lossy(&read.data).into_owned(),
            gap: read.gap.then_some(true),
            reset: reset.then_some(true),
        })
        .await
    }

    /// The terminal's grid, for a client that asked for it, unless a newer one of this attach was
    /// sent already (`sent`: the last `seq` sent); true when the stream may go on.
    async fn resized(&self, grid: GridChange, sent: &mut Option<u64>) -> bool {
        if !self.resizes || sent.is_some_and(|seq| seq >= grid.seq) {
            return true;
        }
        *sent = Some(grid.seq);
        self.send(HostFrame::TerminalResized {
            sub_id: self.sub_id.clone(),
            terminal_id: self.terminal_id.clone(),
            cols: grid.cols,
            rows: grid.rows,
        })
        .await
    }

    /// Everything the attach's buffer holds after `at`. Output always comes from the buffer, so a
    /// frame never splits a character and never mixes attaches; a cursor a clear made stale is a reset.
    async fn drain(&self, attach: &AttachHandle, at: &mut TerminalCursor) -> bool {
        self.drain_to(attach, at, None).await
    }

    /// [`Self::drain`], but no further than `until`: output after a resize goes out after that
    /// resize's frame, so the client parses it under its grid. An `until` of another epoch is from
    /// before a clear this stream already read past (events arrive in order): nothing to send.
    async fn drain_to(
        &self,
        attach: &AttachHandle,
        at: &mut TerminalCursor,
        until: Option<TerminalCursor>,
    ) -> bool {
        loop {
            let max = match until {
                Some(u) if u.epoch == at.epoch => {
                    if at.position >= u.position {
                        return true;
                    }
                    usize::try_from(u.position - at.position)
                        .unwrap_or(REPLAY_CHUNK)
                        .min(REPLAY_CHUNK)
                }
                // A clear this stream has not read yet (epochs only grow): a reset read from the
                // new buffer's start (position 0 after a clear), no further than `until`.
                Some(u) if u.epoch > at.epoch => usize::try_from(u.position)
                    .unwrap_or(REPLAY_CHUNK)
                    .min(REPLAY_CHUNK),
                Some(_) => return true,
                None => REPLAY_CHUNK,
            };
            let r = attach.read(Some(*at), max);
            // The buffer moved on to a later clear than `until`'s: those bytes belong after
            // events this stream has not handled yet (its `Cleared`, a resize), which send them.
            if until.is_some_and(|u| r.epoch != u.epoch) {
                return true;
            }
            if (!r.read.data.is_empty() || r.read.gap || r.reset)
                && !self.output(r.epoch, &r.read, r.reset).await
            {
                return false;
            }
            let moved = r.reset || r.read.position != at.position;
            *at = TerminalCursor {
                epoch: r.epoch,
                position: r.read.position,
            };
            if r.read.eof || !moved {
                return true;
            }
        }
    }
}

/// What a stream does after a kept terminal lost its program.
enum AfterLoss {
    /// A newer attach to follow (the new shell).
    Follow(Subscription),
    /// The terminal's end for good (the core finished it, or it is no longer GOAT's): the reason.
    Final(Value),
    Stop,
}

/// Waits for the new shell: on the core's `restarted` (remembered on the attach if it came early), or
/// by asking the core every [`RESTART_WAIT`]. Sends nothing while it waits.
async fn wait_for_new_shell(
    service: &TerminalService,
    out: &Out,
    attach: &AttachHandle,
    events: &mut broadcast::Receiver<TerminalEvent>,
    cols: u16,
    rows: u16,
) -> AfterLoss {
    loop {
        // A `restarted` is used once; every later look at the core waits a full RESTART_WAIT (or the
        // next `restarted`), so a core that restarts and loses the shell again is not hammered.
        if !attach.take_restart_seen() {
            let woke = tokio::time::timeout(RESTART_WAIT, async {
                loop {
                    match events.recv().await {
                        Ok(TerminalEvent::Restarted) | Err(broadcast::error::RecvError::Closed) => {
                            return None;
                        }
                        // The core finished it (keep turned off, the person closed it): final now.
                        Ok(TerminalEvent::Finished { reason }) => return Some(reason),
                        // A person took it over while the shell restarted.
                        Ok(TerminalEvent::Exited { reason }) if reason["reason"] == "not_owned" => {
                            return Some(reason);
                        }
                        _ => {}
                    }
                }
            })
            .await;
            if let Ok(Some(reason)) = woke {
                return AfterLoss::Final(reason);
            }
            attach.take_restart_seen();
        }
        match service.record(&out.terminal_id).await {
            Ok(info) if !info.live => return AfterLoss::Final(final_reason(&info)),
            Ok(_) => {}
            Err(TerminalError::NotOwned(_)) => {
                return AfterLoss::Final(json!({"reason": "not_owned"}));
            }
            Err(e) => {
                out.error(e).await;
                return AfterLoss::Stop;
            }
        }
        match service
            .subscribe(&out.terminal_id, None, REPLAY_CHUNK, cols, rows)
            .await
        {
            Ok(sub) if sub.attach.id() != attach.id() => return AfterLoss::Follow(sub),
            Ok(_) => {}
            Err(e) => {
                out.error(e).await;
                return AfterLoss::Stop;
            }
        }
    }
}

fn final_reason(info: &TerminalInfo) -> Value {
    json!({"reason": info.reason.as_deref().unwrap_or("exited"), "exit_code": info.exit_code, "signal": info.signal})
}

async fn stream(
    service: Arc<TerminalService>,
    out: Out,
    after: Option<TerminalCursor>,
    cols: u16,
    rows: u16,
) {
    let mut pending: Option<Subscription> = None;
    let mut after = after;
    let mut disconnects = 0u32;
    // The attach whose end was already reported: never report it again.
    let mut reported: Option<u64> = None;
    loop {
        let sub = match pending.take() {
            Some(sub) => sub,
            None => match service
                .subscribe(&out.terminal_id, after, REPLAY_CHUNK, cols, rows)
                .await
            {
                Ok(sub) => sub,
                Err(e) => return out.error(e).await,
            },
        };
        let attach = sub.attach.clone();
        if reported == Some(attach.id()) {
            // Reattaching gave back the attach already reported (the core says the terminal is not
            // live, or it cannot attach yet): ask the core what became of it.
            match service.record(&out.terminal_id).await {
                Ok(info) if !info.live => {
                    let _ = out
                        .send(exit_frame(
                            &out.sub_id,
                            &out.terminal_id,
                            &final_reason(&info),
                        ))
                        .await;
                    return;
                }
                Ok(_) if disconnects < 3 => {
                    disconnects += 1;
                    tokio::time::sleep(Duration::from_millis(250 * u64::from(disconnects))).await;
                    continue;
                }
                Ok(_) => return out.error("could not attach again to the terminal").await,
                Err(e) => return out.error(e).await,
            }
        }
        // A cursor from before (another attach) makes this a reset for the client.
        let reset = sub.read.reset || after.is_some_and(|c| c.epoch != sub.read.epoch);
        let first = sub.read.read;
        if !out.output(sub.read.epoch, &first, reset).await {
            return;
        }
        let mut at = TerminalCursor {
            epoch: sub.read.epoch,
            position: first.position,
        };
        // The replay up to the subscription, then the grid of this attach at that point (a
        // reconnected client may hold an older one). Later output and grid changes follow as
        // events, taken under the same lock as this grid.
        let mut grid_sent = None;
        if !out.drain_to(&attach, &mut at, Some(sub.grid.at)).await
            || !out.resized(sub.grid, &mut grid_sent).await
        {
            return;
        }
        let mut events = sub.events;
        let reason = match sub.exited {
            Some(reason) => reason,
            None => {
                disconnects = 0;
                loop {
                    match events.recv().await {
                        Ok(TerminalEvent::Output { epoch, end, .. }) => {
                            let until = TerminalCursor {
                                epoch,
                                position: end,
                            };
                            if !out.drain_to(&attach, &mut at, Some(until)).await {
                                return;
                            }
                        }
                        // Only the reset itself: output after the clear follows with its events.
                        Ok(TerminalEvent::Cleared { at: cleared }) => {
                            if !out.drain_to(&attach, &mut at, Some(cleared)).await {
                                return;
                            }
                        }
                        // Fell behind: the output from the buffer, and the grid again in case a
                        // resize was among the missed events. Older resizes still queued are
                        // skipped by their `seq`.
                        Err(broadcast::error::RecvError::Lagged(_)) => {
                            if !out.drain(&attach, &mut at).await
                                || !out.resized(attach.grid(), &mut grid_sent).await
                            {
                                return;
                            }
                        }
                        // Output before the resize first, then the grid it changed to.
                        Ok(TerminalEvent::Resized(grid)) => {
                            if !out.drain_to(&attach, &mut at, Some(grid.at)).await
                                || !out.resized(grid, &mut grid_sent).await
                            {
                                return;
                            }
                        }
                        Ok(TerminalEvent::Exited { reason }) => break reason,
                        Ok(TerminalEvent::Restarted | TerminalEvent::Finished { .. }) => {}
                        Err(broadcast::error::RecvError::Closed) => {
                            break json!({"reason": "core_disconnected"});
                        }
                    }
                }
            }
        };
        // The last output (a held-back character is complete now), then one exit frame for this attach.
        if !out.drain(&attach, &mut at).await
            || !out
                .send(exit_frame(&out.sub_id, &out.terminal_id, &reason))
                .await
        {
            return;
        }
        reported = Some(attach.id());
        after = Some(at);
        match reason["reason"].as_str() {
            Some("signaled") => {
                match wait_for_new_shell(&service, &out, &attach, &mut events, cols, rows).await {
                    AfterLoss::Follow(sub) => pending = Some(sub),
                    AfterLoss::Final(reason) => {
                        let _ = out
                            .send(exit_frame(&out.sub_id, &out.terminal_id, &reason))
                            .await;
                        return;
                    }
                    AfterLoss::Stop => return,
                }
            }
            Some("core_disconnected") => {
                disconnects += 1;
                tokio::time::sleep(Duration::from_millis(250 * u64::from(disconnects))).await;
            }
            _ => return,
        }
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::terminal::TerminalConfig;
    use crate::terminal::fake_core::FakeCore;

    fn unconnected() -> Arc<TerminalService> {
        Arc::new(TerminalService::new(TerminalConfig {
            data_dir: "/Users/test/.goat2-dev".into(),
            socket: "/nonexistent/hc.sock".into(),
            hc_program: None,
            history_lines: 1_000,
            history_bytes: 1 << 20,
        }))
    }

    /// One error frame per overflow episode, naming the terminal; nothing more until a new view.
    #[tokio::test]
    async fn an_input_overflow_sends_one_error_per_episode() {
        let service = unconnected();
        let (frames, _) = mpsc::channel(1);
        let mut conn = Conn::new(frames);
        // A core that takes nothing: the connection's queue stays full.
        let (sender, mut held) = mpsc::channel(INPUT_QUEUE);
        conn.input = Some(sender);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let write = |id: &str| Input::Write(id.into(), b"a".to_vec());
        for _ in 0..INPUT_QUEUE {
            queue(&mut conn, &service, &tx, write("t1"));
        }
        assert!(rx.try_recv().is_err(), "the queue holds 1,024 frames");
        for _ in 0..3 {
            queue(&mut conn, &service, &tx, write("t1"));
        }
        queue(&mut conn, &service, &tx, Input::Resize("t1".into(), 80, 24));
        let notice = rx.try_recv().unwrap().0;
        assert_eq!(notice["type"], "error");
        assert_eq!(notice["code"], "terminal_error");
        assert_eq!(notice["message"], format!("t1{INPUT_OVERFLOW}"));
        assert!(notice.get("subId").is_none());
        assert!(rx.try_recv().is_err(), "one notice per episode");

        // Another terminal on the full queue has its own episode.
        queue(&mut conn, &service, &tx, write("t2"));
        queue(&mut conn, &service, &tx, write("t2"));
        assert_eq!(
            rx.try_recv().unwrap().0["message"],
            format!("t2{INPUT_OVERFLOW}")
        );
        assert!(rx.try_recv().is_err());

        // A new view ends the episode once the core has taken everything queued; the next
        // overflow is reported again.
        conn.resume_input("t1");
        while held.try_recv().is_ok() {}
        queue(&mut conn, &service, &tx, write("t1"));
        assert!(rx.try_recv().is_err(), "a drained queue takes the input");
        assert!(held.try_recv().is_ok(), "the input reached the core");
        for _ in 0..=INPUT_QUEUE {
            queue(&mut conn, &service, &tx, write("t1"));
        }
        assert_eq!(
            rx.try_recv().unwrap().0["message"],
            format!("t1{INPUT_OVERFLOW}")
        );
        assert!(rx.try_recv().is_err());
    }

    /// Review P3-T: the web client resubscribes as soon as it sees the notice. While the core
    /// stays behind, that view must not end the episode, or every keystroke prints it again.
    #[tokio::test]
    async fn a_sustained_stall_sends_one_notice_however_often_the_view_resubscribes() {
        let service = unconnected();
        let (frames, _) = mpsc::channel(1);
        let mut conn = Conn::new(frames);
        let (sender, mut held) = mpsc::channel(INPUT_QUEUE);
        conn.input = Some(sender);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let write = |id: &str| Input::Write(id.into(), b"a".to_vec());
        for _ in 0..=INPUT_QUEUE {
            queue(&mut conn, &service, &tx, write("t1"));
        }
        assert_eq!(
            rx.try_recv().unwrap().0["message"],
            format!("t1{INPUT_OVERFLOW}")
        );
        // The core takes one frame now and then but stays behind; the view resubscribes.
        for _ in 0..20 {
            conn.resume_input("t1");
            held.recv().await.unwrap();
            queue(&mut conn, &service, &tx, write("t1"));
            queue(&mut conn, &service, &tx, write("t1"));
        }
        assert!(rx.try_recv().is_err(), "one notice for the whole stall");
        // The core catches up: the resubscribed view types again without a new view.
        while held.try_recv().is_ok() {}
        queue(
            &mut conn,
            &service,
            &tx,
            Input::Write("t1".into(), b"b".to_vec()),
        );
        assert!(rx.try_recv().is_err());
        assert!(matches!(held.try_recv(), Ok(Input::Write(_, bytes)) if bytes == b"b"));
        // A later stall is a new episode with its own notice.
        for _ in 0..=INPUT_QUEUE {
            queue(&mut conn, &service, &tx, write("t1"));
        }
        assert_eq!(
            rx.try_recv().unwrap().0["message"],
            format!("t1{INPUT_OVERFLOW}")
        );
        assert!(rx.try_recv().is_err());
    }

    /// R1-L1: a resize is never lost to a full input queue. It neither stops typing nor sends the
    /// overflow notice; it waits as the terminal's latest size and reaches the core, after the
    /// input queued before it, ahead of the next input.
    #[tokio::test]
    async fn a_resize_on_a_full_queue_is_kept_and_reaches_the_core_in_order() {
        let service = unconnected();
        let (frames, _) = mpsc::channel(1);
        let mut conn = Conn::new(frames);
        let (sender, mut held) = mpsc::channel(INPUT_QUEUE);
        conn.input = Some(sender);
        let (tx, mut rx) = mpsc::unbounded_channel();
        for _ in 0..INPUT_QUEUE {
            queue(
                &mut conn,
                &service,
                &tx,
                Input::Write("t1".into(), b"a".to_vec()),
            );
        }
        queue(&mut conn, &service, &tx, Input::Resize("t1".into(), 90, 30));
        queue(
            &mut conn,
            &service,
            &tx,
            Input::Resize("t1".into(), 100, 40),
        );
        assert!(rx.try_recv().is_err(), "a resize sends no overflow notice");
        assert!(
            !conn.stopped.contains("t1"),
            "a resize does not stop typing"
        );
        for _ in 0..INPUT_QUEUE {
            assert!(matches!(held.try_recv(), Ok(Input::Write(..))));
        }
        queue(
            &mut conn,
            &service,
            &tx,
            Input::Write("t1".into(), b"b".to_vec()),
        );
        assert!(rx.try_recv().is_err());
        assert!(
            matches!(held.try_recv(), Ok(Input::Resize(id, 100, 40)) if id == "t1"),
            "the latest size reaches the core first"
        );
        assert!(matches!(held.try_recv(), Ok(Input::Write(_, bytes)) if bytes == b"b"));
        assert!(held.try_recv().is_err(), "the older size is superseded");
    }

    /// R1-L1: a resize during an overflow episode (typing stopped, queue drained) still reaches the
    /// core; only keystrokes are held back until a new view.
    #[tokio::test]
    async fn a_resize_while_typing_is_stopped_still_reaches_the_core() {
        let service = unconnected();
        let (frames, _) = mpsc::channel(1);
        let mut conn = Conn::new(frames);
        let (sender, mut held) = mpsc::channel(INPUT_QUEUE);
        conn.input = Some(sender);
        let (tx, mut rx) = mpsc::unbounded_channel();
        for _ in 0..=INPUT_QUEUE {
            queue(
                &mut conn,
                &service,
                &tx,
                Input::Write("t1".into(), b"a".to_vec()),
            );
        }
        assert_eq!(
            rx.try_recv().unwrap().0["message"],
            format!("t1{INPUT_OVERFLOW}")
        );
        while held.try_recv().is_ok() {}
        queue(
            &mut conn,
            &service,
            &tx,
            Input::Resize("t1".into(), 120, 50),
        );
        assert!(matches!(held.try_recv(), Ok(Input::Resize(id, 120, 50)) if id == "t1"));
        queue(
            &mut conn,
            &service,
            &tx,
            Input::Write("t1".into(), b"x".to_vec()),
        );
        assert!(
            held.try_recv().is_err(),
            "keystrokes stay stopped until a new view"
        );
        assert!(rx.try_recv().is_err());
    }
    /// A connection whose input task runs [run_input] against a core that applies one input per
    /// permit of the returned gate and reports what it applied, in order.
    fn gated_core(
        conn: &mut Conn,
        capacity: usize,
    ) -> (Arc<tokio::sync::Semaphore>, mpsc::UnboundedReceiver<String>) {
        let (sender, mut rx) = mpsc::channel(capacity);
        conn.input = Some(sender);
        let gate = Arc::new(tokio::sync::Semaphore::new(0));
        let (seen_tx, seen) = mpsc::unbounded_channel::<String>();
        let (pending, wake) = (conn.pending.clone(), conn.wake.clone());
        let core_gate = gate.clone();
        tokio::spawn(async move {
            run_input(&mut rx, &pending, &wake, |input| {
                let (gate, seen_tx) = (core_gate.clone(), seen_tx.clone());
                async move {
                    gate.acquire().await.unwrap().forget();
                    let _ = seen_tx.send(match input {
                        Input::Write(_, bytes) => String::from_utf8(bytes).unwrap(),
                        Input::Resize(id, cols, rows) => format!("{id}:{cols}x{rows}"),
                    });
                }
            })
            .await;
        });
        (gate, seen)
    }

    async fn applied(seen: &mut mpsc::UnboundedReceiver<String>, n: usize) -> Vec<String> {
        let mut order = Vec::new();
        for _ in 0..n {
            order.push(
                tokio::time::timeout(Duration::from_secs(10), seen.recv())
                    .await
                    .unwrap()
                    .unwrap(),
            );
        }
        order
    }

    /// R1-L1: sizes parked on a full queue reach the core once the stalled core catches up, after
    /// the input queued before them and in the order they came, even when nothing more is typed.
    #[tokio::test]
    async fn a_parked_resize_reaches_the_core_with_no_further_input() {
        let service = unconnected();
        let (frames, _) = mpsc::channel(1);
        let mut conn = Conn::new(frames);
        let (gate, mut seen) = gated_core(&mut conn, 2);
        let (tx, mut notices) = mpsc::unbounded_channel();
        let write = |b: &str| Input::Write("t2".into(), b.as_bytes().to_vec());
        // The core takes one write and stalls on it; then the queue fills up behind it.
        queue(&mut conn, &service, &tx, write("0"));
        let sender = conn.input.clone().unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            while sender.capacity() != sender.max_capacity() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        queue(&mut conn, &service, &tx, write("1"));
        queue(&mut conn, &service, &tx, write("2"));
        queue(
            &mut conn,
            &service,
            &tx,
            Input::Resize("t1".into(), 100, 40),
        );
        queue(&mut conn, &service, &tx, Input::Resize("t3".into(), 80, 20));
        assert!(notices.try_recv().is_err());
        gate.add_permits(16);
        assert_eq!(
            applied(&mut seen, 5).await,
            ["0", "1", "2", "t1:100x40", "t3:80x20"]
        );
    }

    /// R1-L1 review P1: a parked size never passes the input queued before it, even when the input
    /// task finds the queue empty in between (it was woken, or took everything, before that input
    /// arrived).
    #[tokio::test]
    async fn a_parked_resize_waits_for_the_input_queued_before_it() {
        let service = unconnected();
        let (frames, _) = mpsc::channel(1);
        let mut conn = Conn::new(frames);
        let (gate, mut seen) = gated_core(&mut conn, 8);
        gate.add_permits(16);
        // As if two inputs had been queued before this size was parked, and the input task wakes
        // while the queue is still empty.
        sizes(&conn.pending).insert(
            "t1".into(),
            Parked {
                cols: 100,
                rows: 40,
                after: 2,
                order: 0,
            },
        );
        conn.wake.notify_one();
        tokio::task::yield_now().await;
        let (tx, _) = mpsc::unbounded_channel();
        queue(
            &mut conn,
            &service,
            &tx,
            Input::Write("t2".into(), b"0".to_vec()),
        );
        queue(
            &mut conn,
            &service,
            &tx,
            Input::Write("t2".into(), b"1".to_vec()),
        );
        assert_eq!(applied(&mut seen, 3).await, ["0", "1", "t1:100x40"]);
    }

    #[tokio::test]
    async fn a_slow_client_holds_two_frames_and_catches_up_from_the_buffer_with_a_gap() {
        let core = FakeCore::start(vec![]).await;
        let service = Arc::new(TerminalService::new(TerminalConfig {
            data_dir: "/Users/test/.goat2-dev".into(),
            socket: core.socket.clone(),
            hc_program: None,
            history_lines: 100_000,
            history_bytes: 64 << 10,
        }));
        let info = service
            .open("thr_1", "/work", vec![], 80, 24)
            .await
            .unwrap();
        let (frames, mut slow) = mpsc::channel::<crate::ws::Tagged>(2);
        tokio::spawn(stream(
            service.clone(),
            Out {
                frames,
                live: Arc::new(AtomicBool::new(true)),
                sub_id: "s".into(),
                terminal_id: info.address.clone(),
                resizes: false,
            },
            None,
            80,
            24,
        ));
        // A fast view proves the core's output keeps flowing while the slow one is stuck.
        let mut fast = service
            .subscribe(&info.address, None, 1 << 20, 80, 24)
            .await
            .unwrap();
        let chunk = format!("{}\n", "y".repeat(1023));
        for _ in 0..2048 {
            core.emit(&info.address, chunk.as_bytes());
        }
        let total = (format!("PAINT {}\r\n", info.address).len() + chunk.len() * 2048) as u64;
        loop {
            match tokio::time::timeout(Duration::from_secs(10), fast.events.recv())
                .await
                .unwrap()
            {
                Ok(TerminalEvent::Output { end, .. }) if end >= total => break,
                Err(broadcast::error::RecvError::Lagged(_))
                    if fast.attach.read(None, 0).read.position >= total =>
                {
                    break;
                }
                _ => {}
            }
        }
        // Only now does the slow client read: it gets bounded frames, a gap, and the end.
        let mut delivered = 0usize;
        let mut gap = false;
        loop {
            let frame = tokio::time::timeout(Duration::from_secs(5), slow.recv())
                .await
                .unwrap()
                .unwrap()
                .0;
            delivered += frame["data"].as_str().unwrap().len();
            gap |= frame["gap"] == true;
            if frame["cursor"]["position"].as_u64() == Some(total) {
                break;
            }
        }
        assert!(
            gap,
            "older output past the 64 KiB buffer is reported as a gap"
        );
        assert!(
            delivered < 512 << 10,
            "the slow client got {delivered} bytes, not all 2 MiB"
        );
    }

    fn resize_test_service(core: &FakeCore) -> Arc<TerminalService> {
        Arc::new(TerminalService::new(TerminalConfig {
            data_dir: "/Users/test/.goat2-dev".into(),
            socket: core.socket.clone(),
            hc_program: None,
            history_lines: 1_000,
            history_bytes: 1 << 20,
        }))
    }

    /// One viewer's subscription, past its first paint; `resizes` is its `resizeNotifications`
    /// opt-in, and such a viewer is told the current grid right after the paint.
    async fn viewer(
        service: &Arc<TerminalService>,
        terminal_id: &str,
        sub_id: &str,
        resizes: bool,
        grid: (u16, u16),
    ) -> mpsc::Receiver<crate::ws::Tagged> {
        let (frames, mut rx) = mpsc::channel::<crate::ws::Tagged>(64);
        tokio::spawn(stream(
            service.clone(),
            Out {
                frames,
                live: Arc::new(AtomicBool::new(true)),
                sub_id: sub_id.into(),
                terminal_id: terminal_id.into(),
                resizes,
            },
            None,
            80,
            24,
        ));
        loop {
            let f = tokio::time::timeout(Duration::from_secs(5), rx.recv())
                .await
                .expect("first paint")
                .unwrap()
                .0;
            if f["data"].as_str().is_some_and(|d| d.contains("PAINT")) {
                break;
            }
        }
        if resizes {
            let now = next_resized(&mut rx, Duration::from_secs(5))
                .await
                .expect("the grid after the paint");
            assert_eq!(
                (now["cols"].clone(), now["rows"].clone()),
                (json!(grid.0), json!(grid.1))
            );
        }
        rx
    }

    /// The next `terminal_resized` frame, or None when none comes within `wait`.
    async fn next_resized(
        rx: &mut mpsc::Receiver<crate::ws::Tagged>,
        wait: Duration,
    ) -> Option<Value> {
        tokio::time::timeout(wait, async {
            loop {
                let f = rx.recv().await?.0;
                if f["type"] == "terminal_resized" {
                    return Some(f);
                }
            }
        })
        .await
        .ok()
        .flatten()
    }

    /// 075 P1-5: two viewers share one terminal (one core attach). A resize sent on viewer A's
    /// connection reaches viewer B as `terminal_resized` with the new grid (and A, which may hold
    /// a stale grid after a reconnect); a viewer that did not opt in gets no such frame.
    #[tokio::test]
    async fn a_resize_by_one_viewer_reaches_the_other_viewers() {
        let core = FakeCore::start(vec![]).await;
        let service = resize_test_service(&core);
        let info = service
            .open("thr_1", "/work", vec![], 80, 24)
            .await
            .unwrap();
        let mut a = viewer(&service, &info.address, "view-a", true, (80, 24)).await;
        let mut b = viewer(&service, &info.address, "view-b", true, (80, 24)).await;
        let mut old = viewer(&service, &info.address, "view-old", false, (80, 24)).await;

        let (frames, _) = mpsc::channel(1);
        let mut conn_a = Conn::new(frames);
        let (tx, mut errors) = mpsc::unbounded_channel();
        queue(
            &mut conn_a,
            &service,
            &tx,
            Input::Resize(info.address.clone(), 100, 40),
        );

        let seen = next_resized(&mut b, Duration::from_secs(5))
            .await
            .expect("viewer B hears of A's resize");
        assert_eq!(
            seen,
            json!({"type": "terminal_resized", "subId": "view-b", "terminalId": info.address,
                "cols": 100, "rows": 40})
        );
        let echo = next_resized(&mut a, Duration::from_secs(5)).await.unwrap();
        assert_eq!(
            (echo["cols"].clone(), echo["rows"].clone()),
            (json!(100), json!(40))
        );
        assert!(
            next_resized(&mut old, Duration::from_millis(300))
                .await
                .is_none(),
            "a viewer without resizeNotifications never sees the new frame"
        );
        assert!(errors.try_recv().is_err());
        assert!(
            core.log()
                .contains(&format!("resize {} 100x40", info.address))
        );

        // The same grid again changes nothing, so nobody is told twice.
        queue(
            &mut conn_a,
            &service,
            &tx,
            Input::Resize(info.address.clone(), 100, 40),
        );
        assert!(
            next_resized(&mut b, Duration::from_millis(300))
                .await
                .is_none()
        );

        // A viewer that subscribes again (a reconnect, with its old 80x24 grid) is told the grid
        // the terminal has now.
        let _again = viewer(&service, &info.address, "view-b2", true, (100, 40)).await;
    }

    /// A resize by another client of the core (a second host, `hc attach`) arrives as the core's
    /// resize notification and reaches every opted-in viewer once; the core repeating the grid
    /// this host already has is not passed on.
    #[tokio::test]
    async fn a_resize_from_elsewhere_reaches_every_viewer_once() {
        let core = FakeCore::start(vec![]).await;
        let service = resize_test_service(&core);
        let info = service
            .open("thr_1", "/work", vec![], 80, 24)
            .await
            .unwrap();
        let mut a = viewer(&service, &info.address, "view-a", true, (80, 24)).await;
        let mut b = viewer(&service, &info.address, "view-b", true, (80, 24)).await;

        core.resized_elsewhere(&info.address, 132, 50);
        for rx in [&mut a, &mut b] {
            let f = next_resized(rx, Duration::from_secs(5)).await.unwrap();
            assert_eq!(
                (f["cols"].clone(), f["rows"].clone()),
                (json!(132), json!(50))
            );
        }
        core.resized_elsewhere(&info.address, 132, 50);
        assert!(
            next_resized(&mut a, Duration::from_millis(300))
                .await
                .is_none()
        );
        assert!(
            next_resized(&mut b, Duration::from_millis(50))
                .await
                .is_none()
        );
    }

    /// Terra C review P1: a stream that fell behind (its client is slow) must not send output that
    /// came after a resize before that resize's frame, or the client parses it under the old grid.
    #[tokio::test]
    async fn output_after_a_resize_follows_the_resize_frame_for_a_slow_viewer() {
        let core = FakeCore::start(vec![]).await;
        let service = resize_test_service(&core);
        let info = service
            .open("thr_1", "/work", vec![], 80, 24)
            .await
            .unwrap();
        // One frame of room and nobody reading: the stream blocks on its first frames.
        let (frames, mut rx) = mpsc::channel::<crate::ws::Tagged>(1);
        tokio::spawn(stream(
            service.clone(),
            Out {
                frames,
                live: Arc::new(AtomicBool::new(true)),
                sub_id: "slow".into(),
                terminal_id: info.address.clone(),
                resizes: true,
            },
            None,
            80,
            24,
        ));
        tokio::time::sleep(Duration::from_millis(300)).await;
        core.emit(&info.address, b"BEFORE");
        core.resized_elsewhere(&info.address, 132, 50);
        core.emit(&info.address, b"AFTER");
        tokio::time::sleep(Duration::from_millis(300)).await;

        let mut shown = String::new();
        let mut shown_at_resize = None;
        while !shown.contains("AFTER") {
            let f = tokio::time::timeout(Duration::from_secs(5), rx.recv())
                .await
                .expect("the stream goes on")
                .unwrap()
                .0;
            if f["type"] == "terminal_resized" && f["cols"] == 132 {
                shown_at_resize = Some(shown.clone());
            }
            shown.push_str(f["data"].as_str().unwrap_or_default());
        }
        let before = shown_at_resize.expect("the 132x50 frame came before AFTER");
        assert!(before.contains("BEFORE"), "{before:?}");
        assert!(!before.contains("AFTER"), "{before:?}");
    }

    /// Terra C review round 2: a clear, a resize and new output queued behind a slow client arrive
    /// as the reset, then the resize, then the new output.
    #[tokio::test]
    async fn a_clear_then_a_resize_keep_their_order_for_a_slow_viewer() {
        let core = FakeCore::start(vec![]).await;
        let service = resize_test_service(&core);
        let info = service
            .open("thr_1", "/work", vec![], 80, 24)
            .await
            .unwrap();
        let (frames, mut rx) = mpsc::channel::<crate::ws::Tagged>(1);
        tokio::spawn(stream(
            service.clone(),
            Out {
                frames,
                live: Arc::new(AtomicBool::new(true)),
                sub_id: "slow".into(),
                terminal_id: info.address.clone(),
                resizes: true,
            },
            None,
            80,
            24,
        ));
        tokio::time::sleep(Duration::from_millis(300)).await;
        core.emit(&info.address, b"OLD");
        tokio::time::sleep(Duration::from_millis(100)).await;
        service.clear(&info.address).await.unwrap();
        core.resized_elsewhere(&info.address, 132, 50);
        core.emit(&info.address, b"AFTER");
        tokio::time::sleep(Duration::from_millis(300)).await;

        let mut order = Vec::new();
        loop {
            let f = tokio::time::timeout(Duration::from_secs(5), rx.recv())
                .await
                .expect("the stream goes on")
                .unwrap()
                .0;
            let data = f["data"].as_str().unwrap_or_default().to_owned();
            if f["reset"] == true {
                order.push("reset".to_owned());
            }
            if f["type"] == "terminal_resized" && f["cols"] == 132 {
                order.push("resize".to_owned());
            }
            if data.contains("OLD") {
                order.push("OLD".to_owned());
            }
            if data.contains("AFTER") {
                order.push("AFTER".to_owned());
                break;
            }
        }
        let tail: Vec<_> = order
            .iter()
            .skip_while(|e| *e != "reset")
            .map(String::as_str)
            .collect();
        assert_eq!(tail, ["reset", "resize", "AFTER"], "{order:?}");
    }

    /// A clear reaches every open view as an empty reset under the new epoch (v1's `cleared` event,
    /// client-runtime terminalSession.ts:195-201), then output continues from there.
    #[tokio::test]
    async fn a_clear_resets_every_open_view_then_output_continues() {
        let core = FakeCore::start(vec![]).await;
        let service = Arc::new(TerminalService::new(TerminalConfig {
            data_dir: "/Users/test/.goat2-dev".into(),
            socket: core.socket.clone(),
            hc_program: None,
            history_lines: 1_000,
            history_bytes: 1 << 20,
        }));
        let info = service
            .open("thr_1", "/work", vec![], 80, 24)
            .await
            .unwrap();
        let (frames, mut rx) = mpsc::channel::<crate::ws::Tagged>(64);
        tokio::spawn(stream(
            service.clone(),
            Out {
                frames,
                live: Arc::new(AtomicBool::new(true)),
                sub_id: "s".into(),
                terminal_id: info.address.clone(),
                resizes: false,
            },
            None,
            80,
            24,
        ));
        let first = loop {
            let f = tokio::time::timeout(Duration::from_secs(5), rx.recv())
                .await
                .unwrap()
                .unwrap()
                .0;
            if f["data"].as_str().is_some_and(|d| d.contains("PAINT")) {
                break f;
            }
        };
        service.clear(&info.address).await.unwrap();
        let reset = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
            .unwrap()
            .0;
        assert_eq!(reset["reset"], true, "{reset}");
        assert_eq!(reset["data"], "");
        assert_eq!(reset["cursor"]["position"], 0);
        assert_ne!(reset["cursor"]["epoch"], first["cursor"]["epoch"]);
        core.emit(&info.address, b"after");
        let next = tokio::time::timeout(Duration::from_secs(5), rx.recv())
            .await
            .unwrap()
            .unwrap()
            .0;
        assert_eq!(next["data"], "after");
        assert_eq!(next["cursor"]["epoch"], reset["cursor"]["epoch"]);
        assert!(next.get("reset").is_none());
    }

    #[tokio::test]
    async fn a_restart_the_core_cannot_attach_yet_is_not_retried_in_a_spin() {
        let core = FakeCore::start(vec![]).await;
        let service = Arc::new(TerminalService::new(TerminalConfig {
            data_dir: "/Users/test/.goat2-dev".into(),
            socket: core.socket.clone(),
            hc_program: None,
            history_lines: 1_000,
            history_bytes: 1 << 20,
        }));
        let info = service
            .open("thr_1", "/work", vec![], 80, 24)
            .await
            .unwrap();
        let (frames, mut rx) = mpsc::channel::<crate::ws::Tagged>(64);
        tokio::spawn(stream(
            service.clone(),
            Out {
                frames,
                live: Arc::new(AtomicBool::new(true)),
                sub_id: "s".into(),
                terminal_id: info.address.clone(),
                resizes: false,
            },
            None,
            80,
            24,
        ));
        loop {
            let f = rx.recv().await.unwrap().0;
            if f["data"].as_str().is_some_and(|d| d.contains("PAINT")) {
                break;
            }
        }
        core.refuse_attach(true);
        core.close_streams(&info.address, json!({"reason": "signaled", "signal": 9}));
        loop {
            if rx.recv().await.unwrap().0["type"] == "terminal_exited" {
                break;
            }
        }
        // The core says restarted, but the shell is lost again before anyone attaches.
        core.event("restarted", &info.address);
        tokio::time::sleep(Duration::from_millis(1_000)).await;
        let refused = core
            .log()
            .iter()
            .filter(|l| l.starts_with("attach refused"))
            .count();
        assert!(
            refused <= 6,
            "{refused} refused attaches in 1 s (RESTART_WAIT is 300 ms in tests)"
        );
        assert!(rx.try_recv().is_err(), "nothing more is sent while waiting");
    }
}

#[cfg(test)]
mod windows_env_tests {
    use super::*;
    use std::ffi::OsString;
    use std::path::PathBuf;

    #[test]
    fn home_dir_falls_back_to_userprofile_on_windows_only() {
        assert_eq!(
            home_dir_from_env_for(None, Some(OsString::from(r"C:\Users\alice")), true),
            Some(PathBuf::from(r"C:\Users\alice"))
        );
        assert_eq!(
            home_dir_from_env_for(
                Some(OsString::from("")),
                Some(OsString::from(r"C:\Users\alice")),
                true,
            ),
            Some(PathBuf::from(r"C:\Users\alice"))
        );
        assert_eq!(
            home_dir_from_env_for(
                Some(OsString::from("/custom/home")),
                Some(OsString::from(r"C:\Users\alice")),
                true,
            ),
            Some(PathBuf::from("/custom/home"))
        );
        assert_eq!(
            home_dir_from_env_for(None, Some(OsString::from(r"C:\Users\alice")), false),
            None
        );
    }

    #[test]
    fn permission_denied_maps_to_not_allowed() {
        let err = TerminalError::Core(super::super::HcError::PermissionDenied("elevated".into()));
        assert_eq!(reason(&err), Reason::NotAllowed);
    }
}
