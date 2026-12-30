// Parity-Pair: packages/goat2-client/runtime/userMessage.ts
//! Canonical Rust internal-delivery classifier & Bot Chat D3 clean-view filter (Wave 19-R R-19C).
//!
//! Single source of truth matching:
//! - `apps/mobile/src/lib/mobileInternalTurnNotice.ts`
//! - `apps/mobile/src/features/threads/thread-feed/renderMessageEntry.tsx`
//! - `packages/client-runtime/src/userMessage.ts`
//! - `crates/goat2-host-scheduler/src/gate_script.rs:102`
//! - `apps/web/src/bot-home/BotChatCleanView.test.tsx` (Bot Chat D3 clean-view suppression)

pub mod assistant_reply;
pub mod assistant_sanitize;
pub mod citation_tags;
pub mod remote_reports;
pub(crate) mod turn_echo;
pub mod types;
pub mod wakes;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_child_wake;
#[cfg(test)]
mod tests_reply;

pub use assistant_reply::sanitize_assistant_reply;
pub use assistant_sanitize::{
    is_suppressed_assistant_message, no_reply_fenced_block_len, sanitize_assistant_text,
};
pub use citation_tags::strip_citation_tags;
pub use remote_reports::{
    RemoteReport, RemoteReportStatus, RemoteReportsMessage, parse_remote_reports,
    remote_report_preview, short_thread_id_label,
};
pub use turn_echo::{no_reply_echo_answer_start, strip_leading_no_reply_echo};
pub use types::{
    BotChatCleanViewDecision, BotChatCleanViewInput, BotChatItemKind, BotChatSuppressionReason,
    InternalDeliveryClassification, InternalDeliveryInput, InternalDeliveryKind,
    StrippedInternalEnvelope,
};
pub use wakes::{
    BOARD_WAKE_TEXT_PREFIX, BoardWakeInfo, ChildCompletionWakeHeader, ChildWakeOutcome,
    GateScriptOutputFrame, PrWatchDetail, PrWatchEvent, PrWatchItem, PrWatchStatus, PrWatchWake,
    board_wake_board_id, child_wake_report, is_board_wake_text, parse_board_wake,
    parse_child_completion_wake_header, parse_gate_script_output,
    parse_legacy_automation_message_id, parse_pr_watch_wake, strip_legacy_automation_prefix,
};

// ---------------------------------------------------------------------------
// Envelope Header Scanners (zero backtracking regexes)
// ---------------------------------------------------------------------------

struct AgentSenderMatch<'a> {
    thread_id: String,
    machine: Option<String>,
    rest: &'a str,
}

fn match_boundary(rest: &str) -> bool {
    rest.is_empty() || rest.starts_with(char::is_whitespace)
}

/// The JSON string at the start of `text`, as the host's note quotes an id or a machine name, and the
/// text after it. None when it is blank or does not end on the line.
fn quoted_literal(text: &str) -> Option<(String, &str)> {
    let inner = text.strip_prefix('"')?;
    let mut escaped = false;
    let end = inner.char_indices().find_map(|(at, c)| {
        let closes = c == '"' && !escaped;
        escaped = c == '\\' && !escaped;
        closes.then_some(at)
    })?;
    let (literal, rest) = text.split_at(end + 2);
    let value: String = serde_json::from_str(literal).ok()?;
    (!value.trim().is_empty()).then_some((value, rest))
}

fn match_agent_sender_prefix(text: &str) -> Option<AgentSenderMatch<'_>> {
    const CLOSE: &str = " sent this message, not the user.]";
    let rest = text.strip_prefix("[GOAT: the agent in GOAT thread ")?;
    let (thread_id, rest) = quoted_literal(rest)?;
    let (machine, rest) = match rest.strip_prefix(" on linked environment ") {
        Some(rest) => {
            let (machine, rest) = quoted_literal(rest)?;
            (Some(machine), rest)
        }
        None => (None, rest),
    };
    let rest = rest.strip_prefix(CLOSE)?;
    match_boundary(rest).then_some(AgentSenderMatch {
        thread_id,
        machine,
        rest,
    })
}

