//! A person's computer use cards past their run (owner 2026-12-10): which cards outlive a normal
//! run end, when they expire, what a late answer tells the agent and what it carries into the
//! run it starts, and what the person's Stop closes. Pure: the host's actor writes the events.

use super::*;
use goat2_contracts::{RequestResolved, TurnItem, TurnItemBody, TurnItemStatus};

/// Whether a person's computer use card ([is_person_cua_card]) left open by a run that has
/// ended is past its time: its `expiresAt`, else [PERSON_CARD_DEFAULT_TTL_MINUTES] after it
/// opened (`openedAt`, which the fold stamps on every open request from its log line); a card
/// with neither is due at once, as it was closed with its run before.
pub fn person_card_expired(opened: &RequestOpened, now_ms: i64) -> bool {
    let at = |t: &str| goat2_engine_api::time::parse_rfc3339_ms(t);
    match (opened.expires_at.as_deref(), opened.opened_at.as_deref()) {
        (Some(expires), _) => at(expires).is_none_or(|ms| ms <= now_ms),
        (None, Some(opened)) => {
            at(opened).is_none_or(|ms| ms + PERSON_CARD_DEFAULT_TTL_MINUTES * 60_000 <= now_ms)
        }
        (None, None) => true,
    }
}

/// Whether `opened` is a person's computer use card left open by a run that is no longer
/// `active` on `thread`, and past its time: the expiry sweep closes it, an answer is refused.
pub fn person_card_due(
    thread: &ThreadId,
    opened: &RequestOpened,
    active: Option<&RunId>,
    now_ms: i64,
) -> bool {
    is_person_cua_card(thread, opened)
        && opened.run_id.as_ref() != active
        && person_card_expired(opened, now_ms)
}

/// Whether the person's `outcome` on `opened` answers a card whose run is no longer `active`:
/// the host then wakes the thread with [late_answer_text] as a System follow-up (never
/// person-authored, so the run it starts is not person-started and gets no FullAccess admission;
/// it carries only the answer itself, [carry_late_answers]).
pub fn is_late_card_answer(
    thread: &ThreadId,
    opened: &RequestOpened,
    active: Option<&RunId>,
    outcome: &RequestOutcome,
) -> bool {
    is_person_cua_card(thread, opened)
        && opened.run_id.as_ref() != active
        && matches!(
            outcome,
            RequestOutcome::Accept | RequestOutcome::AcceptForSession | RequestOutcome::Decline
        )
}

/// What the agent reads when the person answered its card after its run ended.
pub fn late_answer_text(opened: &RequestOpened, outcome: &RequestOutcome) -> String {
    let decision = match outcome {
        RequestOutcome::Decline => "declined it",
        _ if opened.computer_use_app.is_none() => {
            "approved foreground control for the run this message starts"
        }
        RequestOutcome::AcceptForSession => {
            "allowed the app for this conversation, including the run this message starts"
        }
        _ => {
            "approved it, for the run that asked only; ask with computer_use.request again in this run"
        }
    };
    format!(
        "[GOAT: after your run ended, the person answered your computer use request \"{}\": they {decision}.]",
        opened.summary
    )
}

/// What the late answers whose input starts a run carry into it ([carry_late_answers]).
#[derive(Debug, Default)]
pub struct LateCarry {
    /// For the same append as `run.started`: foreground answers (Allow once or Decline) and app
    /// Declines (a Decline also blocks `@App` mention admission in that run).
    pub with_start: Vec<LogEvent>,
    /// Always allow answers on app cards, each with its request id in the run: written right after
    /// `run.started` at a cursor, never past a revoke ([carry_app_always_allows]).
    pub always_allows: Vec<(RequestOpened, RequestId)>,
}

