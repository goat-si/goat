//! What a person does with a bot-to-bot exchange from its card: read it, stop all of it, let it go on after its limit.

use goat2_contracts::{
    AgentSurfaceErrorCode, BOT_EXCHANGE_PAGE_MAX, BotExchangeAction, BotExchangeActionKnown,
    BotExchangeList, BotExchangePage, BotExchangeSummary, InputId, RunId, StoppedBy, ThreadId,
};

use super::*;
use crate::api::{CommandError, InterruptArgs, Reason, command_error};
use crate::core::actor::{Msg, NewInput};

/// How the key of the wake begins that tells a bot the person let its exchange go on.
pub(super) const CONTINUE_KEY: &str = "exchange-continue:";

fn refused(code: AgentSurfaceErrorCode, reason: &str, message: &str) -> CommandError {
    CommandError {
        code,
        reason: reason.to_owned(),
        message: message.to_owned(),
        retryable: false,
        details: None,
    }
}

/// The exchange `id` when its card is in `thread`.
#[allow(clippy::result_large_err)] // reason: wire command error envelope
fn find(
    host: &Host,
    thread: &ThreadId,
    id: &str,
) -> Result<(Flow, BotExchangeSummary), CommandError> {
    let flow = with_flows(host, |f| {
        let found =
            (f.ledger.flows.iter()).find(|f| f.id == id && f.shown_in.as_ref() == Some(thread));
        (false, found.cloned())
    })
    .0;
    flow.and_then(|flow| cards::summary(host, &flow).map(|summary| (flow, summary)))
        .ok_or_else(|| {
            refused(
                AgentSurfaceErrorCode::NotFound,
                "not_found",
                "GOAT no longer has the details of this bot conversation.",
            )
        })
}

pub fn list(host: &Host, thread: &ThreadId) -> BotExchangeList {
    let flows = with_flows(host, |f| {
        let here = (f.ledger.flows.iter()).filter(|f| f.shown_in.as_ref() == Some(thread));
        (false, here.cloned().collect::<Vec<_>>())
    })
    .0;
    let mut exchanges: Vec<_> = (flows.iter())
        .filter_map(|flow| cards::summary(host, flow))
        .collect();
    exchanges.sort_by_key(|e| std::cmp::Reverse(e.updated_at_ms));
    BotExchangeList { exchanges }
}

#[allow(clippy::result_large_err)] // reason: wire command error envelope
pub fn read(
    host: &Host,
    thread: &ThreadId,
    id: &str,
    after: Option<&str>,
) -> Result<BotExchangePage, CommandError> {
    let (flow, exchange) = find(host, thread, id)?;
    let legs = cards::legs(host, &flow);
    let from = match after {
        Some(after) => {
            1 + (legs.iter())
                .position(|leg| leg.leg_id == after)
                .ok_or_else(|| command_error(Reason::InvalidRequest, "after names no request"))?
        }
        None => 0,
    };
    let page: Vec<_> = (legs.iter().skip(from))
        .take(BOT_EXCHANGE_PAGE_MAX)
        .cloned()
        .collect();
    let more = from + page.len() < legs.len();
    Ok(BotExchangePage {
        exchange,
        next: (page.last()).filter(|_| more).map(|leg| leg.leg_id.clone()),
        legs: page,
    })
}

