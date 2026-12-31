//! `delete_finished_threads` (#7237): lists what is below a thread, and deletes the ones a person or the
//! owning agent named, children before their parents.
//!
//! Without targets it only reads. With them each thread is checked again right before its own delete, and
//! the thread's actor refuses once its log moved past what was shown. One refusal never ends the batch.
//! A request answers within its caller's time limit with what it has, and can be sent again: a thread
//! that is already gone answers `deleted`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use goat2_contracts::limits::REQUEST_CONTEXT_MAX_CHARS;
use goat2_contracts::text::clamp_chars;
use goat2_contracts::{
    ClientFrame, CommandValue, ThreadCard, ThreadCleanupFolder, ThreadCleanupItem,
    ThreadCleanupReason as Why, ThreadCleanupResult, ThreadCleanupState as State,
    ThreadCleanupTarget, ThreadId,
};
use goat2_host_ports::mcp::part5_ops::ThreadDeleteFinishedArgs;
use goat2_host_ports::thread_actions::cleanup::{self, Below, IdleDelete, Live};
use goat2_host_worktree::folder_work;
use goat2_host_worktree::git::Git;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::part5_ops::project_delete_approval::{
    caller_live_for_approval, ensure_delete_human_approval,
};
use crate::api::{
    Caller, CommandReply, ErrorCode, Reason, SurfaceError, SurfaceResult, WsHost, command_error,
};
use crate::core::Host;

/// How long one request works.
#[derive(Clone, Copy)]
struct Limits {
    /// No further thread is started after this.
    work_for: Duration,
    /// A delete still going at this point is answered as not reached. It finishes by itself.
    answer_by: Duration,
}
/// A client waits 15 s for an answer, and sends what was not reached again.
const CLIENT: Limits = Limits {
    work_for: Duration::from_secs(8),
    answer_by: Duration::from_secs(14),
};
/// Sending the rest again would ask the person again, so an agent's whole batch gets the time it needs.
const AGENT: Limits = Limits {
    work_for: Duration::from_secs(45),
    answer_by: Duration::from_secs(55),
};
/// Folders read at the same time.
const READS: usize = 8;
const PAGE: usize = 500;
/// An agent's page: the answer goes into its context.
const AGENT_PAGE: usize = 50;
/// Titles named in an approval.
const NAMED: usize = 10;

/// The frame's answer. Only the machine that owns the threads gets here (another one forwards it).
pub(crate) async fn command(host: &Host, frame: ClientFrame) -> CommandReply {
    let ClientFrame::DeleteFinishedThreads {
        thread_id,
        machine: None,
        cursor,
        threads,
        include_unsaved,
        ..
    } = frame
    else {
        return Err(command_error(
            Reason::NotAvailable,
            "that machine is not connected right now",
        ));
    };
    let group = Group::of(host, &thread_id, CLIENT).map_err(|e| *e)?;
    let result = match threads {
        None => group.preview(cursor.as_ref(), PAGE).await?,
        Some(targets) => {
            let unsaved = include_unsaved == Some(true);
            group.delete(&targets, unsaved, None).await
        }
    };
    Ok(CommandValue {
        thread_cleanup: Some(Box::new(result)),
        ..CommandValue::default()
    })
}

/// Everything below one thread, read once per request.
struct Group<'a> {
    host: &'a Host,
    root: ThreadId,
    rows: Vec<Below>,
    kept: BTreeMap<ThreadId, Why>,
    /// Folders a thread outside the group still works in: deleting here loses nothing of them.
    used_outside: HashSet<String>,
    started: Instant,
    limits: Limits,
}

impl<'a> Group<'a> {
    fn of(
        host: &'a Host,
        root: &ThreadId,
        limits: Limits,
    ) -> Result<Self, Box<goat2_contracts::CommandError>> {
        let started = Instant::now();
        let cards = host.store().cards();
        if !cards.iter().any(|card| &card.id == root) {
            return Err(Box::new(command_error(
                Reason::ThreadNotFound,
                "thread not found",
            )));
        }
        let folders: Vec<(ThreadId, String)> = cards
            .iter()
            .filter(|card| card.machine.is_none() && card.archived_at.is_none())
            .filter_map(|card| Some((card.id.clone(), folder_of(card)?.to_owned())))
            .collect();
        let dispatch = host.remote_dispatch();
        let rows = cleanup::below(root, cards, |card| dispatch.local_launcher_of(&card.id));
        let inside: HashSet<&ThreadId> = rows.iter().map(|row| &row.card.id).collect();
        let used_outside = folders
            .into_iter()
            .filter(|(id, _)| !inside.contains(id))
            .map(|(_, folder)| folder)
            .collect();
        let mut kept = BTreeMap::new();
        for row in &rows {
            if let Some(why) = cleanup::keep_reason(row, live(host, &row.card)) {
                kept.insert(row.card.id.clone(), why);
            }
        }
        cleanup::keep_ancestors(&rows, &mut kept);
        Ok(Self {
            host,
            root: root.clone(),
            rows,
            kept,
            used_outside,
            started,
            limits,
        })
    }