fn match_tools_sender_prefix(text: &str) -> Option<&str> {
    let tail = text.strip_prefix(
        "[GOAT: this message came through GOAT's tools, not from the user typing in this chat.]",
    )?;
    match_boundary(tail).then_some(tail)
}

fn match_local_parent_prefix(text: &str) -> Option<&str> {
    let rest = text.strip_prefix("[GOAT: this direct local parent may ask this worker ")?;
    let close = rest.find(']')?;
    let tail = &rest[close + 1..];
    match_boundary(tail).then_some(tail)
}

fn match_sender_note_prefix(text: &str) -> bool {
    match_agent_sender_prefix(text).is_some()
        || match_tools_sender_prefix(text).is_some()
        || match_local_parent_prefix(text).is_some()
}

fn match_watchdog_prefix(text: &str) -> Option<(&str, &str)> {
    let rest = text
        .strip_prefix("[GOAT watchdog:")
        .or_else(|| text.strip_prefix("[GOAT work ledger:"))?;
    let rest = rest.trim_start();
    let close = rest.find(']')?;
    let code = rest[..close].trim();
    if code.is_empty()
        || !code.bytes().all(|b| {
            b.is_ascii_uppercase() || b.is_ascii_digit() || matches!(b, b'_' | b' ' | b'-')
        })
    {
        return None;
    }
    let tail = &rest[close + 1..];
    match_boundary(tail).then_some((code, tail))
}

fn match_work_queue_prefix(text: &str) -> Option<&str> {
    let tail = text.strip_prefix("[GOAT work queue]")?;
    match_boundary(tail).then_some(tail)
}

fn match_runtime_note_prefix(text: &str) -> Option<(&str, &str)> {
    let rest = text.strip_prefix("[GOAT runtime note:")?;
    let close = rest.find(']')?;
    let inner = rest[..close].trim();
    let tail = &rest[close + 1..];
    match_boundary(tail).then_some((inner, tail))
}

fn is_decision_delivery(text: &str) -> bool {
    if text.starts_with("Decision answered:") {
        return true;
    }
    (text.starts_with("Decision expired: ") || text.starts_with("Decision withdrawn: "))
        && text.contains("\nDecision id: ")
}

fn contains_goat_skill_tag(text: &str) -> bool {
    let mut search = text;
    while let Some(idx) = search.find("<goat_skill") {
        let after = &search[idx + "<goat_skill".len()..];
        if after
            .chars()
            .next()
            .is_none_or(|c| !c.is_ascii_alphanumeric() && c != '_')
        {
            return true;
        }
        search = after;
    }
    false
}

fn extract_bot_route_sender(text: &str) -> Option<String> {
    let first = first_non_empty_line(text);
    let rest = first.strip_prefix('[')?;
    let close = rest.find(']')?;
    let inside = &rest[..close];
    if inside.contains('[') || inside.contains('\n') {
        return None;
    }
    let arrow = inside.find('→')?;
    let sender = inside[..arrow].trim();
    let target = inside[arrow + '→'.len_utf8()..].trim();
    if sender.is_empty() || target.is_empty() || sender.chars().count() > 40 {
        return None;
    }
    Some(sender.to_owned())
}

/// `text` without the `[GOAT runtime note: ...]` lines the host put before a message.
pub fn strip_leading_runtime_notes(text: &str) -> String {
    let mut rest = text.trim();
    for _ in 0..6 {
        let Some((_, tail)) = match_runtime_note_prefix(rest) else {
            break;
        };
        rest = tail.trim();
    }
    rest.to_owned()
}

fn first_non_empty_line(text: &str) -> String {
    text.replace("\r\n", "\n")
        .split('\n')
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .to_owned()
}

