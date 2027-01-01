//! `offload_thread`: a person moves a thread from this machine, under pressure, to a healthier one.
//!
//! The move is a clean handoff, not a live migration. Everything is checked first; then the run is
//! stopped, the worktree is captured while nothing else can use it, the source is archived so that
//! nothing starts there again, and the work and the conversation continue in a new thread on the
//! target. The source thread and its folder are never deleted, and a move that ends before the
//! target was asked to start gives the source back.
//!
//! One move per thread, recorded in `<dataDir>/offload/<thread>/` before each step that leaves this
//! machine. A request answers at once with the phase, and sending it again reads the phase. When the
//! target's answer to the start is lost, the source stays archived: this host asks again by itself for
//! a while, also after a restart, and the person can ask again or keep the thread here.

use goat2_host_ports::core::workspace_data::WorkspaceData as _;
use std::path::{Path, PathBuf};
use std::time::Duration;

use goat2_contracts::{
    ClientFrame, CommandError, LogEvent, MachineNewThreadOptions, MachineRef, NotificationSource,
    NotifyKind, ServerProviderState, ThreadCard, ThreadId, ThreadOffloadPhase, UserNotified,
};
use goat2_host_core::mcp::remote_dispatch::{PeerRpcBody, open_and_handshake_peer_rpc};
use goat2_host_peer::client::{BrainStamp, PeerRpcClient, rpc_round_trip};
use goat2_host_ports::core::fork::{history::portable_context, source};
use goat2_host_service::offload_fleet;
use goat2_host_worktree::carry::pack_handoff::rpc::{
    ProbeAnswer, StageChunkReceipt, WireHandoffChunk,
};
use goat2_host_worktree::carry::pack_handoff::{
    CaptureRequest, PackOffer, SensitivePathPolicy, capture_pack, capture_pack_leased,
};
use goat2_host_worktree::{git::Git, lease};
use serde_json::{Value, json};

use crate::api::{CommandReply, Reason, SurfaceResult, WsHost, command_error};
use crate::core::Host;

mod record;

use record::{Driving, Move, Saved, Work};

/// How long the stopped run, its subagents and its background work may take to end.
const STOP_WAIT: Duration = Duration::from_secs(60);
const STOP_POLL: Duration = Duration::from_millis(200);
/// How long a restarted host waits for the target before it continues a move anyway.
const RESUME_TRIES: u32 = 24;
const RESUME_PAUSE: Duration = Duration::from_secs(5);
/// Tries for one message to the target before the move is given up. A restore longer than one message's
/// limit is answered by a later try.
const SEND_TRIES: u32 = 6;
/// Pauses before this host asks again by itself about a start whose answer was lost.
const ASK_AGAIN: [Duration; 6] = [
    Duration::from_secs(15),
    Duration::from_secs(30),
    Duration::from_secs(60),
    Duration::from_secs(120),
    Duration::from_secs(300),
    Duration::from_secs(600),
];
/// The conversation carried in the first message, in bytes.
const CONTEXT_MAX: usize = 48_000;

/// Why the target did not start the continuation.
#[derive(Debug)]
struct StartFailure {
    /// It may have started: the answer was lost.
    unknown: bool,
    message: String,
}

/// The machine a thread moves to.
#[async_trait::async_trait]
trait MoveTarget: Send + Sync {
    async fn options(&self) -> Result<MachineNewThreadOptions, String>;
    /// One `PackHandoff` action. All of them may be sent again.
    async fn pack(&self, action: &str, move_id: &str, payload: Value) -> Result<Value, String>;
    /// Closes any cached Pen pack-handoff stream when the transfer phase finishes or pauses.
    async fn close_pack_stream(&self) {}
    async fn start(&self, frame: ClientFrame) -> Result<ThreadId, StartFailure>;
}

/// A machine in this Pen mesh. Reuses one authenticated `/mesh/rpc` stream across sequential
/// `PackHandoff` actions (chunks + restore) instead of dialing Pen per chunk.
struct Peer {
    host: Host,
    machine: MachineRef,
    source_thread: ThreadId,
    pack_rpc: tokio::sync::Mutex<Option<PeerRpcClient>>,
}