    fn answer(&self, items: Vec<ThreadCleanupItem>) -> ThreadCleanupResult {
        ThreadCleanupResult {
            thread_id: self.root.clone(),
            items,
            next_cursor: None,
            recoverable: self.host.soft_delete_receipts_enabled(),
        }
    }

    /// What would happen to each thread. Changes nothing.
    async fn preview(
        &self,
        after: Option<&ThreadId>,
        limit: usize,
    ) -> Result<ThreadCleanupResult, goat2_contracts::CommandError> {
        let start = match after {
            None => 0,
            Some(id) => {
                let at = self.rows.iter().position(|row| &row.card.id == id);
                at.ok_or_else(|| {
                    command_error(
                        Reason::NotAllowed,
                        "The list changed. Load it again from the start.",
                    )
                })? + 1
            }
        };
        let page = &self.rows[start..self.rows.len().min(start + limit)];
        let mut items = Vec::with_capacity(page.len());
        for some in page.chunks(READS) {
            if !items.is_empty() && self.started.elapsed() >= self.limits.work_for {
                break;
            }
            items.extend(
                futures_util::future::join_all(some.iter().map(|row| self.look(row))).await,
            );
        }
        let mut result = self.answer(items);
        if start + result.items.len() < self.rows.len() {
            result.next_cursor = result.items.last().map(|item| item.thread_id.clone());
        }
        Ok(result)
    }

    async fn look(&self, row: &Below) -> ThreadCleanupItem {
        // Read before everything it vouches for.
        let seq = self.host.store().last_seq(&row.card.id).unwrap_or(0);
        let mut item = item(&row.card, &row.parent, seq);
        if let Some(why) = self.kept.get(&row.card.id) {
            return keep(item, why.clone());
        }
        if super::offload::has_waiting_input(self.host, &row.card.id) {
            return keep(item, Why::Queued);
        }
        item.folder = self.only_there(&row.card).await;
        if item.folder.is_some() {
            item.state = State::Unsaved;
            item.reason = Some(Why::Unsaved);
        }
        item
    }

    /// The thread's folder when it holds work that exists nowhere else.
    async fn only_there(&self, card: &ThreadCard) -> Option<ThreadCleanupFolder> {
        let path = folder_of(card).filter(|path| !self.used_outside.contains(*path))?;
        let own = card.workspace.as_ref().and_then(|w| w.branch.clone());
        let work = folder_work::read(&Git::default(), Path::new(path), own.as_deref()).await;
        if work.as_ref().is_some_and(|work| work.is_empty()) {
            return None;
        }
        let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        let unreadable = work.is_none();
        let read = work.unwrap_or_default();
        Some(ThreadCleanupFolder {
            path: path.to_owned(),
            branch: read.branch.or(own),
            changed_files: count(read.files.changed),
            ignored_files: count(read.files.ignored),
            unpushed_commits: read.commits,
            unreadable,
        })
    }

    /// Deletes the named threads that may still go. `caller` is the agent that asked: it must stay live.
    async fn delete(
        &self,
        targets: &[ThreadCleanupTarget],
        include_unsaved: bool,
        caller: Option<&Caller>,
    ) -> ThreadCleanupResult {
        let named: HashMap<&ThreadId, u64> =
            targets.iter().map(|t| (&t.thread_id, t.seq)).collect();
        let mut items = self.not_listed(targets).await;
        let mut staying: HashSet<&ThreadId> = self
            .rows
            .iter()
            .filter(|row| !named.contains_key(&row.card.id))
            .map(|row| &row.parent)
            .collect();
        for row in &self.rows {
            let Some(&seq) = named.get(&row.card.id) else {
                continue;
            };
            let mut item = item(&row.card, &row.parent, seq);
            item = if self.started.elapsed() >= self.limits.work_for {
                item.state = State::NotReached;
                item
            } else if staying.contains(&row.card.id) {
                keep(item, Why::HasKeptChild)
            } else {
                self.delete_one(row, item, include_unsaved, caller).await
            };
            if item.state != State::Deleted {
                staying.insert(&row.parent);
            }
            items.push(item);
        }
        self.answer(items)
    }

