//! Shared command plumbing: refusals, callers, remote routing, merge-back hand-off and in-flight starts.

use super::*;

/// A command's refusal on its way to the dedupe: the wire error and whether it is a refusal of a
/// passing condition ([passing_refusal]). `passing` never reaches the wire.
#[derive(Debug, Clone)]
pub struct Refused {
    pub(super) error: CommandError,
    pub(super) passing: bool,
    pub(super) reconcile_fork: bool,
}

impl Refused {
    /// A fork exists, but its parent notification needs reconciliation on retry.
    pub fn fork_reconcile(error: CommandError) -> Self {
        tracing::warn!(detail = %error.message, "fork parent reconciliation failed");
        let mut outcome = command_error(
            Reason::UnknownOutcome,
            "the fork effect may exist; retry with the same key to reconcile",
        );
        outcome.retryable = true;
        Self {
            error: outcome,
            passing: false,
            reconcile_fork: true,
        }
    }
    /// A refusal of a passing condition given before the command wrote or sent anything. Use it
    /// only where both hold (see [passing_refusal] for the sites).
    pub fn passing(reason: Reason, message: impl Into<String>) -> Self {
        Self {
            error: command_error(reason, message),
            passing: true,
            reconcile_fork: false,
        }
    }

    /// A passing refusal preserving an already-constructed wire error (e.g., pre-mutation
    /// validation/availability checks before any repository or remote change).
    pub(crate) fn passing_error(error: CommandError) -> Self {
        Self {
            error,
            passing: true,
            reconcile_fork: false,
        }
    }

    /// The same refusal, replayed by the dedupe.
    pub(super) fn cached(self) -> Self {
        Self {
            passing: false,
            reconcile_fork: false,
            ..self
        }
    }
}

/// Any other refusal is replayed (the safe default).
impl From<CommandError> for Refused {
    fn from(error: CommandError) -> Self {
        Self {
            error,
            passing: false,
            reconcile_fork: false,
        }
    }
}

impl From<Box<CommandError>> for Refused {
    fn from(error: Box<CommandError>) -> Self {
        Self::from(*error)
    }
}

impl From<Box<Refused>> for Refused {
    fn from(error: Box<Refused>) -> Self {
        *error
    }
}

/// An actor's refusal keeps its mark ([Refusal::passing]).
impl From<Refusal> for Refused {
    fn from(r: Refusal) -> Self {
        let mut error = command_error(r.code, r.message);
        error.details = r.details;
        Self {
            error,
            passing: r.passing,
            reconcile_fork: false,
        }
    }
}

/// What [execute] answers before the dedupe keeps it.
pub type Executed = Result<CommandValue, Refused>;

/// Settings for a new thread.
pub struct NewThread {
    pub kind: ThreadKind,
    pub title: String,
    pub bot_id: Option<BotId>,
    pub parent: Option<ParentRef>,
    pub launched_by: Option<goat2_contracts::LaunchLineage>,
    /// Recorded as `thread.created` `botWorkKind` (see [bot_work_kind_for]).
    pub bot_work_kind: Option<goat2_contracts::BotWorkKind>,
    pub side_chat_of: Option<ThreadId>,
    pub engine: EngineConfig,
    /// The project the thread belongs to (C5-22 `start_thread` projectId).
    pub project_id: Option<goat2_contracts::ProjectId>,
}

/// Run one command with the dedupe rule.
#[derive(Debug, Clone)]
pub struct CallerRun {
    pub thread_id: ThreadId,
    pub run_id: goat2_contracts::RunId,
    pub process_generation: u64,
}

impl CallerRun {
    /// Whether the thread's published runtime still names this run as live: its active run, the
    /// same process generation, not stopping, not fenced. The actor's `caller_live` check for a
    /// caller on another thread, and the pre-check of [send_with_attachments]; for its own
    /// thread's caller the actor also checks its phase and its own fence flag.
    pub(in crate::core) fn published_live(&self, runtime: Option<&crate::core::Runtime>) -> bool {
        runtime.is_some_and(|rt| {
            rt.active_run.as_ref() == Some(&self.run_id)
                && rt.process_generation == self.process_generation
                && !rt.stopping
                && rt.fenced.is_none()
        })
    }
}

