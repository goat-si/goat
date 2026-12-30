//! Serializes host commands and exposes a payload-free snapshot of the current holder.
use std::sync::Mutex;

use crate::api::Command;

#[derive(Default)]
pub struct CommandLock {
    lock: tokio::sync::Mutex<()>,
    holder: Mutex<Option<(&'static str, std::time::Instant)>>,
}

pub struct CommandGuard<'a> {
    owner: &'a CommandLock,
    guard: Option<tokio::sync::MutexGuard<'a, ()>>,
}

impl CommandLock {
    pub async fn lock(&self, label: &'static str) -> CommandGuard<'_> {
        let guard = self.lock.lock().await;
        *self.holder.lock().unwrap_or_else(|e| e.into_inner()) =
            Some((label, std::time::Instant::now()));
        CommandGuard {
            owner: self,
            guard: Some(guard),
        }
    }

    /// A point-in-time observation, not a claim about the full duration of a wait.
    pub fn holder(&self) -> Option<&'static str> {
        self.holder
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map(|(label, _)| label)
    }

    /// Holder and its age at the time this snapshot is taken.
    pub fn holder_snapshot(&self) -> Option<(&'static str, u64)> {
        self.holder
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .map(|(label, since)| {
                (
                    label,
                    since.elapsed().as_millis().min(u64::MAX as u128) as u64,
                )
            })
    }
}

impl Drop for CommandGuard<'_> {
    fn drop(&mut self) {
        // Keep the metadata lock through unlock so an old guard cannot clear a new holder.
        let mut holder = self.owner.holder.lock().unwrap_or_else(|e| e.into_inner());
        *holder = None;
        drop(self.guard.take());
    }
}

/// Match variants without formatting or serializing their arguments.
pub fn command_label(frame: &crate::api::Command) -> &'static str {
    super::commands::variant_name(frame)
}