    /// Targets that are not below the thread: already deleted, unknown, or somebody else's.
    async fn not_listed(&self, targets: &[ThreadCleanupTarget]) -> Vec<ThreadCleanupItem> {
        let listed: HashSet<&ThreadId> = self.rows.iter().map(|row| &row.card.id).collect();
        let missing: Vec<_> = targets
            .iter()
            .filter(|t| !listed.contains(&t.thread_id))
            .collect();
        if missing.is_empty() {
            return Vec::new();
        }
        let receipts = self.host.list_active_delete_receipts().await;
        let mut items = Vec::new();
        for target in missing {
            let mut item = ThreadCleanupItem {
                thread_id: target.thread_id.clone(),
                parent_thread_id: self.root.clone(),
                title: String::new(),
                seq: target.seq,
                state: State::Kept,
                reason: None,
                message: None,
                folder: None,
            };
            if let Some(card) = self.host.store().card(&target.thread_id) {
                item.title = card.title.to_string();
                item.reason = Some(Why::NotBelow);
            } else if let Some(receipt) = receipts
                .iter()
                .flatten()
                .find(|receipt| receipt.thread_id == target.thread_id)
            {
                item.title = receipt.title.clone().unwrap_or_default();
                item.state = State::Deleted;
            } else {
                item.state = State::Failed;
                item.message = Some("This thread no longer exists.".into());
            }
            items.push(item);
        }
        items
    }

    async fn delete_one(
        &self,
        row: &Below,
        mut item: ThreadCleanupItem,
        include_unsaved: bool,
        caller: Option<&Caller>,
    ) -> ThreadCleanupItem {
        let id = &row.card.id;
        let store = self.host.store();
        if store.last_seq(id) != Some(item.seq) {
            return keep(item, Why::Changed);
        }
        let Some(card) = store.card(id) else {
            return keep(item, Why::Changed);
        };
        let now = Below {
            card,
            ..row.clone()
        };
        if let Some(why) = cleanup::keep_reason(&now, live(self.host, &now.card)) {
            return keep(item, why);
        }
        if super::offload::has_waiting_input(self.host, id) {
            return keep(item, Why::Queued);
        }
        item.folder = self.only_there(&now.card).await;
        if item.folder.is_some() && !include_unsaved {
            return keep(item, Why::Unsaved);
        }
        if item.folder.is_some() && !self.host.soft_delete_receipts_enabled() {
            return keep(item, Why::NotRecoverable);
        }
        let _fenced = match caller {
            None => None,
            Some(caller) => {
                let fence = self.host.fence_lock(&caller.thread_id).lock_owned().await;
                if !caller_live_for_approval(self.host, caller) {
                    item.state = State::NotReached;
                    return item;
                }
                Some(fence)
            }
        };
        let at = IdleDelete {
            at_seq: Some(item.seq),
        };
        let deleting = self.host.delete_idle_thread_maybe_receipt(id, at);
        match tokio::time::timeout_at(self.started + self.limits.answer_by, deleting).await {
            Err(_) => item.state = State::NotReached,
            Ok(Ok(_)) => item.state = State::Deleted,
            // Gone, with something left to say about it.
            Ok(Err(refusal)) if store.card(id).is_none() => {
                item.state = State::Deleted;
                item.message = Some(refusal.message);
            }
            Ok(Err(_)) if store.last_seq(id) != Some(item.seq) => return keep(item, Why::Changed),
            Ok(Err(refusal)) => {
                tracing::warn!(thread = %id, message = %refusal.message, "finished thread not deleted");
                item.state = State::Failed;
                item.message = Some(refusal.message);
            }
        }
        item
    }
}

fn folder_of(card: &ThreadCard) -> Option<&str> {
    card.workspace.as_ref()?.worktree_path.as_deref()
}

fn live(host: &Host, card: &ThreadCard) -> Live {
    let shown = WsHost::serve_snapshot_card(host, card.clone()).0;
    let runtime = host.runtime_of(&card.id).unwrap_or_default();
    Live {
        busy: runtime.busy || runtime.active_run.is_some(),
        subagents: runtime.live_subagents > 0,
        background_processes: shown
            .active_background_processes
            .is_some_and(|running| !running.is_empty()),
        queue_held: shown.queue_held,
    }
}

fn item(card: &ThreadCard, parent: &ThreadId, seq: u64) -> ThreadCleanupItem {
    ThreadCleanupItem {
        thread_id: card.id.clone(),
        parent_thread_id: parent.clone(),
        title: card.title.to_string(),
        seq,
        state: State::Deletable,
        reason: None,
        message: None,
        folder: None,
    }
}

fn keep(mut item: ThreadCleanupItem, why: Why) -> ThreadCleanupItem {
    item.state = State::Kept;
    item.reason = Some(why);
    item
}