/// Lane RP: an Add project frame (`browse_directory`, `open_project_folder`, `create_project`)
/// naming another machine goes to that machine over Pen 2 and never runs here; naming this machine it
/// runs as if it named none. The UI socket routes the same way before a frame reaches the core
/// (goat2-host-ws ws/remote_projects.rs); this covers every other caller of the command path.
type RoutedCommand<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>>;

#[inline(never)]
pub(super) fn route_remote_projects<'a>(
    host: &'a Host,
    frame: &mut Command,
) -> Option<RoutedCommand<'a>> {
    let machine = goat2_host_peer::remote_projects::projects_machine(frame)?.clone();
    if crate::api::WsHost::this_machine(host).is_some_and(|local| local.node_id == machine.node_id)
    {
        goat2_host_peer::remote_projects::clear_projects_machine(frame);
        return None;
    }
    let frame = frame.clone();
    Some(Box::pin(async move {
        let value = Box::pin(crate::mcp::remote_dispatch::ui_remote_projects(
            host, &machine, frame,
        ))
        .await?;
        serde_json::from_value::<CommandValue>(value).map_err(|_| {
            command_error(
                Reason::Internal,
                "the other machine returned an invalid project result",
            )
        })
    }))
}

pub(super) struct PreLockCommand {
    pub(super) frame: Command,
    pub(super) caller_run: Option<CallerRun>,
    pub(super) conn_id: u64,
    pub(super) conn_alive: Option<Arc<std::sync::atomic::AtomicBool>>,
    pub(super) restrict_workspace: bool,
    pub(super) command_label: &'static str,
    pub(super) arrived: tokio::time::Instant,
    pub(super) key: String,
}

pub(super) type PreLockOutcome = Result<Box<CommandReply>, Box<PreLockCommand>>;
type PreLockFuture<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = PreLockOutcome> + Send + 'a>>;

#[inline(never)]
pub(super) fn box_handle_merge_back_pre_lock<'a, 'b>(
    host: &'a Host,
    frame: Command,
    caller_run: Option<CallerRun>,
    conn_id: u64,
    conn_alive: Option<Arc<std::sync::atomic::AtomicBool>>,
    restrict_workspace: bool,
    rest: &'b mut Option<LockedRest<'a>>,
) -> PreLockFuture<'b>
where
    'a: 'b,
{
    Box::pin(handle_merge_back_pre_lock(
        host,
        frame,
        caller_run,
        conn_id,
        conn_alive,
        restrict_workspace,
        rest,
    ))
}

/// The rest of a command that [locked_admission] admitted, run after its frame is gone.
pub(super) type LockedRest<'a> =
    std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'a>>;

/// The serialized command path in two frames. A debug build keeps every temporary of an async fn
/// in its stack frame: [locked_admission] (guards, dedupe, receipts, about 500 KiB from its many
/// 7.3 KB replies) returns before the command it admitted runs, so that frame never sits under the
/// command's own. One task, so task-locals (caller authority, send trace) still apply.
pub(super) async fn handle_merge_back_locked(
    host: &Host,
    passed: Box<PreLockCommand>,
) -> CommandReply {
    let mut rest = None;
    let reply = box_locked_admission(host, passed, &mut rest).await;
    match rest {
        Some(rest) => rest.await,
        None => reply,
    }
}

#[inline(never)]
fn box_locked_admission<'a, 'b>(
    host: &'a Host,
    passed: Box<PreLockCommand>,
    rest: &'b mut Option<LockedRest<'a>>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = CommandReply> + Send + 'b>>
where
    'a: 'b,
{
    Box::pin(locked_admission(host, passed, rest))
}

/// Hands the rest of an admitted command to [handle_merge_back_locked]; its reply replaces this one.
pub(super) fn hand_on<'a>(
    slot: &mut Option<LockedRest<'a>>,
    rest: LockedRest<'a>,
) -> Box<CommandReply> {
    *slot = Some(rest);
    Box::new(Ok(CommandValue::default()))
}

