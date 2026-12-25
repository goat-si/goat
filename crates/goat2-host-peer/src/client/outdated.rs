//! What a machine on an older version cannot take yet, in words for the person.

use super::PeerRpcClient;
use crate::thread_commands::ThreadCommandKind as Kind;

impl PeerRpcClient {
    /// Why a command of `kind` does not go to this machine, shown as `label`. None when it can. An older owner would
    /// refuse the shape of the frame without saying why.
    pub fn outdated_for(&self, kind: Kind, label: &str) -> Option<String> {
        Some(match kind {
            Kind::Artifacts if !self.supports_ui_thread_artifacts => {
                "Update the remote machine to use its artifacts".to_owned()
            }
            Kind::ArtifactLibrary if !self.supports(crate::peer::MESH_CAP_UI_ARTIFACT_LIBRARY) => {
                format!(
                    "Update GOAT 2 on {} to browse its artifact library",
                    self.peer_name
                )
            }
            Kind::MergeReceipts if !self.supports_ui_merge_receipts => {
                format!("Update GOAT 2 on {label}")
            }
            Kind::RemoveWorktree if !self.supports_ui_remove_worktree => {
                format!("Update GOAT 2 on {label}")
            }
            // An older owner refuses the frame shape: the person approves on that machine instead.
            Kind::WorktreeScript if !self.supports_ui_worktree_scripts => {
                format!(
                    "Update GOAT 2 on {label} to approve its setup scripts and Git hooks from another machine"
                )
            }
            Kind::Workspace if !self.supports_ui_thread_workspace => {
                format!("Update GOAT 2 on {label}")
            }
            Kind::MarkRead if !self.supports_ui_mark_read => {
                "Update the remote machine to share read state with it".to_owned()
            }
            Kind::Command if !self.supports_ui_thread_commands => {
                "Update the remote machine to change its threads from here".to_owned()
            }
            Kind::DeleteArchive if !self.supports_ui_delete_archive => {
                // GOAT 1 addresses archive and delete to the thread's own environment
                // (useThreadActionMenu.ts:346); an older owner refuses the frame shape.
                format!(
                    "Update GOAT 2 on {label} to delete or archive its threads from another machine"
                )
            }
            Kind::SecretAnswer if !self.supports_ui_secret_answers => {
                "Update the remote machine to answer its secret requests from here".to_owned()
            }
            Kind::SecretEnvelope if !self.supports_ui_secret_envelopes => {
                "Update the remote machine to send it sealed answers from here".to_owned()
            }
            Kind::MoreCommand if !self.supports_ui_more_thread_commands => {
                format!(
                    "Update GOAT 2 on {label} to reorder its pinned threads or stop its held Codex turns from another machine"
                )
            }
            Kind::SideChatFork if !self.supports_ui_side_chat_fork => {
                // GOAT 1 creates a side chat or fork in the thread's own environment
                // (SideChatSurface.tsx:92-105, useForkThread.ts:80-82); an older owner refuses the frame.
                format!(
                    "Update GOAT 2 on {label} to start side chats and forks of its threads from another machine"
                )
            }
            // An older owner refuses the frame shape: say so before anything is sent.
            Kind::McpApp if !self.supports_ui_mcp_apps => {
                format!(
                    "Update GOAT 2 on {label} to use the app views of its threads from another machine"
                )
            }
            Kind::Branch if !self.supports_ui_branch => {
                format!(
                    "Update GOAT 2 on {label} to edit earlier messages and switch versions of its threads from another machine"
                )
            }
            kind if kind.capability().is_some_and(|cap| !self.supports(cap)) => {
                format!("Update GOAT 2 on {}", self.peer_name)
            }
            _ => return None,
        })
    }
}
