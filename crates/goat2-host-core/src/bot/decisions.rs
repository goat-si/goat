//! Host-bound decision inbox and answer handlers (pure projection, pagination, and remote merging live in
//! `goat2_host_ports::bot::decisions`).

use goat2_contracts::{
    DecisionDock, DecisionFrom, DecisionItem, DecisionPending, DecisionPendingApproval,
    DecisionRoute, DecisionSource, DecisionStatus, LogEvent, RequestId, RequestKind, RequestOpened,
    RequestOutcome, RuntimeMode, ThreadCard, ThreadId, TurnItemBody,
};
use goat2_host_ports::core::workspace_data::WorkspaceData as _;
use serde_json::json;

use crate::api::{Caller, ErrorCode, SurfaceResult};
use crate::core::Host;
use crate::core::actor::{Msg, Resolution};

pub use goat2_host_ports::bot::decisions::*;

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
    let now_ms = goat2_engine_api::time::now_ms();
    let hold_for_coord = super::routing::coordinator_waits_on_human(host, &card.id);
    let mut open: Vec<RequestOpened> = fold
        .open_requests
        .into_iter()
        .filter(|r| resend || r.kind != RequestKind::Resend)
        .filter(|r| {
            !(super::asks::is_agent_ask(r)
                && !hold_for_coord
                && super::asks::expired_with_clock_freeze(
                    &card.id,
                    r,
                    &host.options().data_dir,
                    now_ms,
                ))
        })
        .collect();
    if open.is_empty() {
        return Ok(Vec::new());
    }
    // The inbox recomputes often and a long log is costly: only lines not read before are read.
    let read = |after| read_log(host, card, after);
    match host.inner.bot.state().asked.fill(card, &mut open, read) {
        Ok(()) => {}
        Err(None) => return Ok(Vec::new()),
        Err(Some(err)) => return Err(err),
    }
    let ctx = Ctx::new(host, card, Vec::new());
    Ok(open.iter().map(|r| ctx.item(r, limit.as_ref())).collect())
}

