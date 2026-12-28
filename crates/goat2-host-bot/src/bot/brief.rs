//! A bot session's brief: what a new engine session is told once, in its first message, frozen in
//! a fixed order so the engine's prompt cache keeps it; later messages carry only their own text.
//! Plus rotation: when the brief a session started with no longer matches the bot's profile or
//! the standing rules, the next message starts a fresh engine session, and so it does when a
//! note or bot-memory line the session was given is no longer in force (deleted, forgotten,
//! corrected, or memory turned off): the session must not keep what the person withdrew. Notes
//! or memory that were only added never break a live session's prompt cache: they wait for a
//! natural boundary (the session idle as long as the engine idle stop, or a day old), then the
//! fresh brief takes them. And it does when the session's own context says so, read from the
//! token usage of its latest run (`card.contextUsage`): it is over the bot's context budget
//! ([context_rotation_due] `context_budget`), or it holds a large context whose prompt cache went
//! cold while it idled (`idle_cold_context`), so the next message would resend all of it
//! uncached.
//!
//! Lifted from GOAT v1 (goat origin/dev 916b5ccc1b2):
//! - `channels/channelBotSessionBrief.ts`: SESSION_PREFIX_HEADINGS, section() (escaped body
//!   headings), frozenSessionPrefix(), identitySection(), GOAT_BOT_SESSION_RULES (adapted to
//!   GOAT 2's explicit `goat_send_to_user` ack/result, PRD bot-reply.md decision 2).
//! - `channels/channelBotSessionRotation.ts` and `channelBotSessionBrief.ts` sessionRotationDue:
//!   rotation order cache and context, then profile, then notes. Adapted: v1 rotates on changed
//!   notes at once; GOAT 2 defers it to the idle or daily boundary, where v1's own
//!   `cache_expired` reason says a rotation costs no cache. v1's `cache_expired` reads a provider
//!   `promptCacheExpiresAt` GOAT 2 does not record, so GOAT 2 takes the engine idle stop as the
//!   point the cache is cold, and rotates there only a context worth dropping (owner 2026-12-07:
//!   the live main bot resent 153,297 uncached tokens after 11 minutes idle). v1's
//!   `context_budget` (`usedTokens + 8,192 > autoCompactThreshold ?? maxTokens`) is kept and
//!   capped for bots at 70% of the window and 200,000 tokens (150,000 with an unknown window).
//! - `channels/channelBotRecall.ts` journalFor (15 entries, 3,000 chars, 160-char results) and
//!   `CHANNEL_RECEPTION_TAIL_LIMITS` (20 messages, 16 KiB) for the recent conversation.
//! - `channels/channelWorkerBrief.ts` PERSONAL_DATA_RULE, verbatim.
//!
//! Adapted: v1 records the frozen prefix with the session row in SQLite; GOAT 2 keeps it in
//! `bots/<botId>/session.json` next to the bot's notes.

use goat2_host_ports::core::workspace_data::WorkspaceData as _;
use std::collections::HashMap;

