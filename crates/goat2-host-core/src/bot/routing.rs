//! Parent-first routing of a worker's open decisions and questions (owner decision O-1, keep v1).
//!
//! When a worker thread asks (its own `goat_ask`, or an engine question), the thread that started
//! it is woken with a message naming the item and asked first: it may answer with
//! `goat_decision_answer` or hand the item to the person with `goat_decision_escalate`. The item
//! is routed to the parent only while that wake is still queued or carried by the parent's active
//! run, nobody escalated it, it is not an approval (approvals always need the person) and the
//! worker's runtime mode does not exceed the parent's. Every other open item is the person's.
//! Silence never approves: when the parent's run ends without an answer the item routes to the
//! person.
//!
//! Lifted from GOAT v1 (goat origin/dev 916b5ccc1b2) `apps/server/src/goatclaw/DecisionRouting.ts`
//! (annotate: parentFirst conditions, escalation record; notify: the wake text, adapted to GOAT 2's
//! tool names) and `orchestration-v2/DispatchModeLimit.ts` (runtime mode ranks). The route table is
//! `<dataDir>/decision-routes.json` (v1 `decision_routes` in SQLite).

pub use goat2_host_ports::bot::routing_policy::{
    ASKING_WINDOW as ASKING, ROUTES_FILE as FILE, Route, Routes, decision_wake_text,
    fold_waits_on_human, load_routes, resolve_parent_thread_id, write_routes as write,
};
pub use goat2_host_ports::core::cross_thread::{
    runtime_mode_exceeds as exceeds, runtime_mode_rank_known as rank,
};
use goat2_host_ports::core::workspace_data::WorkspaceData as _;
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::Instant;

use goat2_contracts::{
    DecisionEscalation, DecisionRoute, InputId, RequestKind, RequestOpened, ThreadId,
};

use crate::core::Host;
use crate::core::actor::{InputAck, Msg, NewInput};

fn path(host: &Host) -> PathBuf {
    host.options().data_dir.join(FILE)
}

fn with_table<T>(host: &Host, f: impl FnOnce(&mut Routes) -> T) -> T {
    let mut r = host.inner.bot.state().routes.lock().expect("routes");
    if !r.loaded {
        r.loaded = true;
        r.routes = load_routes(&path(host));
    }
    f(&mut r)
}

fn with<T>(host: &Host, f: impl FnOnce(&mut HashMap<String, Route>) -> T) -> T {
    with_table(host, |table| f(&mut table.routes))
}

/// Tell inbox watchers the routing changed.
fn changed(host: &Host) {
    host.inner.bot.state().inbox_gen.send_modify(|g| *g += 1);
}

fn save(host: &Host) -> std::io::Result<()> {
    let target = path(host);
    with(host, |routes| write(&target, routes))
}

fn save_and_tell(host: &Host) {
    if let Err(err) = save(host) {
        tracing::warn!(%err, "decision routes not written");
    }
    changed(host);
}

/// The parent's thread has the wake, or does not take it. Its turn with the wake can be over by now.
fn asked(host: &Host, id: &str, generation: u64, taken: Option<&InputAck>) {
    let applied = with_table(host, |table| {
        if !table.is_current_generation(id, generation) {
            return false;
        }
        if let Some(r) = table.routes.get_mut(id) {
            r.asking = None;
            r.wake = taken.map(|ack| ack.input_id.clone());
            r.joined = taken.and_then(|ack| ack.run_id.clone());
            true
        } else {
            false
        }
    });
    if applied {
        save_and_tell(host);
        ring_if_person(host, id);
    }
}

/// Immediate parent thread that started `card`: direct `parent`, or local `launched_by`.
pub fn parent_thread_id(host: &Host, card: &goat2_contracts::ThreadCard) -> Option<ThreadId> {
    let node_id = crate::api::WsHost::this_machine(host).map(|m| m.node_id);
    resolve_parent_thread_id(card, node_id.as_deref())
}

/// True when any ancestor coordinator of `child` currently waits on a human request.
pub fn coordinator_waits_on_human(host: &Host, child: &ThreadId) -> bool {
    let store = host.store();
    goat2_host_kit::question_lifecycle::should_keep_child_question_open(
        child.as_str(),
        |id| {
            store
                .card(&ThreadId::new(id))
                .and_then(|c| parent_thread_id(host, &c))
                .map(|p| p.0)
        },
        |ancestor| {
            store
                .fold(&ThreadId::new(ancestor))
                .is_some_and(|f| fold_waits_on_human(&f))
        },
    )
}

/// A worker opened `request`: wake its parent once and route the item to it first. Approvals and
/// sign-ins go to the person only.
pub async fn opened(host: Host, child: ThreadId, request: RequestOpened) {
    if request.kind == RequestKind::UsageLimit {
        return;
    }
    let should_check =
        !super::decisions::human_required(&request.kind) && request.kind != RequestKind::Resend;
    opened_inner(host.clone(), child.clone(), request.clone()).await;
    if should_check {
        ring_if_person(&host, &super::decisions::item_id(&child, &request));
    }
}