/// A command that runs without the command lock: it waits on work outside this host (a peer, git,
/// a download, a person) or serializes itself, so other commands proceed meanwhile.
pub fn runs_off_the_command_lock(frame: &Command) -> bool {
    matches!(
        frame,
        Command::FleetUpdateCheck { .. }
        // The thread actor serializes pause/resume. A native interrupt may wait on the engine.
        | Command::PersistenceControl { .. }
        // Marks only move forward and the attention lock orders them; a cold unread scan reads logs.
        | Command::MarkReadMany { .. }
        | Command::IdentityRead { .. }
        | Command::IdentitySet { .. }
        // Commits through the Pool record's leader (a quorum round trip): never under the command lock.
        | Command::PoolPrimarySet { .. }
        // Reads Tailscale, Pen (up to 5 s) and probes devices (1.5 s each): never under the command lock.
        | Command::TailnetPeersList { .. }
        // A code join waits on another machine and its person (up to 10 minutes): never under the command lock.
        | Command::CodeJoinStart { .. }
        | Command::CodeJoinFinish { .. }
        | Command::CodeJoinAnswer { .. }
        | Command::AccountJoinAnswer { .. }
        | Command::MachineJoinInvite { .. }
        // Waits minutes on OpenCodex Children (P1-03.1); FleetUpdater runs one sync at a time itself.
        // lan_lease changes the in-memory switch only (docs/design/pen-lan-off.md rule 4 B).
        | Command::LanLease { .. }
        | Command::OpencodexSync { .. }
        | Command::SearchAcpRegistry { .. }
        | Command::PrepareAcpRegistryAgent { .. }
        // Starts the agent and waits up to 25 s for its session/list: never under the command lock.
        | Command::ListAcpRegistrySessions { .. }
        // Starts the provider and waits on its service; the driver runs one per account at a time.
        | Command::ProviderConsumeResetCredit { .. }
        | Command::RescanGlobalSkills { .. }
        // Reads a Codex home of any size; imports run one at a time under their own lock.
        | Command::ListCodexThreads { .. }
        | Command::ImportCodexThreads { .. }
        // Orders itself per thread (reservations, then each thread's fence).
        | Command::SetThreadProject { .. }
        | Command::TerminalOpenTui { .. }
        | Command::WorkspaceWriteFile { .. }
        | Command::WorkspaceCreateDirectory { .. }
        | Command::CreateDirectory { .. }
        | Command::GetTurnItem { .. }
        | Command::CreateAssetUrl { .. }
        // Runs a person's script for up to two minutes; the scheduler takes one per routine.
        | Command::TestGateScript { .. }
        // Waits up to stop_agents_wait for runs to end: never under the command lock.
        | Command::StopAgents { .. }
        | Command::CloudAgent { .. } // waits on a provider
        // git, a snapshot and a folder move (P5-W): never under the command lock.
        | Command::RemoveWorktree { .. }
        | Command::CleanWorktreeBuildArtifacts { .. }
        | Command::RestoreThreadWorkspace { .. }
        | Command::HandoffWorktree { .. }
        | Command::ChangeThreadWorkspace { .. }
        | Command::RevertCheckpoint { .. }
        // A provider fork and a file restore; the thread's actor serializes them per thread.
        | Command::RewindBranch { .. }
        | Command::SwitchBranch { .. }
        // Local Git commit/push/create-PR & branch ops (P3-G): serialized per-repo, never under the command lock.
        | Command::GitRunAction { .. }
        | Command::GitPull { .. }
        | Command::IssueWrite { .. }
        | Command::PullRequestRunAction { .. }
        | Command::PullRequestUpdate { .. }
        | Command::PullRequestComment { .. }
        | Command::PullRequestUpdateComment { .. }
        | Command::PullRequestSubmitReview { .. }
        | Command::PullRequestReplyThread { .. }
        | Command::PullRequestSetThreadResolution { .. }
        | Command::PullRequestSetReaction { .. }
        | Command::PullRequestSetFileViewed { .. }
        | Command::PullRequestRequestReviewers { .. }
        | Command::PullRequestSetLabels { .. }
        | Command::PullRequestSetMilestone { .. }
        | Command::PullRequestSetAssignees { .. }
        | Command::GitCreateBranch { .. }
        | Command::GitCheckoutBranch { .. }
        | Command::GitPreparePullRequestThread { .. }
        | Command::GitInit { .. }
        | Command::GitApplyPatch { .. }
        | Command::PublishRepository { .. }
        | Command::GitDeleteBranch { .. }
        | Command::LinkThreadPullRequest { .. }
        | Command::UnlinkThreadPullRequest { .. }
        | Command::WatchThreadPullRequest { .. }
        | Command::RunStorageCleanup { .. }
        | Command::RespondWorktreeCleanupPreview { .. }
        // Downloads and verifies the pinned driver (up to minutes on a slow link); the install
        // runs one at a time on its own lock, never under the command lock.
        | Command::ComputerUseInstallDriver { .. }
        // Pen 2 remote machine open/interest may dial a remote peer: never under the command lock.
        | Command::OpenMachine { .. }
        | Command::RetryMachine { .. }
        | Command::SetMachineInterest { .. }
        | Command::SetMachineEnabled { .. }
        | Command::StartThread { machine: Some(_), .. }
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn holder_tracks_handoffs_and_cancelled_waiters() {
        let lock = std::sync::Arc::new(CommandLock::default());
        assert_eq!(lock.holder(), None);
        let first = lock.lock("first").await;
        assert_eq!(lock.holder(), Some("first"));
        let other = lock.clone();
        let waiting = tokio::spawn(async move {
            other.lock("cancelled").await;
        });
        tokio::task::yield_now().await;
        waiting.abort();
        let _ = waiting.await;
        assert_eq!(lock.holder(), Some("first"));
        drop(first);
        assert_eq!(lock.holder(), None);
        let second = lock.lock("second").await;
        assert_eq!(lock.holder(), Some("second"));
        drop(second);
        assert_eq!(lock.holder(), None);
    }

    #[tokio::test]
    async fn cancellation_of_holder_clears_the_label() {
        let lock = std::sync::Arc::new(CommandLock::default());
        let other = lock.clone();
        let (ready, received) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _guard = other.lock("StopThread").await;
            ready.send(()).unwrap();
            std::future::pending::<()>().await;
        });
        received.await.unwrap();
        assert_eq!(lock.holder(), Some("StopThread"));
        task.abort();
        let _ = task.await;
        assert_eq!(lock.holder(), None);
        let _next = lock.lock("SendInput").await;
        assert_eq!(lock.holder(), Some("SendInput"));
    }

    #[tokio::test]
    async fn holder_snapshot_reports_monotonic_age() {
        let lock = CommandLock::default();
        let _guard = lock.lock("ChangeThread").await;
        {
            let mut holder = lock.holder.lock().unwrap();
            *holder = Some((
                "ChangeThread",
                std::time::Instant::now() - std::time::Duration::from_millis(650),
            ));
        }
        let (label, age_ms) = lock.holder_snapshot().unwrap();
        assert_eq!(label, "ChangeThread");
        assert!(age_ms >= 650);
    }

    #[test]
    fn command_label_ignores_payload() {
        let frame = crate::api::Command::StopThread {
            req_id: "private-request".into(),
            client_request_id: "private-key".into(),
            thread_id: goat2_contracts::ThreadId::new("private-thread"),
            machine: None,
            expected_run_id: None,
        };
        assert_eq!(command_label(&frame), "StopThread");
    }
}
