//! Decisions an agent reads and answers over MCP (`decision.list`, `decision.read`,
//! `decision.answer`): the open requests of the calling thread and of the worker threads it
//! started, as v1 inbox rows (`DecisionItem`). Opening one is `goat_ask` ([super::asks]).
//!
//! Lifted from GOAT v1 (goat origin/dev 916b5ccc1b2) `packages/contracts/src/agentSurface/
//! entries/decision.ts` (paths, names, guide text, a reason with every answer, silence never
//! approves) and `packages/contracts/src/decisions.ts` via lane C's `DecisionItem`: ids
//! `decision:<thread>:<request>` for a durable decision and `pending:<thread>:<request>` for a
//! projected question; a provider approval needs a person (humanRequired). Not carried in Part 2:
//! remote hosts, permission profiles, expiry (GOAT 2 records none yet), escalation and parent
//! routing (a worker's question reaches the person's inbox at once; its parent bot sees it here
//! and may answer it).

use goat2_contracts::{
    DecisionDock, DecisionFrom, DecisionItem, DecisionPending, DecisionPendingApproval,
    DecisionRoute, DecisionSource, DecisionStatus, LogEvent, RequestId, RequestKind, RequestOpened,
    RequestOutcome, RuntimeMode, ThreadCard, ThreadId, TurnItemBody,
};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::api::{Caller, ErrorCode, SurfaceResult};
use crate::core::Host;
use crate::core::actor::{Msg, Resolution};

/// `decision.list`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DecisionListArgs {
    /// Only `open` items are kept by GOAT 2; answered ones are in the asking thread's log.
    #[serde(default)]
    pub status: Option<DecisionStatus>,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub cursor: Option<String>,
}

const DECISION_LIST_DEFAULT_LIMIT: u32 = 20;
const DECISION_LIST_MAX_LIMIT: u32 = 100;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DecisionListCursor {
    created_at: String,
    id: String,
}

fn decision_order_key(
    created_at: &str,
    id: &str,
    other_created_at: &str,
    other_id: &str,
) -> std::cmp::Ordering {
    other_created_at
        .cmp(created_at)
        .then_with(|| id.cmp(other_id))
}

fn paginate_decisions(
    mut items: Vec<DecisionItem>,
    limit: usize,
    after: Option<&DecisionListCursor>,
) -> (Vec<DecisionItem>, bool, Option<String>) {
    items.sort_by(|a, b| decision_order_key(&a.created_at, &a.id, &b.created_at, &b.id));
    if let Some(cursor) = after {
        items.retain(|item| {
            decision_order_key(&cursor.created_at, &cursor.id, &item.created_at, &item.id)
                == std::cmp::Ordering::Less
        });
    }
    let truncated = items.len() > limit;
    items.truncate(limit);
    let next_cursor = truncated
        .then(|| {
            items.last().map(|item| {
                serde_json::to_string(&DecisionListCursor {
                    created_at: item.created_at.clone(),
                    id: item.id.clone(),
                })
                .expect("decision cursor serialization")
            })
        })
        .flatten();
    (items, truncated, next_cursor)
}

/// `decision.read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DecisionReadArgs {
    pub id: String,
}

fn err(code: ErrorCode, reason: &str, message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(code, reason, message, false)
}

/// `decision:<thread>:<request>` or `pending:<thread>:<request>`.
pub fn parse_id(id: &str) -> Option<(ThreadId, RequestId)> {
    let rest = id
        .strip_prefix("decision:")
        .or_else(|| id.strip_prefix("pending:"))?;
    let (thread, request) = rest.rsplit_once(':')?;
    (!thread.is_empty() && !request.is_empty())
        .then(|| (ThreadId::new(thread), RequestId::new(request)))
}

/// v1 item id: `decision:<thread>:<request>` for a durable decision, `pending:...` otherwise.
pub fn item_id(thread: &ThreadId, r: &RequestOpened) -> String {
    let kind = if r.kind == RequestKind::Decision {
        "decision"
    } else {
        "pending"
    };
    format!("{kind}:{thread}:{}", r.request_id)
}