impl Peer {
    async fn dial_pack_client(&self) -> Result<PeerRpcClient, String> {
        let message = |result| match result {
            SurfaceResult::Error { error } => error.message,
            _ => "it gave no answer".to_owned(),
        };
        let svc = self.host.mesh_state().remote_dispatch();
        let mut client = open_and_handshake_peer_rpc(svc, &self.machine.node_id)
            .await
            .map_err(message)?;
        if client.peer_device_id != self.machine.node_id {
            let _ =
                tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
            return Err("its identity changed; check Fleet".to_owned());
        }
        client.stamp(BrainStamp::NotGated).await.map_err(message)?;
        Ok(client)
    }
}

#[async_trait::async_trait]
impl MoveTarget for Peer {
    async fn options(&self) -> Result<MachineNewThreadOptions, String> {
        let id = goat2_host_kit::util::new_id("offload");
        let frame = ClientFrame::GetMachineNewThreadOptions {
            req_id: id.clone(),
            client_request_id: id,
            machine: self.machine.clone(),
        };
        let value = self.host.command(frame).await.map_err(|e| e.message)?;
        value
            .machine_new_thread_options
            .map(|options| *options)
            .ok_or_else(|| "it did not say what it can run".to_owned())
    }

    async fn pack(&self, action: &str, move_id: &str, payload: Value) -> Result<Value, String> {
        let message = |result| match result {
            SurfaceResult::Error { error } => error.message,
            _ => "it gave no answer".to_owned(),
        };
        let svc = self.host.mesh_state().remote_dispatch();
        let timeout = svc.timeout();
        let mut slot = self.pack_rpc.lock().await;
        let reused = slot.is_some();
        let mut client = match slot.take() {
            Some(existing) => existing,
            None => self.dial_pack_client().await?,
        };
        let make_body = || PeerRpcBody::PackHandoff {
            caller_thread_id: self.source_thread.clone(),
            action: action.to_owned(),
            handoff_id: move_id.to_owned(),
            payload: Some(payload.clone()),
        };
        let deadline = tokio::time::Instant::now() + timeout;
        let result = match rpc_round_trip(&mut client, make_body(), deadline).await {
            Ok(resp) => Ok(resp),
            Err(_) if reused => {
                // A cached stream may have gone stale/EOF; drop it and re-dial once cleanly.
                drop(client);
                client = self.dial_pack_client().await?;
                let retry_deadline = tokio::time::Instant::now() + timeout;
                rpc_round_trip(&mut client, make_body(), retry_deadline).await
            }
            Err(err) => Err(err),
        };
        match result {
            Ok(response) => {
                *slot = Some(client);
                match response.into_surface() {
                    SurfaceResult::Ok { value, .. } => Ok(value),
                    other => Err(message(other)),
                }
            }
            Err(err) => Err(message(err)),
        }
    }

    async fn close_pack_stream(&self) {
        if let Some(mut client) = self.pack_rpc.lock().await.take() {
            let _ =
                tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
        }
    }

    async fn start(&self, frame: ClientFrame) -> Result<ThreadId, StartFailure> {
        match self.host.command(frame).await {
            Ok(value) => value.thread_id.ok_or_else(|| StartFailure {
                unknown: true,
                message: "it did not name the new thread".to_owned(),
            }),
            Err(error) => Err(StartFailure {
                unknown: error.reason == Reason::UnknownOutcome.as_str(),
                message: error.message,
            }),
        }
    }
}

/// Another live thread's worktree is this folder.
fn shares_folder(host: &Host, id: &ThreadId, folder: &str) -> bool {
    host.store().cards().iter().any(|card| {
        &card.id != id
            && card.archived_at.is_none()
            && card
                .workspace
                .as_ref()
                .is_some_and(|workspace| workspace.worktree_path.as_deref() == Some(folder))
    })
}

fn refused(message: impl Into<String>) -> CommandError {
    command_error(Reason::NotAllowed, message.into())
}

