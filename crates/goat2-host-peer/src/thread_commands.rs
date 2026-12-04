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
    /// mark_read: `ui_thread_control.mark_read/1`.
    MarkRead,
    /// Everything else in this list: `ui_thread_control.commands/1`.
    Command,
    /// delete_thread, archive_thread: `ui_thread_control.delete_archive/1`; the owner also needs
    /// the sender to have ManageThreads (full peers only).
    DeleteArchive,
    /// answer_secret_request: `ui_thread_control.secret_answers/1`. The sending host forwards it
    /// before its dedupe cache and log, like the owner's own secret path.
    SecretAnswer,
}

macro_rules! forwarded {
    ($frame:expr, $bind:ident => $body:expr, $none:expr) => {
        match $frame {
            ClientFrame::SendInput { machine: $bind, .. }
            | ClientFrame::StopThread { machine: $bind, .. }
            | ClientFrame::ResolveRequest { machine: $bind, .. } => {
                $body(ThreadCommandKind::Control)
            }
            ClientFrame::MarkRead { machine: $bind, .. } => $body(ThreadCommandKind::MarkRead),
            ClientFrame::ChangeThread { machine: $bind, .. }
            | ClientFrame::EditQueued { machine: $bind, .. }
            | ClientFrame::CancelQueued { machine: $bind, .. }
            | ClientFrame::ReorderQueued { machine: $bind, .. }
            | ClientFrame::PromoteToSteer { machine: $bind, .. }
            | ClientFrame::ResumeQueue { machine: $bind, .. }
            | ClientFrame::RetryThread { machine: $bind, .. }
            | ClientFrame::StopAgents { machine: $bind, .. }
            | ClientFrame::RenameThread { machine: $bind, .. }
            | ClientFrame::RegenerateThreadTitle { machine: $bind, .. }
            | ClientFrame::SettleThread { machine: $bind, .. }
            | ClientFrame::UnsettleThread { machine: $bind, .. }
            | ClientFrame::SetAutoSettle { machine: $bind, .. }
            | ClientFrame::SnoozeThread { machine: $bind, .. }
            | ClientFrame::UnsnoozeThread { machine: $bind, .. }
            | ClientFrame::PinThread { machine: $bind, .. }
            | ClientFrame::UnpinThread { machine: $bind, .. }
            | ClientFrame::GetTurnItem { machine: $bind, .. }
            | ClientFrame::RevertCheckpoint { machine: $bind, .. } => {
                $body(ThreadCommandKind::Command)
            }
            ClientFrame::DeleteThread { machine: $bind, .. }
            | ClientFrame::ArchiveThread { machine: $bind, .. } => {
                $body(ThreadCommandKind::DeleteArchive)
            }
            ClientFrame::AnswerSecretRequest { machine: $bind, .. } => {
                $body(ThreadCommandKind::SecretAnswer)
            }
            _ => $none,
        }
    };
}

/// The machine a person's thread command names, when it is one this host forwards to that machine.
pub fn thread_command_machine(frame: &ClientFrame) -> Option<(&MachineRef, ThreadCommandKind)> {
    forwarded!(frame, machine => |kind| machine.as_ref().map(|m| (m, kind)), None)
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
        let mut other = frame(
            serde_json::json!({"type": "fork_thread", "reqId": "r", "clientRequestId": "c", "threadId": "t"}),
        );
        assert_eq!(clear_thread_command_machine(&mut other), None);
    }
}