/// The threads whose items the caller sees: its own and its workers'.
fn visible(host: &Host, caller: &ThreadId) -> Vec<ThreadCard> {
    host.store()
        .cards()
        .into_iter()
        .filter(|c| {
            &c.id == caller || super::routing::parent_thread_id(host, c).as_ref() == Some(caller)
        })
        .collect()
}

/// The calling agent's runtime mode (its dispatch-mode limit).
fn caller_limit(host: &Host, caller: &Caller) -> Option<RuntimeMode> {
    host.store()
        .card(&caller.thread_id)
        .map(|c| c.engine.runtime_mode.clone())
}

pub(crate) fn human_required(kind: &RequestKind) -> bool {
    // Only a person can sign in, type a secret or finish a step on a handed-over screen; a
    // newer kind this host does not know needs the person too (never granted to an agent).
    matches!(
        kind,
        RequestKind::Approval
            | RequestKind::Signin
            | RequestKind::Secret
            | RequestKind::Handoff
            | RequestKind::Unknown(_)
    )
}

/// The open items of one thread. `limit` = the reading agent's runtime mode: a question whose
/// thread runs with more than that needs a person (v1 DecisionInbox projectPending,
/// exceededDispatchModeLimit); None = the person reads.
pub fn items_of(
    host: &Host,
    card: &ThreadCard,
    limit: Option<RuntimeMode>,
) -> Result<Vec<DecisionItem>, InboxError> {
    project(host, card, limit, false)
}

/// Why the decisions could not be read (fixed text, never a path or a value). A thread deleted
/// while it is read is no error (it has no items). A read that failed this time (I/O, the card
/// index) fails the whole read, so nobody is shown an item missing its question or its time and
/// the caller retries (v1 DecisionFeed.ts:120). A thread the store holds as damaged (a corrupt
/// or replaced log, a line from a newer build, a poisoned thread) stays so until a restart: it
/// is [InboxError::Damaged], which costs only that thread's items and is reported beside the
/// others ([InboxRead::unreadable]); v1 read one database snapshot and had no such case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum InboxError {
    #[error("a thread's state could not be read")]
    Fold,
    #[error("a thread's log could not be read")]
    Log,
    #[error("a thread's log is damaged and cannot be read until the host restarts")]
    Damaged,
}

/// The store holds this failure for the thread until a restart (not worth retrying now).
fn damaged(err: &crate::store::StoreError) -> bool {
    use crate::store::StoreError as E;
    matches!(
        err,
        E::CorruptLog { .. } | E::UnsupportedEvent { .. } | E::Poisoned { .. } | E::Json(_)
    )
}

/// The inbox: every readable item, and the threads whose decisions could not be read because
/// their log is damaged (their items are missing; say so).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct InboxRead {
    pub items: Vec<DecisionItem>,
    pub unreadable: Vec<ThreadId>,
}

/// `resend`: include resend holds (the person's inbox lists and counts them, owner O-2; agents
/// never answer them).
fn project(
    host: &Host,
    card: &ThreadCard,
    limit: Option<RuntimeMode>,
    resend: bool,
) -> Result<Vec<DecisionItem>, InboxError> {
    let store = host.store();
    let fold = match store.fold_checked(&card.id) {
        Ok(Some(fold)) => fold,
        Ok(None) => return Ok(Vec::new()),
        Err(err) => {
            tracing::warn!(thread = %card.id, %err, "decisions: a thread's state could not be read");
            return Err(if damaged(&err) {
                InboxError::Damaged
            } else {
                InboxError::Fold
            });
        }
    };
    let open: Vec<RequestOpened> = fold
        .open_requests
        .into_iter()
        .filter(|r| resend || r.kind != RequestKind::Resend)
        // An agent's ask past its expiresAt is no longer open, even before the expiry timer
        // closes it (v1 DecisionInbox runs expire() first on every read).
        .filter(|r| !(super::asks::is_agent_ask(r) && super::asks::expired(r)))
        .collect();
    if open.is_empty() {
        return Ok(Vec::new());
    }
    // The log is read only when an item needs it (a question card's body, or an opened time
    // the fold does not have): the inbox recomputes often, and a long thread's log is costly.
    let read_log = open
        .iter()
        .any(|r| r.item_id.is_some() || r.opened_at.is_none());
    let Some(ctx) = Ctx::new(host, card, read_log)? else {
        return Ok(Vec::new());
    };
    Ok(open.iter().map(|r| ctx.item(r, limit.as_ref())).collect())
}