/// The frame's answer. Only the machine that owns the thread gets here (another one forwards it).
pub(crate) async fn offload_thread(host: &Host, frame: ClientFrame) -> CommandReply {
    let ClientFrame::OffloadThread {
        client_request_id,
        thread_id,
        machine: None,
        source_node_id,
        target_node_id,
        abandon,
        ..
    } = frame
    else {
        return Err(command_error(
            Reason::NotAvailable,
            "that machine is not connected right now",
        ));
    };
    let here = WsHost::this_machine(host).map(|machine| machine.node_id);
    if here.as_deref() != Some(source_node_id.as_str()) {
        return Err(refused("The thread is no longer on that machine."));
    }
    let card = host
        .store()
        .card(&thread_id)
        .ok_or_else(|| command_error(Reason::ThreadNotFound, "thread not found"))?;
    let saved = Saved::of(&host.options().data_dir, &thread_id);
    let internal = |message: String| command_error(Reason::Internal, message);
    if abandon == Some(true) {
        return give_up(host, &saved).await;
    }
    let driving = Driving::claim_or_join(&saved, &client_request_id);
    // Read after the claim: what is read now is not changed by another task, or is being driven.
    let known = saved.load().map_err(internal)?;
    let asked = |record: &Move| record.requests.contains(&client_request_id);
    let Some(driving) = driving else {
        return match known {
            Some(record) if record.open() || asked(&record) => record.answer(),
            _ => Err(command_error(
                Reason::NotAvailable,
                "This thread is being moved.",
            )),
        };
    };
    match known {
        // Its outcome is not known and this request was told so: only a new request asks again.
        Some(record) if record.open() && record.message.is_some() && asked(&record) => {
            return record.answer();
        }
        // The person took the thread back instead of settling the move. "Try again" may still mean
        // that move, so this request only learns how it ended. The next one is a new move.
        Some(mut record)
            if given_back(&record, &card)
                || (record.phase == ThreadOffloadPhase::Abandoned && record.message.is_some()) =>
        {
            let told = may_run_there(&record);
            record.phase = ThreadOffloadPhase::Abandoned;
            record.message = None;
            record.requests.push(client_request_id);
            close(&saved, &mut record, &driving).map_err(internal)?;
            record.message = Some(told);
            return record.answer();
        }
        // Any other request continues the open move, whoever asked for it.
        Some(mut record) if record.open() => {
            record.message = None;
            if !asked(&record) {
                record.requests.push(client_request_id);
            }
            saved.save(&record).map_err(internal)?;
            let answer = record.answer();
            spawn(host, saved, record, driving);
            return answer;
        }
        Some(record)
            if asked(&record)
                || (record.phase == ThreadOffloadPhase::Moved && card.archived_at.is_some()) =>
        {
            return record.answer();
        }
        _ => {}
    }
    let target = check(host, &card, &source_node_id, target_node_id.as_deref()).await?;
    let record = Move {
        id: goat2_host_kit::util::new_id("mv"),
        requests: vec![client_request_id],
        thread_id,
        target,
        phase: ThreadOffloadPhase::Checking,
        message: None,
        new_thread_id: None,
        captured_runs: 0,
        work: None,
    };
    saved.save(&record).map_err(internal)?;
    spawn(host, saved, record.clone(), driving);
    record.answer()
}

/// The person took the thread back out of the archive while its move waited for the target's answer.
fn given_back(record: &Move, card: &ThreadCard) -> bool {
    record.phase == ThreadOffloadPhase::Starting && card.archived_at.is_none()
}

/// Input nobody has answered yet would be left behind.
pub(super) fn has_waiting_input(host: &Host, id: &ThreadId) -> bool {
    host.store().fold(id).is_some_and(|fold| {
        !fold.held_inputs.is_empty()
            || fold
                .queued_inputs
                .iter()
                .any(|input| !fold.active_run_input_ids.contains(&input.input_id))
    })
}

/// Whether the thread may move to that machine now. Changes nothing.
const HOLDS_DATA: &str = "it holds Google Workspace data, which stays on this machine";