pub async fn act(
    host: &Host,
    thread: &ThreadId,
    id: &str,
    action: BotExchangeActionKnown,
    revision: Option<u64>,
    leg: Option<&str>,
) -> Result<BotExchangeSummary, CommandError> {
    let (flow, summary) = find(host, thread, id)?;
    if !summary.actions.contains(&BotExchangeAction::from(action)) {
        // A second press of Stop finds what the first one did.
        if action == BotExchangeActionKnown::Stop && flow.stopped_at_ms.is_some() {
            return Ok(summary);
        }
        return Err(refused(
            AgentSurfaceErrorCode::FailedPrecondition,
            "not_available",
            "This is not possible for the bot conversation any more.",
        ));
    }
    match action {
        BotExchangeActionKnown::Stop => stop(host, id).await?,
        BotExchangeActionKnown::Continue => {
            if revision != Some(summary.revision) {
                return Err(refused(
                    AgentSurfaceErrorCode::Conflict,
                    "stale_revision",
                    "The bot conversation has changed since. Look at it again.",
                ));
            }
            go_on(host, id).await?;
        }
        BotExchangeActionKnown::Resend => {
            let offered = (cards::legs(host, &flow).into_iter())
                .find(|l| l.can_resend && Some(l.leg_id.as_str()) == leg);
            let Some(leg) = offered else {
                return Err(refused(
                    AgentSurfaceErrorCode::FailedPrecondition,
                    "not_available",
                    "This message cannot be sent again.",
                ));
            };
            resend::resend(host, &flow, &leg.leg_id).await?;
        }
    }
    cards::changed(host);
    find(host, thread, id).map(|(_, summary)| summary)
}

fn unstored() -> CommandError {
    command_error(
        Reason::NotAvailable,
        "The change to the bot conversation could not be stored. Nothing was changed.",
    )
}

/// Stops every bot that works for the exchange. The mark is stored first, so nothing new is handed on from then on. Each
/// thread then takes its queued work back and ends its run. No lock is held while a thread is asked.
pub(super) async fn stop(host: &Host, id: &str) -> Result<(), CommandError> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let (threads, stored) = with_flows(host, |f| {
        let changed = f.ledger.stop(id, now_ms);
        (changed, f.ledger.threads_of(id))
    });
    if !stored {
        return Err(unstored());
    }
    remote::stop_elsewhere(host, id);
    take_back(host, threads).await;
    Ok(())
}

/// Takes the work of stopped exchanges back from `threads` and from every running one, and ends what it set up.
async fn take_back(host: &Host, threads: BTreeSet<ThreadId>) {
    let running = running_threads(host);
    let all: BTreeSet<ThreadId> = threads.into_iter().chain(running).collect();
    futures_util::future::join_all(all.iter().map(|thread| withdraw(host, thread))).await;
    let work = with_flows(host, |f| (false, f.ledger.withdrawn_work())).0;
    for (work, thread) in work {
        if work.starts_with("proc_") {
            host.stop_bg_process(&thread, &work).await;
        } else {
            crate::bot::waits::withdraw(host, &work);
        }
        work_ended(host, &work);
    }
}

/// Finishes every stop that left something at work or in a queue, as after a restart in the middle of one.
pub(super) async fn finish_stops(host: &Host) {
    let stopped: Vec<Flow> = with_flows(host, |f| {
        let stopped = f.ledger.flows.iter().filter(|f| f.stopped_at_ms.is_some());
        (false, stopped.cloned().collect())
    })
    .0;
    for flow in stopped.iter().filter(|flow| cards::still_works(host, flow)) {
        let threads = with_flows(host, |f| (false, f.ledger.threads_of(&flow.id))).0;
        take_back(host, threads).await;
    }
}

/// The threads whose run stands in an exchange.
fn running_threads(host: &Host) -> Vec<ThreadId> {
    let runs = with_flows(host, |f| {
        (false, f.runs.keys().cloned().collect::<BTreeSet<RunId>>())
    })
    .0;
    (host.store().cards().into_iter())
        .filter(|card| {
            card.active_run_id
                .as_ref()
                .is_some_and(|run| runs.contains(run))
        })
        .map(|card| card.id)
        .collect()
}

