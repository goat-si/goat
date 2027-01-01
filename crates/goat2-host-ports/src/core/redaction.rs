//! Redaction of approval items and tool outputs before they reach the log (moved from
//! `goat2-host-core::core::actor::redaction`, host free).

use goat2_contracts::{TurnItem, TurnItemBody};

use crate::secrets::approval_values::ApprovalValues;

fn ensure_compact_output_writable(meta: &mut goat2_contracts::CompactToolOutput) {
    goat2_contracts::tool_output_meta::fit_compact_tool_output(meta);
}

/// Takes secrets out of what a started item shows live: the patch of a file change, and what a subagent was
/// asked and said. `clean` is the host's rule for live text. [redact_approval_item] does it for completed ones.
pub fn clean_started_item(
    values: &ApprovalValues,
    item: &mut TurnItem,
    clean: impl Fn(&mut String),
) {
    match &mut item.body {
        TurnItemBody::FileChange { .. } => {
            redact_tool_output_values(values, &mut item.body);
            if let TurnItemBody::FileChange {
                patch, diff_str, ..
            } = &mut item.body
            {
                for patch in [patch, diff_str].into_iter().flatten() {
                    *patch = crate::store::scrub_unified_patch_with(
                        patch,
                        crate::secrets::redact::redact_text,
                    );
                }
            }
        }
        TurnItemBody::Subagent {
            prompt,
            progress,
            result,
            ..
        } => {
            let more = [progress, result, &mut item.title].into_iter().flatten();
            more.chain([prompt]).for_each(clean);
        }
        _ => {}
    }
}

fn visible_text(values: &ApprovalValues, text: &str) -> String {
    let clean = values.redact(text);
    let marker = goat2_secret_redaction::replacement().as_bytes();
    goat2_secret_redaction::live::redact_prefix(&clean, marker, true)
        .0
        .unwrap_or(clean)
}

/// Providers can put the tool identity and its arguments in different display fields.
pub fn redact_approval<'a>(
    values: &ApprovalValues,
    item: Option<&'a mut TurnItem>,
    fields: impl IntoIterator<Item = &'a mut String>,
) {
    use zeroize::Zeroize;
    let mut shown: Vec<_> = fields.into_iter().collect();
    let mut exact = None;
    let mut buttons = &mut [][..];
    if let Some(item) = item {
        if !matches!(item.body, TurnItemBody::ApprovalRequest { .. }) {
            redact_approval_item(values, item);
        } else if let TurnItemBody::ApprovalRequest {
            prompt,
            reason,
            options,
            exact: whole,
            ..
        } = &mut item.body
        {
            exact = Some(whole);
            shown.extend([&mut item.title, prompt, reason].into_iter().flatten());
            buttons = options.as_deref_mut().unwrap_or_default();
        }
    }
    let vault = shown
        .iter_mut()
        .any(|s| goat2_contracts::redact_vault_call_text(s))
        || buttons.iter_mut().any(|o| {
            goat2_contracts::redact_vault_call_text(&mut o.label)
                || o.warning
                    .as_mut()
                    .is_some_and(goat2_contracts::redact_vault_call_text)
        });
    for button in buttons {
        if vault && button.decision.is_known() {
            button.label.zeroize();
            button.label.push_str(button.decision.as_str());
            button.warning.zeroize();
        } else {
            shown.push(&mut button.label);
            shown.extend(&mut button.warning);
        }
    }
    let mut changed = vault;
    for text in shown {
        let clean = if vault {
            goat2_contracts::VAULT_STORE_REDACTED.to_owned()
        } else {
            visible_text(values, text)
        };
        if clean != *text {
            text.zeroize();
            *text = clean;
            changed = true;
        }
    }
    if let Some(exact) = exact {
        *exact &= !changed;
    }
}

