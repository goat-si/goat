//! The request a control plan opens in the asking thread, and the person's answer to it.

use std::time::Duration;

use goat2_contracts::human_approval::ActionOffer;
use goat2_contracts::limits::{NEEDS_YOU_SUMMARY_MAX_CHARS, REQUEST_CONTEXT_MAX_CHARS};
use goat2_contracts::text::clamp_chars;
use goat2_contracts::{
    ApprovalDecision, ApprovalOption, CONTROL_APPROVAL_PREFIX, ControlPlanReview, ItemId, LogEvent,
    ProviderRequestKind, RequestId, RequestKind, RequestOpened, RequestOrigin, RequestOutcome,
    RequestResolved, RunId, ThreadId, TurnItem, TurnItemBody, TurnItemStatus,
};
use goat2_host_mcp::human_approval_lease::OFFER_TTL_MS;
use goat2_host_ports::grants::person_runs;
use tokio::sync::broadcast::Receiver;
use tokio::sync::broadcast::error::RecvError;

use super::card::{Card, LEASE_LABEL};
use super::{RUN, Refused};
use crate::api::{
    ActiveCodeCellCall, Caller, ErrorCode, Handoff, HandoffApproval, NextCall, SurfaceResult,
};
use crate::core::Host;

pub(super) enum Standing {
    Opened(RequestId),
    /// The person declined this plan earlier in the run.
    Declined,
}

#[derive(PartialEq, Eq)]
pub(super) enum Answer {
    Resolved(RequestOutcome),
    Expired,
}

pub(super) fn unavailable() -> Refused {
    Box::new(SurfaceResult::err(
        ErrorCode::Unavailable,
        "unavailable",
        "The approval of the plan could not be checked. Try again.",
        true,
    ))
}

async fn read<T: Send + 'static>(
    host: &Host,
    thread: &ThreadId,
    see: impl Fn(&[&LogEvent]) -> T + Send + 'static,
) -> Result<T, Refused> {
    let (host, thread) = (host.clone(), thread.clone());
    tokio::task::spawn_blocking(move || {
        (host.gate_logs()).with_events(host.store().as_ref(), &thread, see)
    })
    .await
    .map_err(|_| unavailable())?
    .map_err(|_| unavailable())
}

/// Whether a person started the asking run.
pub(super) async fn person_started(host: &Host, caller: &Caller) -> Result<bool, Refused> {
    let run = caller.run_id.clone();
    read(host, &caller.thread_id, move |events| {
        person_runs(events.iter().copied()).contains(&run)
    })
    .await
}

/// The ids of the cards for one plan in one run: the first, then one more for each time it was asked again.
fn base_id(thread: &ThreadId, run: &RunId, plan_hash: &str) -> String {
    let id = crate::util::stable_id(&[thread.as_str(), RUN, run.as_str(), plan_hash]);
    format!("{CONTROL_APPROVAL_PREFIX}{id}")
}

/// How often this run asked about the plan, and whether the person declined the last time.
async fn earlier(host: &Host, caller: &Caller, base: &str) -> Result<(u32, bool), Refused> {
    let base = base.to_owned();
    read(host, &caller.thread_id, move |events| {
        let mut asked = 0_u32;
        let mut declined = false;
        for event in events {
            match event {
                LogEvent::RequestOpened(opened)
                    if opened.request_id.as_str().starts_with(&base) =>
                {
                    asked += 1;
                }
                LogEvent::RequestResolved(done) if done.request_id.as_str().starts_with(&base) => {
                    declined = done.outcome == RequestOutcome::Decline;
                }
                _ => {}
            }
        }
        (asked, declined)
    })
    .await
}

/// Whether the person declined this plan earlier in the run. Full access does not lift that.
pub(super) async fn was_declined(
    host: &Host,
    caller: &Caller,
    plan_hash: &str,
) -> Result<bool, Refused> {
    let base = base_id(&caller.thread_id, &caller.run_id, plan_hash);
    earlier(host, caller, &base)
        .await
        .map(|(_, declined)| declined)
}

/// Opens the card in the caller's thread. The run fence is held until it is in the log, so the run cannot end in between
/// and leave it open.
pub(super) async fn open(
    host: &Host,
    caller: &Caller,
    card: &Card,
    offer: &ActionOffer,
    lease: bool,
    cell: Option<&ActiveCodeCellCall>,
) -> Result<Standing, Refused> {
    let fenced = crate::control::gate::check_live_write(host, caller, RUN)
        .await
        .map_err(Box::new)?;
    let base = base_id(&caller.thread_id, &caller.run_id, &card.plan_hash);
    let (asked, declined) = earlier(host, caller, &base).await?;
    if declined {
        return Ok(Standing::Declined);
    }
    let id = RequestId::new(if asked == 0 {
        base
    } else {
        format!("{base}_{asked}")
    });
    let opened = opened(host, caller, &id, card, offer, lease, cell);
    let events = vec![LogEvent::RequestOpened(opened)];
    let appended = host.append_async(&caller.thread_id, events).await;
    drop(fenced);
    appended.map_err(|error| {
        tracing::warn!(%error, "the approval request of a control plan was not opened");
        unavailable()
    })?;
    Ok(Standing::Opened(id))
}

