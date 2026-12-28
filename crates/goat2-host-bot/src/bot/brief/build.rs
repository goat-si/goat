use super::*;

/// The first message of a new session for `message` (the person's text of the run's first
/// input), and the record to keep once the engine took it.
pub fn build(
    host: &Host,
    bot: &BotProfile,
    message: &str,
    exclude: &[goat2_contracts::InputId],
) -> (String, SessionRecord) {
    build_with_handoff(host, bot, message, message, exclude, None)
}

/// Like [build], separating `query` (the raw user message used for BM25/keyword note recall)
/// from `message` (the rendered user input), and optionally consolidating a concise provider
/// handoff summary + redacted recent conversation inside the single bot brief envelope.
pub fn build_with_handoff(
    host: &Host,
    bot: &BotProfile,
    message: &str,
    query: &str,
    exclude: &[goat2_contracts::InputId],
    handoff: Option<&HandoffContext>,
) -> (String, SessionRecord) {
    let (text, record, _) =
        build_with_handoff_and_range(host, bot, message, query, exclude, handoff);
    (text, record)
}

pub fn build_with_handoff_and_range(
    host: &Host,
    bot: &BotProfile,
    message: &str,
    query: &str,
    exclude: &[goat2_contracts::InputId],
    handoff: Option<&HandoffContext>,
) -> (String, SessionRecord, std::ops::Range<usize>) {
    let l1_lines = l1_delivered_bot_memory_lines(host, bot);
    build_with_handoff_options_and_range(host, bot, message, query, exclude, handoff, &l1_lines)
}

/// Formatter-produced mapping for a message embedded in the final brief section.
pub fn map_message_range(
    message: &str,
    rendered: std::ops::Range<usize>,
    source: std::ops::Range<usize>,
) -> Option<std::ops::Range<usize>> {
    message.get(source.clone())?;
    let trimmed = message.trim();
    let trim_start = message.len() - message.trim_start().len();
    let trim_end = trim_start + trimmed.len();
    if trimmed.is_empty() {
        return Some(rendered.start..rendered.start);
    }
    let source =
        source.start.max(trim_start).min(trim_end)..source.end.max(trim_start).min(trim_end);
    let before = &message[trim_start..source.start];
    let inside = &message[source.clone()];
    let escaped_before = trimmed
        .split_inclusive('\n')
        .scan(0usize, |offset, line| {
            let start = *offset;
            *offset += line.len();
            Some((start, line))
        })
        .filter(|(start, line)| trim_start + *start < source.start && line.starts_with("## "))
        .count();
    let escaped_inside = trimmed
        .split_inclusive('\n')
        .scan(0usize, |offset, line| {
            let start = *offset;
            *offset += line.len();
            Some((start, line))
        })
        .filter(|(start, line)| {
            trim_start + *start >= source.start
                && trim_start + *start < source.end
                && line.starts_with("## ")
        })
        .count();
    let start = rendered.start + before.len() + escaped_before;
    let end = start + inside.len() + escaped_inside;
    (end <= rendered.end).then_some(start..end)
}

/// Builds a bot session brief while deduplicating ONLY the legacy standing-note lines that L1
/// `<goat_memory>` already delivered from `bots/<botId>/MEMORY.md` (`l1_delivered_lines`).
///
/// Any legacy note saved via `goat_bot_notes_change` that is NOT present in `l1_delivered_lines`
/// continues to be delivered in `## Standing notes` so v1 standing notes are never silently lost.
pub fn build_with_handoff_options(
    host: &Host,
    bot: &BotProfile,
    message: &str,
    query: &str,
    exclude: &[goat2_contracts::InputId],
    handoff: Option<&HandoffContext>,
    l1_delivered_lines: &[String],
) -> (String, SessionRecord) {
    let (text, record, _) = build_with_handoff_options_and_range(
        host,
        bot,
        message,
        query,
        exclude,
        handoff,
        l1_delivered_lines,
    );
    (text, record)
}