fn is_recalled_memory_summary_text(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.eq_ignore_ascii_case("recalled memories")
        || trimmed.eq_ignore_ascii_case("recalling memories")
        || trimmed.eq_ignore_ascii_case("recalling memories…")
        || trimmed.eq_ignore_ascii_case("recalling memories...")
    {
        return true;
    }
    if let Some(rest) = trimmed
        .strip_prefix("Recalled ")
        .or_else(|| trimmed.strip_prefix("recalled "))
    {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits > 0 {
            let after = rest[digits..].trim();
            if after.eq_ignore_ascii_case("memory") || after.eq_ignore_ascii_case("memories") {
                return true;
            }
        }
    }
    false
}

fn is_memory_tool_name(tool_name: &str) -> bool {
    matches!(
        tool_name.trim().to_ascii_lowercase().as_str(),
        "memory_search"
            | "memory_read"
            | "memory_read_file"
            | "memory_write"
            | "memory_write_file"
            | "memory_forget"
            | "memory_turn_receipt"
            | "memory_recall"
            | "memory.search"
            | "memory.read"
            | "memory.write"
            | "memory.forget"
    )
}

/// Strips leading host envelope headers (`[GOAT: ...]`, `[GOAT watchdog: ...]`, `[GOAT work queue]`,
/// `[GOAT work ledger: ...]`, `[GOAT runtime note: ...]`) and extracts clean readable summary/body
/// plus sender attribution.
pub fn strip_internal_envelope(text: &str) -> StrippedInternalEnvelope {
    let mut remaining = text.trim();
    let mut runtime_note_inner: Option<String> = None;
    let mut sender_label: Option<String> = None;
    let mut sender_thread_id: Option<String> = None;
    let mut sender_machine: Option<String> = None;
    let mut only_sender_note = false;

    for _ in 0..6 {
        if let Some(m) = match_agent_sender_prefix(remaining) {
            only_sender_note = true;
            if sender_label.is_none() {
                sender_label = m
                    .machine
                    .clone()
                    .or_else(|| Some(short_thread_id_label(&m.thread_id)));
            }
            if sender_thread_id.is_none() {
                sender_thread_id = Some(m.thread_id);
            }
            if sender_machine.is_none() {
                sender_machine = m.machine;
            }
            remaining = m.rest.trim();
            continue;
        }
        if let Some(tail) = match_tools_sender_prefix(remaining) {
            remaining = tail.trim();
            continue;
        }
        if let Some(tail) = match_local_parent_prefix(remaining) {
            remaining = tail.trim();
            continue;
        }
        if let Some((_, tail)) = match_watchdog_prefix(remaining) {
            remaining = tail.trim();
            continue;
        }
        if let Some(tail) = match_work_queue_prefix(remaining) {
            remaining = tail.trim();
            continue;
        }
        if let Some((inner, tail)) = match_runtime_note_prefix(remaining) {
            if !inner.is_empty() {
                runtime_note_inner = Some(inner.to_owned());
            }
            remaining = tail.trim();
            continue;
        }
        break;
    }

    let raw_body = if !remaining.is_empty() {
        remaining.to_owned()
    } else if let Some(inner) = runtime_note_inner {
        inner
    } else if only_sender_note {
        // An attachment with no text: the note says who sent it and is not the message.
        String::new()
    } else {
        text.trim().to_owned()
    };
    let clean_body = sanitize_assistant_text(&raw_body, false);
    let body = if clean_body.is_empty() {
        raw_body
    } else {
        clean_body
    };
    if let Some(bot_sender) = extract_bot_route_sender(&body) {
        sender_label = Some(bot_sender);
    }
    let summary = first_non_empty_line(&body);
    StrippedInternalEnvelope {
        summary,
        body,
        sender_label,
        sender_thread_id,
        sender_machine,
    }
}