async fn opened_inner(host: Host, child: ThreadId, request: RequestOpened) {
    // Only what a parent may answer wakes it (the same rule decision.answer applies).
    if super::decisions::human_required(&request.kind) || request.kind == RequestKind::Resend {
        return;
    }
    let store = host.store().clone();
    let Some(card) = store.card(&child) else {
        return;
    };
    let Some(parent) = parent_thread_id(&host, &card) else {
        return;
    };
    let Some(parent_card) = store.card(&parent) else {
        return;
    };
    if parent_card.archived_at.is_some()
        || super::registry::bot_of_thread(&host, &parent).is_some_and(|b| b.archived_at.is_some())
        || exceeds(&parent_card.engine.runtime_mode, &card.engine.runtime_mode)
    {
        return;
    }
    // The wake quotes the question. A parent that may not have it leaves it to the person.
    if host.admit_into_thread(&parent, [&child]).is_err() {
        return;
    }
    // Re-check that the request is still open (a worker may withdraw a non-blocking ask
    // before this spawned task runs).
    if !store.fold(&child).is_some_and(|f| {
        f.open_requests
            .iter()
            .any(|r| r.request_id == request.request_id)
    }) {
        return;
    }
    let id = super::decisions::item_id(&child, &request);
    let generation = with_table(&host, |table| {
        if table.routes.contains_key(&id) {
            return None;
        }
        let generation = table.register_generation(child.as_str(), request.request_id.as_str());
        table.routes.insert(
            id.clone(),
            Route {
                parent: parent.clone(),
                generation,
                wake: None,
                joined: None,
                escalation: None,
                asking: Some(Instant::now()),
            },
        );
        Some(generation)
    });
    let Some(generation) = generation else {
        return;
    };
    let text = decision_wake_text(&child, &card.title, &request.summary, &id);
    let input = NewInput::system(text, format!("decision-route:{id}"));
    let make = |tx| Msg::Input(input, tx);
    // On a Hub, asking a bot's thread ends only with the turn.
    let taken = |ack: &InputAck| asked(&host, &id, generation, Some(ack));
    let wake = crate::core::commands::ask_answered(&host, &parent, make, taken).await;
    // A wake that was refused, or that the Hub did not let run, routes the item to the person (v1 failed_at).
    if let Err(err) = wake {
        tracing::warn!(item = %id, err = %err.message, "decision wake not delivered");
        asked(&host, &id, generation, None);
    }
}

// Notify once when a still-open parent-answerable worker request reaches the person.
fn ring_if_person(host: &Host, id: &str) {
    let Some((child, request_id)) = super::decisions::parse_id(id) else {
        return;
    };
    let Some(fold) = host.store().fold(&child) else {
        return;
    };
    let Some(request) = fold
        .open_requests
        .iter()
        .find(|r| r.request_id == request_id)
    else {
        return;
    };
    if routed_to(host, id, false).0 != DecisionRoute::Person {
        return;
    }
    let fresh = host
        .inner
        .bot
        .state()
        .routes
        .lock()
        .expect("routes")
        .notified
        .insert(id.to_owned());
    if fresh && let (Some(bell), Some(card)) = (host.doorbell(), host.store().card(&child)) {
        goat2_host_ports::push::ring::ring_for_request(bell, &card, request, card.applied_seq);
    }
}

pub(crate) fn parent_finished(host: &Host, parent: &ThreadId) {
    let ids = with(host, |routes| {
        routes
            .iter()
            .filter(|(_, route)| &route.parent == parent)
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>()
    });
    for id in ids {
        ring_if_person(host, &id);
    }
}

/// The route of an item, if a parent was asked.
pub fn route(host: &Host, item_id: &str) -> Option<Route> {
    with(host, |routes| routes.get(item_id).cloned())
}

/// v1 annotate: who is asked first while the item is open.
pub fn routed_to(
    host: &Host,
    item_id: &str,
    approval: bool,
) -> (DecisionRoute, Option<DecisionEscalation>) {
    let Some(r) = route(host, item_id) else {
        return (DecisionRoute::Person, None);
    };
    if r.escalation.is_some() || approval {
        return (DecisionRoute::Person, r.escalation);
    }
    let is_asked = r.asking.is_some_and(|since| since.elapsed() < ASKING);
    let has_wake = r.wake.as_ref().is_some_and(|wake| {
        host.store().fold(&r.parent).is_some_and(|f| {
            f.queued_inputs.iter().any(|q| &q.input_id == wake)
                || (f.active_run_id.is_some()
                    && (f.active_run_id == r.joined || f.active_run_input_ids.contains(wake)))
        })
    });
    // Checked on every read, not only at open: a parent whose mode a person lowered (or a worker
    // whose mode rose) while the wake is live can no longer answer, so the person gets it now.
    let store = host.store();
    let child = super::decisions::parse_id(item_id).and_then(|(child, _)| store.card(&child));
    let parent_ok = match (store.card(&r.parent), child) {
        (Some(parent), Some(child)) => {
            parent.archived_at.is_none()
                && super::registry::bot_of_thread(host, &r.parent)
                    .is_none_or(|b| b.archived_at.is_none())
                && !exceeds(&parent.engine.runtime_mode, &child.engine.runtime_mode)
        }
        _ => false,
    };
    (
        if (is_asked || has_wake) && parent_ok {
            DecisionRoute::Parent
        } else {
            DecisionRoute::Person
        },
        None,
    )
}

