//! The card fields the child-card indexes read, and the row and placement predicates of
//! `packages/client-runtime/src/goat2/threadRegistry.ts` over them.
//!
//! [ChildCard] is a flat, owned subset of the wire `ThreadCard` (`crates/goat2-contracts/src/card.rs`). Each optional field
//! the row view compares has one empty form on the wire: `parent`, `archivedAt` and `needsYou` are always sent and
//! nullable; `machine`, `launchedBy`, `via`, `activeRunId`, `activeRunStartedAt`, `latestRunCompletedAt`,
//! `latestRunOutcome` and `fenced` are left out when empty, never `null`; `openAsks` is left out when 0. So `Option` (and
//! 0) gives the same answers as the JavaScript `===` comparisons on cards a host sends.

use super::remote_id::trimmed_non_empty;

/// Where a delegated card says it was launched from (`ThreadCard.launchedBy`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LaunchedBy {
    pub thread_id: String,
    /// The launcher's machine as the host names it (environment id, node id or `goat2-local`), untrimmed.
    pub environment_id: Option<String>,
    /// `delegate_task`, `thread_launch`, ...
    pub via: Option<String>,
    /// `launch`, `side_chat`, ...
    pub kind: Option<String>,
}

/// One held thread card, as far as child lists need it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChildCard {
    pub id: String,
    /// `machine.nodeId`: the remote machine the card is from; `None` for the connected host.
    pub node_id: Option<String>,
    /// `parent.threadId`; `None` when `parent` is null.
    pub parent_thread_id: Option<String>,
    pub launched_by: Option<LaunchedBy>,
    pub title: String,
    pub status: String,
    pub active_run_id: Option<String>,
    pub active_run_started_at: Option<String>,
    pub latest_run_completed_at: Option<String>,
    pub latest_run_outcome: Option<String>,
    pub latest_answer_excerpt: String,
    pub archived_at: Option<String>,
    pub fenced: bool,
    /// `needsYou.kind`.
    pub needs_you_kind: Option<String>,
    pub open_asks: u32,
    /// `engine.providerInstanceId`.
    pub provider_instance_id: String,
    /// `engine.modelSelection.model`.
    pub model: String,
}

/// The key a card is held under: its thread id on its machine (`cardRegistryKey`, which joins them with NUL; a
/// machine node id holds no NUL, so the pair names the same cards).
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct CardKey {
    pub node_id: Option<String>,
    pub thread_id: String,
}

impl CardKey {
    pub fn new(thread_id: &str, node_id: Option<&str>) -> Self {
        Self {
            node_id: node_id.map(str::to_owned),
            thread_id: thread_id.to_owned(),
        }
    }

    pub fn of(card: &ChildCard) -> Self {
        Self::new(&card.id, card.node_id.as_deref())
    }
}

/// `isRunningChildCard`.
pub(crate) fn is_running(card: &ChildCard) -> bool {
    let archived = card.archived_at.as_deref().is_some_and(|at| !at.is_empty());
    !card.fenced && !archived && (card.active_run_id.is_some() || card.status == "running")
}

impl ChildCard {
    /// What a child row shows of the two cards is the same (`childCardViewEqual`): a running child's answer excerpt
    /// is left out, so its streaming ticks do not re-render the parent.
    pub fn shows_same_row(&self, other: &ChildCard) -> bool {
        view_equal(self, other)
    }
}

/// `childCardViewEqual` for two different card objects.
pub(crate) fn view_equal(a: &ChildCard, b: &ChildCard) -> bool {
    let both_running = is_running(a) && is_running(b);
    a.id == b.id
        && a.title == b.title
        && a.status == b.status
        && a.active_run_id == b.active_run_id
        && a.active_run_started_at == b.active_run_started_at
        && a.latest_run_completed_at == b.latest_run_completed_at
        && a.latest_run_outcome == b.latest_run_outcome
        && (both_running || a.latest_answer_excerpt == b.latest_answer_excerpt)
        && a.archived_at == b.archived_at
        && a.fenced == b.fenced
        && a.needs_you_kind == b.needs_you_kind
        && a.open_asks == b.open_asks
        && a.provider_instance_id == b.provider_instance_id
        && a.model == b.model
        && a.parent_thread_id == b.parent_thread_id
        && a.launched_by.as_ref().map(|l| &l.thread_id)
            == b.launched_by.as_ref().map(|l| &l.thread_id)
        && a.node_id == b.node_id
}

/// `isRemoteDelegatedChild`: a parentless card started by `delegate_task` as a launch, with a launcher id.
pub(crate) fn delegated_launch(card: &ChildCard) -> Option<&LaunchedBy> {
    if card.parent_thread_id.is_some() {
        return None;
    }
    let launcher = card.launched_by.as_ref()?;
    let is_launch = matches!(launcher.kind.as_deref(), None | Some("launch"));
    (launcher.via.as_deref() == Some("delegate_task")
        && !launcher.thread_id.is_empty()
        && is_launch)
        .then_some(launcher)
}

/// `launcherDependency`: a delegated card whose owner other cards decide (it names a launcher machine), as its
/// launcher id and trimmed launcher machine.
pub(crate) fn launcher_dependency(card: &ChildCard) -> Option<(&str, &str)> {
    let launcher = delegated_launch(card)?;
    let env = trimmed_non_empty(launcher.environment_id.as_deref())?;
    Some((&launcher.thread_id, env))
}