/// What every item of one thread shares.
struct Ctx<'a> {
    host: &'a Host,
    card: &'a ThreadCard,
    lines: Vec<goat2_contracts::LogLine>,
    bot: Option<goat2_contracts::BotId>,
    parent_title: Option<String>,
}

impl<'a> Ctx<'a> {
    /// None = the thread was deleted while it was read (no items, no error).
    fn new(
        host: &'a Host,
        card: &'a ThreadCard,
        read_log: bool,
    ) -> Result<Option<Self>, InboxError> {
        let store = host.store();
        let parent_id = super::routing::parent_thread_id(host, card);
        let parent = parent_id.as_ref().and_then(|id| store.card(id));
        let lines = if read_log {
            match store.read_after(&card.id, 0) {
                Ok(lines) => lines,
                Err(err) => {
                    // Damage first: a quarantined thread's card() reads as None too, which is
                    // not a deletion. card_checked tells gone (Ok(None)) from unreadable.
                    if damaged(&err) {
                        tracing::warn!(thread = %card.id, %err, "decisions: a thread's log is damaged");
                        return Err(InboxError::Damaged);
                    }
                    if matches!(store.card_checked(&card.id), Ok(None)) {
                        return Ok(None);
                    }
                    tracing::warn!(thread = %card.id, %err, "decisions: a thread's log could not be read");
                    return Err(InboxError::Log);
                }
            }
        } else {
            Vec::new()
        };
        Ok(Some(Self {
            host,
            card,
            lines,
            // The bot whose work this is: the bot thread itself, or the bot that started this
            // worker.
            bot: card
                .bot_id
                .clone()
                .or_else(|| parent.as_ref().and_then(|c| c.bot_id.clone())),
            parent_title: parent.map(|c| c.title),
        }))
    }

    fn opened_at(&self, r: &RequestOpened) -> String {
        // The fold keeps when each open request opened; the log only for older ones.
        if let Some(at) = &r.opened_at {
            return at.clone();
        }
        self.lines
            .iter()
            .find(
                |l| matches!(&l.event, LogEvent::RequestOpened(o) if o.request_id == r.request_id),
            )
            .map(|l| l.at.clone())
            .unwrap_or_else(|| self.card.updated_at.clone())
    }