pub fn redact_approval_item(values: &ApprovalValues, item: &mut TurnItem) {
    item.redact_screen_tool();
    let live = goat2_secret_redaction::live_secret_count() != 0;
    let scrub_live_and_pattern = |text: &str| -> String {
        let without_live = values.redact(text);
        crate::secrets::redact::redact_text(&without_live)
    };
    match &mut item.body {
        TurnItemBody::ApprovalRequest { .. } => redact_approval(values, Some(item), []),
        TurnItemBody::AssistantMessage { text, .. }
        | TurnItemBody::UserMessage { text, .. }
        | TurnItemBody::Reasoning { text, .. }
        | TurnItemBody::ProposedPlan { markdown: text, .. }
        | TurnItemBody::SystemNotice { message: text, .. }
            if live =>
        {
            for text in std::iter::once(text).chain(&mut item.title) {
                *text = visible_text(values, text);
            }
        }
        TurnItemBody::Error { failure, .. } => {
            for text in std::iter::once(&mut failure.message)
                .chain(&mut failure.log)
                .chain(&mut item.title)
            {
                if !goat2_contracts::redact_vault_call_text(text) {
                    *text = visible_text(values, text);
                }
            }
        }
        TurnItemBody::CommandExecution {
            input,
            output,
            command_actions,
            ..
        } if live => {
            use goat2_contracts::CommandAction;
            for action in command_actions.iter_mut().flatten() {
                match action {
                    CommandAction::Read { path } | CommandAction::List { path: Some(path) } => {
                        *path = visible_text(values, path)
                    }
                    CommandAction::List { path: None } => {}
                    CommandAction::Search { query, path } => {
                        for text in query.iter_mut().chain(path) {
                            *text = visible_text(values, text);
                        }
                    }
                }
            }
            for text in std::iter::once(input).chain(output).chain(&mut item.title) {
                *text = visible_text(values, text);
            }
        }
        TurnItemBody::DynamicTool {
            tool_name,
            input,
            tool_summary,
            output_meta,
            output,
            ..
        } => {
            if live && output_meta.is_some() {
                goat2_engine_api::ToolRedaction::default().scrub_output_meta(output_meta);
            }
            if live || !values.is_empty() {
                if let Some(name) = tool_name {
                    *name = visible_text(values, name);
                }
                redact_json_values(values, input);
                if let Some(output) = output {
                    redact_json_values(values, output);
                }
            }
            let is_screen = goat2_contracts::is_screen_tool_call(tool_name.as_deref(), input);
            if is_screen {
                if let Some(title) = item.title.as_deref()
                    && scrub_live_and_pattern(title) != title
                {
                    item.title = Some("Screen tool".to_owned());
                }
                let mut drop_empty_meta = false;
                if let Some(meta) = output_meta.as_deref_mut() {
                    if let Some(sr) = meta.screen_run.as_mut() {
                        if let Some(title) = sr.title.as_deref()
                            && scrub_live_and_pattern(title) != title
                        {
                            sr.title = None;
                            item.title = Some("Screen tool".to_owned());
                        }
                        if let Some(targets) = sr.targets.as_mut() {
                            targets.retain(|t| {
                                scrub_live_and_pattern(&t.label) == t.label
                                    && t.bundle_id
                                        .as_deref()
                                        .is_none_or(|b| scrub_live_and_pattern(b) == b)
                            });
                            if targets.is_empty() {
                                sr.targets = None;
                            }
                        }
                        if let Some(calls) = sr.calls.as_mut() {
                            for call in calls {
                                if call.subject.as_ref().is_some_and(|subject| {
                                    scrub_live_and_pattern(&subject.label) != subject.label
                                }) {
                                    call.subject = None;
                                }
                                if call
                                    .error_code
                                    .as_ref()
                                    .is_some_and(|code| scrub_live_and_pattern(code) != *code)
                                {
                                    call.error_code = None;
                                }
                            }
                        }
                        meta.screen_run = goat2_contracts::sanitize_screen_run_meta(sr);
                        *tool_summary = meta
                            .screen_run
                            .as_ref()
                            .and_then(goat2_contracts::format_screen_run_summary);
                        if meta.screen_run.is_none() {
                            drop_empty_meta = true;
                        }
                    } else if let Some(summary) = tool_summary.as_deref()
                        && scrub_live_and_pattern(summary) != summary
                    {
                        *tool_summary = None;
                    }
                    ensure_compact_output_writable(meta);
                } else if let Some(summary) = tool_summary.as_deref()
                    && scrub_live_and_pattern(summary) != summary
                {
                    *tool_summary = None;
                }
                if drop_empty_meta {
                    *output_meta = None;
                }
                if let Some(summary) = tool_summary.as_deref()
                    && scrub_live_and_pattern(summary) != summary
                {
                    *tool_summary = None;
                }
            } else {
                if let Some(title) = item.title.as_mut() {
                    *title = scrub_live_and_pattern(title);
                }
                if let Some(summary) = tool_summary.as_mut() {
                    *summary = scrub_live_and_pattern(summary);
                }
                if let Some(meta) = output_meta.as_deref_mut() {
                    if let Some(calls) = meta.inner_calls.as_mut() {
                        for call in calls.iter_mut() {
                            if let Some(args) = call.args_summary.as_mut() {
                                *args = scrub_live_and_pattern(args);
                            }
                            if let Some(sum) = call.summary.as_mut() {
                                *sum = scrub_live_and_pattern(sum);
                            }
                        }
                    }
                    if let Some(sr) = meta.screen_run.as_mut() {
                        if let Some(title) = sr.title.as_deref()
                            && scrub_live_and_pattern(title) != title
                        {
                            sr.title = None;
                        }
                        if let Some(targets) = sr.targets.as_mut() {
                            targets.retain(|t| {
                                scrub_live_and_pattern(&t.label) == t.label
                                    && t.bundle_id
                                        .as_deref()
                                        .is_none_or(|b| scrub_live_and_pattern(b) == b)
                            });
                            if targets.is_empty() {
                                sr.targets = None;
                            }
                        }
                        if let Some(calls) = sr.calls.as_mut() {
                            for call in calls {
                                if call.subject.as_ref().is_some_and(|subject| {
                                    scrub_live_and_pattern(&subject.label) != subject.label
                                }) {
                                    call.subject = None;
                                }
                                if call
                                    .error_code
                                    .as_ref()
                                    .is_some_and(|code| scrub_live_and_pattern(code) != *code)
                                {
                                    call.error_code = None;
                                }
                            }
                        }
                        meta.screen_run = goat2_contracts::sanitize_screen_run_meta(sr);
                    }
                    ensure_compact_output_writable(meta);
                }
            }
        }
        TurnItemBody::Subagent {
            prompt,
            progress,
            result,
            ..
        } => {
            let more = [progress, result, &mut item.title].into_iter().flatten();
            more.chain([prompt])
                .for_each(|text| *text = scrub_live_and_pattern(text));
        }
        _ => {
            if let Some(title) = &mut item.title {
                *title = visible_text(values, title);
            }
        }
    }
}

