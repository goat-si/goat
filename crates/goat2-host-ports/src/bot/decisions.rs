//! The argument types of `decision.list` / `decision.read` and the inbox read error, moved from goat2-host
//! `bot/decisions.rs` (PART_HOT Wave 2 W2-ports): `McpHost` and the inbox feed name them.

use goat2_contracts::DecisionStatus;
use serde::{Deserialize, Serialize};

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
    /// Only this machine's items: this host's name or node id, or a machine the caller launched
    /// a worker on (v1 `DecisionListInput.host`). Absent: this host and every such machine.
    #[serde(default)]
    pub host: Option<String>,
}

/// `decision.read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DecisionReadArgs {
    pub id: String,
    /// The asking thread's machine (v1 `DecisionGetInput.host`); absent: this host, else the
    /// caller's launch on another machine that owns the thread.
    #[serde(default)]
    pub host: Option<String>,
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

use goat2_contracts::{
    DecisionDock, DecisionFrom, DecisionItem, DecisionPending, DecisionRoute, DecisionSource,
    LogEvent, MachineRef, NeedsYou, RequestId, RequestKind, RequestOpened, RequestOutcome,
    ThreadCard, ThreadId,
};

use crate::api::{ErrorCode, SurfaceResult};

pub use super::asks::decision_item_id as item_id;
use super::asks::request_item_id;

pub const DECISION_LIST_DEFAULT_LIMIT: u32 = 20;

pub const DECISION_LIST_MAX_LIMIT: u32 = 100;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DecisionListCursor {
    pub created_at: String,
    pub id: String,
}

pub fn decision_order_key(
    created_at: &str,
    id: &str,
    other_created_at: &str,
    other_id: &str,
) -> std::cmp::Ordering {
    other_created_at
        .cmp(created_at)
        .then_with(|| id.cmp(other_id))
}