    fn item(&self, r: &RequestOpened, limit: Option<&RuntimeMode>) -> DecisionItem {
        let (host, card) = (self.host, self.card);
        let at = self.opened_at(r);
        let body = r
            .item
            .as_ref()
            .map(|item| item.body.clone())
            .or_else(|| request_item(&self.lines, r).map(|done| done.item.body.clone()));
        let (questions, approval, context) = match body {
            Some(TurnItemBody::UserInputRequest { questions, .. }) => {
                let context = questions
                    .iter()
                    .map(|q| q.question.clone())
                    .collect::<Vec<_>>()
                    .join("\n");
                (questions, None, context)
            }
            Some(TurnItemBody::ApprovalRequest {
                request_kind,
                prompt,
                ..
            }) => (
                Vec::new(),
                Some(DecisionPendingApproval {
                    kind: request_kind,
                    prompt: prompt.clone(),
                }),
                prompt.unwrap_or_default(),
            ),
            _ => (Vec::new(), None, String::new()),
        };
        // What the person needs to know (v1 DecisionItem.context): the ask's own context, else
        // the questions or the approval prompt.
        let context = r
            .context
            .clone()
            .filter(|c| !c.trim().is_empty())
            .unwrap_or(context);
        let durable = r.kind == RequestKind::Decision;
        let id = item_id(&card.id, r);
        let human = human_required(&r.kind)
            || limit.is_some_and(|l| super::routing::exceeds(l, &card.engine.runtime_mode));
        let (route, escalation) = super::routing::routed_to(host, &id, human_required(&r.kind));
        // 71 section 5: counted = open, routed to the person, not a usage limit.
        let counted = route == DecisionRoute::Person && r.kind != RequestKind::UsageLimit;
        DecisionItem {
            machine: None,
            kind: Some(r.kind.clone()),
            bot_id: self.bot.clone(),
            counted,
            dock: Some(DecisionDock {
                thread_id: card.id.clone(),
                request_id: r.request_id.clone(),
            }),
            id,
            source: if durable {
                DecisionSource::Decision
            } else {
                DecisionSource::PendingRequest
            },
            from: DecisionFrom {
                thread_id: Some(card.id.clone()),
                thread_title: Some(card.title.clone()),
                parent_thread_id: super::routing::parent_thread_id(host, card),
                parent_thread_title: self.parent_title.clone(),
            },
            title: r.summary.clone(),
            context,
            options: r.options.clone().unwrap_or_default(),
            recommended: r.recommended.clone(),
            expires_at: r.expires_at.clone(),
            status: DecisionStatus::Open,
            answer: None,
            answered_by: None,
            answered_by_label: None,
            created_at: at.clone(),
            updated_at: at,
            human_required: human,
            routed_to: Some(route),
            escalation,
            pending: (!durable).then(|| DecisionPending {
                thread_id: card.id.clone(),
                request_id: r.request_id.clone(),
                questions,
                approval,
            }),
            // C5-21: clamped only where an item leaves the host (decision.list / decision.read
            // here, the inbox feed in core): answers are checked against the full item.
            truncated: false,
        }
    }
}

/// The waiting item a request points at (its question or approval card). Item ids can repeat
/// across runs (an ACP agent relaunched on its resumed session numbers its turns from 1 again,
/// goat2-engine-acp engine.rs turn ids), so a run's request takes the item of its own run, and a
/// thread-level request (runId null) the newest with that id written at or before its
/// request.opened: the host writes a request's item in the same append, just before the request
/// (actor.rs engine requests, mcp_ops.rs agent asks).
fn request_item<'l>(
    lines: &'l [goat2_contracts::LogLine],
    r: &RequestOpened,
) -> Option<&'l goat2_contracts::ItemCompleted> {
    let item = r.item_id.as_ref()?;
    let completions = |lines: &'l [goat2_contracts::LogLine]| {
        lines.iter().rev().filter_map(move |l| match &l.event {
            LogEvent::ItemCompleted(done) if &done.item.id == item => Some(done.as_ref()),
            _ => None,
        })
    };
    match &r.run_id {
        Some(run) => completions(lines).find(|done| &done.run_id == run),
        None => {
            let end = lines
                .iter()
                .position(|l| {
                    matches!(&l.event, LogEvent::RequestOpened(o) if o.request_id == r.request_id)
                })
                .map_or(lines.len(), |at| at + 1);
            completions(&lines[..end]).next()
        }
    }
}

/// Texts the host and the store write when they close a request nobody answered.
const HOST_CLOSES: [&str; 4] = [
    "the run ended",
    "closed by the engine",
    "The host restarted before this request was answered.",
    "expired unanswered",
];

/// v1 status of a closed request (`DecisionInbox.ts:366-373`): a question or decision
/// closed with Cancel is withdrawn, a person's Cancel on an approval is an answer; closes nobody
/// answered (run end, engine, restart) are withdrawn.
pub fn closed_status(
    r: &RequestOpened,
    outcome: &RequestOutcome,
    text: Option<&str>,
) -> DecisionStatus {
    match outcome {
        RequestOutcome::Expired => DecisionStatus::Expired,
        RequestOutcome::Withdrawn | RequestOutcome::Unknown(_) => DecisionStatus::Withdrawn,
        RequestOutcome::Cancel => {
            let host_close = text.is_some_and(|t| HOST_CLOSES.contains(&t));
            if host_close || r.kind != RequestKind::Approval {
                DecisionStatus::Withdrawn
            } else {
                DecisionStatus::Answered
            }
        }
        _ => DecisionStatus::Answered,
    }
}