/// A tool's output with every live MCP secret value removed (the values the shared ruleset cannot
/// recognise: approval_values), before the store keeps it in the item's blob (owner 2026-12-01). A
/// dynamic tool's strings and keys are each redacted, so its JSON stays valid.
pub fn redact_tool_output_values(values: &ApprovalValues, body: &mut TurnItemBody) {
    match body {
        TurnItemBody::CommandExecution {
            output: Some(output),
            ..
        } => *output = values.redact(output),
        TurnItemBody::DynamicTool {
            output: Some(output),
            ..
        } => redact_json_values(values, output),
        TurnItemBody::FileChange {
            patch, diff_str, ..
        } if !values.is_empty() => {
            if let Some(patch) = patch {
                *patch = crate::store::scrub_unified_patch_with(patch, |text| values.redact(text));
            }
            if let Some(diff_str) = diff_str {
                *diff_str =
                    crate::store::scrub_unified_patch_with(diff_str, |text| values.redact(text));
            }
        }
        TurnItemBody::Handoff {
            summary: Some(summary),
            ..
        } => *summary = values.redact(summary),
        _ => {}
    }
}

fn redact_json_values(values: &ApprovalValues, value: &mut serde_json::Value) {
    use serde_json::Value;
    match value {
        Value::String(s) => *s = visible_text(values, s),
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| redact_json_values(values, item)),
        Value::Object(map) => {
            for (key, mut v) in std::mem::take(map) {
                redact_json_values(values, &mut v);
                goat2_secret_redaction::insert_apart(map, visible_text(values, &key), v);
            }
        }
        _ => {}
    }
}

