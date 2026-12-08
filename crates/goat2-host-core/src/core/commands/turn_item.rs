//! Turn item details and their transport bounds.

use super::*;

// v1 WireProjection.ts:38-60,315-346: detail output is limited to 256 KiB.
pub(super) const DETAIL_MAX: usize = 256 * 1024;
pub(super) const DETAIL_MARKER: &str = "\n… output truncated for transport";

pub(super) fn bound_detail(text: &mut String) {
    bound_text(text, DETAIL_MAX);
}

/// Cut text to at most \`max\` bytes, the marker included, on a character boundary (v1 truncateDetail).
pub(super) fn bound_text(text: &mut String, max: usize) {
    if text.len() > max {
        let mut end = max.saturating_sub(DETAIL_MARKER.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push_str(DETAIL_MARKER);
    }
}

/// A JSON value within \`max\` bytes: a string is cut as text, anything larger is cut as its JSON.
/// Returns the bytes it now takes.
pub(super) fn bound_value(value: &mut Value, max: usize) -> usize {
    if let Some(text) = value.as_str() {
        let mut text = text.to_owned();
        bound_text(&mut text, max);
        let len = text.len();
        *value = Value::String(text);
        return len;
    }
    let mut text = serde_json::to_string(value).unwrap_or_default();
    if text.len() > max {
        bound_text(&mut text, max);
        let len = text.len();
        *value = Value::String(text);
        return len;
    }
    text.len()
}

/// The item's latest snapshot: a live running item from the active run (live-only `ItemStarted`,
/// never logged) if one matches, else its completed line in the thread log with its body restored
/// from a blob: a tool's kept output (owner 2026-12-01) or a long text's full body. Omitted tool
/// output with no blob (lines written before tool output was kept, file patches) is re-read from
/// the engine through that line's own locator, while its session lives. Item ids can repeat across
/// runs (an ACP agent relaunched on its resumed session numbers its turns from 1 again), so with
/// `run` only that run's live or completed item matches; without it the newest match does (the
/// active run's live item first, else the newest completed line).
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
    // Check live running items and read `head` under `publish_order` so an item transitioning from
    // live (`ItemStarted`) to stored (`ItemCompleted`) is never missed or observed stale.
    let (running, running_other_run, head) = {
        let order = host.publish_order(thread);
        let _ordered = order.lock().expect("publish order");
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
        let thread_id = thread.clone();
        let item_id = id.clone();
        let run_id = run.cloned();
        let (mut item, engine_locator) = tokio::task::spawn_blocking(
            move || -> Result<_, Box<goat2_contracts::CommandError>> {
                let mut before = head.saturating_add(1);
                // The store seeks backwards in <= 1 MiB pages; worst case scans this thread's entire log,
                // including sealed segments, but never reads any other thread or retains the whole log.
                let completed = loop {
                    let (lines, more, first) = store
                        .read_page_cursor(&thread_id, before, 200)
                        .map_err(|e| Box::new(store_error(e)))?;
                    if let Some(item) = lines.into_iter().rev().find_map(|line| match line.event {
                        LogEvent::ItemCompleted(item)
                            if item.item.id == item_id
                                && run_id.as_ref().is_none_or(|run| item.run_id == *run) =>
                        {
                            Some(*item)
                        }
                        _ => None,
                    }) {
                        break item;
                    }
                    if !more {
                        return Err(Box::new(command_error(
                            Reason::RequestNotFound,
                            "item not found",
                        )));
                    }
                    before = first.filter(|seq| *seq < before).ok_or_else(|| {
                        Box::new(command_error(
                            Reason::Internal,
                            "thread history page did not advance",
                        ))
                    })?;
                };
                let mut item = completed.item;
                if let Some(blob) = &completed.blob {
                    let mut text = String::from_utf8(
                        store
                            .read_blob(&thread_id, blob)
                            .map_err(|e| Box::new(store_error(e)))?,
                    )
                    .map_err(|_| {
                        Box::new(command_error(Reason::Internal, "item blob is not UTF-8"))
                    })?;
                    // Restored text obeys the same detail limit as output (lane E review P2). A dynamic
                    // tool's blob is JSON: it is read whole and bounded as a value below.
                    if !matches!(item.body, TurnItemBody::DynamicTool { .. }) {
                        bound_detail(&mut text);
                    }
                    match &mut item.body {
                        // The tool's kept output: the engine is not asked (ItemCompleted.blob).
                        TurnItemBody::CommandExecution {
                            output,
                            output_omitted,
                            ..
                        } => {
                            *output = Some(text);
                            *output_omitted = None;
                        }
                        TurnItemBody::DynamicTool {
                            output,
                            output_omitted,
                            ..
                        } => {
                            let value = serde_json::from_str(&text).map_err(|_| {
                                Box::new(command_error(
                                    Reason::Internal,
                                    "the kept tool output is not JSON",
                                ))
                            })?;
                            *output = Some(value);
                            *output_omitted = None;
                        }
                        TurnItemBody::UserMessage { text: field, .. }
                        | TurnItemBody::AssistantMessage { text: field, .. }
                        | TurnItemBody::Reasoning { text: field, .. } => *field = text,
                        TurnItemBody::ProposedPlan { markdown, .. } => *markdown = text,
                        TurnItemBody::FileChange {
                            diff_str,
                            patch,
                            patch_omitted,
                            ..
                        } => {
                            if *patch_omitted == Some(true) {
                                *patch = Some(text);
                                *patch_omitted = None;
                            } else {
                                *diff_str = Some(text);
                            }
                        }
                        TurnItemBody::Subagent { result, .. } => *result = Some(text),
                        TurnItemBody::SystemNotice { message, .. } => *message = text,
                        TurnItemBody::Compaction { summary, .. } => *summary = Some(text),
                        _ => {
                            return Err(Box::new(command_error(
                                Reason::Internal,
                                "item has an unexpected blob",
                            )));
                        }
                    }
                }
                Ok((item, completed.engine_locator))
            },
        )
        .await
        .map_err(|e| command_error(Reason::Internal, format!("item lookup failed: {e}")))?
        .map_err(|e| *e)?;
        let omitted = match &item.body {
            TurnItemBody::CommandExecution { output_omitted, .. }
            | TurnItemBody::DynamicTool { output_omitted, .. } => *output_omitted == Some(true),
            TurnItemBody::FileChange { patch_omitted, .. } => *patch_omitted == Some(true),
            _ => false,
        };
        if omitted {
            let session = host
                .inner
                .sessions
                .lock()
                .expect("sessions")
                .get(thread)
                .map(|(_, session)| Arc::clone(session))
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
                    // The engine no longer has that turn or item (another engine thread, a reset).
                    goat2_engine_api::EngineError::Unavailable(_) => {
                        command_error(Reason::NotAvailable, "the engine no longer has this item")
                    }
                    _ => command_error(Reason::Internal, "the engine could not read this item"),
                })?;
            // Retain all identity, status and summary fields from the log, trusting only the body
            // field requested from the engine's locator.
            match (&mut item.body, read.body) {
                (
                    TurnItemBody::CommandExecution {
                        output,
                        output_omitted,
                        ..
                    },
                    TurnItemBody::CommandExecution { output: full, .. },
                ) => {
                    *output = full;
                    *output_omitted = None;
                    // Read back from the engine: the same ruleset as every stored command item.
                    if let Some(output) = output {
                        crate::secrets::redact_in_place(output);
                    }
                }
                (
                    TurnItemBody::DynamicTool {
                        input,
                        output,
                        output_omitted,
                        ..
                    },
                    TurnItemBody::DynamicTool {
                        input: full_input,
                        output: full,
                        ..
                    },
                ) => {
                    // The log keeps at most a call's target (lane B: a goat_call is logged as {path});
                    // the engine's full arguments win whenever it returns them (v1's detail view returned
                    // them; bounded below).
                    if !full_input.is_null() {
                        *input = full_input;
                    }
                    *output = full;
                    *output_omitted = None;
                }
                (
                    TurnItemBody::FileChange {
                        patch,
                        patch_omitted,
                        ..
                    },
                    TurnItemBody::FileChange { patch: full, .. },
                ) => {
                    *patch = full.map(|raw| {
                        let scrubbed = if host.inner.secrets.approval_values().is_empty() {
                            raw
                        } else {
                            goat2_thread_store::scrub_unified_patch_with(&raw, |text| {
                                host.inner.secrets.approval_values().redact(text)
                            })
                        };
                        goat2_thread_store::scrub_unified_patch_with(
                            &scrubbed,
                            crate::secrets::redact::redact_text,
                        )
                    });
                    *patch_omitted = None;
                }
                _ => {
                    return Err(command_error(
                        Reason::Internal,
                        "the engine returned a different item type",
                    ));
                }
            }
            let missing = match &item.body {
                TurnItemBody::CommandExecution { output, .. } => output.is_none(),
                TurnItemBody::DynamicTool { output, .. } => output.is_none(),
                TurnItemBody::FileChange { patch, .. } => patch.is_none(),
                _ => false,
            };
            if missing {
                return Err(command_error(
                    Reason::NotAvailable,
                    "the engine did not return the omitted tool output",
                ));
            }
        }
        item
    };
    match &mut item.body {
        TurnItemBody::CommandExecution {
            output: Some(output),
            ..
        } => bound_detail(output),
        // One 256 KiB budget for a tool's output and its arguments together (lane E): the output
        // first, the arguments get what is left (at least the marker's room).
        TurnItemBody::DynamicTool { input, output, .. } => {
            let used = output
                .as_mut()
                .map_or(0, |output| bound_value(output, DETAIL_MAX));
            if !input.is_null() {
                bound_value(
                    input,
                    DETAIL_MAX
                        .saturating_sub(used)
                        .max(DETAIL_MARKER.len() + 64),
                );
            }
        }
        TurnItemBody::FileChange { patch, .. }
            if patch.as_ref().is_some_and(|p| p.len() > DETAIL_MAX) =>
        {
            *patch = None
        }
        TurnItemBody::Subagent {
            result: Some(result),
            ..
        } => bound_detail(result),
        _ => {}
    }
    // G25 2C (C5-40): a native subagent's run as its running session can read it (the child's
    // transcript). Reply-only: never appended, never sent live. Read outside every host lock and
    // bounded in time; anything that fails leaves the reply as the log has it.
    let mut subagent_activity = None;
    if matches!(item.body, TurnItemBody::Subagent { .. }) && !running_other_run {
        let session = host
            .inner
            .sessions
            .lock()
            .expect("sessions")
            .get(thread)
            .map(|(_, session)| Arc::clone(session));
        if let Some(session) = session
            && let Ok(Ok(Some(detail))) = tokio::time::timeout(
                SUBAGENT_DETAIL_TIMEOUT,
                session.read_subagent_detail(item.id.as_str()),
            )
            .await
            && let TurnItemBody::Subagent {
                result,
                model,
                duration_ms,
                ..
            } = &mut item.body
        {
            if result.is_none() {
                *result = detail.result.map(|mut text| {
                    bound_detail(&mut text);
                    text
                });
            }
            if model.is_none() {
                // The contract's one-line name rule, so a bad driver value cannot fail the reply.
                *model = detail.model.filter(|m| {
                    !m.trim().is_empty()
                        && m.encode_utf16().count() <= 200
                        && !m
                            .chars()
                            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
                });
            }
            if duration_ms.is_none() {
                *duration_ms = detail.duration_ms;
            }
            subagent_activity = Some(detail.activity);
        }
    }
    Ok(CommandValue {
        turn_item: Some(Box::new(item)),
        subagent_activity,
        ..Default::default()
    })
}

/// How long get_turn_item waits for a subagent transcript read.
pub(super) const SUBAGENT_DETAIL_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);