/// Takes the work of stopped exchanges back from `thread`: what is queued goes, and a run that works for nothing else
/// ends. A run that also carries a person's message is theirs and goes on.
pub(super) async fn withdraw(host: &Host, thread: &ThreadId) {
    let Some(fold) = host.store().fold(thread) else {
        return;
    };
    let queued: Vec<InputId> = with_flows(host, |f| {
        let gone = (fold.queued_inputs.iter())
            .map(|q| q.input_id.clone())
            .filter(|input| f.ledger.withdrawn(input));
        (false, gone.collect())
    })
    .0;
    if !queued.is_empty()
        && let Err(why) =
            crate::core::commands::ask(host, thread, |tx| Msg::Withdraw(queued, tx)).await
    {
        tracing::warn!(target: "goat2_host_core::bot::board_collab", %thread, why = %why.message, "queued work of a stopped exchange was not withdrawn");
    }
    let Some(run) = host.runtime_of(thread).and_then(|rt| rt.active_run) else {
        return;
    };
    let withdrawn = with_flows(host, |f| {
        let at = f.runs.get(&run);
        (false, at.is_some_and(|at| f.ledger.is_withdrawn(at)))
    })
    .0;
    let theirs = with_flows(host, |f| {
        (
            false,
            (f.ledger.worker(thread)).is_some_and(|w| f.ledger.goes_on(&w.person)),
        )
    })
    .0;
    if !withdrawn || theirs || origin::has_persons_message(host, thread, &run) {
        return;
    }
    // It also works for an exchange nobody stopped: it goes on there.
    let inputs = origin::inputs_of(host, thread, &run);
    let goes_on = with_flows(host, |f| {
        let Some(left) = f.ledger.left_after_stop(&inputs) else {
            return (false, false);
        };
        let hop = f.runs.get(&run).map_or(left.hop, |at| at.hop.max(left.hop));
        let at = Cursor { hop, ..left };
        let now_ms = chrono::Utc::now().timestamp_millis();
        let changed = f.ledger.stand(&run, &at, now_ms);
        f.runs.insert(run.clone(), at);
        (changed, true)
    })
    .0;
    if goes_on {
        return;
    }
    let args = InterruptArgs {
        thread_id: thread.clone(),
        run_id: Some(run),
        reason: Some("The person stopped this bot-to-bot exchange.".to_owned()),
        stopped_by: Some(StoppedBy::Person),
        stop_cascade: false,
        client_request_id: None,
    };
    if let Err(why) = host.interrupt_thread(args, false).await {
        tracing::warn!(target: "goat2_host_core::bot::board_collab", %thread, why = %why.message, "a run of a stopped exchange was not interrupted");
    }
}

/// [withdraw] from a hook, which must not wait for a thread.
pub(super) fn withdraw_soon(host: &Host, thread: &ThreadId) {
    let Ok(runtime) = tokio::runtime::Handle::try_current() else {
        return;
    };
    let (on, thread) = (host.clone(), thread.clone());
    let task = runtime.spawn(async move { withdraw(&on, &thread).await });
    host.track(&task);
}

/// Allows four more hand-offs and wakes the bot whose hand-off the limit refused.
async fn go_on(host: &Host, id: &str) -> Result<(), CommandError> {
    let now_ms = chrono::Utc::now().timestamp_millis();
    let ((wake, max), stored) = with_flows(host, |f| {
        let last = f.ledger.allow_more(id, now_ms);
        let max = (f.ledger.flows.iter().find(|f| f.id == id)).map_or(0, Flow::max_hops);
        let wake = last.map(|last| {
            let key = format!("{CONTINUE_KEY}{id}:{max}");
            f.ledger
                .start_work(&key, last.at.clone(), &last.from_thread, None, now_ms);
            (key, last)
        });
        (true, (wake, max))
    });
    if !stored {
        return Err(unstored());
    }
    let Some((key, last)) = wake else {
        return Ok(());
    };
    let name = (host
        .bots_snapshot()
        .into_iter()
        .find(|b| b.bot_id == last.to))
    .map_or_else(|| "the other bot".to_owned(), |b| b.name);
    let text = format!(
        "[GOAT] The person lets the bots go on, up to hand-off {max}. Your last message to {name} was not sent. Send it again if it is still needed."
    );
    let input = NewInput::system(text, key);
    crate::core::commands::ask(host, &last.from_thread, |tx| Msg::Wake(input, tx))
        .await
        .map(|_| ())
        .map_err(|why| command_error(why.code, why.message))
}