/// The thread's lines after `after`. Err(None): the thread was deleted while it was read.
fn read_log(
    host: &Host,
    card: &ThreadCard,
    after: u64,
) -> Result<Vec<goat2_contracts::LogLine>, Option<InboxError>> {
    let store = host.store();
    store.read_after(&card.id, after).map_err(|err| {
        // Damage first: a quarantined thread's card() reads as None too, which is
        // not a deletion. card_checked tells gone (Ok(None)) from unreadable.
        if damaged(&err) {
            tracing::warn!(thread = %card.id, %err, "decisions: a thread's log is damaged");
            return Some(InboxError::Damaged);
        }
        if matches!(store.card_checked(&card.id), Ok(None)) {
            return None;
        }
        tracing::warn!(thread = %card.id, %err, "decisions: a thread's log could not be read");
        Some(InboxError::Log)
    })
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
    fn new(host: &'a Host, card: &'a ThreadCard, lines: Vec<goat2_contracts::LogLine>) -> Self {
        let parent_id = super::routing::parent_thread_id(host, card);
        let parent = parent_id.as_ref().and_then(|id| host.store().card(id));
        Self {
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
        }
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
        let asked = (r.item.as_deref()).or_else(|| request_item(&self.lines, r).map(|d| &d.item));
        let (questions, approval, context) = match asked.map(|item| item.body.clone()) {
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
                options,
                ..
            }) => (
                Vec::new(),
                Some(DecisionPendingApproval {
                    kind: request_kind,
                    prompt: prompt.clone(),
                    options,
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
            pending: (!durable).then(|| {
                let (thread, request) = (card.id.clone(), r.request_id.clone());
                DecisionPending::new(thread, request, questions, approval, asked)
            }),
            // C5-21: clamped only where an item leaves the host (decision.list / decision.read
            // here, the inbox feed in core): answers are checked against the full item.
            truncated: false,
            approval_origin: super::routing::parent_thread_id(host, card).map(|pid| {
                let bname = self
                    .bot
                    .as_ref()
                    .and_then(|id| host.bot(id))
                    .map(|b| b.name);
                goat2_host_ports::connectors::provenance::build_approval_origin(
                    card.id.clone(),
                    Some(pid),
                    bname,
                )
            }),
            external_send_warning: None,
        }
    }
}

/// Closed items of one thread, newest first (I-6 history: answered, expired, withdrawn).
pub fn closed(host: &Host, card: &ThreadCard) -> Result<Vec<DecisionItem>, InboxError> {
    let ctx = match read_log(host, card, 0) {
        Ok(lines) => Ctx::new(host, card, lines),
        Err(None) => return Ok(Vec::new()),
        Err(Some(err)) => return Err(err),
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
                    // No question names these answers: show the words, not their JSON.
                    (None, Some(answers), text) if super::asks::asks_without_questions(&r) => {
                        super::asks::recorded_words(answers, text.as_deref())
                    }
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
    let cards = host
        .store()
        // Every item comes from fold.open_requests (asks, approvals, resend holds, usage limits,
        // secrets, handoffs; routes and escalations only annotate one), and the store keeps the
        // invariant "an open request <=> card.needs_you" (goat2-thread-store fold.rs
        // refresh_status: set from the last open request, cleared only when none is open). So
        // an idle thread is never folded: host start and the inbox feed do not grow with idle
        // threads (demo criterion 1). tests/inbox_feed.rs holds a resend hold and a usage limit
        // on quiet threads to it.
        .cards_where(&mut |c| c.needs_you.is_some());
    host.inner.bot.state().asked.keep(&cards);
    for c in cards {
        match project(host, &c, None, true) {
            Ok(items) => read.items.extend(items),
            Err(InboxError::Damaged) => read.unreadable.push(c.id.clone()),
            Err(e) => return Err(e),
        }
    }
    if let Some(links) = host.inner.mesh.remote_links().get() {
        merge_remote_inbox_items(&mut read.items, &links.hub());
    } else {
        read.items
            .sort_by(|a, b| b.created_at.cmp(&a.created_at).then(a.id.cmp(&b.id)));
    }
    Ok(read)
}

/// Bumped when routing changes what [inbox] returns without a card change.
pub fn watch(host: &Host) -> tokio::sync::watch::Receiver<u64> {
    host.inner.bot.state().inbox_gen.subscribe()
}

pub async fn list(host: &Host, caller: &Caller, args: DecisionListArgs) -> SurfaceResult {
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
    // `host` picks one machine: this one, or one the caller launched workers on (v1
    // DecisionListInput.host). Absent: this host and every machine the caller launched on.
    let only = match crate::mcp::remote_dispatch::resolve_target_host(host, args.host.as_deref()) {
        Ok(only) => only,
        Err(e) => return e,
    };
    let local_wanted = args.host.is_none() || only.is_none();
    let status = args.status.filter(|s| *s != DecisionStatus::Open);
    let local = if !local_wanted {
        Ok(Ok(InboxRead::default()))
    } else if let Some(status) = status {
        let host2 = host.clone();
        let me = caller.thread_id.clone();
        tokio::task::spawn_blocking(move || {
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
        .await
    } else {
        let host2 = host.clone();
        let me = caller.thread_id.clone();
        let limit = caller_limit(host, caller);
        tokio::task::spawn_blocking(move || {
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
        .await
    };
    // Workers the caller launched on other machines: their items are read there (lane
    // goat2_decision_free_text); a machine that cannot be read is named, never silently left out.
    let remote = if matches!(local, Ok(Ok(_))) {
        crate::mcp::remote_dispatch::decision_list_launched(
            host,
            caller,
            only.as_deref(),
            status,
            args.cursor.as_deref(),
            page_limit as u32,
        )
        .await
    } else {
        crate::mcp::remote_dispatch::RemoteDecisions::default()
    };
    listed(local, remote, page_limit, after.as_ref())
}

/// A list answer (damaged threads named in `unreadable`, their items missing; machines that could
/// not be read in `unavailableHosts`), or a local read that failed this time as a retryable error
/// (never an empty or silently partial list).
fn listed(
    items: Result<Result<InboxRead, InboxError>, tokio::task::JoinError>,
    remote: crate::mcp::remote_dispatch::RemoteDecisions,
    limit: usize,
    after: Option<&DecisionListCursor>,
) -> SurfaceResult {
    match items {
        Ok(Ok(mut read)) => {
            read.items.extend(remote.items);
            read.unreadable.extend(remote.unreadable);
            let (page, mut truncated, mut next_cursor) =
                paginate_decisions(read.items, limit, after);
            // A machine with more after its page: this page is not the last either.
            if remote.truncated && !truncated {
                truncated = true;
                next_cursor = page.last().map(|item| {
                    serde_json::to_string(&DecisionListCursor {
                        created_at: item.created_at.clone(),
                        id: item.id.clone(),
                    })
                    .expect("decision cursor serialization")
                });
            }
            let items: Vec<DecisionItem> = page.into_iter().map(wire).collect();
            let mut value = json!({
                "items": items,
                "truncated": truncated,
                "nextCursor": next_cursor,
            });
            if !read.unreadable.is_empty() {
                value["unreadable"] = json!(read.unreadable);
            }
            if !remote.unavailable_hosts.is_empty() {
                value["unavailableHosts"] = json!(remote.unavailable_hosts);
            }
            SurfaceResult::ok(value)
        }
        Ok(Err(e)) => unreadable(e),
        Err(e) => SurfaceResult::err(ErrorCode::Internal, "internal", e.to_string(), false),
    }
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

pub async fn read(host: &Host, caller: &Caller, args: DecisionReadArgs) -> SurfaceResult {
    match crate::mcp::remote_dispatch::decision_machine(
        host,
        caller,
        &args.id,
        args.host.as_deref(),
    ) {
        Err(e) => return e,
        Ok(Some(machine)) => {
            return crate::mcp::remote_dispatch::decision_read_remote(
                host, caller, &machine, args.id,
            )
            .await;
        }
        Ok(None) => {}
    }
    match find(host, caller, &args.id) {
        Ok(item) => SurfaceResult::ok(json!({ "item": wire(item) })),
        Err(e) => *e,
    }
}

pub async fn answer(
    host: &Host,
    caller: &Caller,
    args: goat2_contracts::DecisionAnswerInput,
) -> SurfaceResult {
    let item = match find(host, caller, &args.id) {
        Ok(item) => item,
        Err(e) => return *e,
    };
    let (thread, _) = parse_id(&item.id).expect("listed id");
    if thread == caller.thread_id {
        return err(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "the asking thread cannot answer its own question; the person or its parent does",
        );
    }
    if let Err(refusal) = host.admit_from_senders(&thread, [&caller.thread_id]) {
        return refusal.into();
    }
    let answerer = host
        .store()
        .card(&caller.thread_id)
        .map(|c| c.title)
        .unwrap_or_else(|| caller.thread_id.to_string());
    answer_item(host, item, &args, answerer).await
}

/// Answers `item` (found for the answerer with its limit, never a clamped copy) as `answerer`:
/// the local parent here, or a launcher on another machine through its peer RPC.
pub async fn answer_item(
    host: &Host,
    item: DecisionItem,
    args: &goat2_contracts::DecisionAnswerInput,
    answerer: String,
) -> SurfaceResult {
    let (thread, request) = parse_id(&item.id).expect("listed id");
    if item.human_required {
        return err(
            ErrorCode::PermissionDenied,
            "human_required",
            "an approval or sign-in needs the person; it stays in their inbox",
        );
    }
    let resolution = match item.source {
        DecisionSource::Decision => {
            match decision_choice(&item, args) {
                Ok(DecisionChoice::Option(option)) => Resolution {
                    request_id: request,
                    outcome: RequestOutcome::Decided,
                    option_id: Some(option),
                    text: Some(args.reason.clone()),
                    answers: None,
                    answered_by: Some(answerer.clone()),
                },
                // The answerer's own words (lane goat2_decision_free_text): recorded as
                // `answered` with the text and no option, and told to the asking thread.
                Ok(DecisionChoice::Typed(text)) => Resolution {
                    request_id: request,
                    outcome: RequestOutcome::Answered,
                    option_id: None,
                    text: Some(text),
                    answers: None,
                    answered_by: Some(answerer.clone()),
                },
                Err(message) => {
                    return err(ErrorCode::InvalidRequest, "invalid_params", message);
                }
            }
        }
        DecisionSource::PendingRequest => {
            if args.text.is_some() {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "text answers a durable decision; a question is answered with answers {questionId: answer}",
                );
            }
            let Some(answers) = args.answers.clone() else {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "a question is answered with answers {questionId: answer}",
                );
            };
            // Text is read before answers that no question names, so the answer goes into it, with
            // the reason as its note. A question with questions gets the reason as a note there.
            let words = host
                .store()
                .fold(&thread)
                .is_some_and(|fold| {
                    fold.open_requests
                        .iter()
                        .any(|r| r.request_id == request && super::asks::asks_without_questions(r))
                })
                .then(|| super::asks::words_without_questions(&answers))
                .flatten();
            let text = match words {
                Some(words) => super::asks::words_with_note(&words, Some(&args.reason)),
                None => args.reason.clone(),
            };
            Resolution {
                request_id: request,
                outcome: RequestOutcome::Answered,
                option_id: None,
                text: Some(text),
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

/// One thread another machine's thread launched here, as the peer side of a remote
/// `decision.*` reads it: the card, the runtime mode the launcher may answer up to (the launch's
/// ceiling and the launcher's mode now, the stricter), and the launcher's title.
pub struct Launched {
    pub card: ThreadCard,
    pub limit: RuntimeMode,
    pub launcher_title: Option<String>,
}

/// One page of the items of the threads `launcher` (on another machine) launched here: newest
/// first after `cursor` (a `decision.list` cursor), at most `limit` (1 to
/// [DECISION_LIST_MAX_LIMIT]), clamped for the wire, each naming its launcher as parent: the open
/// ones with the launcher's limit (a question above it needs the person, as for a local parent),
/// or with `status` the history. Damaged threads are named in [InboxRead::unreadable]; the bool
/// says more items follow the page.
pub fn launched_items(
    host: &Host,
    launched: &[Launched],
    launcher: &ThreadId,
    status: Option<DecisionStatus>,
    cursor: Option<&str>,
    limit: Option<u32>,
) -> Result<(InboxRead, bool), Box<SurfaceResult>> {
    let after = match cursor {
        Some(raw) => match parse_cursor(raw) {
            Some(cursor) => Some(cursor),
            None => {
                return Err(missing(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "Invalid cursor",
                ));
            }
        },
        None => None,
    };
    let limit = limit
        .unwrap_or(DECISION_LIST_MAX_LIMIT)
        .clamp(1, DECISION_LIST_MAX_LIMIT) as usize;
    let mut out = InboxRead::default();
    for l in launched {
        let items = match status.filter(|s| *s != DecisionStatus::Open) {
            Some(status) => closed(host, &l.card)
                .map(|items| items.into_iter().filter(|i| i.status == status).collect()),
            None => items_of(host, &l.card, Some(l.limit.clone())),
        };
        match items {
            Ok(items) => out.items.extend(items.into_iter().map(|mut item| {
                item.from
                    .parent_thread_id
                    .get_or_insert_with(|| launcher.clone());
                if item.from.parent_thread_title.is_none() {
                    item.from.parent_thread_title = l.launcher_title.clone();
                }
                item
            })),
            Err(InboxError::Damaged) => out.unreadable.push(l.card.id.clone()),
            Err(e) => return Err(Box::new(unreadable(e))),
        }
    }
    let (page, truncated, _) = paginate_decisions(out.items, limit, after.as_ref());
    out.items = page.into_iter().map(wire).collect();
    Ok((out, truncated))
}

/// The open item `id` of a thread in `launched` (the full item, for answering; [wire] it before
/// sending it as a read).
pub fn find_launched(
    host: &Host,
    launched: &[Launched],
    id: &str,
) -> Result<DecisionItem, Box<SurfaceResult>> {
    let Some((thread, _)) = parse_id(id) else {
        return Err(missing(
            ErrorCode::InvalidRequest,
            "invalid_params",
            "not a decision id",
        ));
    };
    let Some(l) = launched.iter().find(|l| l.card.id == thread) else {
        return Err(missing(
            ErrorCode::NotFound,
            "decision_not_found",
            "no such decision here",
        ));
    };
    items_of(host, &l.card, Some(l.limit.clone()))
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

/// v1 decision.escalate: the parent the item was routed to hands it to the person.
pub async fn escalate(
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
#[path = "decisions_tests.rs"]
mod tests;