async fn check(
    host: &Host,
    card: &ThreadCard,
    source: &str,
    target: Option<&str>,
) -> Result<MachineRef, CommandError> {
    offload_fleet::movable(card, |id, folder| shares_folder(host, id, folder))
        .map_err(|why| refused(format!("This thread cannot move: {why}.")))?;
    if has_waiting_input(host, &card.id) {
        return Err(refused(
            "This thread cannot move: it has messages waiting to be sent.",
        ));
    }
    if host.keeps_workspace_data(&card.id) {
        return Err(refused(format!("This thread cannot move: {HOLDS_DATA}.")));
    }
    let devices = host.devices().sessions_for_thread(card.id.as_str()).await;
    if !devices.is_empty() {
        return Err(refused(
            "This thread cannot move: it has a device open here.",
        ));
    }
    let snapshot = match WsHost::fleet(host) {
        Some(Ok(snapshot)) => snapshot,
        Some(Err(why)) => return Err(command_error(Reason::NotAvailable, why)),
        None => {
            return Err(command_error(
                Reason::NotAvailable,
                "Fleet is not available",
            ));
        }
    };
    let decision = offload_fleet::plan(
        &snapshot,
        source,
        target,
        |node| WsHost::offload_target_facts(host, node),
        &offload_fleet::policy(),
    )
    .ok_or_else(|| command_error(Reason::NotAvailable, "this machine has no current reading"))?;
    let chosen = decision.target_host_id().ok_or_else(|| {
        refused(format!(
            "That machine no longer fits: {}",
            decision.summary()
        ))
    })?;
    snapshot
        .machines
        .iter()
        .map(|machine| &machine.status.machine)
        .find(|machine| machine.node_id == chosen)
        .cloned()
        .ok_or_else(|| command_error(Reason::NotAvailable, "that machine left the fleet"))
}

fn peer(host: &Host, record: &Move) -> Peer {
    Peer {
        host: host.clone(),
        machine: record.target.clone(),
        source_thread: record.thread_id.clone(),
        pack_rpc: tokio::sync::Mutex::new(None),
    }
}

fn spawn(host: &Host, saved: Saved, record: Move, driving: Driving) {
    let host = host.clone();
    tokio::spawn(async move {
        let peer = peer(&host, &record);
        drive(&host, &saved, record, &peer, driving).await;
        ask_again(&host, &saved, &peer, &ASK_AGAIN).await;
    });
}

/// Asks the target again about a start whose answer was lost, until it is known, the person decided or
/// a newer request took over. The thread is free for the person between two tries.
async fn ask_again(host: &Host, saved: &Saved, target: &dyn MoveTarget, pauses: &[Duration]) {
    for pause in pauses {
        tokio::time::sleep(*pause).await;
        // Someone asks right now: the next turn looks at what came of it.
        let Some(driving) = Driving::claim(saved) else {
            continue;
        };
        let Ok(Some(mut record)) = saved.load() else {
            return;
        };
        if !record.open() || ended_by_person(host, saved, &mut record, &driving) {
            return;
        }
        drive(host, saved, record, target, driving).await;
    }
}

/// Ends the move when the person took the thread back meanwhile, or it is gone. The saved message is
/// for the next request about the thread, which may still mean this move.
fn ended_by_person(host: &Host, saved: &Saved, record: &mut Move, driving: &Driving) -> bool {
    let card = host.store().card(&record.thread_id);
    if card.is_some_and(|card| !given_back(record, &card)) {
        return false;
    }
    record.phase = ThreadOffloadPhase::Abandoned;
    record.message = Some(may_run_there(record));
    if let Err(error) = close(saved, record, driving) {
        tracing::error!(thread = %record.thread_id, %error, "offload: end not saved");
    }
    true
}

fn may_run_there(record: &Move) -> String {
    format!(
        "{} may already be running the continuation. Check there before you continue here.",
        record.target.name
    )
}

/// Settles the moves a stopped host left open. One that had not left this machine ends here, and its
/// thread stays. One that had is continued once its target answers.
pub(crate) fn resume_open_moves(host: &Host) {
    let Ok(folders) = std::fs::read_dir(host.options().data_dir.join("offload")) else {
        return;
    };
    for dir in folders.flatten().map(|entry| entry.path()) {
        let saved = Saved { dir };
        let Some(driving) = Driving::claim(&saved) else {
            continue;
        };
        match saved.load() {
            Ok(Some(record)) if record.open() => {
                let host = host.clone();
                tokio::spawn(async move {
                    let peer = peer(&host, &record);
                    resume(&host, &saved, record, &peer, driving).await;
                    ask_again(&host, &saved, &peer, &ASK_AGAIN).await;
                });
            }
            Ok(_) => {}
            Err(error) => tracing::warn!(%error, "offload: a saved move was not resumed"),
        }
    }
}

