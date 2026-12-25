//! Thread commands a host forwards to the machine that owns the thread. The person's own host gets the frame
//! with `machine` set, clears it and sends the frame on `/mesh/rpc` as `PeerRpcBody::UiThreadControl`; the owner
//! runs it as its own command (`crate::rpc` closes the accepted fields per frame type). Clients mirror this list in
//! `packages/contracts-rs/src/remoteThreadOps.ts` (REMOTE_THREAD_OPS "owner" entries).

use goat2_contracts::{ClientFrame, MachineRef};

/// Which peer capability a forwarded thread command needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadCommandKind {
    /// send_input, stop_thread, resolve_request: `ui_thread_control/1`.
    Control,
    /// Artifact commands: `ui_thread_control.artifacts/1`.
    Artifacts,
    /// Artifact library commands: `ui_thread_control.artifact_library/1`.
    ArtifactLibrary,
    /// mark_read: `ui_thread_control.mark_read/1`.
    MarkRead,
    /// mark_read_many: ui_thread_control.mark_read_many/1.
    MarkReadMany,
    /// Everything else in this list: `ui_thread_control.commands/1`.
    Command,
    /// delete_thread, archive_thread: `ui_thread_control.delete_archive/1`; the owner also needs
    /// the sender to have ManageThreads (full peers only).
    DeleteArchive,
    /// answer_secret_request: `ui_thread_control.secret_answers/1`. The sending host forwards it
    /// before its dedupe cache and log, like the owner's own secret path.
    SecretAnswer,
    /// open_secret_intake, answer_secret_envelope: `ui_thread_control.secret_envelopes/1`. Forwarded like a
    /// secret answer, with the phone it came from.
    SecretEnvelope,
    /// remote_vault: `remote_vault/1`. The sending host keeps no receipt and writes no log.
    RemoteVault,
    /// A side chat start (start_thread with sideChatOf) and fork_thread:
    /// `ui_thread_control.side_chat_fork/1`. The owner creates the side chat or fork next to the
    /// thread and keeps its own receipt; the sending host keeps none.
    SideChatFork,
    /// reorder_pinned_thread, stop_held_turn: `ui_thread_control.more_commands/1`.
    MoreCommand,
    /// Workspace status, restore, change and worktree handoff.
    Workspace,
    /// Managed worktree removal requires owner trust.
    RemoveWorktree,
    /// offload_thread: `ui_thread_control.offload/1`; the owner also needs ManageThreads, since a
    /// move stops and archives the thread there.
    Offload,
    /// delete_finished_threads: `ui_thread_control.delete_finished/1`, with ManageThreads like a delete.
    DeleteFinished,
    /// set_thread_project: `ui_thread_control.set_project/1`, with ManageThreads.
    SetProject,
    /// bot_exchange_list, bot_exchange_read, bot_exchange_action: `ui_thread_control.bot_exchanges/1`.
    BotExchange,
    /// Person merge and fresh memory receipt reads.
    MergeReceipts,
    /// approve_worktree_script: `ui_thread_control.worktree_scripts/1`; the owner also needs the
    /// sender to have ManageThreads (full peers only), since an approval lets repository code run there.
    WorktreeScript,
    /// mcp_app_request: `ui_thread_control.mcp_apps/1`. The owner answers it as its own command,
    /// under a request key scoped to the sending peer.
    McpApp,
    /// rewind_branch, switch_branch: `ui_thread_control.branch/1`. The owner keeps the receipt under
    /// a key scoped to the sending peer.
    Branch,
}