/// Closed items of one thread, newest first (I-6 history: answered, expired, withdrawn).
pub fn closed(host: &Host, card: &ThreadCard) -> Result<Vec<DecisionItem>, InboxError> {
    let Some(ctx) = Ctx::new(host, card, true)? else {
        return Ok(Vec::new());
    };
    let mut opened: std::collections::HashMap<RequestId, RequestOpened> =
        std::collections::HashMap::new();
    let mut out = Vec::new();
    for line in &ctx.lines {
        match &line.event {
            LogEvent::RequestOpened(r) if r.kind != RequestKind::Resend => {
                opened.insert(r.request_id.clone(), r.clone());
            }
            LogEvent::RequestResolved(done) => {
                let Some(r) = opened.remove(&done.request_id) else {
                    continue;
                };
                let mut item = ctx.item(&r, None);
                item.status = closed_status(&r, &done.outcome, done.text.as_deref());
                item.answer = match (&done.option_id, &done.answers, &done.text) {
                    (Some(option), _, _) => Some(option.clone()),
                    (None, Some(answers), _) => serde_json::to_string(answers).ok(),
                    (None, None, text) => text.clone(),
                };
                item.answered_by =
                    (item.status == DecisionStatus::Answered).then(|| "person".to_owned());
                item.updated_at = line.at.clone();
                item.counted = false;
                item.routed_to = None;
                item.dock = None;
                out.push(item);
            }
            _ => {}
        }
    }
    out.reverse();
    Ok(out)
}

/// Every open item the person may see (the inbox, v1 DecisionFeed), newest first (v1
/// decisionOrder: createdAt desc, then id). Lane E's subscribe_inbox serves it; it changes with
/// card updates and with [watch]. Blocking: it reads every card's fold and, for threads with open
/// requests, their log from disk, so call it from `spawn_blocking`, not on an async worker.
/// Err when a read failed this time (retry): never a silently partial inbox. A damaged thread
/// costs only its own items and is named in [InboxRead::unreadable].
pub fn inbox(host: &Host) -> Result<InboxRead, InboxError> {
    let mut read = InboxRead::default();
    for c in host
        .store()
        .cards()
        .iter()
        // Every item comes from fold.open_requests (asks, approvals, resend holds, usage limits,
        // secrets, handoffs; routes and escalations only annotate one), and the store keeps the
        // invariant "an open request <=> card.needs_you" (goat2-thread-store fold.rs
        // refresh_status: set from the last open request, cleared only when none is open). So
        // an idle thread is never folded: host start and the inbox feed do not grow with idle
        // threads (demo criterion 1). tests/inbox_feed.rs holds a resend hold and a usage limit
        // on quiet threads to it.
        .filter(|c| c.needs_you.is_some())
    {
        match project(host, c, None, true) {
            Ok(items) => read.items.extend(items),
            Err(InboxError::Damaged) => read.unreadable.push(c.id.clone()),
            Err(e) => return Err(e),
        }
    }
    read.items
        .sort_by(|a, b| b.created_at.cmp(&a.created_at).then(a.id.cmp(&b.id)));
    Ok(read)
}

/// Bumped when routing changes what [inbox] returns without a card change.
pub fn watch(host: &Host) -> tokio::sync::watch::Receiver<u64> {
    host.inner.bot.inbox_gen.subscribe()
}