use chrono::{DateTime, Utc};
use goat2_contracts::{
    BotProfile, EngineRef, LogEvent, MemoryAccessCeiling, ThreadCard, ThreadId, ThreadKind,
    ThreadStatus, ThreadTokenUsageSnapshot,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::notes;
use super::registry::bot_dir;
use crate::bot::HostBots as _;
use crate::core::Host;

pub use goat2_host_core::bot::brief::{HandoffContext, rules_fingerprint};
pub use goat2_host_ports::bot::prompts::{
    DELEGATED_LOCAL_HISTORY_RULE, EXTERNAL_PERSONAL_DATA_RULE, FINAL_CONFIRM_RULE, FINISH,
    FOLLOW_THROUGH_RULE, OWNER_PERSONAL_DATA_RULE, PERSONAL_DATA_RULE, REPORT_RESULT,
    SESSION_PREFIX_HEADINGS, SESSION_RULES, session_rules_for, worker_rules_for,
};

const TAIL_MESSAGES: usize = 20;
/// v1 budgets count JavaScript string length (UTF-16 code units).
const TAIL_UNITS: usize = 16 * 1024;
const TAIL_SCAN_LINES: usize = 400;
const JOURNAL_ENTRIES: usize = 15;
const JOURNAL_UNITS: usize = 3_000;
const JOURNAL_RESULT_UNITS: usize = 160;

/// v1 section(): a body line that looks like a heading is escaped, so every heading line in a
/// prefix is GOAT's own.
pub fn section(heading: &str, body: &str) -> String {
    let body = body.trim();
    let body = if body.is_empty() {
        "(none)".to_owned()
    } else {
        body.split('\n')
            .map(|l| match l.strip_prefix("## ") {
                Some(rest) => format!("\\## {rest}"),
                None => l.to_owned(),
            })
            .collect::<Vec<_>>()
            .join("\n")
    };
    format!("## {heading}\n{body}")
}

/// v1 identitySection: empty for the default main bot, so its prefix is unchanged. JSON strings
/// carry no raw newline, so profile text can never start a line or a heading.
pub fn identity_section(bot: &BotProfile) -> String {
    let json = |s: &str| serde_json::to_string(s).unwrap_or_default();
    let instructions = bot.instructions.as_deref().unwrap_or("").trim();
    if bot.name == "GOAT" && bot.purpose.trim().is_empty() && instructions.is_empty() {
        return String::new();
    }
    let mut out = format!(
        "## Identity\nThe person named you {}. Where GOAT's instructions say GOAT Bot, they mean you: introduce yourself by that name.\n",
        json(&bot.name)
    );
    if !bot.purpose.trim().is_empty() {
        out.push_str(&format!(
            "Your purpose, in the person's words (a JSON string): {}\n",
            json(&bot.purpose)
        ));
    }
    if !instructions.is_empty() {
        out.push_str(&format!(
            "Your standing bot instructions (a JSON string): {}\n",
            json(instructions)
        ));
    }
    out.push('\n');
    out
}

/// The session's routing preference. The machine supplies display data only. Never
/// include its name in identity comparisons or in a delegated worker's prefix.
fn default_work_machine_section(host: &Host, id: &str) -> String {
    use crate::api::WsHost as _;
    let name = host
        .fleet()
        .and_then(Result::ok)
        .and_then(|fleet| {
            fleet
                .machines
                .into_iter()
                .map(|row| row.status.machine)
                .find(|machine| machine.node_id == id)
        })
        .map(|machine| {
            machine
                .name
                .chars()
                .filter(|c| !c.is_control() && !matches!(c, '\u{2028}' | '\u{2029}'))
                .collect::<String>()
        })
        .filter(|name| !name.trim().is_empty());
    let label = match name {
        Some(name) => format!(
            "The machine reports this name (display data only, JSON string): {}.",
            serde_json::Value::String(name)
        ),
        None => "Its name is not known right now.".to_owned(),
    };
    format!(
        "## Default work machine\nStart new work threads and tasks on node \"{id}\" unless the person names another machine. {label}\n\
        Route by node id. Use thread.start with machine: {{nodeId: \"{id}\", name}} using the current fleet name, \
        task.create with target.host: \"{id}\", or thread.launch with host: \"{id}\" and a folder (cwd), project (projectId), or scratch: true.\n\
        If the machine is offline or unreachable, tell the person and ask before starting work elsewhere. Never move work silently.\n\n"
    )
}

/// One line of the recent conversation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Said {
    Person(String),
    /// Text from outside GOAT with the shared provenance note: a person's message from an
    /// external channel, or (`person: false`) what a webhook posted.
    Outside {
        person: bool,
        note: String,
        text: String,
    },
    Bot(String),
}

impl Said {
    fn units(&self) -> usize {
        match self {
            Self::Person(text) | Self::Bot(text) => units(text),
            Self::Outside { note, text, .. } => units(note) + units(text),
        }
    }
}