impl ThreadCommandKind {
    /// The capability a kind needs when its refusal only names the machine to update. The other
    /// kinds have a flag and a message of their own. After a refused mark_read_many the client
    /// sends single marks.
    pub fn capability(self) -> Option<&'static str> {
        match self {
            Self::MarkReadMany => Some(crate::peer::MESH_CAP_UI_MARK_READ_MANY),
            Self::RemoteVault => Some(crate::peer::MESH_CAP_REMOTE_VAULT),
            Self::Offload => Some(crate::peer::MESH_CAP_UI_OFFLOAD),
            Self::DeleteFinished => Some(crate::peer::MESH_CAP_UI_DELETE_FINISHED),
            Self::SetProject => Some(crate::peer::MESH_CAP_UI_SET_PROJECT),
            Self::BotExchange => Some(crate::peer::MESH_CAP_UI_BOT_EXCHANGES),
            _ => None,
        }
    }
}

/// The answer to a read nobody attended, for a machine that cannot tell it from a person's own: it is not sent there,
/// and the next attended read moves that machine's mark too.
pub fn skipped_read(
    frame: &ClientFrame,
    supports: impl Fn(&str) -> bool,
) -> Option<goat2_contracts::CommandValue> {
    let mut value = goat2_contracts::CommandValue::default();
    match frame {
        ClientFrame::MarkRead {
            attended: Some(false),
            thread_id,
            ..
        } => value.thread_id = Some(thread_id.clone()),
        ClientFrame::MarkReadMany {
            attended: Some(false),
            ..
        } => {
            value.mark_read_many = Some(Box::new(goat2_contracts::MarkReadManyResult::default()));
        }
        _ => return None,
    }
    (!supports(crate::peer::MESH_CAP_UI_READ_ATTENDED)).then_some(value)
}

/// Person controls that also require ManageThreads on the owner, before receipt lookup.
pub fn requires_manage_threads(frame: &ClientFrame) -> bool {
    matches!(
        frame,
        ClientFrame::DeleteThread { .. }
            | ClientFrame::ArchiveThread { .. }
            | ClientFrame::SetThreadParent { .. }
            | ClientFrame::SetThreadProject { .. }
            | ClientFrame::RemoveWorktree { .. }
            | ClientFrame::OffloadThread { .. }
            | ClientFrame::DeleteFinishedThreads { .. }
            | ClientFrame::ApproveWorktreeScript { .. }
    )
}

pub const MANAGE_THREADS_DENIED: &str = "Peer is not permitted to manage threads on this machine";