pub(crate) async fn list(host: &Host, caller: &Caller, args: DecisionListArgs) -> SurfaceResult {
    let page_limit = args
        .limit
        .unwrap_or(DECISION_LIST_DEFAULT_LIMIT)
        .clamp(1, DECISION_LIST_MAX_LIMIT) as usize;
    let after = match args.cursor.as_deref() {
        Some(raw) => match serde_json::from_str::<DecisionListCursor>(raw) {
            Ok(cursor) if !cursor.id.is_empty() => Some(cursor),
            _ => {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "Invalid cursor",
                );
            }
        },
        None => None,
    };
    if let Some(status) = args.status.filter(|s| *s != DecisionStatus::Open) {
        let host2 = host.clone();
        let me = caller.thread_id.clone();
        let items = tokio::task::spawn_blocking(move || {
            let mut out = InboxRead::default();
            for c in visible(&host2, &me) {
                match closed(&host2, &c) {
                    Ok(items) => out
                        .items
                        .extend(items.into_iter().filter(|i| i.status == status)),
                    Err(InboxError::Damaged) => out.unreadable.push(c.id.clone()),
                    Err(e) => return Err(e),
                }
            }
            Ok(out)
        })
        .await;
        return listed(items, page_limit, after.as_ref());
    }
    let host2 = host.clone();
    let me = caller.thread_id.clone();
    let limit = caller_limit(host, caller);
    let items = tokio::task::spawn_blocking(move || {
        let mut out = InboxRead::default();
        for c in visible(&host2, &me) {
            match items_of(&host2, &c, limit.clone()) {
                Ok(items) => out.items.extend(items),
                Err(InboxError::Damaged) => out.unreadable.push(c.id.clone()),
                Err(e) => return Err(e),
            }
        }
        Ok(out)
    })
    .await;
    listed(items, page_limit, after.as_ref())
}

/// A list answer (damaged threads named in `unreadable`, their items missing), or a read that
/// failed this time as a retryable error (never an empty or silently partial list).
fn listed(
    items: Result<Result<InboxRead, InboxError>, tokio::task::JoinError>,
    limit: usize,
    after: Option<&DecisionListCursor>,
) -> SurfaceResult {
    match items {
        Ok(Ok(read)) => {
            let (page, truncated, next_cursor) = paginate_decisions(read.items, limit, after);
            let items: Vec<DecisionItem> = page.into_iter().map(wire).collect();
            if read.unreadable.is_empty() {
                SurfaceResult::ok(json!({
                    "items": items,
                    "truncated": truncated,
                    "nextCursor": next_cursor,
                }))
            } else {
                SurfaceResult::ok(json!({
                    "items": items,
                    "truncated": truncated,
                    "nextCursor": next_cursor,
                    "unreadable": read.unreadable,
                }))
            }
        }
        Ok(Err(e)) => unreadable(e),
        Err(e) => SurfaceResult::err(ErrorCode::Internal, "internal", e.to_string(), false),
    }
}

fn unreadable(e: InboxError) -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::Unavailable,
        "decisions_unreadable",
        e.to_string(),
        // A damaged thread stays so until a restart; a failed read may work next time.
        e != InboxError::Damaged,
    )
}

fn missing(code: ErrorCode, reason: &str, message: &str) -> Box<SurfaceResult> {
    Box::new(err(code, reason, message))
}

fn find(host: &Host, caller: &Caller, id: &str) -> Result<DecisionItem, Box<SurfaceResult>> {
    let Some((thread, _)) = parse_id(id) else {
        return Err(missing(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "not a decision id",
        ));
    };
    let Some(card) = visible(host, &caller.thread_id)
        .into_iter()
        .find(|c| c.id == thread)
    else {
        return Err(missing(
            ErrorCode::NotFound,
            "decision_not_found",
            "no such decision here",
        ));
    };
    items_of(host, &card, caller_limit(host, caller))
        .map_err(|e| Box::new(unreadable(e)))?
        .into_iter()
        .find(|i| i.id == id)
        .ok_or_else(|| {
            missing(
                ErrorCode::NotFound,
                "decision_not_found",
                "the decision is not open",
            )
        })
}

pub(crate) async fn read(host: &Host, caller: &Caller, args: DecisionReadArgs) -> SurfaceResult {
    match find(host, caller, &args.id) {
        Ok(item) => SurfaceResult::ok(json!({ "item": wire(item) })),
        Err(e) => *e,
    }
}

/// An item as an agent tool returns it (C5-21 bounds). Only the tool results are clamped:
/// [find] and [inbox] keep every option, so one the clamp left out can still be answered.
fn wire(mut item: DecisionItem) -> DecisionItem {
    item.clamp_for_wire();
    item
}