/// The late answers whose input starts `run` (in answer order), recorded for `run` itself so every
/// reader of the run's approvals sees them; a Decline wins over any approval for the same request.
/// Owner 2026-12-11: the person who just clicked Always allow on an app card is not asked again by
/// the run their click starts, so that answer carries as Allow once of that app for `run` only,
/// through [carry_app_always_allows]. A late Allow once of an app does not carry (#5064): a revoke
/// of an app with no Always allow leaves no durable record a later check could see.
///
/// The answers wait for their run in the thread actor's memory only, so a host restart before that
/// run starts drops them and the agent asks again (#5240 review P2). That is deliberate: the
/// person's Stop drops a waiting late approval from memory and writes nothing to the log (its
/// `answer:` input stays queued), so a carry rebuilt from the log after a restart could not tell an
/// approval the person stopped from one still waiting and would bring the stopped one back.
/// Carrying across a restart needs a durable record of that drop first.
pub fn carry_late_answers(
    thread: &ThreadId,
    run: &RunId,
    answers: &[(RequestOpened, RequestOutcome)],
) -> LateCarry {
    let foreground = foreground_request_id(thread, run);
    let mut carried: Vec<(RequestId, &RequestOpened, RequestOutcome)> = Vec::new();
    for (card, outcome) in answers {
        let Some(base) = person_card_base_for(thread, card, run) else {
            continue;
        };
        let outcome = match outcome {
            RequestOutcome::Decline => RequestOutcome::Decline,
            RequestOutcome::Accept if base == foreground => RequestOutcome::Accept,
            RequestOutcome::AcceptForSession
                if base != foreground
                    && card
                        .computer_use_app
                        .as_ref()
                        .is_some_and(|a| !crate::cua::approvals::is_ephemeral_pid_key(&a.app)) =>
            {
                RequestOutcome::AcceptForSession
            }
            _ => continue,
        };
        match carried.iter_mut().find(|(id, _, _)| *id == base) {
            Some(kept) if kept.2 == RequestOutcome::Decline => {}
            Some(kept) => *kept = (base, card, outcome),
            None => carried.push((base, card, outcome)),
        }
    }
    let mut carry = LateCarry::default();
    for (base, card, outcome) in carried {
        if outcome == RequestOutcome::AcceptForSession {
            carry.always_allows.push((card.clone(), base));
        } else {
            carry
                .with_start
                .extend(carried_record(run, base, card, outcome));
        }
    }
    carry
}

/// The Allow once records for `run` of the late Always allows in `always_allows` whose app no
/// revoke followed in `events`: the thread's log as read at the cursor they are appended at, so
/// a revoke written in between makes that append fail and the check run again.
pub fn carry_app_always_allows(
    events: &[&LogEvent],
    thread: &ThreadId,
    run: &RunId,
    always_allows: &[(RequestOpened, RequestId)],
) -> Vec<LogEvent> {
    let mut records = Vec::new();
    for (card, base) in always_allows {
        let Some(app) = &card.computer_use_app else {
            continue;
        };
        if !crate::cua::approvals::is_ephemeral_pid_key(&app.app)
            && !app_revoked_since(events.iter().copied(), thread, &card.request_id, &app.app)
        {
            records.extend(carried_record(
                run,
                base.clone(),
                card,
                RequestOutcome::Accept,
            ));
        }
    }
    records
}

fn carried_record(
    run: &RunId,
    base: RequestId,
    card: &RequestOpened,
    outcome: RequestOutcome,
) -> [LogEvent; 2] {
    let mut opened = card.clone();
    opened.request_id = base.clone();
    opened.run_id = Some(run.clone());
    (
        opened.item,
        opened.item_id,
        opened.opened_at,
        opened.expires_at,
    ) = (None, None, None, None);
    [
        LogEvent::RequestOpened(opened),
        resolved(
            base,
            outcome,
            format!("the person's answer to {}", card.request_id),
        ),
    ]
}

/// Whether `app` must not carry from the person's answer to `card`: the answer is not in
/// `events` (one thread's log), or a revoke of `app` resolved `Withdrawn` after it.
pub fn app_revoked_since<'a>(
    events: impl IntoIterator<Item = &'a LogEvent>,
    thread: &ThreadId,
    card: &RequestId,
    app: &str,
) -> bool {
    let key = app_key(app);
    let mut answered = false;
    let mut revokes = std::collections::HashSet::new();
    for event in events {
        match event {
            LogEvent::RequestResolved(r) if &r.request_id == card => answered = true,
            LogEvent::RequestOpened(o)
                if answered
                    && o.origin == Some(RequestOrigin::Engine)
                    && o.kind == RequestKind::Approval =>
            {
                if let Some(found) = revoked_app(o, thread)
                    && app_key(&found) == key
                {
                    revokes.insert(o.request_id.clone());
                }
            }
            LogEvent::RequestResolved(r)
                if revokes.remove(&r.request_id) && r.outcome == RequestOutcome::Withdrawn =>
            {
                return true;
            }
            _ => {}
        }
    }
    !answered
}