async fn resume(
    host: &Host,
    saved: &Saved,
    mut record: Move,
    target: &dyn MoveTarget,
    driving: Driving,
) {
    if matches!(
        record.phase,
        ThreadOffloadPhase::Checking | ThreadOffloadPhase::Stopping
    ) {
        let message = "GOAT restarted before anything was moved.".to_owned();
        return finish(
            host,
            saved,
            &mut record,
            Err(Stopped::Failed(message)),
            &driving,
        )
        .await;
    }
    // The connections to other machines come up after the host.
    for _ in 0..RESUME_TRIES {
        if target.options().await.is_ok() {
            break;
        }
        tokio::time::sleep(RESUME_PAUSE).await;
    }
    // Also when the person took it back during the wait.
    if ended_by_person(host, saved, &mut record, &driving) {
        return;
    }
    drive(host, saved, record, target, driving).await;
}

/// Ends an unfinished move on the person's word and gives the source back.
async fn give_up(host: &Host, saved: &Saved) -> CommandReply {
    let Some(driving) = Driving::claim(saved) else {
        return Err(command_error(
            Reason::NotAvailable,
            "The move is still running. Try again in a moment.",
        ));
    };
    let internal = |message: String| command_error(Reason::Internal, message);
    let Some(mut record) = saved.load().map_err(internal)?.filter(Move::open) else {
        return Err(refused("This thread has no unfinished move."));
    };
    let asked = record.phase == ThreadOffloadPhase::Starting;
    set_archived(host, &record, false).await.map_err(refused)?;
    record.phase = ThreadOffloadPhase::Abandoned;
    let told = asked.then(|| may_run_there(&record));
    record.message = None;
    close(saved, &mut record, &driving).map_err(internal)?;
    record.message = told;
    record.answer()
}

/// Saves a record, and drops what a finished move no longer needs: the work and the conversation.
fn close(saved: &Saved, record: &mut Move, driving: &Driving) -> Result<(), String> {
    if !record.open() {
        record.work = None;
    }
    driving.save_ended(saved, record)?;
    if !record.open() {
        let _ = std::fs::remove_file(saved.pack());
    }
    Ok(())
}

async fn set_archived(host: &Host, record: &Move, archived: bool) -> Result<(), String> {
    let id = goat2_host_kit::util::new_id("offload");
    host.command(ClientFrame::ArchiveThread {
        req_id: id.clone(),
        client_request_id: id,
        thread_id: record.thread_id.clone(),
        machine: None,
        archived,
    })
    .await
    .map(|_| ())
    .map_err(|e| e.message)
}

/// How a move ended early.
enum Stopped {
    /// Nothing runs on the target: the source is the person's again.
    Failed(String),
    /// The target may have started: only a repeat can tell. The source stays archived.
    Unknown(String),
}