pub(crate) async fn answer(
    host: &Host,
    caller: &Caller,
    args: goat2_contracts::DecisionAnswerInput,
) -> SurfaceResult {
    let item = match find(host, caller, &args.id) {
        Ok(item) => item,
        Err(e) => return *e,
    };
    let (thread, request) = parse_id(&item.id).expect("listed id");
    if thread == caller.thread_id {
        return err(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "the asking thread cannot answer its own question; the person or its parent does",
        );
    }
    if item.human_required {
        return err(
            ErrorCode::PermissionDenied,
            "human_required",
            "an approval or sign-in needs the person; it stays in their inbox",
        );
    }
    let answerer = host
        .store()
        .card(&caller.thread_id)
        .map(|c| c.title)
        .unwrap_or_else(|| caller.thread_id.to_string());
    let resolution = match item.source {
        DecisionSource::Decision => {
            let Some(option) = args.option_id.clone() else {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "a decision is answered with optionId",
                );
            };
            if !item.options.iter().any(|o| o.id == option) {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "optionId is not one of the options",
                );
            }
            Resolution {
                request_id: request,
                outcome: RequestOutcome::Decided,
                option_id: Some(option),
                text: Some(args.reason.clone()),
                answers: None,
                answered_by: Some(answerer.clone()),
            }
        }
        DecisionSource::PendingRequest => {
            let Some(answers) = args.answers.clone() else {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "a question is answered with answers {questionId: answer}",
                );
            };
            Resolution {
                request_id: request,
                outcome: RequestOutcome::Answered,
                option_id: None,
                text: Some(args.reason.clone()),
                answers: Some(answers),
                answered_by: Some(answerer.clone()),
            }
        }
    };
    match crate::core::commands::ask(host, &thread, |tx| Msg::Resolve(resolution, tx)).await {
        Ok(()) => SurfaceResult::ok(json!({ "id": item.id, "status": "answered" })),
        Err(r) => err(ErrorCode::FailedPrecondition, r.code.as_str(), r.message),
    }
}