pub fn paginate_decisions(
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

pub fn err(code: ErrorCode, reason: &str, message: impl Into<String>) -> SurfaceResult {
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

pub fn human_required(kind: &RequestKind) -> bool {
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

/// The store holds this failure for the thread until a restart (not worth retrying now).
pub fn damaged(err: &crate::store::StoreError) -> bool {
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

/// The waiting item a request points at (its question or approval card). Item ids can repeat
/// across runs (an ACP agent relaunched on its resumed session numbers its turns from 1 again,
/// goat2-engine-acp engine.rs turn ids), so a run's request takes the item of its own run, and a
/// thread-level request (runId null) the newest with that id written at or before its
/// request.opened: the host writes a request's item in the same append, just before the request
/// (actor.rs engine requests, mcp_ops.rs agent asks).
pub fn request_item<'l>(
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
pub const HOST_CLOSES: [&str; 4] = [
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

/// The Inbox items of other machines' open requests: one per reachable peer's thread whose card says
/// `needsYou`, clamped for the wire, each naming the machine that owns it. The only builder: the
/// person's Inbox feed and [merge_remote_inbox_items] both use it. Unreachable or detached peers and
/// fenced threads have no item, so an offline peer never holds up the local Inbox (`B-F08`). It
/// reads the hub's inbox index and never clones quiet cards.
///
/// A card carries a summary, so what an item lets a client do depends on the request's kind
/// ([named_request], docs/design/devlog/2026-12-23-host-b27-cross-device-answers.md):
/// - Resend: complete, under the owner's own item id. Its answers are fixed (Resend, Drop), so the
///   summary hides nothing.
/// - Question, approval, decision: names the request (`dock`) but stays `truncated` with no `pending`: a
///   client shows the thread's own content before it offers an answer. It keeps this hub's
///   placeholder id: a phone paired to the owner too holds the owner's complete item under the owner's
///   id, and a summary with the same id would take its options away.
/// - Anything else, or no request named: a placeholder the client can only open.
pub fn remote_inbox_items(hub: &goat2_mesh::remote::RemoteCards) -> Vec<DecisionItem> {
    let mut out = Vec::new();
    for owner in hub.inbox_snapshot() {
        for card in owner.cards.iter().filter(|card| card.fenced.is_none()) {
            let Some(needs) = card.needs_you.as_ref() else {
                continue;
            };
            let parent = card
                .parent
                .as_ref()
                .and_then(|parent| owner.parents.get(&parent.thread_id));
            out.push(remote_inbox_item(&owner.machine, card, needs, parent));
        }
    }
    out
}

fn remote_inbox_item(
    machine: &MachineRef,
    card: &ThreadCard,
    needs: &NeedsYou,
    parent: Option<&goat2_mesh::cards::InboxParentMeta>,
) -> DecisionItem {
    let named = named_request(&card.id, needs);
    let complete = named.is_some() && needs.kind == RequestKind::Resend;
    let at = card
        .needs_you_at
        .clone()
        .unwrap_or_else(|| card.updated_at.clone());
    let mut item = DecisionItem {
        machine: Some(machine.clone()),
        kind: Some(needs.kind.clone()),
        bot_id: card
            .bot_id
            .clone()
            .or_else(|| parent.and_then(|p| p.bot_id.clone())),
        counted: needs.kind != RequestKind::UsageLimit,
        dock: named.clone().map(|request_id| DecisionDock {
            thread_id: card.id.clone(),
            request_id,
        }),
        id: match named.as_ref().filter(|_| complete) {
            Some(request) => request_item_id(&card.id, &needs.kind, request),
            None => placeholder_id(machine, &card.id, &needs.kind),
        },
        source: if needs.kind == RequestKind::Decision {
            DecisionSource::Decision
        } else {
            DecisionSource::PendingRequest
        },
        from: DecisionFrom {
            thread_id: Some(card.id.clone()),
            thread_title: Some(card.title.clone()),
            parent_thread_id: card.parent.as_ref().map(|p| p.thread_id.clone()),
            parent_thread_title: parent.map(|p| p.title.clone()),
        },
        title: if needs.summary.trim().is_empty() {
            card.title.clone()
        } else {
            needs.summary.clone()
        },
        context: String::new(),
        options: Vec::new(),
        recommended: None,
        expires_at: None,
        status: DecisionStatus::Open,
        answer: None,
        answered_by: None,
        answered_by_label: None,
        created_at: at.clone(),
        updated_at: at,
        human_required: human_required(&needs.kind),
        routed_to: Some(DecisionRoute::Person),
        escalation: None,
        pending: named
            .filter(|_| complete)
            .map(|request_id| DecisionPending {
                thread_id: card.id.clone(),
                request_id,
                questions: Vec::new(),
                approval: None,
            }),
        truncated: true,
        approval_origin: None,
        external_send_warning: None,
    };
    item.clamp_for_wire();
    // Everything but a resend is a summary, also when nothing was cut. A resend is complete also when
    // its thread's long title was.
    item.truncated = !complete;
    item
}

/// The request an item may name so that another device can answer it, if the owner's card names one.
/// None for the kinds whose installed phone builds would enable an answer from the name alone
/// (sign-in, secret, handoff) and for kinds with no such answer; for a full-access escalation, which
/// only the machine that asks answers (also refused there; an owner never puts its id on a card);
/// and for an id an item cannot carry within its wire bounds.
fn named_request(thread: &ThreadId, needs: &NeedsYou) -> Option<RequestId> {
    if !matches!(
        needs.kind,
        RequestKind::Resend | RequestKind::Question | RequestKind::Approval | RequestKind::Decision
    ) {
        return None;
    }
    let request = needs
        .request_id
        .as_ref()
        .and_then(NeedsYou::shared_request_id)?;
    let too_long = request_item_id(thread, &needs.kind, &request)
        .chars()
        .nth(goat2_contracts::limits::DECISION_ID_MAX_CHARS)
        .is_some();
    (!request.as_str().is_empty() && !too_long).then_some(request)
}

/// The item id of a request this hub knows only as a summary: one per machine, thread and kind.
fn placeholder_id(machine: &MachineRef, thread: &ThreadId, kind: &RequestKind) -> String {
    let slug = |text: &str, max: usize| -> String {
        text.chars()
            .map(|ch| if ch == ':' { '-' } else { ch })
            .take(max)
            .collect()
    };
    let request = format!(
        "remote-{}-{}",
        slug(&machine.node_id, 64),
        slug(kind.as_str(), 32)
    );
    request_item_id(thread, kind, &RequestId::new(request))
}

/// Replaces any previously merged remote items in `items` with the current reachable remote peer
/// snapshot from `hub` and sorts newest-first (`created_at desc, id asc`).
pub fn merge_remote_inbox_items(
    items: &mut Vec<DecisionItem>,
    hub: &goat2_mesh::remote::RemoteCards,
) {
    items.retain(|item| item.machine.is_none());
    items.extend(remote_inbox_items(hub));
    items.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(a.id.cmp(&b.id)));
}

pub fn unreadable(e: InboxError) -> SurfaceResult {
    SurfaceResult::err(
        ErrorCode::Unavailable,
        "decisions_unreadable",
        e.to_string(),
        // A damaged thread stays so until a restart; a failed read may work next time.
        e != InboxError::Damaged,
    )
}

pub fn missing(code: ErrorCode, reason: &str, message: &str) -> Box<SurfaceResult> {
    Box::new(err(code, reason, message))
}

/// An item as an agent tool returns it (C5-21 bounds). Only the tool results are clamped:
/// [find] and [inbox] keep every option, so one the clamp left out can still be answered.
pub fn wire(mut item: DecisionItem) -> DecisionItem {
    item.clamp_for_wire();
    item
}

/// A `decision.list` cursor, or None when it is not one.
pub fn parse_cursor(raw: &str) -> Option<DecisionListCursor> {
    serde_json::from_str::<DecisionListCursor>(raw)
        .ok()
        .filter(|cursor| !cursor.id.is_empty())
}

/// An item as a read returns it (C5-21 bounds).
pub fn wire_item(item: DecisionItem) -> DecisionItem {
    wire(item)
}

/// How a durable decision is answered: one of its options, or the answerer's own words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecisionChoice {
    Option(String),
    Typed(String),
}

/// The answer `args` gives `item` (a durable decision, checked against the full stored item):
/// `optionId` names one of its options, `text` is a typed answer, and `optionId: "other"` with
/// `text` is a typed answer too when no option has that id (an "Other" choice).
pub fn decision_choice(
    item: &DecisionItem,
    args: &goat2_contracts::DecisionAnswerInput,
) -> Result<DecisionChoice, &'static str> {
    let other = |o: &str| {
        args.text.is_some()
            && o == goat2_contracts::DECISION_OTHER_OPTION_ID
            && !item.options.iter().any(|x| x.id == o)
    };
    let option = args.option_id.as_deref().filter(|o| !other(o));
    match (option, &args.text) {
        (Some(_), Some(_)) => Err("send optionId or text, not both"),
        (Some(option), None) if item.options.iter().any(|o| o.id == option) => {
            Ok(DecisionChoice::Option(option.to_owned()))
        }
        (Some(_), None) => Err("optionId is not one of the options"),
        (None, Some(text)) => Ok(DecisionChoice::Typed(text.clone())),
        (None, None) => Err("a decision is answered with optionId, or with text in your own words"),
    }
}

#[cfg(test)]
#[path = "decisions_tests.rs"]
mod tests;
