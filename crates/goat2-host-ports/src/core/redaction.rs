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

pub fn redact_approval_item(values: &ApprovalValues, item: &mut TurnItem) {
    let scrub_live_and_pattern = |text: &str| -> String {
        let without_live = values.redact(text);
        crate::secrets::redact::redact_text(&without_live)
    };
    match &mut item.body {
        TurnItemBody::ApprovalRequest {
            prompt,
            reason,
            options,
            exact,
            ..
        } => {
            let shown = (prompt.clone(), reason.clone());
            if let Some(title) = &mut item.title {
                *title = values.redact(title);
            }
            if let Some(prompt) = prompt {
                *prompt = values.redact(prompt);
            }
            if let Some(reason) = reason {
                *reason = values.redact(reason);
            }
            *exact &= shown == (prompt.clone(), reason.clone());
            if let Some(options) = options {
                for option in options {
                    option.label = values.redact(&option.label);
                    if let Some(warning) = &mut option.warning {
                        *warning = values.redact(warning);
                    }
                }
            }
        }
        TurnItemBody::DynamicTool {
            tool_name,
            input,
            tool_summary,
            output_meta,
            ..
        } => {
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
                *title = values.redact(title);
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
        Value::String(s) => *s = values.redact(s),
        Value::Array(items) => items
            .iter_mut()
            .for_each(|item| redact_json_values(values, item)),
        Value::Object(map) => {
            for (key, mut v) in std::mem::take(map) {
                redact_json_values(values, &mut v);
                let mut key = values.redact(&key);
                // Two keys redacted alike stay two entries.
                if map.contains_key(&key) {
                    key = (2..)
                        .map(|n| format!("{key} {n}"))
                        .find(|k| !map.contains_key(k))
                        .expect("a free key");
                }
                map.insert(key, v);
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
    use serde_json::Value;
    match value {
        Value::String(s) => Value::String(values.redact(s)),
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|item| json_values_redacted(values, item))
                .collect(),
        ),
        Value::Object(source) => {
            let mut map = serde_json::Map::new();
            for (key, v) in source {
                let v = json_values_redacted(values, v);
                let mut key = values.redact(key);
                // Two keys redacted alike stay two entries.
                if map.contains_key(&key) {
                    key = (2..)
                        .map(|n| format!("{key} {n}"))
                        .find(|k| !map.contains_key(k))
                        .expect("a free key");
                }
                map.insert(key, v);
            }
            Value::Object(map)
        }
        other => other.clone(),
    }
}

/// Redact approval requests, completed items, and tool output values against live MCP approval
/// secrets, then sanitize GenUI payloads (moved from `host_publish.rs`).
pub fn redact_approval_events(values: &ApprovalValues, events: &mut [goat2_contracts::LogEvent]) {
    use goat2_contracts::{LogEvent, RequestKind, TurnItemBody};
    for event in &mut *events {
        match event {
            LogEvent::RequestOpened(opened) if opened.kind == RequestKind::Approval => {
                opened.summary = values.redact(&opened.summary);
                if let Some(context) = &mut opened.context {
                    *context = values.redact(context);
                }
                if let Some(item) = &mut opened.item {
                    redact_approval_item(values, item);
                }
                if let Some(options) = &mut opened.options {
                    for option in options {
                        option.label = values.redact(&option.label);
                        option.consequence = values.redact(&option.consequence);
                    }
                }
            }
            LogEvent::ItemCompleted(done)
                if matches!(done.item.body, TurnItemBody::ApprovalRequest { .. }) =>
            {
                redact_approval_item(values, &mut done.item);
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