/// v1 decision.escalate: the parent the item was routed to hands it to the person.
pub(crate) async fn escalate(
    host: &Host,
    caller: &Caller,
    args: goat2_contracts::DecisionEscalateInput,
) -> SurfaceResult {
    let item = match find(host, caller, &args.id) {
        Ok(item) => item,
        Err(e) => return *e,
    };
    let title = host
        .store()
        .card(&caller.thread_id)
        .map(|c| c.title)
        .unwrap_or_else(|| caller.thread_id.to_string());
    match super::routing::escalate(host, &item.id, &caller.thread_id, &title, &args.reason) {
        Ok(escalation) => {
            let item = find(host, caller, &args.id)
                .map(|i| *Box::new(i))
                .unwrap_or(item);
            SurfaceResult::ok(json!({ "item": item, "escalation": escalation }))
        }
        Err("routes_unwritable") => err(
            ErrorCode::Unavailable,
            "routes_unwritable",
            "the escalation could not be saved; try again",
        ),
        Err(_) => err(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "only the parent the item was routed to may escalate it, while it is open",
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids() {
        assert_eq!(
            parse_id("pending:thr_1:ask_2"),
            Some((ThreadId::new("thr_1"), RequestId::new("ask_2")))
        );
        assert_eq!(parse_id("decision:thr_1:"), None);
        assert_eq!(parse_id("other:thr_1:x"), None);
    }

    fn line(seq: u64, event: LogEvent) -> goat2_contracts::LogLine {
        goat2_contracts::LogLine::new(seq, "2026-11-30T00:00:00Z", event)
    }

    fn done(run: &str, item: &str, text: &str) -> LogEvent {
        LogEvent::ItemCompleted(Box::new(goat2_contracts::ItemCompleted {
            run_id: run.into(),
            item: crate::engine::fake::assistant_item(
                &ThreadId::new("thr"),
                &item.into(),
                "turn",
                text,
            ),
            engine_locator: None,
            blob: None,
        }))
    }

    fn opened(request: &str, run: Option<&str>, item: &str) -> RequestOpened {
        RequestOpened {
            response_mode: None,
            restart_questions: None,
            resumed_after_restart: None,
            computer_use_app: None,
            opened_at: None,
            request_id: request.into(),
            run_id: run.map(Into::into),
            item_id: Some(item.into()),
            kind: RequestKind::Approval,
            summary: String::new(),
            context: None,
            options: None,
            recommended: None,
            item: None,
            origin: None,
            expires_at: None,
            secret: None,
            handoff: None,
            code_cell_approval: None,
        }
    }

    fn text_of(found: Option<&goat2_contracts::ItemCompleted>) -> Option<&str> {
        match &found?.item.body {
            TurnItemBody::AssistantMessage { text, .. } => Some(text),
            _ => None,
        }
    }

    /// Item ids repeat across runs (an ACP agent relaunched on its session numbers its turns from
    /// 1 again): a run's request takes its own run's item, a thread-level one the newest at or
    /// before its request.opened; neither takes a later run's item with the same id.
    #[test]
    fn a_request_takes_its_own_item_when_ids_repeat() {
        let run_1 = opened("req-1", Some("run-1"), "x");
        let thread_level = opened("req-t", None, "x");
        let lines = vec![
            line(1, done("run-1", "x", "first")),
            line(2, LogEvent::RequestOpened(run_1.clone())),
            line(3, done("run-2", "x", "second")),
            line(4, LogEvent::RequestOpened(thread_level.clone())),
            line(5, done("run-3", "x", "third")),
        ];
        assert_eq!(text_of(request_item(&lines, &run_1)), Some("first"));
        assert_eq!(text_of(request_item(&lines, &thread_level)), Some("second"));
        // A run without that item has none (never another run's).
        assert_eq!(
            text_of(request_item(&lines, &opened("req-9", Some("run-9"), "x"))),
            None
        );
        assert_eq!(
            text_of(request_item(&lines, &opened("req-1", Some("run-1"), "y"))),
            None
        );
    }

    fn decision_item(id: &str, created_at: &str) -> DecisionItem {
        DecisionItem {
            machine: None,
            kind: Some(RequestKind::Decision),
            bot_id: None,
            counted: true,
            dock: None,
            id: id.into(),
            source: DecisionSource::Decision,
            from: DecisionFrom {
                thread_id: Some("thr-1".into()),
                thread_title: Some("t".into()),
                parent_thread_id: None,
                parent_thread_title: None,
            },
            title: format!("title {id}"),
            context: String::new(),
            options: Vec::new(),
            recommended: None,
            expires_at: None,
            status: DecisionStatus::Open,
            answer: None,
            answered_by: None,
            answered_by_label: None,
            created_at: created_at.into(),
            updated_at: created_at.into(),
            human_required: false,
            routed_to: None,
            escalation: None,
            pending: None,
            truncated: false,
        }
    }

    #[test]
    fn decision_list_pagination_is_deterministic_and_sets_truncated_accurately() {
        let items = vec![
            decision_item("decision:t:c", "2026-12-01T10:00:00Z"),
            decision_item("decision:t:b", "2026-12-01T12:00:00Z"),
            decision_item("decision:t:a", "2026-12-01T12:00:00Z"),
            decision_item("decision:t:d", "2026-12-01T11:00:00Z"),
            decision_item("decision:t:e", "2026-12-01T09:00:00Z"),
        ];
        let mut seen = Vec::new();
        let mut cursor: Option<DecisionListCursor> = None;
        let mut pages = 0usize;
        loop {
            pages += 1;
            let (page, truncated, next_cursor) =
                paginate_decisions(items.clone(), 2, cursor.as_ref());
            seen.extend(page.into_iter().map(|i| i.id));
            if !truncated {
                assert!(next_cursor.is_none());
                break;
            }
            let raw = next_cursor.expect("truncated page must return nextCursor");
            cursor = Some(serde_json::from_str(&raw).unwrap());
        }
        assert_eq!(pages, 3);
        assert_eq!(
            seen,
            vec![
                "decision:t:a",
                "decision:t:b",
                "decision:t:d",
                "decision:t:c",
                "decision:t:e",
            ]
        );
    }
}