/// Whether a live MCP secret value occurs in any string or key of a tool's output.
pub fn json_values_occur(values: &ApprovalValues, value: &serde_json::Value) -> bool {
    use serde_json::Value;
    match value {
        Value::String(s) => values.occurs_in(s),
        Value::Array(items) => items.iter().any(|item| json_values_occur(values, item)),
        Value::Object(map) => map
            .iter()
            .any(|(key, v)| values.occurs_in(key) || json_values_occur(values, v)),
        _ => false,
    }
}

/// [redact_json_values] into a new value, the original left as it is (the host keeps a cut
/// output's original for its reseal).
pub fn json_values_redacted(
    values: &ApprovalValues,
    value: &serde_json::Value,
) -> serde_json::Value {
    let mut clean = value.clone();
    redact_json_values(values, &mut clean);
    clean
}

/// Redact approval requests, completed items, and tool output values against live MCP approval
/// secrets, then sanitize GenUI payloads (moved from `host_publish.rs`).
pub fn redact_approval_events(values: &ApprovalValues, events: &mut [goat2_contracts::LogEvent]) {
    use goat2_contracts::{LogEvent, RequestKind};
    for event in &mut *events {
        if goat2_secret_redaction::live_secret_count() != 0 {
            let text = match &mut *event {
                LogEvent::InputAccepted(e) => Some(&mut e.text),
                LogEvent::InputChanged(e) => e.text.as_mut(),
                LogEvent::RunFinished(e) => e.reason.as_mut(),
                LogEvent::RequestResolved(e) => e.text.as_mut(),
                LogEvent::UserNotified(e) => Some(&mut e.text),
                LogEvent::ChildStarted(e) => Some(&mut e.task),
                LogEvent::ChildReported(e) => Some(&mut e.summary),
                _ => None,
            };
            if let Some(text) = text {
                *text = visible_text(values, text);
            }
        }
        match event {
            LogEvent::RequestOpened(opened) if opened.kind == RequestKind::Approval => {
                let fields = std::iter::once(&mut opened.summary)
                    .chain(&mut opened.context)
                    .chain(
                        opened
                            .options
                            .iter_mut()
                            .flatten()
                            .flat_map(|o| [&mut o.label, &mut o.consequence]),
                    );
                redact_approval(values, opened.item.as_deref_mut(), fields);
            }
            LogEvent::ItemCompleted(done) => {
                redact_approval_item(values, &mut done.item);
                redact_tool_output_values(values, &mut done.item.body);
            }
            _ => {}
        }
    }
    goat2_host_kit::genui_sanitize::sanitize_log_events(events);
}

/// Original tool output retained when sealing cut or redacted it, so a racing secret registration
/// can reseal from the full original.
pub enum SealedOriginal {
    Command(String),
    Dynamic(serde_json::Value),
    FileChangePatch(String),
}