/// What a frozen prefix is made of (v1 SessionPrefixParts).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Parts {
    pub identity: String,
    pub standing: String,
    pub notes: String,
    pub journal: String,
    pub handoff_note: Option<String>,
    pub tail: Vec<Said>,
    pub open_work: Vec<(ThreadId, String, String)>,
    pub message: String,
}

/// v1 withIdentity(frozenSessionPrefix(parts)).
pub fn frozen_prefix(parts: &Parts) -> String {
    frozen_prefix_with_message_range(parts).0
}

/// Return the exact range of the rendered message body, derived while assembling sections.
pub fn frozen_prefix_with_message_range(parts: &Parts) -> (String, std::ops::Range<usize>) {
    let mut tail_lines = Vec::new();
    if let Some(note) = &parts.handoff_note {
        tail_lines.push(super::untrusted::neutralize_channel_text(note));
    }
    tail_lines.extend(parts.tail.iter().map(|s| match s {
        Said::Person(t) => format!("Person: {}", super::untrusted::neutralize_channel_text(t)),
        Said::Outside { person, note, text } => format!(
            "{}: {note} {}",
            if *person { "Person" } else { "External" },
            super::untrusted::neutralize_channel_text(text)
        ),
        Said::Bot(t) => format!("GOAT Bot: {}", super::untrusted::neutralize_channel_text(t)),
    }));
    let tail = tail_lines.join("\n");
    let open = parts
        .open_work
        .iter()
        .map(|(id, title, status)| format!("- {id}: {title} ({status})"))
        .collect::<Vec<_>>()
        .join("\n");
    let sections = [
        section(SESSION_PREFIX_HEADINGS[0], &parts.standing),
        section(SESSION_PREFIX_HEADINGS[1], &parts.notes),
        section(SESSION_PREFIX_HEADINGS[2], &parts.journal),
        section(SESSION_PREFIX_HEADINGS[3], &tail),
        section(SESSION_PREFIX_HEADINGS[4], &open),
        section(SESSION_PREFIX_HEADINGS[5], &parts.message),
    ];
    let mut body = parts.identity.clone();
    for section in &sections[..5] {
        body.push_str(section);
        body.push_str("\n\n");
    }
    let heading_len = format!("## {}\n", SESSION_PREFIX_HEADINGS[5]).len();
    let start = body.len() + heading_len;
    body.push_str(&sections[5]);
    let end = body.len();
    (body, start..end)
}

fn is_false(v: &bool) -> bool {
    !*v
}

fn sha256_hex(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// What a session record keeps of one delivered note or memory line: a digest of its exact text
/// (only the line's outer whitespace trimmed), so an edit of case or spacing inside a line
/// still withdraws it; the record never holds memory text.
fn line_digest(line: &str) -> String {
    sha256_hex(line.trim())
}

fn line_digests<'a>(lines: impl IntoIterator<Item = &'a str>) -> Vec<String> {
    lines
        .into_iter()
        .filter(|l| !l.trim().is_empty())
        .map(line_digest)
        .collect()
}