/// Classifies a `user`-role or system turn item as an automation/internal/cross-thread/watchdog/
/// remote-reports/PR-watch/board-wake/runtime-note/decision envelope vs a real person's message (`None`).
pub fn classify_internal_delivery(
    input: &InternalDeliveryInput,
) -> Option<InternalDeliveryClassification> {
    let mut delivery = classify_delivery(input)?;
    // The client looked the bot up for the thread the host recorded as the sender. A delivery that
    // is about another thread (a child's completion) is not from that bot.
    let known = |value: &Option<String>| {
        let value = value.as_deref().map(str::trim).filter(|v| !v.is_empty());
        value.map(str::to_owned)
    };
    if delivery.sender_thread_id.is_some()
        && delivery.sender_thread_id == known(&input.sender_thread_id)
    {
        delivery.sender_bot_id = known(&input.sender_bot_id);
        delivery.sender_bot_name = known(&input.sender_bot_name);
        delivery.sender_is_bot = delivery.sender_bot_id.is_some();
    }
    Some(delivery)
}

fn classify_delivery(input: &InternalDeliveryInput) -> Option<InternalDeliveryClassification> {
    if input.has_guest {
        return None;
    }

    let trimmed = input.text.trim();
    let created_by = input.created_by.as_deref().map(str::trim);
    let creation_source = input.creation_source.as_deref().map(str::trim);
    let sender_thread_id = input
        .sender_thread_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let scheduled_task_id = input
        .scheduled_task_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let internal = matches!(
        created_by,
        Some("system" | "agent" | "t3code" | "automation")
    ) || sender_thread_id.is_some()
        || creation_source == Some("mcp");
    let human_typed = created_by == Some("user") && creation_source != Some("provider");

    // 1. Scheduled automation turns (`renderMessageEntry.tsx:161`, `userMessage.ts:76-94`, `gate_script.rs:102`).
    let gate_frame = parse_gate_script_output(&input.text);
    if let Some(task_id) = scheduled_task_id {
        let prompt_base = strip_legacy_automation_prefix(&input.text).unwrap_or(&input.text);
        let body = gate_frame
            .as_ref()
            .map(|g| {
                strip_legacy_automation_prefix(&g.prompt_without_gate_frame)
                    .unwrap_or(&g.prompt_without_gate_frame)
                    .trim()
                    .to_owned()
            })
            .unwrap_or_else(|| prompt_base.trim().to_owned());
        return Some(InternalDeliveryClassification {
            kind: InternalDeliveryKind::Automation,
            watchdog_code: None,
            scheduled_task_id: Some(task_id.to_owned()),
            sender_label: None,
            sender_thread_id: sender_thread_id.map(str::to_owned),
            sender_machine: None,
            summary: first_non_empty_line(&body),
            body,
            gate_script_output: gate_frame,
            remote_reports: None,
            pr_watch: None,
            board_wake: None,
            sender_bot_id: None,
            sender_bot_name: None,
            sender_is_bot: false,
        });
    }
    if let Some(after_legacy) = strip_legacy_automation_prefix(&input.text) {
        let legacy_task_id = input
            .message_id
            .as_deref()
            .and_then(parse_legacy_automation_message_id);
        if legacy_task_id.is_some() || created_by == Some("agent") {
            let body = gate_frame
                .as_ref()
                .map(|g| {
                    strip_legacy_automation_prefix(&g.prompt_without_gate_frame)
                        .unwrap_or(&g.prompt_without_gate_frame)
                        .trim()
                        .to_owned()
                })
                .unwrap_or_else(|| after_legacy.trim().to_owned());
            return Some(InternalDeliveryClassification {
                kind: InternalDeliveryKind::Automation,
                watchdog_code: None,
                scheduled_task_id: legacy_task_id,
                sender_label: None,
                sender_thread_id: sender_thread_id.map(str::to_owned),
                sender_machine: None,
                summary: first_non_empty_line(&body),
                body,
                gate_script_output: gate_frame,
                remote_reports: None,
                pr_watch: None,
                board_wake: None,
                sender_bot_id: None,
                sender_bot_name: None,
                sender_is_bot: false,
            });
        }
    }

    // 2. `<remote_reports>` regardless of `createdBy` (`mobileInternalTurnNotice.ts:392-394`).
    if trimmed.starts_with("<remote_reports>") {
        let parsed = parse_remote_reports(&input.text);
        let clean = sanitize_assistant_text(trimmed, false);
        let summary = parsed
            .as_ref()
            .and_then(|m| m.reports.first())
            .map(|r| r.preview.clone())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| first_non_empty_line(&clean));
        return Some(InternalDeliveryClassification {
            kind: InternalDeliveryKind::RemoteReports,
            watchdog_code: None,
            scheduled_task_id: None,
            sender_label: None,
            sender_thread_id: sender_thread_id.map(str::to_owned),
            sender_machine: None,
            summary,
            body: clean,
            gate_script_output: None,
            remote_reports: parsed,
            pr_watch: None,
            board_wake: None,
            sender_bot_id: None,
            sender_bot_name: None,
            sender_is_bot: false,
        });
    }

    let after_runtime = strip_leading_runtime_notes(trimmed);
    let mut stripped = strip_internal_envelope(trimmed);
    let child_wake = parse_child_completion_wake_header(&after_runtime);
    if child_wake.is_none()
        && let Some(recorded) = sender_thread_id
        && let Some(noted) = &stripped.sender_thread_id
        && noted != recorded
    {
        // The host recorded who sent it. A note in the text that names another thread is the
        // sender's own words, so nothing it says about the sender counts.
        stripped.sender_thread_id = Some(recorded.to_owned());
        stripped.sender_label = Some(short_thread_id_label(recorded));
        stripped.sender_machine = None;
    }
    if let Some(wake) = &child_wake {
        // The title wins over the "[sender → target]" reading of the header line.
        stripped.sender_label = Some(wake.label());
        stripped.sender_thread_id = Some(wake.child_thread_id.clone());
        stripped.summary = wake.summary();
        let report = child_wake_report(&stripped.body);
        stripped.body = if report.is_empty() {
            stripped.summary.clone()
        } else {
            report.to_owned()
        };
    }

    let make = |kind: InternalDeliveryKind,
                watchdog_code: Option<String>,
                summary: String,
                body: String,
                sender_label: Option<String>,
                sender_tid: Option<String>,
                sender_machine: Option<String>,
                pr_watch: Option<PrWatchWake>,
                board_wake: Option<BoardWakeInfo>| InternalDeliveryClassification {
        kind,
        watchdog_code,
        scheduled_task_id: None,
        sender_label,
        sender_thread_id: sender_tid.or_else(|| sender_thread_id.map(str::to_owned)),
        sender_machine,
        summary,
        body,
        gate_script_output: None,
        remote_reports: None,
        pr_watch,
        board_wake,
        sender_bot_id: None,
        sender_bot_name: None,
        sender_is_bot: false,
    };

    if internal {
        if is_decision_delivery(&after_runtime) {
            return Some(make(
                InternalDeliveryKind::Decision,
                None,
                first_non_empty_line(&after_runtime),
                after_runtime,
                stripped.sender_label,
                stripped.sender_thread_id,
                stripped.sender_machine,
                None,
                None,
            ));
        }
        if let Some((code, _)) = match_watchdog_prefix(&after_runtime) {
            return Some(make(
                InternalDeliveryKind::Watchdog,
                Some(code.to_owned()),
                stripped.summary,
                stripped.body,
                stripped.sender_label,
                stripped.sender_thread_id,
                stripped.sender_machine,
                None,
                None,
            ));
        }
        if match_work_queue_prefix(&after_runtime).is_some() {
            return Some(make(
                InternalDeliveryKind::Watchdog,
                Some("WORK_QUEUE".to_owned()),
                stripped.summary,
                stripped.body,
                stripped.sender_label,
                stripped.sender_thread_id,
                stripped.sender_machine,
                None,
                None,
            ));
        }
        if match_runtime_note_prefix(trimmed).is_some() {
            return Some(make(
                InternalDeliveryKind::RuntimeNote,
                None,
                stripped.summary,
                stripped.body,
                stripped.sender_label,
                stripped.sender_thread_id,
                stripped.sender_machine,
                None,
                None,
            ));
        }
        if created_by == Some("system") {
            if let Some(wake) = parse_pr_watch_wake(&input.text) {
                let summary = wake
                    .items
                    .first()
                    .map(|it| format!("PR #{}", it.number))
                    .unwrap_or_else(|| stripped.summary.clone());
                return Some(make(
                    InternalDeliveryKind::PrWatch,
                    None,
                    summary,
                    stripped.body,
                    stripped.sender_label,
                    stripped.sender_thread_id,
                    stripped.sender_machine,
                    Some(wake),
                    None,
                ));
            }
            if let Some(bw) = parse_board_wake(&input.text) {
                return Some(make(
                    InternalDeliveryKind::BoardWake,
                    None,
                    bw.summary.clone(),
                    bw.body.clone(),
                    bw.board_id.clone(),
                    stripped.sender_thread_id,
                    stripped.sender_machine,
                    None,
                    Some(bw),
                ));
            }
        }
        let explicit_cross_thread = sender_thread_id.is_some()
            || creation_source == Some("mcp")
            || match_sender_note_prefix(&after_runtime)
            || child_wake.is_some()
            || contains_goat_skill_tag(trimmed);
        if !explicit_cross_thread && let Some(gf) = gate_frame {
            let body = gf.prompt_without_gate_frame.clone();
            return Some(InternalDeliveryClassification {
                kind: InternalDeliveryKind::Automation,
                watchdog_code: None,
                scheduled_task_id: None,
                sender_label: None,
                sender_thread_id: sender_thread_id.map(str::to_owned),
                sender_machine: None,
                summary: first_non_empty_line(&body),
                body,
                gate_script_output: Some(gf),
                remote_reports: None,
                pr_watch: None,
                board_wake: None,
                sender_bot_id: None,
                sender_bot_name: None,
                sender_is_bot: false,
            });
        }
        if created_by == Some("agent") || explicit_cross_thread {
            return Some(make(
                InternalDeliveryKind::CrossThread,
                None,
                stripped.summary,
                stripped.body,
                stripped.sender_label,
                stripped.sender_thread_id,
                stripped.sender_machine,
                None,
                None,
            ));
        }
        if matches!(created_by, Some("system" | "t3code" | "automation")) {
            return Some(make(
                InternalDeliveryKind::SystemNotice,
                None,
                stripped.summary,
                stripped.body,
                stripped.sender_label,
                stripped.sender_thread_id,
                stripped.sender_machine,
                None,
                None,
            ));
        }
    }

    // Host envelopes are engine/system-only. A person may paste the same text into chat.
    if human_typed {
        return None;
    }

    if let Some(gf) = gate_frame {
        let body = gf.prompt_without_gate_frame.clone();
        return Some(InternalDeliveryClassification {
            kind: InternalDeliveryKind::Automation,
            watchdog_code: None,
            scheduled_task_id: None,
            sender_label: None,
            sender_thread_id: sender_thread_id.map(str::to_owned),
            sender_machine: None,
            summary: first_non_empty_line(&body),
            body,
            gate_script_output: Some(gf),
            remote_reports: None,
            pr_watch: None,
            board_wake: None,
            sender_bot_id: None,
            sender_bot_name: None,
            sender_is_bot: false,
        });
    }

    if let Some((code, _)) = match_watchdog_prefix(&after_runtime) {
        return Some(make(
            InternalDeliveryKind::Watchdog,
            Some(code.to_owned()),
            stripped.summary,
            stripped.body,
            stripped.sender_label,
            stripped.sender_thread_id,
            stripped.sender_machine,
            None,
            None,
        ));
    }
    if match_work_queue_prefix(&after_runtime).is_some() {
        return Some(make(
            InternalDeliveryKind::Watchdog,
            Some("WORK_QUEUE".to_owned()),
            stripped.summary,
            stripped.body,
            stripped.sender_label,
            stripped.sender_thread_id,
            stripped.sender_machine,
            None,
            None,
        ));
    }
    if match_runtime_note_prefix(trimmed).is_some() {
        return Some(make(
            InternalDeliveryKind::RuntimeNote,
            None,
            stripped.summary,
            stripped.body,
            stripped.sender_label,
            stripped.sender_thread_id,
            stripped.sender_machine,
            None,
            None,
        ));
    }

    if match_sender_note_prefix(&after_runtime)
        || trimmed.starts_with("<goat_skill ")
        || child_wake.is_some()
    {
        return Some(make(
            InternalDeliveryKind::CrossThread,
            None,
            stripped.summary,
            stripped.body,
            stripped.sender_label,
            stripped.sender_thread_id,
            stripped.sender_machine,
            None,
            None,
        ));
    }

    None
}