/// v1 decision.escalate: only the parent the item was routed to, only while open; the first
/// escalation is kept and a repeat changes nothing. The change, its write and a rollback happen
/// under one routes lock, so a concurrent repeat never acknowledges an escalation that a failed
/// write then takes back.
pub fn escalate(
    host: &Host,
    item_id: &str,
    by: &ThreadId,
    by_title: &str,
    reason: &str,
) -> Result<DecisionEscalation, &'static str> {
    let target = path(host);
    let (escalation, changed) = with(host, |routes| {
        let Some(r) = routes.get_mut(item_id) else {
            return Err("not_allowed");
        };
        if &r.parent != by {
            return Err("not_allowed");
        }
        if let Some(e) = &r.escalation {
            return Ok((e.clone(), false));
        }
        let e = DecisionEscalation {
            by: by_title.to_owned(),
            at: crate::util::now_rfc3339(),
            reason: reason.to_owned(),
        };
        r.escalation = Some(e.clone());
        if let Err(err) = write(&target, routes) {
            // Not acknowledged unless it is kept: the item stays with the parent.
            tracing::warn!(%err, "decision routes not written");
            if let Some(r) = routes.get_mut(item_id) {
                r.escalation = None;
            }
            return Err("routes_unwritable");
        }
        Ok((e, true))
    })?;
    if changed {
        self::changed(host);
        ring_if_person(host, item_id);
    }
    Ok(escalation)
}

/// Host start: an open worker ask with no route was opened just before the host stopped (the
/// route is made by a task after the append). Route it now, so the parent is still asked first.
/// When the wake already reached the parent's log (the stop came between the wake and the route
/// file), the route is rebuilt around that wake and nothing is sent twice.
pub fn reconcile(host: &Host) {
    host.track(&{
        let host = host.clone();
        tokio::spawn(async move {
            let h = host.clone();
            let unrouted = tokio::task::spawn_blocking(move || unrouted(&h))
                .await
                .unwrap_or_default();
            let mut adopted = false;
            for (child, request, sent) in unrouted {
                match sent {
                    Some((parent, wake)) => {
                        let id = super::decisions::item_id(&child, &request);
                        adopted |= with_table(&host, |table| {
                            if table.routes.contains_key(&id) {
                                return false;
                            }
                            let generation = table.next_generation();
                            table.routes.insert(
                                id,
                                Route {
                                    parent,
                                    generation,
                                    wake: Some(wake),
                                    joined: None,
                                    escalation: None,
                                    asking: None,
                                },
                            );
                            true
                        });
                    }
                    None => opened(host.clone(), child, request).await,
                }
            }
            if adopted {
                save_and_tell(&host);
            }
        })
    });
}

/// An unrouted open request of a worker, with its parent's wake if one was already accepted.
type Unrouted = (ThreadId, RequestOpened, Option<(ThreadId, InputId)>);

/// Open requests of worker threads that have no route (blocking: folds, reads the route file and,
/// for those, the parent's log).
fn unrouted(host: &Host) -> Vec<Unrouted> {
    let store = host.store();
    let mut out = Vec::new();
    // An open request sets card.needs_you (see decisions::inbox), so idle threads are not folded.
    for card in store.cards() {
        if card.needs_you.is_none() {
            continue;
        }
        let Some(parent) = parent_thread_id(host, &card) else {
            continue;
        };
        let Some(fold) = store.fold(&card.id) else {
            continue;
        };
        let now = goat2_engine_api::time::now_ms();
        let hold_for_coord = coordinator_waits_on_human(host, &card.id);
        for r in fold.open_requests {
            if r.kind == RequestKind::UsageLimit {
                continue;
            }
            if super::asks::is_agent_ask(&r)
                && !hold_for_coord
                && super::asks::expired_with_clock_freeze(
                    &card.id,
                    &r,
                    &host.options().data_dir,
                    now,
                )
            {
                continue;
            }
            let id = super::decisions::item_id(&card.id, &r);
            if route(host, &id).is_some() {
                continue;
            }
            let key = format!("decision-route:{id}");
            let sent = store
                .read_after(&parent, 0)
                .unwrap_or_default()
                .into_iter()
                .find_map(|l| match l.event {
                    goat2_contracts::LogEvent::InputAccepted(i) if i.client_request_id == key => {
                        Some((parent.clone(), i.input_id))
                    }
                    _ => None,
                });
            out.push((card.id.clone(), r, sent));
        }
    }
    out
}

#[cfg(test)]
#[path = "routing_tests.rs"]
mod tests;