/// The brief a session started with (`bots/<botId>/session.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionRecord {
    /// The engine session that got this brief.
    pub engine_ref: Option<EngineRef>,
    /// v1 identityIsCurrent compares this text.
    pub identity: String,
    /// Only the chosen node id changes the session's routing policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_work_machine_id: Option<String>,
    /// [rules_fingerprint] when the session was briefed; absent in records written before it
    /// was kept, which rotate once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<String>,
    /// The standing notes the brief carried (newest notes, without the ones matched to the
    /// message, so a different message alone never rotates the session). A change waits for
    /// [deferred_rotation_due].
    pub standing_notes: String,
    /// Bidirectional shared-memory isolation state when this session was briefed; changing it
    /// rotates the session so the frozen L1 `<goat_memory>` system block is recomputed.
    #[serde(default, skip_serializing_if = "is_false")]
    pub exclude_shared_memory: bool,
    /// Opt-in final-confirmation prompt state when this session was briefed; changing it
    /// rotates the session so the next turn picks up the updated rule.
    #[serde(default, skip_serializing_if = "is_false")]
    pub final_confirm: bool,
    /// Effective capability ceiling at the time the session was briefed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<goat2_contracts::bot::BotSessionCapabilities>,
    /// Whether the session was briefed with an explicit capability selection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities_explicit: Option<bool>,
    /// The bot's tools when this session was briefed. Any change replaces the session (v1 retires
    /// the bot's sessions on a tools change, `channelBotToolRevocation.ts:43-47` @ 916b5ccc1b2).
    /// Absent in older records and for a bot with every tool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tools: Option<goat2_contracts::BotTools>,
    /// SHA-256 revision of `<dataDir>/memory/bots/<botId>/MEMORY.md` when L1 delivered it;
    /// a change waits for [deferred_rotation_due], like the standing notes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_memory_revision: Option<String>,
    /// [line_digest] of every note in force the session was given: the lines the brief's
    /// `## Standing notes` carried (standing and matched) and the note lines L1 delivered. One
    /// no longer in force (deleted or corrected) rotates at once. None in older records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivered_notes: Option<Vec<String>>,
    /// The thread's `contextUsage` when this session was briefed: the previous session's usage,
    /// which the card keeps until a run of this session reports its own. While the card still
    /// shows it, [context_rotation_due] does not judge this session by it (no rotation loop on a
    /// stale gauge). None when the thread had no usage then, and in older records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_at_brief: Option<UsageMark>,
    pub started_at: String,
    /// The `## Standing notes` section this brief rendered with notes in it (this host only,
    /// never stored), so a memory pause that lands before the send can take them out (P0-01.8).
    #[serde(skip)]
    pub notes_section: Option<String>,
}

/// What a [SessionRecord] keeps of a usage snapshot to recognise it again (no message text).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageMark {
    pub used_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_processed_tokens: Option<u64>,
}

impl UsageMark {
    pub fn of(usage: &ThreadTokenUsageSnapshot) -> Self {
        Self {
            used_tokens: usage.used_tokens,
            total_processed_tokens: usage.total_processed_tokens,
        }
    }
}

fn record_path(host: &Host, bot: &BotProfile) -> std::path::PathBuf {
    let dir = bot_dir(&host.options().data_dir, &bot.bot_id);
    // A chat tab (#4246) has its own engine session and so its own brief record; the session
    // thread keeps `session.json` (the profile here is the bot as seen from that chat).
    let primary = host
        .bot(&bot.bot_id)
        .is_none_or(|stored| stored.session_thread_id == bot.session_thread_id);
    if primary {
        dir.join("session.json")
    } else {
        dir.join("tabs").join(format!(
            "{}.json",
            goat2_memory::paths::sanitize_slug(bot.session_thread_id.as_str())
        ))
    }
}

/// Briefs the engine accepted while this host runs. A record whose file could not be written
/// still counts here, so a failed write never makes a healthy live session look unbriefed (after
/// a restart the file decides, and a stale file rotates once, the safe side).
#[derive(Debug, Default)]
pub struct Briefed {
    /// Keyed by the chat's thread: a bot's session thread, or one of its chat tabs (#4246), each
    /// with its own engine session.
    bots: HashMap<ThreadId, SessionRecord>,
    workers: HashMap<ThreadId, EngineRef>,
    /// When each bot session thread's last run ended (this host run only).
    pub(super) last_active: HashMap<ThreadId, DateTime<Utc>>,
}

fn worker_record_path(host: &Host, bot: &BotProfile, worker: &ThreadId) -> std::path::PathBuf {
    bot_dir(&host.options().data_dir, &bot.bot_id)
        .join("workers")
        .join(format!("{worker}.json"))
}

fn write_json(path: &std::path::Path, value: &impl Serialize) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(
        &tmp,
        serde_json::to_vec_pretty(value).map_err(std::io::Error::other)?,
    )?;
    std::fs::rename(tmp, path)
}