/// The person's Stop closes every person computer use card still open on `thread` (`open`: its
/// open requests), from any run, except those of `active`, which close when that interrupted run
/// ends.
pub fn close_person_cards<'a>(
    thread: &ThreadId,
    open: impl IntoIterator<Item = &'a RequestOpened>,
    active: Option<&RunId>,
) -> Vec<LogEvent> {
    open.into_iter()
        .filter(|r| is_person_cua_card(thread, r) && r.run_id.as_ref() != active)
        .map(|r| {
            resolved(
                r.request_id.clone(),
                RequestOutcome::Cancel,
                "stopped".into(),
            )
        })
        .collect()
}

fn resolved(request_id: RequestId, outcome: RequestOutcome, text: String) -> LogEvent {
    LogEvent::RequestResolved(RequestResolved {
        request_id,
        outcome,
        option_id: None,
        text: Some(text),
        answers: None,
    })
}

/// The "Allow GOAT foreground computer use?" card `computer_use.request({ foreground: true })`
/// opens for `thread`'s `run` (moved from goat2-host-core's extra_dispatch), and its summary. Only `purpose` is
/// shortened when the card is too long, so its caller removes secrets from it first.
pub fn foreground_card(
    thread: &ThreadId,
    run: &RunId,
    id: RequestId,
    purpose: &str,
    minutes: Option<u64>,
    expires_at: Option<String>,
) -> (RequestOpened, String) {
    use goat2_contracts::limits::{NEEDS_YOU_SUMMARY_MAX_CHARS, REQUEST_CONTEXT_MAX_CHARS};
    use goat2_contracts::text::{clamp_chars, words_before_tail};
    let summary = clamp_chars(
        "Allow GOAT foreground computer use?",
        NEEDS_YOU_SUMMARY_MAX_CHARS,
    );
    let words = format!(
        "GOAT's computer use wants temporary foreground desktop control for this run.\nPurpose: {purpose}"
    );
    let mut scope = String::new();
    if let Some(m) = minutes {
        scope.push_str(&format!(
            "\nThis approval request expires in {m} minute(s)."
        ));
    }
    scope.push_str(
        "\nApprove: this run only (can bring windows to the front and use foreground input); if the run has ended, the run your answer starts. Decline: not in that run.",
    );
    let context = words_before_tail(&words, &scope, REQUEST_CONTEXT_MAX_CHARS);
    let now = crate::util::now_rfc3339();
    let option = |decision, label: &str| goat2_contracts::ApprovalOption {
        decision,
        label: label.to_owned(),
        warning: None,
    };
    let item = Some(Box::new(TurnItem {
        id: goat2_contracts::ItemId::new(id.to_string()),
        thread_id: thread.clone(),
        run_id: Some(run.clone()),
        provider_thread_id: None,
        provider_turn_id: None,
        native_item_ref: None,
        parent_item_id: None,
        ordinal: 0,
        status: TurnItemStatus::Waiting,
        title: Some(summary.clone()),
        started_at: Some(now.clone()),
        completed_at: None,
        updated_at: now,
        body: TurnItemBody::ApprovalRequest {
            request_id: id.clone(),
            request_kind: goat2_contracts::ProviderRequestKind::Permission,
            prompt: Some(summary.clone()),
            reason: Some(context.clone()),
            options: Some(vec![
                option(goat2_contracts::ApprovalDecision::Accept, "Approve"),
                option(goat2_contracts::ApprovalDecision::Decline, "Decline"),
            ]),
            exact: false,
        },
    }));
    let opened = RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        code_cell_approval: None,
        computer_use_app: None,
        opened_at: None,
        request_id: id,
        run_id: Some(run.clone()),
        item_id: None,
        kind: RequestKind::Approval,
        summary: summary.clone(),
        context: Some(context),
        options: None,
        recommended: None,
        item,
        origin: Some(RequestOrigin::Engine),
        expires_at,
        secret: None,
        handoff: None,
    };
    (opened, summary)
}