/// Seal one tool item's output in place against live `values` and the store's seal functions.
pub fn seal_tool_output_with(
    values: &ApprovalValues,
    body: &mut TurnItemBody,
    seal_command: fn(&str) -> Option<(String, bool)>,
    seal_dynamic: fn(&serde_json::Value) -> Option<(serde_json::Value, bool)>,
    seal_patch: fn(&str) -> Option<(String, bool)>,
) -> Option<SealedOriginal> {
    match body {
        TurnItemBody::CommandExecution {
            output,
            output_omitted,
            ..
        } if output.as_ref().is_some_and(|o| !o.is_empty()) => {
            let original = output.take().expect("checked above");
            let redacted = values
                .occurs_in(&original)
                .then(|| values.redact(&original));
            match seal_command(redacted.as_deref().unwrap_or(&original)) {
                Some((kept, cut)) => {
                    let changed = cut || kept != original;
                    *output = Some(kept);
                    changed.then_some(SealedOriginal::Command(original))
                }
                None => {
                    *output_omitted = Some(true);
                    None
                }
            }
        }
        TurnItemBody::DynamicTool {
            output,
            output_omitted,
            ..
        } if output.as_ref().is_some_and(|o| !o.is_null()) => {
            let original = output.take().expect("checked above");
            let redacted = json_values_occur(values, &original)
                .then(|| json_values_redacted(values, &original));
            match seal_dynamic(redacted.as_ref().unwrap_or(&original)) {
                Some((kept, cut)) => {
                    let changed = cut || kept != original;
                    *output = Some(kept);
                    changed.then_some(SealedOriginal::Dynamic(original))
                }
                None => {
                    *output_omitted = Some(true);
                    None
                }
            }
        }
        TurnItemBody::FileChange {
            patch,
            patch_omitted,
            ..
        } if patch.as_ref().is_some_and(|p| !p.is_empty()) => {
            let original = patch.take().expect("checked above");
            let redacted = (!values.is_empty()).then(|| {
                crate::store::scrub_unified_patch_with(&original, |text| values.redact(text))
            });
            match seal_patch(redacted.as_deref().unwrap_or(&original)) {
                Some((kept, ruleset_changed)) => {
                    let changed = ruleset_changed || kept != original;
                    *patch = Some(kept);
                    changed.then_some(SealedOriginal::FileChangePatch(original))
                }
                None => {
                    *patch_omitted = Some(true);
                    None
                }
            }
        }
        _ => None,
    }
}

#[test]
fn vault_approval_scrubs_sibling_fields_and_keeps_the_decision() {
    use goat2_contracts::{LogEvent, RequestKind, RequestOpened};
    let mut read =
        serde_json::json!({"name":"workspace.read","args":{"path":"vault.rs"}}).to_string();
    let values = ApprovalValues::default();
    redact_approval(&values, None, [&mut read]);
    assert!(read.contains("vault.rs"));
    let mut opened = RequestOpened::new("req".into(), None, RequestKind::Approval, "ink".into());
    opened.context = Some("ink".into());
    opened.item = Some(serde_json::from_value(serde_json::json!({
        "id":"a","threadId":"t","ordinal":0,"status":"completed","updatedAt":"2026-12-31T00:00:00Z",
        "type":"approval_request","requestId":"req","requestKind":"permission","title":"ink",
        "prompt":"goat_secret_create","reason":"ink","exact":true,
        "options":[{"decision":"decline","label":"ink","warning":"ink"}]
    })).unwrap());
    let mut events = [LogEvent::RequestOpened(opened)];
    redact_approval_events(&values, &mut events);
    let event = serde_json::to_value(&events[0]).unwrap();
    assert!(!event.to_string().contains("ink"));
    let LogEvent::RequestOpened(opened) = &events[0] else {
        unreachable!()
    };
    let item = serde_json::to_value(opened.item.as_ref().unwrap()).unwrap();
    assert!(item.get("exact").is_none());
    assert_eq!(item["options"][0]["decision"], "decline");
}