impl From<String> for Stopped {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

/// Runs the move from its saved phase to its end and records how it ended.
async fn drive(
    host: &Host,
    saved: &Saved,
    mut record: Move,
    target: &dyn MoveTarget,
    driving: Driving,
) {
    let ended = run(host, saved, &mut record, target).await;
    finish(host, saved, &mut record, ended, &driving).await;
}

async fn finish(
    host: &Host,
    saved: &Saved,
    record: &mut Move,
    ended: Result<ThreadId, Stopped>,
    driving: &Driving,
) {
    match ended {
        Ok(new_thread) => {
            record.phase = ThreadOffloadPhase::Moved;
            record.new_thread_id = Some(new_thread);
            record.message = None;
        }
        Err(Stopped::Unknown(message)) => {
            note(host, &record.thread_id, &message);
            record.message = Some(message);
        }
        Err(Stopped::Failed(message)) => {
            tracing::warn!(thread = %record.thread_id, target = %record.target.node_id, %message, "offload: not moved");
            record.phase = ThreadOffloadPhase::Failed;
            record.message = Some(match set_archived(host, record, false).await {
                Ok(()) => message,
                Err(why) => format!("{message} The thread could not be restored: {why}"),
            });
        }
    }
    if let Err(error) = close(saved, record, driving) {
        tracing::error!(thread = %record.thread_id, %error, "offload: outcome not saved");
    }
}

/// Writes in the source thread, once, why it is archived without a known continuation: the window
/// that asked may be gone.
fn note(host: &Host, id: &ThreadId, text: &str) {
    let written = source::read_source_lines(host.store().as_ref(), id).is_ok_and(|lines| {
        lines.iter().rev().take(20).any(|line| {
            matches!(&line.event, LogEvent::UserNotified(note) if note.kind == NotifyKind::Notice && note.text == text)
        })
    });
    if written {
        return;
    }
    let notice = LogEvent::UserNotified(UserNotified {
        work: None,
        stall: None,
        webhook: None,
        run_id: None,
        kind: NotifyKind::Notice,
        text: text.to_owned(),
        source: Some(NotificationSource::Fixed),
    });
    if let Err(error) = host.append(id, vec![notice]) {
        tracing::warn!(thread = %id, %error, "offload: notice not written");
    }
}

async fn run(
    host: &Host,
    saved: &Saved,
    record: &mut Move,
    target: &dyn MoveTarget,
) -> Result<ThreadId, Stopped> {
    let name = record.target.name.clone();
    // An earlier try may have reached the target: no refusal now says that it did not start.
    let asked_before = record.phase == ThreadOffloadPhase::Starting;
    if matches!(
        record.phase,
        ThreadOffloadPhase::Checking | ThreadOffloadPhase::Stopping
    ) {
        prepare(host, saved, record, target).await?;
    }
    let work = record
        .work
        .clone()
        .ok_or_else(|| "The saved move is incomplete.".to_owned())?;
    if record.phase == ThreadOffloadPhase::Transferring {
        // Archived before anything leaves: from here no agent, schedule or wake starts it again.
        set_archived(host, record, true).await?;
        send(host, saved, record, &work, target)
            .await
            .map_err(|why| format!("{name} did not take the work: {why}"))?;
        unused(host, record)?;
        record.phase = ThreadOffloadPhase::Starting;
        saved.save(record)?;
    }
    // Its text is the first message there, and that machine would not know what it holds.
    if host.keeps_workspace_data(&record.thread_id) {
        return Err(if asked_before {
            unconfirmed(&name)
        } else {
            Stopped::Failed(format!("The conversation was not sent: {HOLDS_DATA}."))
        });
    }
    let frame: ClientFrame = serde_json::from_value(work.start)
        .map_err(|e| format!("The saved start is unreadable: {e}"))?;
    match target.start(frame).await {
        Ok(thread) => Ok(thread),
        Err(failure) if failure.unknown || asked_before => {
            tracing::warn!(thread = %record.thread_id, target = %record.target.node_id, message = %failure.message, "offload: start outcome unknown");
            Err(unconfirmed(&name))
        }
        Err(failure) => Err(Stopped::Failed(format!(
            "{name} did not start the continuation: {}",
            failure.message
        ))),
    }
}

/// The same words each time, so the thread is told once.
fn unconfirmed(name: &str) -> Stopped {
    Stopped::Unknown(format!(
        "This thread was moved to {name}, but {name} did not confirm that it continues there. GOAT keeps asking for a while. Look on {name} before you restore this thread and continue here."
    ))
}

/// Runs of the thread so far.
fn runs(host: &Host, id: &ThreadId) -> Result<usize, String> {
    let lines = source::read_source_lines(host.store().as_ref(), id).map_err(|e| e.message)?;
    Ok(lines
        .iter()
        .filter(|line| matches!(line.event, LogEvent::RunStarted(_)))
        .count())
}

/// The source was not used since it was captured (a person can still write in an archived thread).
fn unused(host: &Host, record: &Move) -> Result<(), String> {
    let card = host.store().card(&record.thread_id);
    if card.is_some_and(|card| card.active_run_id.is_none())
        && runs(host, &record.thread_id)? == record.captured_runs
    {
        Ok(())
    } else {
        Err("The thread was used again here, so it was not moved.".to_owned())
    }
}

/// Everything up to the first message that carries work: checks that change nothing, then the stop
/// and the capture. Leaves the record at `transferring` with all the target will get.
async fn prepare(
    host: &Host,
    saved: &Saved,
    record: &mut Move,
    target: &dyn MoveTarget,
) -> Result<(), String> {
    let name = record.target.name.clone();
    let card = host
        .store()
        .card(&record.thread_id)
        .ok_or("The thread is gone.")?;
    let folder = card
        .workspace
        .as_ref()
        .and_then(|workspace| workspace.worktree_path.clone())
        .ok_or("The thread has no worktree.")?;
    let folder = PathBuf::from(folder);
    let options = target
        .options()
        .await
        .map_err(|why| format!("{name} cannot take the thread: {why}"))?;
    let key = card.repository_key.as_deref().unwrap_or_default();
    let mut projects = options.projects.iter().filter(|project| {
        project
            .repository_identity
            .as_ref()
            .is_some_and(|identity| identity.grouping_key() == key)
            && options.worktree_project_ids.contains(&project.id)
    });
    let project = match (projects.next(), projects.next()) {
        (Some(project), None) => project,
        (None, _) => return Err(format!("{name} does not have this project.")),
        (Some(_), Some(_)) => return Err(format!("{name} has this project more than once.")),
    };
    let provider = &card.engine.provider_instance_id;
    let ready = options.providers.iter().any(|entry| {
        &entry.instance_id == provider
            && entry.enabled
            && (entry.probe.status == ServerProviderState::Ready
                // Signed out, only models of connected providers work.
                || (!card.engine.model_selection.model.starts_with("aside/")
                    && crate::providers::capability_manifest::account_signed_out(&entry.probe)))
    });
    if !ready {
        return Err(format!("{name} cannot run {} yet.", provider.as_str()));
    }
    let destination = project.workspace_root.as_str().to_owned();
    let probe = target
        .pack("probe", &record.id, json!({ "repoRoot": destination }))
        .await;
    // Close the stream before stop_thread/quiet (up to 60s) so we don't hold an idle RPC socket.
    target.close_pack_stream().await;
    let probe = probe.map_err(|why| format!("{name} cannot take the worktree: {why}"))?;
    let probe: ProbeAnswer =
        serde_json::from_value(probe).map_err(|_| format!("{name} gave an unreadable answer."))?;
    let git = Git::default();
    let policy = SensitivePathPolicy::default();
    let request = || CaptureRequest {
        source: &folder,
        destination_haves: &probe.haves,
        transcript: &[],
        policy: &policy,
    };
    // What would be refused later (a secret, a size, no shared history) is refused before the stop.
    capture_pack(&git, request())
        .await
        .map_err(|e| format!("The work cannot be carried: {}", e.detail))?;

    if has_waiting_input(host, &record.thread_id) {
        return Err("It has messages waiting to be sent.".to_owned());
    }
    record.phase = ThreadOffloadPhase::Stopping;
    saved.save(record)?;
    let stopped = "The thread is stopped and was not moved.";
    host.stop_thread(&record.thread_id, true)
        .await
        .map_err(|e| format!("The thread could not be stopped: {}", e.message))?;
    let hold = quiet(host, &record.thread_id, &folder)
        .await
        .ok_or_else(|| format!("{stopped} Its work did not end in time."))?;
    let offer = capture_pack_leased(&git, request(), &hold)
        .await
        .map_err(|e| format!("{stopped} The work cannot be carried: {}", e.detail))?;
    let context = context(host, &record.thread_id)?;
    record.captured_runs = runs(host, &record.thread_id)?;
    let manifest = offer.manifest().clone();
    let suffix: String = record.id.chars().rev().take(8).collect();
    let branch = format!(
        "{}-moved-{suffix}",
        manifest.source_branch.as_deref().unwrap_or("goat")
    );
    let mut start = json!({
        "type": "start_thread",
        "reqId": record.id,
        "clientRequestId": format!("offload-{}", record.id),
        "kind": "user",
        "title": card.title,
        "machine": record.target,
        "projectId": project.id,
        "modelSelection": card.engine.model_selection,
        "runtimeMode": card.engine.runtime_mode,
        "text": context,
        "workspaceStrategy": {
            "type": "existing_worktree",
            "worktreePath": probe.worktree_dir,
            "branch": branch,
        },
    });
    if let Some(mode) = &card.engine.interaction_mode {
        start["interactionMode"] = json!(mode);
    }
    record.work = Some(Work {
        manifest,
        destination_repo: destination,
        worktree_dir: probe.worktree_dir,
        supports_base64: probe.supports_base64,
        branch,
        start,
    });
    saved.write("pack", offer.pack())?;
    record.phase = ThreadOffloadPhase::Transferring;
    saved.save(record)?;
    drop(hold);
    Ok(())
}

/// Waits until nothing of the thread runs, then takes its folder for this move alone.
async fn quiet(host: &Host, id: &ThreadId, folder: &Path) -> Option<lease::WorkspaceLease> {
    let end = tokio::time::Instant::now() + STOP_WAIT;
    loop {
        let settled = host.store().card(id).is_some_and(|card| {
            card.active_run_id.is_none()
                && card.children.running == 0
                && card
                    .active_background_processes
                    .as_ref()
                    .is_none_or(Vec::is_empty)
        });
        // The actor refuses while a subagent of its own or a queued input is left.
        if settled
            && host.stop_idle_session_for_workspace(id).await.is_ok()
            && let Some(hold) = lease::try_lease(folder)
        {
            return Some(hold);
        }
        if tokio::time::Instant::now() >= end {
            return None;
        }
        tokio::time::sleep(STOP_POLL).await;
    }
}

/// The continuation's first message: what happened, and the conversation so far without secrets.
fn context(host: &Host, id: &ThreadId) -> Result<String, String> {
    let store = host.store();
    let card = store.card(id).ok_or("The thread is gone.")?;
    let lines = source::read_source_lines(store.as_ref(), id).map_err(|e| e.message)?;
    let last = lines.iter().rev().find_map(|line| match &line.event {
        LogEvent::RunFinished(finished) => Some(finished.run_id.clone()),
        _ => None,
    });
    let point = source::resolve_source_point(&card, &lines, last.as_ref())
        .map_err(|e| format!("The conversation cannot be carried: {}", e.message))?;
    let history = portable_context(
        store.as_ref(),
        &point.forked_from,
        &lines,
        Some(CONTEXT_MAX),
    )
    .map_err(|e| format!("The conversation cannot be carried: {}", e.message))?;
    let history =
        goat2_host_ports::core::handoff::redact_handoff_text(host.approval_values(), &history);
    Ok(format!(
        "This thread was moved here from another machine because that one was overloaded. Its run was stopped there. This worktree holds the same files, uncommitted changes included. Continue the work from where it stopped.\n\nThe conversation so far:\n\n{history}"
    ))
}

/// Sends the saved pack and has the target place it. Every step answers the same when it is repeated.
async fn send(
    host: &Host,
    saved: &Saved,
    record: &Move,
    work: &Work,
    target: &dyn MoveTarget,
) -> Result<(), String> {
    let pack = std::fs::read(saved.pack()).map_err(|e| format!("the saved work is gone: {e}"))?;
    let offer = PackOffer::from_saved(work.manifest.clone(), pack).map_err(|e| e.detail)?;
    let result = async {
        let mut remaining: Option<std::collections::HashSet<u32>> = None;
        for index in 0..u32::try_from(work.manifest.chunk_count()).unwrap_or(u32::MAX) {
            if let Some(missing) = remaining.as_ref()
                && !missing.contains(&index)
            {
                continue;
            }
            unused(host, record)?;
            let Some(chunk) = offer.chunk(index) else {
                break;
            };
            let chunk = WireHandoffChunk::from_chunk(&chunk, work.supports_base64);
            let payload = json!({ "manifest": work.manifest, "chunk": chunk });
            let answer = again(target, "stage_chunk", &record.id, payload).await?;
            if let Ok(receipt) = serde_json::from_value::<StageChunkReceipt>(answer) {
                remaining = Some(receipt.missing_chunks.into_iter().collect());
                if receipt.complete {
                    break;
                }
            }
        }
        let payload = json!({
            "manifest": work.manifest,
            "destinationRepo": work.destination_repo,
            "branch": work.branch,
            "worktreeDir": work.worktree_dir,
        });
        again(target, "restore", &record.id, payload)
            .await
            .map(|_| ())
    }
    .await;
    target.close_pack_stream().await;
    result
}

async fn again(
    target: &dyn MoveTarget,
    action: &str,
    id: &str,
    payload: Value,
) -> Result<Value, String> {
    let mut tries = 1;
    loop {
        match target.pack(action, id, payload.clone()).await {
            Ok(value) => return Ok(value),
            Err(why) if tries >= SEND_TRIES => return Err(why),
            Err(_) => {
                tokio::time::sleep(Duration::from_secs(u64::from(tries))).await;
                tries += 1;
            }
        }
    }
}

#[cfg(test)]
#[path = "offload_tests.rs"]
mod tests;