// ------------------------------------------------------------------ thread.delete_finished

fn refused(code: ErrorCode, reason: &str, message: &str) -> Box<SurfaceError> {
    Box::new(SurfaceError::new(code, reason, message, false))
}

/// An agent of this machine, and only about its own threads.
pub(crate) fn authorize(host: &Host, caller: &Caller) -> Result<(), Box<SurfaceError>> {
    if goat2_host_ports::core::mcp_ops::outside_client_for_caller(caller).is_some()
        || crate::auth::active_remote_mcp().is_some()
        || host.store().card(&caller.thread_id).is_none()
    {
        return Err(refused(
            ErrorCode::PermissionDenied,
            "not_your_child",
            "Only a thread of this machine may delete the finished threads below it.",
        ));
    }
    Ok(())
}

pub(crate) async fn mcp(host: &Host, caller: &Caller, args: Value) -> SurfaceResult {
    match mcp_answer(host, caller, args).await {
        Ok(result) => SurfaceResult::ok(json!(result)),
        Err(refusal) => *refusal,
    }
}

async fn mcp_answer(
    host: &Host,
    caller: &Caller,
    args: Value,
) -> Result<ThreadCleanupResult, Box<SurfaceResult>> {
    let error = |e: Box<SurfaceError>| Box::new(SurfaceResult::Error { error: *e });
    let command = |e: goat2_contracts::CommandError| {
        Box::new(SurfaceResult::err(e.code, e.reason, e.message, e.retryable))
    };
    let invalid = |m: &str| error(refused(ErrorCode::InvalidRequest, "invalid_params", m));
    let args: ThreadDeleteFinishedArgs =
        serde_json::from_value(args).map_err(|e| invalid(&e.to_string()))?;
    args.check().map_err(invalid)?;
    authorize(host, caller).map_err(error)?;
    let group = Group::of(host, &caller.thread_id, AGENT).map_err(|e| command(*e))?;
    let Some(targets) = args.threads.as_deref() else {
        let page = group.preview(args.cursor.as_ref(), AGENT_PAGE).await;
        return page.map_err(command);
    };
    // Named before a person is asked, so that they never approve what cannot happen.
    let titles: HashMap<&ThreadId, &str> = group
        .rows
        .iter()
        .map(|row| (&row.card.id, row.card.title.as_str()))
        .collect();
    let mut exact: Vec<_> = targets.iter().map(|t| (&t.thread_id, t.seq)).collect();
    exact.sort();
    if let Some((id, _)) = exact
        .iter()
        .find(|(id, _)| !titles.contains_key(id) && host.store().card(id).is_some())
    {
        return Err(error(refused(
            ErrorCode::PermissionDenied,
            "not_your_child",
            &format!("Thread '{id}' is not below this thread."),
        )));
    }
    let mut scope = format!(
        "thread.delete_finished:{}",
        json!([args.client_request_id, exact])
    );
    if let Some(cell) = super::code_run::current_active_code_cell() {
        scope.push_str(&format!(
            ":codecell:{}:{}:{}",
            cell.lineage_id, cell.step_index, cell.fingerprint
        ));
    }
    let named: Vec<String> = targets
        .iter()
        .filter_map(|t| titles.get(&t.thread_id))
        .take(NAMED)
        .map(|title| format!("'{}'", clamp_chars(title, 60)))
        .collect();
    let more = targets.len().saturating_sub(named.len());
    let mut list = named.join(", ");
    if more > 0 {
        list.push_str(&format!(" and {more} more"));
    }
    let kept_for = if host.soft_delete_receipts_enabled() {
        "They can be restored for 7 days."
    } else {
        "They cannot be restored."
    };
    // The title is the same for every choice, so a Decline holds for another choice in the same run.
    let fenced = ensure_delete_human_approval(
        host,
        caller,
        scope,
        "Delete finished threads?".to_owned(),
        clamp_chars(
            &format!(
                "Approve deleting exactly these {} via thread.delete_finished: {list}. {kept_for} Threads that work again or have unsaved work are kept.",
                targets.len()
            ),
            REQUEST_CONTEXT_MAX_CHARS,
        ),
        "A person must approve deleting these threads.".into(),
        "thread.delete_finished",
    )
    .await
    .map_err(Box::new)?;
    // Deleting checks before each thread that the run is still live, so a person can stop it midway.
    drop(fenced);
    // The person may have taken a while: look again, with the request's whole time.
    let group = Group::of(host, &caller.thread_id, AGENT).map_err(|e| command(*e))?;
    Ok(group.delete(targets, false, Some(caller)).await)
}

#[cfg(test)]
#[path = "thread_cleanup_tests.rs"]
mod tests;