fn opened(
    host: &Host,
    caller: &Caller,
    id: &RequestId,
    card: &Card,
    offer: &ActionOffer,
    lease: bool,
    cell: Option<&ActiveCodeCellCall>,
) -> RequestOpened {
    let option = |decision, label: &str| ApprovalOption {
        decision,
        label: label.to_owned(),
        warning: None,
    };
    let mut options = vec![option(ApprovalDecision::Accept, "Approve")];
    if lease {
        options.push(option(ApprovalDecision::AcceptForSession, LEASE_LABEL));
    }
    options.push(option(ApprovalDecision::Decline, "Decline"));
    let summary = clamp_chars(&card.summary, NEEDS_YOU_SUMMARY_MAX_CHARS);
    let now = crate::util::now_rfc3339();
    let item = TurnItem {
        id: ItemId::new(id.to_string()),
        thread_id: caller.thread_id.clone(),
        run_id: Some(caller.run_id.clone()),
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
            request_kind: ProviderRequestKind::Permission,
            prompt: Some(format!("{}\n{}", card.summary, card.detail)),
            reason: Some(card.choices.clone()),
            options: Some(options),
            exact: false,
        },
    };
    let context = format!("{}\n{}", card.detail, card.choices);
    RequestOpened {
        response_mode: None,
        restart_questions: None,
        resumed_after_restart: None,
        opened_at: None,
        computer_use_app: None,
        request_id: id.clone(),
        run_id: Some(caller.run_id.clone()),
        item_id: None,
        kind: RequestKind::Approval,
        summary,
        context: Some(clamp_chars(&context, REQUEST_CONTEXT_MAX_CHARS)),
        options: None,
        recommended: None,
        item: Some(Box::new(item)),
        origin: Some(RequestOrigin::Engine),
        expires_at: expires_at(offer),
        secret: None,
        handoff: None,
        code_cell_approval: cell
            .map(|cell| Box::new(host.code_cell_approval_for_request(&caller.thread_id, id, cell))),
    }
}

fn expires_at(offer: &ActionOffer) -> Option<String> {
    let at = chrono::DateTime::from_timestamp_millis(offer.expires_at_ms)?;
    Some(at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
}

/// Whether the card still waits for the person.
pub(super) fn is_open(host: &Host, thread: &ThreadId, id: &str) -> bool {
    let fold = host.store().fold(thread);
    fold.is_some_and(|fold| (fold.open_requests.iter()).any(|open| open.request_id.as_str() == id))
}

/// The answer a code cell gets while the card is open.
pub(super) fn handoff(id: &RequestId, offer: &ActionOffer, review: ControlPlanReview) -> Handoff {
    Handoff {
        handoff_id: id.to_string(),
        approval: Some(Box::new(HandoffApproval::ControlPlan {
            control_plan: review,
        })),
        kind: "approval".to_owned(),
        title: "This plan needs a person's approval. GOAT asked them on the needs-you card and makes the changes as soon as they approve. Call control.run again with the same arguments to read the result.".to_owned(),
        state: "pending".to_owned(),
        expires_at: expires_at(offer),
        target_path: RUN.to_owned(),
    }
}

pub(super) fn needs_human(handoff: Handoff) -> Refused {
    let next = NextCall {
        after: "approval".to_owned(),
        path: RUN.to_owned(),
        args: None,
    };
    Box::new(SurfaceResult::needs_human(handoff, Some(next)))
}

/// Waits for the person's answer. At the end of the offer the card is closed as expired.
pub(super) async fn wait(
    host: &Host,
    thread: &ThreadId,
    id: &RequestId,
    wake: &mut Receiver<Option<ThreadId>>,
) -> Result<Answer, Refused> {
    let ttl = Duration::from_millis(OFFER_TTL_MS.unsigned_abs());
    let ends = tokio::time::Instant::now() + ttl;
    loop {
        if let Some(outcome) = outcome_of(host, thread, id).await? {
            return Ok(Answer::Resolved(outcome));
        }
        loop {
            tokio::select! {
                event = wake.recv() => match event {
                    Ok(Some(changed)) if changed == *thread => break,
                    Ok(Some(_)) => {}
                    Err(RecvError::Lagged(_)) => break,
                    // The host shuts down.
                    Ok(None) | Err(RecvError::Closed) => return Err(unavailable()),
                },
                () = tokio::time::sleep_until(ends) => {
                    close_expired(host, thread, id).await;
                    return Ok(Answer::Expired);
                }
            }
        }
    }
}

async fn outcome_of(
    host: &Host,
    thread: &ThreadId,
    id: &RequestId,
) -> Result<Option<RequestOutcome>, Refused> {
    let id = id.clone();
    read(host, thread, move |events| {
        events.iter().rev().find_map(|event| match event {
            LogEvent::RequestResolved(done) if done.request_id == id => Some(done.outcome.clone()),
            _ => None,
        })
    })
    .await
}

/// Closes the card when it is still open. A click that lands in between keeps its own record, and the gate refuses it.
async fn close_expired(host: &Host, thread: &ThreadId, id: &RequestId) {
    let (host, thread, id) = (host.clone(), thread.clone(), id.clone());
    let close = move || {
        for _ in 0..16 {
            let open = (host.store().fold(&thread))
                .is_some_and(|fold| fold.open_requests.iter().any(|open| open.request_id == id));
            let Some(card) = host.store().card(&thread).filter(|_| open) else {
                return;
            };
            let expired = LogEvent::RequestResolved(RequestResolved {
                request_id: id.clone(),
                outcome: RequestOutcome::Expired,
                option_id: None,
                text: None,
                answers: None,
            });
            match host.append_if(&thread, &crate::store::card_cursor(&card), vec![expired]) {
                Ok(None) => {}
                Ok(Some(_)) => return,
                Err(error) => {
                    tracing::warn!(%error, "an expired control approval was not closed");
                    return;
                }
            }
        }
    };
    let _ = tokio::task::spawn_blocking(close).await;
}