macro_rules! forwarded {
    ($frame:expr, $bind:ident => $body:expr, $none:expr) => {
        match $frame {
            ClientFrame::SendInput { machine: $bind, .. }
            | ClientFrame::StopThread { machine: $bind, .. }
            | ClientFrame::ResolveRequest { machine: $bind, .. } => {
                $body(ThreadCommandKind::Control)
            }
            ClientFrame::ArtifactList { machine: $bind, .. }
            | ClientFrame::ArtifactGet { machine: $bind, .. }
            | ClientFrame::ArtifactReadText { machine: $bind, .. }
            | ClientFrame::ArtifactCreate { machine: $bind, .. }
            | ClientFrame::ArtifactPromote { machine: $bind, .. }
            | ClientFrame::ArtifactSetPinned { machine: $bind, .. }
            | ClientFrame::ArtifactRestore { machine: $bind, .. }
            | ClientFrame::ArtifactDelete { machine: $bind, .. }
            | ClientFrame::ArtifactRename { machine: $bind, .. }
            | ClientFrame::ArtifactUpdate { machine: $bind, .. }
            | ClientFrame::ArtifactSetStarred { machine: $bind, .. }
            | ClientFrame::ArtifactSaveToWorkspace { machine: $bind, .. } => {
                $body(ThreadCommandKind::Artifacts)
            }
            ClientFrame::ArtifactQuery { machine: $bind, .. }
            | ClientFrame::ArtifactFacets { machine: $bind, .. }
            | ClientFrame::ArtifactPreviews { machine: $bind, .. }
            | ClientFrame::ArtifactSetArchived { machine: $bind, .. }
            | ClientFrame::ArtifactSetPurpose { machine: $bind, .. }
            | ClientFrame::ArtifactMarkOpened { machine: $bind, .. } => {
                $body(ThreadCommandKind::ArtifactLibrary)
            }
            ClientFrame::MarkRead { machine: $bind, .. } => $body(ThreadCommandKind::MarkRead),
            ClientFrame::MarkReadMany { machine: $bind, .. } => {
                $body(ThreadCommandKind::MarkReadMany)
            }
            ClientFrame::ChangeThread { machine: $bind, .. }
            | ClientFrame::EditQueued { machine: $bind, .. }
            | ClientFrame::CancelQueued { machine: $bind, .. }
            | ClientFrame::ReorderQueued { machine: $bind, .. }
            | ClientFrame::PromoteToSteer { machine: $bind, .. }
            | ClientFrame::ResumeQueue { machine: $bind, .. }
            | ClientFrame::HoldQueue { machine: $bind, .. }
            | ClientFrame::ListQueued { machine: $bind, .. }
            | ClientFrame::RetryThread { machine: $bind, .. }
            | ClientFrame::ClearSession { machine: $bind, .. }
            | ClientFrame::StopAgents { machine: $bind, .. }
            | ClientFrame::RenameThread { machine: $bind, .. }
            | ClientFrame::RegenerateThreadTitle { machine: $bind, .. }
            | ClientFrame::SettleThread { machine: $bind, .. }
            | ClientFrame::UnsettleThread { machine: $bind, .. }
            | ClientFrame::SetAutoSettle { machine: $bind, .. }
            | ClientFrame::SnoozeThread { machine: $bind, .. }
            | ClientFrame::UnsnoozeThread { machine: $bind, .. }
            | ClientFrame::SetThreadParent { machine: $bind, .. }
            | ClientFrame::PinThread { machine: $bind, .. }
            | ClientFrame::UnpinThread { machine: $bind, .. }
            | ClientFrame::GetTurnItem { machine: $bind, .. }
            | ClientFrame::RevertCheckpoint { machine: $bind, .. }
            | ClientFrame::HandoffTakeOver { machine: $bind, .. }
            | ClientFrame::StopComputerUse { machine: $bind, .. }
            | ClientFrame::ResumeComputerUse { machine: $bind, .. } => {
                $body(ThreadCommandKind::Command)
            }
            ClientFrame::DeleteThread { machine: $bind, .. }
            | ClientFrame::ArchiveThread { machine: $bind, .. } => {
                $body(ThreadCommandKind::DeleteArchive)
            }
            ClientFrame::RemoveWorktree { machine: $bind, .. } => {
                $body(ThreadCommandKind::RemoveWorktree)
            }
            ClientFrame::OffloadThread { machine: $bind, .. } => $body(ThreadCommandKind::Offload),
            ClientFrame::DeleteFinishedThreads { machine: $bind, .. } => {
                $body(ThreadCommandKind::DeleteFinished)
            }
            ClientFrame::SetThreadProject { machine: $bind, .. } => {
                $body(ThreadCommandKind::SetProject)
            }
            ClientFrame::BotExchangeList { machine: $bind, .. }
            | ClientFrame::BotExchangeRead { machine: $bind, .. }
            | ClientFrame::BotExchangeAction { machine: $bind, .. } => {
                $body(ThreadCommandKind::BotExchange)
            }
            ClientFrame::ApproveWorktreeScript { machine: $bind, .. } => {
                $body(ThreadCommandKind::WorktreeScript)
            }
            ClientFrame::AnswerSecretRequest { machine: $bind, .. } => {
                $body(ThreadCommandKind::SecretAnswer)
            }
            ClientFrame::OpenSecretIntake { machine: $bind, .. }
            | ClientFrame::AnswerSecretEnvelope { machine: $bind, .. } => {
                $body(ThreadCommandKind::SecretEnvelope)
            }
            ClientFrame::RemoteVault { machine: $bind, .. } => {
                $body(ThreadCommandKind::RemoteVault)
            }
            // A start names a machine for a launch too (UiStartThread); only a side chat start is a
            // command on an existing thread of that machine.
            ClientFrame::StartThread {
                machine: $bind,
                side_chat_of: Some(_),
                ..
            }
            | ClientFrame::ForkThread { machine: $bind, .. }
            | ClientFrame::CreateSideChat { machine: $bind, .. }
            | ClientFrame::PreCompactFork { machine: $bind, .. } => {
                $body(ThreadCommandKind::SideChatFork)
            }
            ClientFrame::ReorderPinnedThread { machine: $bind, .. }
            | ClientFrame::StopHeldTurn { machine: $bind, .. }
            | ClientFrame::PersistenceControl { machine: $bind, .. }
            | ClientFrame::GoalControl { machine: $bind, .. } => {
                $body(ThreadCommandKind::MoreCommand)
            }
            ClientFrame::GetThreadWorkspaceStatus { machine: $bind, .. }
            | ClientFrame::RestoreThreadWorkspace { machine: $bind, .. }
            | ClientFrame::ChangeThreadWorkspace { machine: $bind, .. }
            | ClientFrame::HandoffWorktree { machine: $bind, .. } => {
                $body(ThreadCommandKind::Workspace)
            }
            ClientFrame::MergeBack { machine: $bind, .. }
            | ClientFrame::MemoryTurnReceipt { machine: $bind, .. } => {
                $body(ThreadCommandKind::MergeReceipts)
            }
            ClientFrame::McpAppRequest { machine: $bind, .. } => $body(ThreadCommandKind::McpApp),
            ClientFrame::RewindBranch { machine: $bind, .. }
            | ClientFrame::SwitchBranch { machine: $bind, .. } => $body(ThreadCommandKind::Branch),
            _ => $none,
        }
    };
}