/// True when a user-role turn must be hidden in Bot Chat (keeps person-facing `Decision` turns).
pub fn is_hidden_in_bot_chat(input: &InternalDeliveryInput) -> bool {
    classify_internal_delivery(input).is_some_and(|c| c.kind != InternalDeliveryKind::Decision)
}

/// True when a normal-thread user-role message is an internal/automation/system envelope that must
/// never render as a plain right-aligned "sent by me" bubble.
pub fn is_non_user_internal_thread_message(input: &InternalDeliveryInput) -> bool {
    classify_internal_delivery(input).is_some()
}

/// Evaluates Bot Chat D3 clean-view suppression for one item (`UserMessage`, `AssistantMessage`,
/// `TurnMemory`, `ToolCall`, `SystemRow`).
///
/// - Bot Chat hides internal deliveries (keeping person-facing `Decision` with leading runtime
///   notes stripped), suppresses `NO_REPLY`/`[SILENT]`/protocol-only assistant replies, and hides
///   `"Recalled N memories"` / turn-memory & tool work-trace rows.
/// - Coding threads (`is_bot_chat == false`) keep turn-memory and tool rows while still applying
///   `NO_REPLY`/`[SILENT]`/protocol sanitization on assistant messages and returning structured
///   `InternalDeliveryClassification` on user/system turns.
pub fn evaluate_bot_chat_clean_view(input: &BotChatCleanViewInput) -> BotChatCleanViewDecision {
    match input.item_kind {
        BotChatItemKind::UserMessage => {
            let turn_input = InternalDeliveryInput {
                text: input.text.clone(),
                message_id: input.message_id.clone(),
                created_by: input.created_by.clone(),
                sender_thread_id: input.sender_thread_id.clone(),
                creation_source: input.creation_source.clone(),
                scheduled_task_id: input.scheduled_task_id.clone(),
                has_guest: input.has_guest,
                sender_bot_id: input.sender_bot_id.clone(),
                sender_bot_name: input.sender_bot_name.clone(),
            };
            let classified = classify_internal_delivery(&turn_input);
            if let Some(ref c) = classified
                && input.is_bot_chat
            {
                if c.kind == InternalDeliveryKind::Decision {
                    let cleaned = strip_leading_runtime_notes(&input.text);
                    return BotChatCleanViewDecision {
                        hidden: false,
                        reason: None,
                        sanitized_text: (cleaned != input.text).then_some(cleaned),
                        classification: classified,
                    };
                }
                return BotChatCleanViewDecision {
                    hidden: true,
                    reason: Some(BotChatSuppressionReason::InternalDelivery),
                    sanitized_text: None,
                    classification: classified,
                };
            }
            BotChatCleanViewDecision {
                hidden: false,
                reason: None,
                sanitized_text: None,
                classification: classified,
            }
        }
        BotChatItemKind::AssistantMessage => {
            if !input.has_attachments
                && (!input.streaming || input.is_bot_chat)
                && (is_suppressed_assistant_message(&input.text, input.streaming)
                    || (input.is_bot_chat
                        && crate::mobile_ui_contracts::is_no_reply_suppressed(&input.text)))
            {
                return BotChatCleanViewDecision {
                    hidden: true,
                    reason: Some(BotChatSuppressionReason::SilentOrNoReply),
                    sanitized_text: None,
                    classification: None,
                };
            }
            let sanitized = sanitize_assistant_reply(&input.text, input.streaming);
            if !input.streaming && sanitized.trim().is_empty() && !input.has_attachments {
                return BotChatCleanViewDecision {
                    hidden: true,
                    reason: Some(BotChatSuppressionReason::EmptyAfterProtocolSanitize),
                    sanitized_text: None,
                    classification: None,
                };
            }
            let changed = (sanitized != input.text).then_some(sanitized);
            BotChatCleanViewDecision {
                hidden: false,
                reason: None,
                sanitized_text: changed,
                classification: None,
            }
        }
        BotChatItemKind::TurnMemory => {
            if input.is_bot_chat {
                BotChatCleanViewDecision {
                    hidden: true,
                    reason: Some(BotChatSuppressionReason::BotChatRecalledMemoryHidden),
                    sanitized_text: None,
                    classification: None,
                }
            } else {
                BotChatCleanViewDecision {
                    hidden: false,
                    reason: None,
                    sanitized_text: None,
                    classification: None,
                }
            }
        }
        BotChatItemKind::ToolCall => {
            if !input.is_bot_chat {
                return BotChatCleanViewDecision {
                    hidden: false,
                    reason: None,
                    sanitized_text: None,
                    classification: None,
                };
            }
            let is_mem = input.tool_name.as_deref().is_some_and(is_memory_tool_name)
                || is_recalled_memory_summary_text(&input.text);
            BotChatCleanViewDecision {
                hidden: true,
                reason: Some(if is_mem {
                    BotChatSuppressionReason::BotChatRecalledMemoryHidden
                } else {
                    BotChatSuppressionReason::BotChatWorkTraceHidden
                }),
                sanitized_text: None,
                classification: None,
            }
        }
        BotChatItemKind::SystemRow => {
            if input.is_bot_chat && is_recalled_memory_summary_text(&input.text) {
                return BotChatCleanViewDecision {
                    hidden: true,
                    reason: Some(BotChatSuppressionReason::BotChatRecalledMemoryHidden),
                    sanitized_text: None,
                    classification: None,
                };
            }
            let turn_input = InternalDeliveryInput {
                text: input.text.clone(),
                message_id: input.message_id.clone(),
                created_by: input
                    .created_by
                    .clone()
                    .or_else(|| Some("system".to_owned())),
                sender_thread_id: input.sender_thread_id.clone(),
                creation_source: input.creation_source.clone(),
                scheduled_task_id: input.scheduled_task_id.clone(),
                has_guest: input.has_guest,
                sender_bot_id: input.sender_bot_id.clone(),
                sender_bot_name: input.sender_bot_name.clone(),
            };
            let classified = classify_internal_delivery(&turn_input);
            if input.is_bot_chat
                && let Some(ref c) = classified
            {
                if c.kind == InternalDeliveryKind::Decision {
                    let cleaned = strip_leading_runtime_notes(&input.text);
                    return BotChatCleanViewDecision {
                        hidden: false,
                        reason: None,
                        sanitized_text: (cleaned != input.text).then_some(cleaned),
                        classification: classified,
                    };
                }
                return BotChatCleanViewDecision {
                    hidden: true,
                    reason: Some(BotChatSuppressionReason::InternalDelivery),
                    sanitized_text: None,
                    classification: classified,
                };
            }
            BotChatCleanViewDecision {
                hidden: false,
                reason: None,
                sanitized_text: None,
                classification: classified,
            }
        }
    }
}
