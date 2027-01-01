//! Turn item details and their transport bounds (pure helpers in `goat2_host_ports::core::turn_item`).

use super::*;
use goat2_engine_api::native_work::missing_output;
use goat2_host_ports::core::turn_item::{
    apply_subagent_detail, bound_item_detail, find_completed_item, is_item_omitted,
    merge_engine_item_body, read_native_agent,
};

fn live_session(host: &Host, thread: &ThreadId) -> Option<Arc<dyn crate::engine::EngineSession>> {
    let sessions = host.inner.sessions.lock().expect("sessions");
    sessions.get(thread).map(|(_, session)| Arc::clone(session))
}

pub(super) async fn get_turn_item(
    host: &Host,
    thread: &ThreadId,
    id: &ItemId,
    run: Option<&RunId>,
) -> CommandReply {
    let store = &host.inner.store;
    if store.last_seq(thread).is_none() {
        return Err(command_error(Reason::ThreadNotFound, "thread not found"));
    }
    let (running, running_other_run, head) = {
        let order = host.publish_order(thread);
        let _ordered = goat2_thread_store::lock_off_async_workers(&order).expect("publish order");
        let head = store
            .last_seq(thread)
            .ok_or_else(|| command_error(Reason::ThreadNotFound, "thread not found"))?;
        let live_item = host
            .inner
            .live
            .lock()
            .expect("live")
            .get(thread)
            .and_then(|live| live.running_items.get(id))
            .cloned();
        match live_item {
            Some(item) if run.is_none_or(|run| item.run_id.as_ref() == Some(run)) => {
                (Some((*item).clone()), false, head)
            }
            Some(_) => (None, true, head),
            None => (None, false, head),
        }
    };
    let mut item = if let Some(item) = running {
        item
    } else {
        let store = Arc::clone(&host.inner.store);
        let (thread_id, item_id, run_id) = (thread.clone(), id.clone(), run.cloned());
        let found = tokio::task::spawn_blocking(move || {
            find_completed_item(store.as_ref(), &thread_id, head, &item_id, run_id.as_ref())
        })
        .await
        .map_err(|e| command_error(Reason::Internal, format!("item lookup failed: {e}")))?
        .map_err(|e| *e)?;
        let Some((mut item, engine_locator)) = found else {
            // An agent of a native workflow has no item: its live session knows it by its id.
            let session = live_session(host, thread).filter(|_| !running_other_run);
            let (session, card) = (session.as_deref(), host.inner.store.card(thread));
            let live = host.live_work(thread);
            let agent = read_native_agent(session, card, id, run, live.as_deref());
            let read = tokio::time::timeout(SUBAGENT_DETAIL_TIMEOUT, agent).await;
            let (item, activity) = (read.ok().flatten())
                .ok_or_else(|| command_error(Reason::RequestNotFound, "item not found"))?;
            return Ok(CommandValue {
                turn_item: Some(Box::new(item)),
                subagent_activity: Some(activity),
                ..Default::default()
            });
        };
        if is_item_omitted(&item) {
            let session = live_session(host, thread)
                .ok_or_else(|| command_error(Reason::NotAvailable, "no session is running"))?;
            let locator = engine_locator.as_ref().ok_or_else(|| {
                command_error(Reason::NotAvailable, "this item has no engine locator")
            })?;
            let read = session
                .read_item(locator)
                .await
                .map_err(|error| match error {
                    goat2_engine_api::EngineError::Unsupported(_) => command_error(
                        Reason::NotAvailable,
                        "this engine cannot re-read tool output",
                    ),
                    goat2_engine_api::EngineError::Unavailable(_) => {
                        command_error(Reason::NotAvailable, "the engine no longer has this item")
                    }
                    _ => command_error(Reason::Internal, "the engine could not read this item"),
                })?;
            let approval_values = host.inner.secrets.approval_values();
            merge_engine_item_body(
                &mut item,
                read.body,
                |text| approval_values.redact(text),
                !approval_values.is_empty(),
            )
            .map_err(|e| *e)?;
        }
        item
    };
    goat2_host_ports::core::redaction::redact_approval_item(
        host.inner.secrets.approval_values(),
        &mut item,
    );
    bound_item_detail(&mut item);
    let mut subagent_activity = None;
    if matches!(item.body, TurnItemBody::Subagent { .. })
        && !running_other_run
        && let Some(session) = live_session(host, thread)
    {
        let detail = tokio::time::timeout(
            SUBAGENT_DETAIL_TIMEOUT,
            session.read_subagent_detail(item.id.as_str()),
        )
        .await;
        if let Ok(Ok(Some(detail))) = detail {
            subagent_activity = Some(apply_subagent_detail(&mut item, detail));
        }
        let output = missing_output(session.as_ref(), &item);
        let output = tokio::time::timeout(SUBAGENT_DETAIL_TIMEOUT, output).await;
        if let (Ok(Some(output)), TurnItemBody::Subagent { result, .. }) = (output, &mut item.body)
        {
            *result = Some(host.inner.secrets.approval_values().redact(&output));
            bound_item_detail(&mut item);
        }
    }
    goat2_host_kit::genui_sanitize::sanitize_turn_item(&mut item);
    Ok(CommandValue {
        turn_item: Some(Box::new(item)),
        subagent_activity,
        ..Default::default()
    })
}

/// How long get_turn_item waits for a subagent transcript read.
pub(super) const SUBAGENT_DETAIL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