fn build_with_handoff_options_and_range(
    host: &Host,
    bot: &BotProfile,
    message: &str,
    query: &str,
    exclude: &[goat2_contracts::InputId],
    handoff: Option<&HandoffContext>,
    l1_delivered_lines: &[String],
) -> (String, SessionRecord, std::ops::Range<usize>) {
    let path = notes::resolved_notes_path(&host.options().data_dir, bot.bot_id.as_str());
    let snap = if super::notes_allowed(host, &bot.session_thread_id) {
        notes_or_warn(&path, query, bot)
    } else {
        notes::NotesSnapshot::default()
    };
    let bot_memory_revision =
        notes::v2_bot_memory_revision(host.memory_service().memory_root(), bot.bot_id.as_str());
    let filtered_section = filter_notes_covered_by_l1(&snap.section(), l1_delivered_lines);
    // What the session is given, for [notes_withdrawn]: the notes the brief carries plus the L1
    // lines that are notes in force now (a line already replaced by a correction is not kept,
    // so it can never count as withdrawn later).
    let memory_digests = line_digests(l1_delivered_lines.iter().map(String::as_str));
    let mut delivered_notes = line_digests(filtered_section.lines());
    if let Some(in_force) = notes_in_force(host, bot) {
        delivered_notes.extend(
            memory_digests
                .iter()
                .filter(|d| in_force.contains(*d))
                .cloned(),
        );
    }
    let notes_text = if filtered_section.is_empty() {
        String::new()
    } else {
        format!("{}\n{}", notes::NOTES_REPLACED_RULE, filtered_section)
    };
    let kids = children(host, &bot.session_thread_id);
    // A Pool stand-in continues the main bot's replicated conversation.
    let mut recent = match crate::bot::pool_sync::replicated_tail(host, bot, exclude) {
        Some(said) => within_tail_budget(said),
        None => tail(host, &bot.session_thread_id, exclude),
    };
    if handoff.is_some() {
        let values = host.approval_values();
        for entry in &mut recent {
            match entry {
                Said::Person(t) | Said::Bot(t) | Said::Outside { text: t, .. } => {
                    *t = goat2_host_ports::core::handoff::redact_handoff_text(values, t);
                }
            }
        }
    }
    let handoff_note = handoff.map(|h| {
        let same_target = h.from_provider == h.to_provider && h.from_model == h.to_model;
        match (same_target, h.covered_runs) {
            (true, Some(runs)) => format!(
                "[Fresh session started on {} ({}) after switching providers; prior runs covered: {}..={}.]",
                h.to_provider, h.to_model, runs.from, runs.to
            ),
            (true, None) => format!(
                "[Fresh session started on {} ({}) after switching providers.]",
                h.to_provider, h.to_model
            ),
            (false, Some(runs)) => format!(
                "[Continued from {} ({}) on {} ({}); prior runs covered: {}..={}.]",
                h.from_provider, h.from_model, h.to_provider, h.to_model, runs.from, runs.to
            ),
            (false, None) => format!(
                "[Continued from {} ({}) on {} ({}).]",
                h.from_provider, h.from_model, h.to_provider, h.to_model
            ),
        }
    });
    let notes_section =
        (!notes_text.is_empty()).then(|| section(SESSION_PREFIX_HEADINGS[1], &notes_text));
    let external_boundary =
        crate::bot::capabilities::is_external_boundary(host, &bot.session_thread_id);
    let mut parts = Parts {
        identity: identity_section(bot),
        standing: session_rules_for(external_boundary, bot.final_confirm),
        notes: notes_text,
        journal: journal(&kids.recent),
        handoff_note,
        tail: recent,
        open_work: {
            let mut open = open_work(&kids.open);
            open.extend(crate::bot::board_collab::open_work(host, &bot.bot_id));
            open
        },
        message: message.to_owned(),
    };
    let record = SessionRecord {
        engine_ref: None,
        identity: parts.identity.clone(),
        default_work_machine_id: bot.default_work_machine_id.clone(),
        rules: Some(rules_fingerprint()),
        standing_notes: snap.standing,
        exclude_shared_memory: bot.exclude_shared_memory,
        final_confirm: bot.final_confirm,
        capabilities: Some(crate::bot::capabilities::effective_bot_capabilities(bot)),
        capabilities_explicit: Some(bot.capabilities.is_some()),
        tools: bot.tools.clone(),
        bot_memory_revision,
        delivered_notes: Some(delivered_notes),
        usage_at_brief: host
            .store()
            .card(&bot.session_thread_id)
            .and_then(|c| c.context_usage)
            .map(|u| UsageMark::of(&u)),
        started_at: crate::util::now_rfc3339(),
        notes_section,
    };
    // Add guidance only to the rendered session, after recording the stable identity.
    if let Some(id) = bot
        .default_work_machine_id
        .as_deref()
        .filter(|id| goat2_contracts::execution_machine::is_machine_node_id(id))
    {
        parts
            .identity
            .push_str(&default_work_machine_section(host, id));
    }
    let (text, range) = frozen_prefix_with_message_range(&parts);
    (text, record, range)
}