pub(super) struct DetachedStart {
    pub(super) key: String,
    pub(super) args: Value,
    pub(super) frame: Command,
    pub(super) arrived: tokio::time::Instant,
    pub(super) conn_id: u64,
    pub(super) conn_alive: Option<Arc<std::sync::atomic::AtomicBool>>,
    pub(super) answered: tokio::sync::watch::Sender<Option<CommandReply>>,
}

pub(super) enum RefreshAdmission {
    Reply(Box<CommandReply>),
    Wait(tokio::sync::watch::Receiver<Option<CommandReply>>),
    Run(tokio::sync::watch::Sender<Option<CommandReply>>),
}

/// Ends an in-flight entry: with the reply, or (dropped unanswered) with an error for waiters.
pub(super) struct FinishInFlight<'a> {
    pub(super) host: &'a Host,
    pub(super) key: &'a str,
    pub(super) answered: Option<tokio::sync::watch::Sender<Option<CommandReply>>>,
    pub(super) issue_write: bool,
    pub(super) persist_unknown_on_drop: bool,
    pub(super) unknown_on_drop: bool,
}

impl FinishInFlight<'_> {
    pub(super) fn answer(&mut self, reply: CommandReply) {
        if let Some(answered) = self.answered.take() {
            self.host
                .inner
                .in_flight
                .lock()
                .expect("in flight")
                .remove(self.key);
            let _ = answered.send(Some(reply));
        }
    }
}

impl Drop for FinishInFlight<'_> {
    fn drop(&mut self) {
        if self.persist_unknown_on_drop && self.answered.is_some() {
            // Keep the in-flight entry until a command-lock turn has passed: a concurrent retry
            // may already have read the cache and still needs to find this reservation.
            let cleaning = self
                .host
                .inner
                .in_flight
                .lock()
                .expect("in flight")
                .get(self.key)
                .is_some_and(|e| {
                    e.args.get("type").and_then(Value::as_str)
                        == Some("clean_worktree_build_artifacts")
                });
            let mut error = command_error(
                Reason::UnknownOutcome,
                if cleaning {
                    "Build output may have been removed. Refresh the worktree list before trying again."
                } else if self.issue_write {
                    "The change may have been applied. Check the issue before trying again."
                } else {
                    "The change may have been applied. Check the pull request before trying again."
                },
            );
            error.retryable = false;
            {
                let mut dedupe = self.host.inner.dedupe.lock().expect("dedupe");
                let in_flight = self.host.inner.in_flight.lock().expect("in flight");
                if let Some(entry) = in_flight.get(self.key) {
                    dedupe.insert(
                        self.key.to_owned(),
                        DedupeEntry {
                            args: Some(entry.args.clone()),
                            rebuilt: None,
                            reply: Err(error.clone()),
                            rerun: false,
                        },
                    );
                }
            }
            if let Some(answered) = self.answered.take() {
                let _ = answered.send(Some(Err(error)));
            }
            let host = self.host.clone();
            let key = self.key.to_owned();
            tokio::spawn(async move {
                let _guard = host.inner.command_lock.lock("pr_write_cancelled").await;
                host.inner.in_flight.lock().expect("in flight").remove(&key);
            });
            return;
        }
        self.answer(Err(command_error(
            if self.unknown_on_drop {
                Reason::UnknownOutcome
            } else {
                Reason::Internal
            },
            "the command stopped before it answered",
        )));
    }
}

pub(super) fn thread_value(id: &ThreadId) -> CommandValue {
    CommandValue {
        thread_id: Some(id.clone()),
        ..Default::default()
    }
}

/// A command that runs without the command lock: it waits on work outside this host (a peer, git,
/// a download, a person) or serializes itself, so other commands proceed meanwhile.
pub(super) fn runs_off_the_command_lock(frame: &Command) -> bool {
    matches!(
        frame,
        Command::FleetUpdateCheck { .. }
        // The thread actor serializes pause/resume. A native interrupt may wait on the engine.
        | Command::PersistenceControl { .. }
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
        | Command::RescanGlobalSkills { .. }
        | Command::TerminalOpenTui { .. }
        | Command::WorkspaceWriteFile { .. }
        | Command::WorkspaceCreateDirectory { .. }
        | Command::CreateDirectory { .. }
        | Command::GetTurnItem { .. }
        | Command::CreateAssetUrl { .. }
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