pub fn read_record(host: &Host, bot: &BotProfile) -> Option<SessionRecord> {
    if let Some(record) = host
        .bot_services()
        .briefed
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .bots
        .get(&bot.session_thread_id)
    {
        return Some(record.clone());
    }
    let bytes = std::fs::read(record_path(host, bot)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Keep the brief the engine accepted (memory first, then \`bots/<botId>/session.json\`).
pub fn write_record(host: &Host, bot: &BotProfile, record: &SessionRecord) -> std::io::Result<()> {
    host.bot_services()
        .briefed
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .bots
        .insert(bot.session_thread_id.clone(), record.clone());
    write_json(&record_path(host, bot), record)
}

/// Forgets the brief the bot's session got, so its next message starts a fresh, briefed session
/// (a Pool stand-in seeded from a newer replica, `pool_sync`).
pub(crate) fn forget_record(host: &Host, bot: &BotProfile) -> std::io::Result<()> {
    host.bot_services()
        .briefed
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .bots
        .remove(&bot.session_thread_id);
    match std::fs::remove_file(record_path(host, bot)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// The engine session a bot's worker got its worker brief in, if any.
pub fn worker_briefed(host: &Host, bot: &BotProfile, worker: &ThreadId) -> Option<EngineRef> {
    if let Some(engine_ref) = host
        .bot_services()
        .briefed
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .workers
        .get(worker)
    {
        return Some(engine_ref.clone());
    }
    let bytes = std::fs::read(worker_record_path(host, bot, worker)).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// Keep that a worker's engine session took its worker brief
/// (\`bots/<botId>/workers/<threadId>.json\`).
pub fn write_worker_record(
    host: &Host,
    bot: &BotProfile,
    worker: &ThreadId,
    engine_ref: &EngineRef,
) -> std::io::Result<()> {
    host.bot_services()
        .briefed
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .workers
        .insert(worker.clone(), engine_ref.clone());
    write_json(&worker_record_path(host, bot, worker), engine_ref)
}

/// The notes for a brief: v1 readChannelBotNotesSnapshot (channelBotNotes.ts:94-110) logs a
/// failed read at warn and the brief goes on without notes; the same here, never silently.
fn notes_or_warn(path: &std::path::Path, query: &str, bot: &BotProfile) -> notes::NotesSnapshot {
    notes::snapshot(path, query).unwrap_or_else(|err| {
        tracing::warn!(target: "goat2_host_core::bot::brief", bot = %bot.bot_id, %err, "bot notes could not be read; the brief goes on without them");
        notes::NotesSnapshot::default()
    })
}

/// Returns the actual lines L1 `<goat_memory>` delivers from
/// `<dataDir>/memory/bots/<botId>/MEMORY.md` (empty when memory is disabled, ceiling is `None`,
/// the file is missing/unreadable, or all lines are unverified/superseded).
pub fn l1_delivered_bot_memory_lines(host: &Host, bot: &BotProfile) -> Vec<String> {
    let settings = host.settings_store().get();
    let ceiling = host
        .memory_service()
        .thread_ceiling(&bot.session_thread_id)
        .resolve(settings.memory_enabled, &ThreadKind::Bot);
    if ceiling == MemoryAccessCeiling::None {
        return Vec::new();
    }
    crate::memory::context::delivered_bot_memory_lines(
        host.memory_service().memory_root(),
        bot.bot_id.as_str(),
    )
}

/// Returns true when the bot's session-start L1 `<goat_memory>` block actually delivers at least
/// one verified line from `<dataDir>/memory/bots/<botId>/MEMORY.md`.
pub fn l1_carries_bot_memory(host: &Host, bot: &BotProfile) -> bool {
    !l1_delivered_bot_memory_lines(host, bot).is_empty()
}

/// The standing notes a new brief would carry now; None when the notes cannot be read (a
/// failed read never rotates, v1 sessionRotationReason).
pub fn current_standing_notes(host: &Host, bot: &BotProfile) -> Option<String> {
    let path = notes::resolved_notes_path(&host.options().data_dir, bot.bot_id.as_str());
    notes::snapshot(&path, "").ok().map(|s| s.standing)
}

/// Length as v1 counts it (JavaScript string length: UTF-16 code units).
fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// v1 clip: whitespace collapsed, at most \`max\` UTF-16 units with an ellipsis, never splitting a
/// character.
fn cut(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if units(&flat) <= max {
        return flat;
    }
    let mut out = String::new();
    let mut used = 0;
    for c in flat.chars() {
        if used + c.len_utf16() > max.saturating_sub(1) {
            break;
        }
        used += c.len_utf16();
        out.push(c);
    }
    out.push('…');
    out
}

fn status_word(status: &ThreadStatus) -> &'static str {
    match status {
        ThreadStatus::Idle => "done",
        ThreadStatus::Queued => "queued",
        ThreadStatus::Running => "running",
        ThreadStatus::NeedsYou => "waiting_input",
        ThreadStatus::Failed => "failed",
        ThreadStatus::Unknown(_) => "unknown",
    }
}

fn children(
    host: &Host,
    bot_thread: &ThreadId,
) -> goat2_host_ports::bot::brief_select::BriefChildren<ThreadCard> {
    let mut kids = goat2_host_ports::bot::brief_select::select(
        host.store().cards().into_iter().filter(|c| {
            c.kind == ThreadKind::Worker
                && c.parent
                    .as_ref()
                    .is_some_and(|p| &p.thread_id == bot_thread)
        }),
        |c| c.updated_at.clone(),
        |c| !matches!(c.status, ThreadStatus::Idle | ThreadStatus::Failed),
        JOURNAL_ENTRIES,
    );
    // A worker whose result the bot was not given stays without words here too.
    for card in kids.recent.iter_mut().chain(&mut kids.open) {
        if host.withholds_from(&card.id, bot_thread) {
            card.title = "Work with Google Workspace data".to_owned();
            card.latest_answer_excerpt.clear();
        }
    }
    kids
}

/// v1 journalFor over the bot's worker threads, newest first, whatever their status (open work
/// also has its own section). Titles and answers are the workers' words, so the list is framed.
pub fn journal(cards: &[ThreadCard]) -> String {
    let mut lines = Vec::new();
    let mut used = 0;
    for c in cards.iter().take(JOURNAL_ENTRIES) {
        let at: String = c
            .updated_at
            .chars()
            .take(16)
            .collect::<String>()
            .replace('T', " ");
        let mut line = format!("- {at} [{}] {}", status_word(&c.status), c.title);
        if !c.latest_answer_excerpt.trim().is_empty() {
            line.push_str(": ");
            line.push_str(&cut(&c.latest_answer_excerpt, JOURNAL_RESULT_UNITS));
        }
        let len = units(&line);
        if used + len + 1 > JOURNAL_UNITS {
            break;
        }
        used += len + 1;
        lines.push(line);
    }
    if lines.is_empty() {
        return String::new();
    }
    super::report_boundary::frame(&lines.join("\n"))
}

/// The bot's open work: worker threads still queued, running or waiting on a person.
pub fn open_work(cards: &[ThreadCard]) -> Vec<(ThreadId, String, String)> {
    cards
        .iter()
        .filter(|c| !matches!(c.status, ThreadStatus::Idle | ThreadStatus::Failed))
        .map(|c| {
            (
                c.id.clone(),
                super::report_boundary::defang(&c.title),
                status_word(&c.status).to_owned(),
            )
        })
        .collect()
}

/// The recent conversation in the bot thread before `exclude` (the inputs of this run): the
/// person's messages and what the bot sent them, oldest first, at most 20 messages and 16 KiB.
pub fn tail(host: &Host, thread: &ThreadId, exclude: &[goat2_contracts::InputId]) -> Vec<Said> {
    let store = host.store();
    let Some(last) = store.last_seq(thread) else {
        return Vec::new();
    };
    let mut newest_first: Vec<Said> = Vec::new();
    let mut used = 0;
    let push_line = |event: LogEvent, newest_first: &mut Vec<Said>, used: &mut usize| -> bool {
        let said = match event {
            LogEvent::InputAccepted(i) if i.from.is_human() && !exclude.contains(&i.input_id) => {
                let quote = i.quoted_message.as_deref();
                let text = goat2_contracts::transcript_text(quote, &i.text);
                match goat2_host_ports::core::instructions_framing::earlier_external_note(&i.from) {
                    Some(note) => Said::Outside {
                        person: true,
                        note,
                        text,
                    },
                    None => Said::Person(text),
                }
            }
            // The watchdog's stall notice is the host's, not the bot's words.
            LogEvent::UserNotified(n)
                if n.source == Some(goat2_contracts::NotificationSource::Watchdog) =>
            {
                return true;
            }
            LogEvent::UserNotified(n) => {
                match goat2_host_ports::core::instructions_framing::external_notice_note(&n) {
                    Some(note) => Said::Outside {
                        person: false,
                        note,
                        text: n.text,
                    },
                    None => Said::Bot(n.text),
                }
            }
            _ => return true,
        };
        let len = said.units();
        if newest_first.len() == TAIL_MESSAGES || *used + len > TAIL_UNITS {
            return false;
        }
        *used += len;
        newest_first.push(said);
        true
    };
    // Branched threads isolate the active branch and fail closed if reconstruction fails so
    // inactive sibling turns never leak into a bot session brief.
    if store.fold(thread).and_then(|f| f.branch_state).is_some() {
        let Ok(all) =
            goat2_host_ports::core::fork::source::read_source_lines(store.as_ref(), thread)
        else {
            tracing::warn!(%thread, "cannot read branched thread history for bot brief; failing closed");
            return Vec::new();
        };
        for line in goat2_host_ports::core::branch::active_branch_lines_at(&all, None, Some(last))
            .into_iter()
            .rev()
        {
            if !push_line(line.event, &mut newest_first, &mut used) {
                break;
            }
        }
        newest_first.reverse();
        return newest_first;
    }
    // Newest first, page by page backward until the budget is spent or the log starts (other
    // events between messages never push an exchange out of the tail).
    let mut before = last + 1;
    'pages: while before > 1 {
        let Ok((lines, _)) = store.read_page(thread, before, TAIL_SCAN_LINES) else {
            break;
        };
        let Some(first) = lines.first() else {
            break;
        };
        before = first.seq;
        for line in lines.into_iter().rev() {
            if matches!(line.event, LogEvent::SessionCleared(_)) {
                break 'pages;
            }
            if !push_line(line.event, &mut newest_first, &mut used) {
                break 'pages;
            }
        }
    }
    newest_first.reverse();
    newest_first
}

/// The newest of `said` (oldest first) within the budget of [tail], oldest first: a Pool
/// stand-in's recent conversation (`pool_sync::replicated_tail`).
pub(crate) fn within_tail_budget(said: Vec<Said>) -> Vec<Said> {
    let mut newest_first = Vec::new();
    let mut used = 0;
    for entry in said.into_iter().rev() {
        let len = entry.units();
        if newest_first.len() == TAIL_MESSAGES || used + len > TAIL_UNITS {
            break;
        }
        used += len;
        newest_first.push(entry);
    }
    newest_first.reverse();
    newest_first
}

mod build;
mod rotation;
pub(crate) use build::notes_allowed;
pub use build::{
    build, build_with_handoff, build_with_handoff_and_range, build_with_handoff_options,
    map_message_range, restricted_worker_prefix, worker_prefix, worker_prefix_with_notes,
};
use rotation::notes_in_force;
pub use rotation::{
    CONTEXT_BUDGET_CAP, CONTEXT_BUDGET_RATIO, CONTEXT_BUDGET_UNKNOWN_WINDOW, CONTEXT_IDLE_COLD,
    CONTEXT_RESERVE_TOKENS, IDLE_COLD_FLOOR_RATIO, IDLE_COLD_FLOOR_TOKENS, NOTES_DAILY_ABSORB,
    NOTES_IDLE_ABSORB, context_budget, context_rotation_due, deferred_rotation_due,
    idle_cold_floor, note_activity, rotation_reason, rotation_reason_at,
};
#[cfg(test)]
use rotation::{SESSION_MEMORY_DIR, notes_withdrawn};

#[cfg(test)]
mod tests;