/// Drops ONLY legacy standing-note lines whose normalized content is already delivered inside L1
/// (`l1_delivered_lines`), preserving any distinct legacy notes written by `goat_bot_notes_change`.
fn filter_notes_covered_by_l1(section: &str, l1_delivered_lines: &[String]) -> String {
    if section.trim().is_empty() || l1_delivered_lines.is_empty() {
        return section.to_owned();
    }
    let normalized_l1: Vec<String> = l1_delivered_lines
        .iter()
        .map(|l| normalize_note_for_dedup(l))
        .filter(|l| !l.is_empty())
        .collect();
    if normalized_l1.is_empty() {
        return section.to_owned();
    }
    let mut kept = Vec::new();
    for raw_line in section.lines() {
        let parsed = notes::parse_lines(raw_line);
        let candidate = parsed
            .first()
            .map(|p| normalize_note_for_dedup(&p.text))
            .unwrap_or_else(|| normalize_note_for_dedup(raw_line));
        let raw_norm = normalize_note_for_dedup(raw_line);
        let already_in_l1 = !candidate.is_empty()
            && normalized_l1.iter().any(|l1| {
                l1 == &candidate
                    || l1 == &raw_norm
                    || l1.contains(&candidate)
                    || candidate.contains(l1.as_str())
            });
        if !already_in_l1 {
            kept.push(raw_line);
        }
    }
    kept.join("\n")
}

fn normalize_note_for_dedup(line: &str) -> String {
    let trimmed = line
        .trim()
        .trim_start_matches("- ")
        .trim_start_matches("* ")
        .trim();
    notes::collapse(trimmed).to_lowercase()
}

/// v1 workerInstruction for a worker thread a bot started (local worker): the task first, then
/// where it came from, the bot's notes in force, and the worker rules.
pub fn worker_prefix(host: &Host, bot: &BotProfile, task: &str, worker: &ThreadId) -> String {
    worker_prefix_with_notes(host, bot, task, worker).0
}

/// [worker_prefix], the notes line it carries (None = no notes), so a memory pause that lands
/// before the send can take it out again (P0-01.8), and where the task sits in the result (the
/// authored span for native skill dispatch).
pub fn worker_prefix_with_notes(
    host: &Host,
    bot: &BotProfile,
    task: &str,
    worker: &ThreadId,
) -> (String, Option<String>, std::ops::Range<usize>) {
    let path = notes::resolved_notes_path(&host.options().data_dir, bot.bot_id.as_str());
    let snap = if super::notes_allowed(host, worker) {
        notes_or_warn(&path, task, bot)
    } else {
        notes::NotesSnapshot::default()
    };
    let external_boundary = crate::bot::capabilities::is_external_boundary(host, worker);
    let (mut prefix, notes_line, range) =
        worker_prefix_from_snapshot(bot, task, worker, &snap, external_boundary);
    if crate::bot::capabilities::local_owner_worker_history_allowed(host, worker) {
        prefix.push('\n');
        prefix.push_str(DELEGATED_LOCAL_HISTORY_RULE);
    }
    (prefix, notes_line, range)
}

/// The worker brief for a thread without personal context: identity and worker rules, never the
/// bot's notes.
pub fn restricted_worker_prefix(
    bot: &BotProfile,
    task: &str,
    worker: &ThreadId,
    external_boundary: bool,
) -> (String, std::ops::Range<usize>) {
    let (prefix, _, range) = worker_prefix_from_snapshot(
        bot,
        task,
        worker,
        &notes::NotesSnapshot::default(),
        external_boundary,
    );
    (prefix, range)
}

fn worker_prefix_from_snapshot(
    bot: &BotProfile,
    task: &str,
    worker: &ThreadId,
    snap: &notes::NotesSnapshot,
    external_boundary: bool,
) -> (String, Option<String>, std::ops::Range<usize>) {
    let notes_rule = if snap.section().is_empty() {
        String::new()
    } else {
        format!(
            "Standing notes from the person; follow them. {}\nNotes in force:\n{}",
            notes::NOTES_REPLACED_RULE,
            snap.section()
        )
    };
    let mut lines = vec![
        task.to_owned(),
        String::new(),
        "---".to_owned(),
        format!(
            "This work came in through GOAT from {} as worker thread {worker}.",
            bot.name
        ),
    ];
    let notes_line = (!notes_rule.is_empty()).then(|| format!("\n{notes_rule}"));
    if !notes_rule.is_empty() {
        lines.push(notes_rule);
    }
    lines.extend(
        worker_rules_for(external_boundary, bot.final_confirm)
            .into_iter()
            .map(str::to_owned),
    );
    let identity = identity_section(bot);
    let range = identity.len()..identity.len() + task.len();
    (
        format!("{}{}", identity, lines.join("\n")),
        notes_line,
        range,
    )
}

/// P0-01.8 (GOAT 1 channelBotNotes.ts:164 reads notes only when the memory ceiling is not
/// none): a bot's notes go to a session only while memory can be read there: memory is on
/// (the host setting and the memory service) and the thread's effective ceiling is not None.
pub(crate) fn notes_allowed(host: &Host, thread: &ThreadId) -> bool {
    let Some(card) = host.store().card(thread) else {
        return false;
    };
    let enabled = host.settings_store().get().memory_enabled && host.memory_service().is_enabled();
    host.memory_service()
        .thread_ceiling(thread)
        .resolve(enabled, &card.kind)
        != MemoryAccessCeiling::None
}