/// The machine a person's thread command names, when it is one this host forwards to that machine.
pub fn thread_command_machine(frame: &ClientFrame) -> Option<(&MachineRef, ThreadCommandKind)> {
    forwarded!(frame, machine => |kind| machine.as_ref().map(|m| (m, kind)), None)
}

/// The kind of a forwarded thread command, whether or not it still names a machine (the owner gets
/// it without one).
pub fn forwarded_kind(frame: &ClientFrame) -> Option<ThreadCommandKind> {
    forwarded!(frame, _machine => Some, None)
}

/// Clears the machine before the frame goes to its owner (the owner runs it as a local command). Returns the
/// command's kind, or None for a frame that is not a forwarded thread command.
pub fn clear_thread_command_machine(frame: &mut ClientFrame) -> Option<ThreadCommandKind> {
    forwarded!(frame, machine => |kind| { *machine = None; Some(kind) }, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(json: serde_json::Value) -> ClientFrame {
        serde_json::from_value(json).expect("frame")
    }

    #[test]
    fn names_and_clears_the_machine_of_forwarded_thread_commands() {
        let machine = serde_json::json!({"nodeId": "mbp-hub", "name": "jun's MacBook Pro"});
        for (json, kind) in [
            (
                serde_json::json!({"type": "change_thread", "reqId": "r", "clientRequestId": "c", "threadId": "t", "machine": machine, "runtimeMode": "full-access"}),
                ThreadCommandKind::Command,
            ),
            (
                serde_json::json!({"type": "rename_thread", "reqId": "r", "clientRequestId": "c", "threadId": "t", "machine": machine, "title": "x"}),
                ThreadCommandKind::Command,
            ),
            (
                serde_json::json!({"type": "settle_thread", "reqId": "r", "clientRequestId": "c", "threadId": "t", "machine": machine}),
                ThreadCommandKind::Command,
            ),
            (
                serde_json::json!({"type": "stop_thread", "reqId": "r", "clientRequestId": "c", "threadId": "t", "machine": machine}),
                ThreadCommandKind::Control,
            ),
            (
                serde_json::json!({"type": "mark_read", "reqId": "r", "clientRequestId": "c", "threadId": "t", "machine": machine, "seq": 3}),
                ThreadCommandKind::MarkRead,
            ),
            (
                serde_json::json!({"type": "mark_read_many", "reqId": "r", "clientRequestId": "c", "machine": machine, "entries": [{"threadId": "t", "seq": 3}]}),
                ThreadCommandKind::MarkReadMany,
            ),
            (
                serde_json::json!({"type": "delete_thread", "reqId": "r", "clientRequestId": "c", "threadId": "t", "machine": machine}),
                ThreadCommandKind::DeleteArchive,
            ),
            (
                serde_json::json!({"type": "archive_thread", "reqId": "r", "clientRequestId": "c", "threadId": "t", "machine": machine, "archived": true}),
                ThreadCommandKind::DeleteArchive,
            ),
            (
                serde_json::json!({"type": "answer_secret_request", "reqId": "r", "clientRequestId": "c", "threadId": "t", "machine": machine, "requestId": "q", "answer": {"type": "decline"}}),
                ThreadCommandKind::SecretAnswer,
            ),
            (
                serde_json::json!({"type": "open_secret_intake", "reqId": "r", "clientRequestId": "c", "threadId": "t", "machine": machine, "requestId": "q"}),
                ThreadCommandKind::SecretEnvelope,
            ),
            (
                serde_json::json!({"type": "start_thread", "reqId": "r", "clientRequestId": "c", "kind": "user", "title": "Side 1", "sideChatOf": "t", "machine": machine}),
                ThreadCommandKind::SideChatFork,
            ),
            (
                serde_json::json!({"type": "fork_thread", "reqId": "r", "clientRequestId": "c", "threadId": "t", "machine": machine}),
                ThreadCommandKind::SideChatFork,
            ),
            (
                serde_json::json!({"type": "reorder_pinned_thread", "reqId": "r", "clientRequestId": "c", "threadId": "t", "machine": machine, "orderKey": "a0"}),
                ThreadCommandKind::MoreCommand,
            ),
            (
                serde_json::json!({"type": "stop_held_turn", "reqId": "r", "clientRequestId": "c", "threadId": "t", "machine": machine, "nativeTurnId": "turn-1"}),
                ThreadCommandKind::MoreCommand,
            ),
            (
                serde_json::json!({"type":"get_thread_workspace_status","reqId":"r","clientRequestId":"c","threadId":"t","machine":machine}),
                ThreadCommandKind::Workspace,
            ),
            (
                serde_json::json!({"type":"restore_thread_workspace","reqId":"r","clientRequestId":"c","threadId":"t","machine":machine,"mode":"restore"}),
                ThreadCommandKind::Workspace,
            ),
            (
                serde_json::json!({"type":"change_thread_workspace","reqId":"r","clientRequestId":"c","threadId":"t","machine":machine,"workspaceStrategy":{"type":"root"}}),
                ThreadCommandKind::Workspace,
            ),
            (
                serde_json::json!({"type":"delete_finished_threads","reqId":"r","clientRequestId":"c","threadId":"t","machine":machine,"threads":[{"threadId":"a","seq":3}],"includeUnsaved":true}),
                ThreadCommandKind::DeleteFinished,
            ),
            (
                serde_json::json!({"type":"set_thread_project","reqId":"r","clientRequestId":"c","threadId":"t","machine":machine,"projectId":null}),
                ThreadCommandKind::SetProject,
            ),
            (
                serde_json::json!({"type":"offload_thread","reqId":"r","clientRequestId":"c","threadId":"t","machine":machine,"sourceNodeId":"mbp-hub"}),
                ThreadCommandKind::Offload,
            ),
            (
                serde_json::json!({"type":"handoff_worktree","reqId":"r","clientRequestId":"c","threadId":"t","machine":machine,"branch":"topic"}),
                ThreadCommandKind::Workspace,
            ),
            (
                serde_json::json!({"type":"merge_back","reqId":"r","clientRequestId":"c","threadId":"t","targetThreadId":"u","machine":machine}),
                ThreadCommandKind::MergeReceipts,
            ),
            (
                serde_json::json!({"type":"memory_turn_receipt","reqId":"r","clientRequestId":"c","threadId":"t","turnId":"turn","machine":machine}),
                ThreadCommandKind::MergeReceipts,
            ),
            (
                serde_json::json!({"type":"persistence_control","reqId":"r","clientRequestId":"c","threadId":"t","machine":machine,"action":"resume","expectedRunId":"run"}),
                ThreadCommandKind::MoreCommand,
            ),
            (
                serde_json::json!({"type": "goal_control", "reqId": "r", "clientRequestId": "c", "threadId": "t", "machine": machine, "action": "resume"}),
                ThreadCommandKind::MoreCommand,
            ),
            (
                serde_json::json!({"type":"handoff_take_over","reqId":"r","clientRequestId":"c","threadId":"t","requestId":"req-1","machine":machine}),
                ThreadCommandKind::Command,
            ),
            (
                serde_json::json!({"type":"stop_computer_use","reqId":"r","clientRequestId":"c","reason":"user stop","machine":machine}),
                ThreadCommandKind::Command,
            ),
            (
                serde_json::json!({"type":"resume_computer_use","reqId":"r","clientRequestId":"c","machine":machine}),
                ThreadCommandKind::Command,
            ),
            (
                serde_json::json!({"type":"approve_worktree_script","reqId":"r","clientRequestId":"c","threadId":"t","machine":machine,"expectedRunId":"prep-1","expectedDigest":"a".repeat(64)}),
                ThreadCommandKind::WorktreeScript,
            ),
            (
                serde_json::json!({"type":"mcp_app_request","reqId":"r","clientRequestId":"c","threadId":"t","itemId":"i","machine":machine,"request":{"op":"call_tool","name":"n","arguments":{}}}),
                ThreadCommandKind::McpApp,
            ),
            (
                serde_json::json!({"type":"rewind_branch","reqId":"r","clientRequestId":"c","threadId":"t","targetRunId":"run","machine":machine}),
                ThreadCommandKind::Branch,
            ),
            (
                serde_json::json!({"type":"switch_branch","reqId":"r","clientRequestId":"c","threadId":"t","targetRunId":"run","machine":machine}),
                ThreadCommandKind::Branch,
            ),
        ] {
            let mut f = frame(json);
            let (m, k) = thread_command_machine(&f).expect("forwarded");
            assert_eq!((m.node_id.as_str(), k), ("mbp-hub", kind));
            assert_eq!(clear_thread_command_machine(&mut f), Some(kind));
            assert!(thread_command_machine(&f).is_none(), "machine cleared");
        }
    }

    #[test]
    fn a_local_frame_or_an_unforwarded_type_is_not_a_remote_thread_command() {
        let local = frame(
            serde_json::json!({"type": "rename_thread", "reqId": "r", "clientRequestId": "c", "threadId": "t", "title": "x"}),
        );
        assert!(thread_command_machine(&local).is_none());
        let local_approve = frame(
            serde_json::json!({"type":"approve_worktree_script","reqId":"r","clientRequestId":"c","threadId":"t","expectedRunId":"prep-1","expectedDigest":"a".repeat(64)}),
        );
        assert!(thread_command_machine(&local_approve).is_none());
        // Approving lets repository code run on the owner: owner-trusted peers only.
        assert!(requires_manage_threads(&local_approve));
        // A start on another machine without sideChatOf is a launch (UiStartThread), never a thread command.
        let launch = frame(
            serde_json::json!({"type": "start_thread", "reqId": "r", "clientRequestId": "c", "kind": "user", "machine": {"nodeId": "mbp-hub", "name": "x"}}),
        );
        assert!(thread_command_machine(&launch).is_none());
    }
}
