//! Slack's agent surface state, moved out of goat2-host-core (`channels::slack_runtime::agent`,
//! host-core Wave C): what a conversation's bot shows in Slack, streams and request cards in
//! flight, the auth-notice cooldown, and the stream coverage plan the outbox scan uses. The host
//! makes the Slack calls; this module holds the state and the pure decisions.
//!
//! Lifted from GOAT v1 (goat origin/dev 916b5ccc1b2, `apps/server/src/channels/slack/`):
//! - `slackMessageFormatting.ts:114-184` slackChoiceBlocks ([cards]).
//! - `SlackChannelAdapter.ts:295-300,410-411`: a bound bot's reply carries its name as `username`
//!   with the GOAT icon, or `<name>: ` before the text without `chat:write.customize`.

pub mod cards;
pub mod live;
pub mod ops;

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use goat2_contracts::UserInputQuestion;
use goat2_contracts::leaf_directives::strip_leaf_directives;
use goat2_host_kit::inline_marks::{strip_inline_marks, strip_inline_marks_streaming};
use goat2_host_kit::push::silence::is_no_reply_placeholder;
use serde_json::Value;

use crate::slack::conversations::{
    SlackCardClaim, SlackConversationStore, SlackPostedCard, SlackStreamedText,
};
use crate::slack_native::format::continued;

/// How long streamed text gathers before one append (Slack's chat.appendStream is Tier 4).
pub const COALESCE: Duration = Duration::from_millis(400);
/// A watcher with nothing to stream ends after this once the bot is idle; the next run starts one.
pub const WATCH_IDLE: Duration = Duration::from_secs(120);
/// How long a finished stream waits for the line of its run that repeats it.
pub const STREAMED_KEEP_MS: u64 = 24 * 60 * 60 * 1000;
/// v1 SlackChannelAdapter.ts:295 SLACK_GOAT_ICON (verbatim).
pub const GOAT_ICON: &str = "https://raw.githubusercontent.com/goat-si/goat/3afb4afcc06deb0e7702ac843187f6e6cafec975/apps/web/public/icon-192x192.png";
/// Button action ids of a request card. Option buttons are numbered (`goat_request_option_1`,
/// ...) because Slack wants the action ids of one block to be unique.
pub const ACTION_OPTION: &str = "goat_request_option";
pub const ACTION_APPROVE: &str = "goat_request_approve";
pub const ACTION_APPROVE_SESSION: &str = "goat_request_approve_session";
pub const ACTION_DENY: &str = "goat_request_deny";
/// v1 slackMessageFormatting.ts:115-118.
pub const BUTTON_TEXT_LIMIT: usize = 75;
pub const SECTION_TEXT_LIMIT: usize = 3000;
pub const BUTTON_VALUE_LIMIT: usize = 2000;
/// Slack's limit of elements in one actions block.
pub const MAX_BUTTONS: usize = 25;
/// Per-`(connection_id, user_id)` cooldown before enqueuing another unlinked/link-rejected notice.
pub const AUTH_NOTICE_COOLDOWN: Duration = Duration::from_secs(60);
/// Hard cap on tracked cooldown entries so unlinked-user floods cannot exhaust memory.
pub const AUTH_NOTICE_COOLDOWN_MAX_ENTRIES: usize = 4_096;
/// Starter prompts for the agent's Messages tab and a new Assistant thread.
pub const SUGGESTED_PROMPTS: [(&str, &str); 4] = [
    ("What can you do?", "What can you help me with?"),
    (
        "What's in progress?",
        "Summarize what my GOAT threads are working on right now.",
    ),
    (
        "Review a pull request",
        "Review my latest pull request and tell me what needs attention.",
    ),
    (
        "Plan my day",
        "Help me plan the most important work for today.",
    ),
];

/// Where the bot's live status and stream go: the latest Slack message a conversation's bot works
/// on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub connection_id: String,
    pub team_id: String,
    pub channel_id: String,
    pub user_id: String,
    pub message_ts: String,
    /// The Slack thread the message was in, if any.
    pub inbound_thread_ts: Option<String>,
    pub is_dm: bool,
    /// The conversation's reply thread (the root in a channel; none in a DM).
    pub conversation_thread_ts: Option<String>,
}

impl Target {
    /// A channel alone, for calls about a message in it.
    pub(crate) fn channel(connection_id: &str, channel_id: &str) -> Self {
        Self {
            connection_id: connection_id.to_owned(),
            team_id: String::new(),
            channel_id: channel_id.to_owned(),
            user_id: String::new(),
            message_ts: String::new(),
            inbound_thread_ts: None,
            is_dm: false,
            conversation_thread_ts: None,
        }
    }

    /// The thread a status, stream or card goes to: the conversation's root in a channel, the
    /// message's own thread in a DM (an agent or Assistant thread). None = a plain DM message,
    /// which Slack cannot stream into.
    pub fn thread_ts(&self) -> Option<&str> {
        if self.is_dm {
            self.inbound_thread_ts.as_deref()
        } else {
            self.conversation_thread_ts.as_deref()
        }
    }
}

/// What the bot's status shows in Slack now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Shown {
    #[default]
    Idle,
    Agent {
        channel_id: String,
        thread_ts: Option<String>,
    },
    Assistant {
        channel_id: String,
        thread_ts: String,
    },
    Eyes {
        channel_id: String,
        ts: String,
    },
}

#[derive(Default)]
pub struct ThreadState {
    pub target: Option<Target>,
    /// A bound bot's name (none for the main bot): the replies' `username`.
    pub bot_name: Option<String>,
    /// Whom the progress of a run nobody asked for in Slack is written for.
    pub(crate) reader: Option<live::Reader>,
    /// A Slack stream of this conversation is open or being stopped: the outbox scan waits.
    pub stream_active: bool,
    pub watching: bool,
}

/// A request card this host posted (until it is settled).
#[derive(Debug, Clone)]
pub struct Card {
    pub channel_id: String,
    pub ts: String,
    pub text: String,
    /// A question card's question (its buttons are this question's options).
    pub question: Option<UserInputQuestion>,
}

impl From<SlackPostedCard> for Card {
    fn from(card: SlackPostedCard) -> Self {
        Self {
            channel_id: card.channel_id,
            ts: card.ts,
            text: card.text,
            question: card.question,
        }
    }
}

impl From<&Card> for SlackPostedCard {
    fn from(card: &Card) -> Self {
        Self {
            channel_id: card.channel_id.clone(),
            ts: card.ts.clone(),
            text: card.text.clone(),
            question: card.question.clone(),
        }
    }
}

#[derive(Default)]
pub struct AgentInner {
    pub threads: HashMap<String, ThreadState>,
    /// Connections whose workspace cannot stream (not_allowed, missing_scope, ...).
    pub no_stream: HashSet<String>,
    /// Connections without chat:write.customize: a bound bot's name goes before the text.
    pub no_customize: HashSet<String>,
    pub cards: HashMap<String, Card>,
    /// Requests a card was posted (or is being posted) for, with their thread. A post that surely
    /// did not reach Slack leaves the map, so the next scan's reconcile posts it again; a scan
    /// drops the requests it read as closed.
    pub carded: HashMap<String, String>,
    /// Requests a click is resolving now: a second click meanwhile does nothing.
    pub resolving: HashSet<String>,
    /// Posts of a request's card that surely never left (with its thread), for the backoff.
    pub card_attempts: HashMap<String, (String, u32)>,
    /// Bounded per-`(connection_id, user_id)` cooldown timestamps for `AccountNotLinked` /
    /// `LinkCodeRejected` notices so unlinked users cannot flood `slack_outbox`.
    pub auth_notice_cooldown: HashMap<(String, String), Instant>,
}

/// The agent-surface state of one host's Slack runtime. In memory: a restart starts clean, the
/// durable outbox still has every reply, and the durable card records ([SlackConversationStore]
/// `slack_cards`) every request card claimed.
#[derive(Default)]
pub struct AgentState {
    inner: Mutex<AgentInner>,
}

impl AgentState {
    /// Returns `true` when an auth/link notice may be enqueued for `(connection_id, user_id)` and
    /// records the cooldown timestamp; returns `false` when still within cooldown or when the
    /// bounded table is saturated by active cooldowns (fail-closed against OOM/flooding).
    pub fn allow_auth_notice(&self, connection_id: &str, user_id: &str) -> bool {
        self.allow_auth_notice_at(
            connection_id,
            user_id,
            Instant::now(),
            AUTH_NOTICE_COOLDOWN,
            AUTH_NOTICE_COOLDOWN_MAX_ENTRIES,
        )
    }

    pub fn allow_auth_notice_at(
        &self,
        connection_id: &str,
        user_id: &str,
        now: Instant,
        cooldown: Duration,
        max_entries: usize,
    ) -> bool {
        let mut inner = self.lock();
        let key = (connection_id.to_owned(), user_id.to_owned());
        if let Some(last) = inner.auth_notice_cooldown.get(&key)
            && now.saturating_duration_since(*last) < cooldown
        {
            return false;
        }
        if !inner.auth_notice_cooldown.contains_key(&key)
            && inner.auth_notice_cooldown.len() >= max_entries
        {
            inner
                .auth_notice_cooldown
                .retain(|_, ts| now.saturating_duration_since(*ts) < cooldown);
            if inner.auth_notice_cooldown.len() >= max_entries {
                return false;
            }
        }
        inner.auth_notice_cooldown.insert(key, now);
        true
    }

    pub fn clear_auth_notice_cooldown(&self, connection_id: &str, user_id: &str) {
        let mut inner = self.lock();
        inner
            .auth_notice_cooldown
            .remove(&(connection_id.to_owned(), user_id.to_owned()));
    }
}

/// A reply line of a conversation thread, as the outbox scan sees it.
#[derive(Debug, Clone)]
pub struct ReplyLine {
    pub text: String,
    /// A run's result (`NotifyKind::Result`): may be the streamed answer without its repeated ack.
    pub is_result: bool,
    /// The run that wrote it: only a stream of the same run can have shown it.
    pub run_id: Option<String>,
}

/// True when the streamed text already showed this notified line. guards::final_text drops an ack
/// the final answer repeats, so a result may be the streamed text's tail after a whitespace.
pub fn already_shown(streamed: &str, line: &ReplyLine) -> bool {
    let shown = streamed.trim();
    let text = line.text.trim();
    if text.is_empty() {
        return false;
    }
    shown == text
        || (line.is_result
            && shown.len() > text.len()
            && shown.ends_with(text)
            && shown[..shown.len() - text.len()].ends_with(char::is_whitespace))
}

/// What a stream of the line's run already put in Slack.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Covered {
    /// Slack confirmed all of it: the outbox posts nothing.
    All,
    /// The stream was cut short (a refused part, or a crash before its progress was saved):
    /// the outbox posts the line past what Slack confirmed. It may repeat the last uncertain
    /// chunk; it never repeats what Slack confirmed and never drops what it did not.
    Rest(String),
}

pub fn covered(record: &SlackStreamedText, line: &ReplyLine) -> Option<Covered> {
    let shown = record.shown();
    if already_shown(shown, line) {
        return Some(Covered::All);
    }
    let (shown, text, attempted) = (shown.trim(), line.text.trim(), record.text.trim());
    if text.is_empty()
        || !text.starts_with(shown)
        || !(attempted.starts_with(text) || text.starts_with(attempted))
    {
        return None;
    }
    let rest = continued(text, shown.len());
    let rest = rest.trim_start();
    Some(if rest.is_empty() {
        Covered::All
    } else {
        Covered::Rest(rest.to_owned())
    })
}

/// For each reply line, the stream record of its own run that covers it, and how (each record
/// covers one line at most; a full match wins over a partial one). A line of another run, or of
/// no run, is never covered.
pub fn plan(records: &[SlackStreamedText], lines: &[ReplyLine]) -> Vec<Option<(i64, Covered)>> {
    let mut pool: Vec<&SlackStreamedText> = records.iter().collect();
    lines
        .iter()
        .map(|line| {
            let run = line.run_id.as_deref()?;
            let candidates: Vec<(usize, Covered)> = pool
                .iter()
                .enumerate()
                .filter(|(_, r)| r.run_id == run)
                .filter_map(|(i, r)| covered(r, line).map(|c| (i, c)))
                .collect();
            let (index, how) = candidates
                .iter()
                .find(|(_, c)| *c == Covered::All)
                .or_else(|| candidates.first())
                .cloned()?;
            Some((pool.remove(index).id, how))
        })
        .collect()
}

/// The line without the raw directives its engine leaked, as a stream shows it ([LiveText::settle]). Empty when nothing
/// for a person is left.
fn without_directives(line: &ReplyLine) -> ReplyLine {
    let mut line = line.clone();
    if let Cow::Owned(rest) = strip_leaf_directives(&line.text, false) {
        line.text = match is_no_reply_placeholder(&rest) {
            true => String::new(),
            false => rest.trim_end().trim_start_matches(['\n', '\r']).to_owned(),
        };
    }
    line
}

/// What the outbox still has to post: each line (by its index) without raw directives and without what a stream already
/// shows, and the stream records that covered one.
pub fn unshown(
    records: &[SlackStreamedText],
    lines: &[ReplyLine],
) -> (Vec<(usize, String)>, Vec<i64>) {
    let lines: Vec<ReplyLine> = lines.iter().map(without_directives).collect();
    let (mut queue, mut consumed) = (Vec::new(), Vec::new());
    for (index, (line, cover)) in lines.iter().zip(plan(records, &lines)).enumerate() {
        if line.text.trim().is_empty() {
            continue;
        }
        let left = match cover {
            Some((record, how)) => {
                consumed.push(record);
                match how {
                    Covered::All => None,
                    Covered::Rest(rest) => Some(rest),
                }
            }
            None => Some(line.text.clone()),
        };
        queue.extend(left.map(|text| (index, text)));
    }
    (queue, consumed)
}

impl AgentState {
    pub fn lock(&self) -> std::sync::MutexGuard<'_, AgentInner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The message a conversation's bot is about to work on.
    pub fn note_inbound(&self, thread_id: &str, target: Target) {
        self.lock()
            .threads
            .entry(thread_id.to_owned())
            .or_default()
            .target = Some(target);
    }

    pub fn set_bot_name(&self, thread_id: &str, name: Option<String>) {
        self.lock()
            .threads
            .entry(thread_id.to_owned())
            .or_default()
            .bot_name = name;
    }

    /// The bound bot's name for an outbox row (`notify:<threadId>:<seq>`); none for notices and the
    /// main bot.
    pub fn bot_name_for_key(&self, idempotency_key: &str) -> Option<String> {
        let thread_id = idempotency_key.strip_prefix("notify:")?.rsplit_once(':')?.0;
        self.lock()
            .threads
            .get(thread_id)
            .and_then(|t| t.bot_name.clone())
    }

    pub fn customize_ok(&self, connection_id: &str) -> bool {
        !self.lock().no_customize.contains(connection_id)
    }

    pub fn mark_no_customize(&self, connection_id: &str) {
        self.lock().no_customize.insert(connection_id.to_owned());
    }

    /// The connection was set up again, perhaps with more scopes: Slack is asked anew.
    pub fn forget_refusals(&self, connection_id: &str) {
        let mut inner = self.lock();
        inner.no_stream.remove(connection_id);
        inner.no_customize.remove(connection_id);
    }

    pub fn stream_ok(&self, connection_id: &str) -> bool {
        !self.lock().no_stream.contains(connection_id)
    }

    /// A stream of the conversation is being written: the outbox scan leaves its reply lines for
    /// later (the watcher scans again when the stream ends), so a line never goes out beside the
    /// stream that shows it. A finished stream is recorded durably before this turns false.
    pub fn stream_open(&self, thread_id: &str) -> bool {
        self.lock()
            .threads
            .get(thread_id)
            .is_some_and(|t| t.stream_active)
    }

    pub fn set_stream_active(&self, thread_id: &str, active: bool) {
        self.lock()
            .threads
            .entry(thread_id.to_owned())
            .or_default()
            .stream_active = active;
    }

    pub fn target(&self, thread_id: &str) -> Option<Target> {
        self.lock()
            .threads
            .get(thread_id)
            .and_then(|t| t.target.clone())
    }

    pub fn card(&self, request_id: &str) -> Option<Card> {
        self.lock().cards.get(request_id).cloned()
    }

    /// Forgets the card claims and retry counts of the thread's requests no longer `open`, here
    /// and in the durable records. Called by the thread's scans, one at a time, so a newer claim
    /// is never dropped by an older read. Returns the requests whose posted card this host never
    /// claimed since it started (closed while it was down): their cards are put back here so the
    /// caller can clear their buttons.
    pub fn retain_open_cards(
        &self,
        store: &SlackConversationStore,
        thread_id: &str,
        open: &[String],
    ) -> Vec<String> {
        let closed = store.retain_cards(thread_id, open).unwrap_or_else(|err| {
            tracing::warn!(thread = %thread_id, %err, "Slack card records of closed requests kept");
            Vec::new()
        });
        let mut inner = self.lock();
        let mut unsettled = Vec::new();
        for (request_id, card) in closed {
            if !inner.carded.contains_key(&request_id) && !inner.cards.contains_key(&request_id) {
                inner.cards.insert(request_id.clone(), card.into());
                unsettled.push(request_id);
            }
        }
        inner
            .carded
            .retain(|id, thread| thread != thread_id || open.contains(id));
        inner
            .card_attempts
            .retain(|id, (thread, _)| thread != thread_id || open.contains(id));
        unsettled
    }

    /// Claims a request's card in memory: false when this host already has it (posted, or on its
    /// way).
    pub fn claim_card(&self, request_id: &str, thread_id: &str) -> bool {
        let mut inner = self.lock();
        if inner.carded.contains_key(request_id) {
            return false;
        }
        inner
            .carded
            .insert(request_id.to_owned(), thread_id.to_owned());
        true
    }

    /// The durable claim after [Self::claim_card] (on a blocking thread): true when the card is
    /// to be posted now. A card claimed before a restart is taken back (the card Slack confirmed,
    /// if it did) and never posted again. Without the store the card is posted, as before the
    /// records existed, and the failure is logged.
    pub async fn claim_card_durably(
        self: Arc<Self>,
        store: Arc<SlackConversationStore>,
        thread_id: String,
        request_id: String,
        now_ms: u64,
    ) -> bool {
        let claim = move || self.claim_held(&store, &thread_id, &request_id, now_ms);
        tokio::task::spawn_blocking(claim).await.unwrap_or(true)
    }

    fn claim_held(
        &self,
        store: &SlackConversationStore,
        thread_id: &str,
        request_id: &str,
        now_ms: u64,
    ) -> bool {
        match store.claim_card(thread_id, request_id, now_ms) {
            Ok(SlackCardClaim::Claimed) => true,
            Ok(SlackCardClaim::Held { posted }) => {
                if let Some(card) = posted {
                    self.lock().cards.insert(request_id.to_owned(), card.into());
                }
                false
            }
            Err(err) => {
                tracing::warn!(thread = %thread_id, %err, "Slack card record unavailable; posting");
                true
            }
        }
    }

    /// Slack confirmed the card: recorded durably first, then kept here (for its buttons), so a
    /// card this host shows is always one a restart takes back.
    pub async fn card_posted(
        self: Arc<Self>,
        store: Arc<SlackConversationStore>,
        thread_id: String,
        request_id: String,
        card: Card,
    ) {
        let (request, posted) = (request_id.clone(), SlackPostedCard::from(&card));
        let record = move || store.card_posted(&thread_id, &request, &posted);
        if let Ok(Err(err)) = tokio::task::spawn_blocking(record).await {
            tracing::warn!(%err, "Slack card record not updated");
        }
        let mut inner = self.lock();
        inner.cards.insert(request_id.clone(), card);
        inner.card_attempts.remove(&request_id);
    }

    /// Nothing reached Slack and nothing is retried now (Slack refused it for good, or the request
    /// has no card): the durable claim goes, so a restart tries again as before the records.
    pub async fn card_refused(
        self: Arc<Self>,
        store: Arc<SlackConversationStore>,
        thread_id: String,
        request_id: String,
    ) {
        let release = move || store.release_card(&thread_id, &request_id);
        if let Ok(Err(err)) = tokio::task::spawn_blocking(release).await {
            tracing::warn!(%err, "Slack card claim not released");
        }
    }

    /// The card's post surely never reached Slack: its claims go (here and durably) so a later
    /// scan posts it again. Returns how many posts of it failed so far (for the backoff).
    pub async fn card_not_sent(
        self: Arc<Self>,
        store: Arc<SlackConversationStore>,
        thread_id: String,
        request_id: String,
    ) -> u32 {
        let (thread, request) = (thread_id.clone(), request_id.clone());
        let release = move || store.release_card(&thread, &request);
        if let Ok(Err(err)) = tokio::task::spawn_blocking(release).await {
            tracing::warn!(thread = %thread_id, %err, "Slack card claim not released");
        }
        let mut inner = self.lock();
        inner.carded.remove(&request_id);
        let entry = inner
            .card_attempts
            .entry(request_id)
            .or_insert_with(|| (thread_id, 0));
        entry.1 += 1;
        entry.1
    }
}

/// One assistant message streaming into Slack.
pub struct LiveText {
    pub item_id: goat2_contracts::ItemId,
    pub stream: u64,
    /// The run the item belongs to (the thread's active run when its stream started).
    pub run_id: Option<String>,
    /// The stream's durable record ([SlackStreamedText]).
    pub record: Option<i64>,
    /// UTF-16 units of the item received: the next delta's offset.
    pub units: u64,
    /// The item as received, with its inline marks.
    received: String,
    /// The item ended: nothing of it is held back any more.
    pub ended: bool,
    /// What Slack may show of it ([Self::settle]).
    pub text: String,
    /// Bytes of `text` already in the Slack stream.
    pub sent: usize,
    /// The Slack stream's message ts once started.
    pub ts: Option<String>,
    pub channel_id: String,
    /// Text was missed (a lagged receiver, a gap): the stream (if any) is stopped as it is and the
    /// outbox posts the whole answer.
    pub broken: bool,
    /// No stream for this item (unsupported, or it ended before the first flush): the outbox has it.
    pub skip: bool,
    pub due: Option<tokio::time::Instant>,
}

impl LiveText {
    pub fn new(item_id: goat2_contracts::ItemId, stream: u64, offset: u64) -> Self {
        Self {
            item_id,
            stream,
            run_id: None,
            record: None,
            units: offset,
            received: String::new(),
            ended: false,
            text: String::new(),
            sent: 0,
            ts: None,
            channel_id: String::new(),
            // Joined mid-item without its start (offset > 0): never streamed.
            broken: offset != 0,
            skip: false,
            due: None,
        }
    }

    pub fn push(&mut self, offset: u64, text: &str) {
        if self.broken {
            return;
        }
        if offset != self.units {
            self.broken = true;
            return;
        }
        self.received.push_str(text);
        self.units += text.encode_utf16().count() as u64;
        if self.due.is_none() && !self.skip {
            self.due = Some(tokio::time::Instant::now() + COALESCE);
        }
    }

    /// Brings [Self::text] up to what was received, without raw directive lines and inline mark syntax. Slack only
    /// appends, so a text that no longer starts with what was sent breaks the stream.
    pub fn settle(&mut self) {
        if self.broken {
            return;
        }
        let shown = strip_leaf_directives(&self.received, !self.ended);
        let text = if self.ended {
            strip_inline_marks(&shown)
        } else {
            strip_inline_marks_streaming(without_open_directive(&shown))
        };
        if text.starts_with(&self.text[..self.sent]) {
            self.text = text.into_owned();
        } else {
            self.broken = true;
        }
    }
}

/// `text` without a last line that is still open and may turn out to be a directive: one that has only spaces or one
/// colon so far, or one that opens with `::`. A brace inside a value can make such a line look like prose until its last character, and
/// Slack takes nothing back.
fn without_open_directive(text: &str) -> &str {
    let start = text.rfind('\n').map_or(0, |at| at + 1);
    let line = text[start..].trim_start_matches(' ');
    if matches!(line, "" | ":") || line.starts_with("::") {
        &text[..start]
    } else {
        text
    }
}

pub fn text_of<'a>(event: &'a Value, key: &str) -> Option<&'a str> {
    event
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
}

/// The conversation a Slack event is about: one per DM channel, else the thread's root.
pub fn event_conversation_key(
    team: &str,
    channel: &str,
    thread_ts: Option<&str>,
) -> Option<String> {
    if channel.starts_with('D') {
        Some(format!("{team}:{channel}:dm"))
    } else {
        thread_ts.map(|ts| format!("{team}:{channel}:{ts}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_question_card_has_no_mark_syntax_and_an_approval_shows_its_command() {
        let shown = |kind: &str| {
            let request: goat2_contracts::RequestOpened =
                serde_json::from_value(serde_json::json!({
                    "requestId": "req_1", "runId": "run_1", "itemId": null, "kind": kind,
                    "summary": "echo :mark[now]{rank=1}"
                }))
                .unwrap();
            let text = cards::card_text(&request, "echo :mark[now]{rank=1}");
            let (blocks, fallback) = cards::card_message(&request, &text, &[]);
            format!("{text} {blocks} {fallback}")
        };
        assert!(!shown("question").contains(":mark"));
        assert_eq!(shown("approval").matches(":mark[now]{rank=1}").count(), 3);
    }

    #[test]
    fn a_streamed_answer_never_shows_mark_syntax() {
        let answer = "결론: :mark[캐시 문제]{rank=1 tone=warn}입니다.\n\n`:mark[x]` stays. Result:";
        let mut item = LiveText::new(goat2_contracts::ItemId::new("itm_1"), 1, 0);
        let mut slack = String::new();
        let mut offset = 0;
        for c in answer.chars() {
            item.push(offset, &c.to_string());
            offset += c.len_utf16() as u64;
            item.settle();
            assert!(!item.broken);
            slack.push_str(&item.text[item.sent..]);
            item.sent = item.text.len();
            assert!(!slack.replace("`:mark[x", "").contains(":m"), "{slack}");
        }
        assert!(slack.ends_with("Result"));
        item.ended = true;
        item.settle();
        slack.push_str(&item.text[item.sent..]);
        assert_eq!(slack, "결론: 캐시 문제입니다.\n\n`:mark[x]` stays. Result:");
    }

    #[test]
    fn a_stream_whose_sent_text_would_change_is_left_to_the_outbox() {
        let mut item = LiveText::new(goat2_contracts::ItemId::new("itm_1"), 1, 0);
        item.push(0, "one :mark[two]{rank=1}");
        item.settle();
        assert_eq!((item.text.as_str(), item.broken), ("one two", false));
        // Slack already shows something the answer no longer starts with.
        item.text = "one 2".to_owned();
        item.sent = item.text.len();
        item.push(22, " three");
        item.settle();
        assert!(item.broken);
        assert_eq!(item.text, "one 2");
    }

    /// Every way to cut the answer into appends: what Slack got is the answer without its raw directives.
    #[test]
    fn a_streamed_answer_never_shows_a_raw_directive() {
        let leak = r#"::browser-complete{title="Checked browser availability only"}"#;
        for (answer, shown) in [
            (format!("Done.\n{leak}\nAll pass."), "Done.\nAll pass."),
            (format!("{leak}\nAll pass."), "All pass."),
            (format!("All pass.\n{leak}"), "All pass.\n"),
            (
                format!("All pass.\r\n  {leak}\r\nBye."),
                "All pass.\r\nBye.",
            ),
            (format!("One.\n   {leak}  \n\n  Two."), "One.\n\n  Two."),
            (leak.to_owned(), ""),
            // A brace inside a value looks like the end of the directive for a while.
            (
                "Done.\n::code-comment{title=\"x\" body=\"Use {foo} and bar\"}\nAll pass."
                    .to_owned(),
                "Done.\nAll pass.",
            ),
            (
                "::x{a={b}} is prose.\nBye.".to_owned(),
                "::x{a={b}} is prose.\nBye.",
            ),
            (
                "Use :mark[it]{rank=1}:\n```\n::x{}\n```\n::x y\nEnd ::".to_owned(),
                "Use it:\n```\n::x{}\n```\n::x y\nEnd ::",
            ),
        ] {
            for step in [1, 2, 3, 7, 1000] {
                let mut item = LiveText::new(goat2_contracts::ItemId::new("itm_1"), 1, 0);
                let mut slack = String::new();
                let mut offset = 0;
                let chars: Vec<char> = answer.chars().collect();
                for part in chars.chunks(step) {
                    let part: String = part.iter().collect();
                    item.push(offset, &part);
                    offset += part.encode_utf16().count() as u64;
                    item.settle();
                    assert!(!item.broken, "{answer:?} by {step} after {slack:?}");
                    slack.push_str(&item.text[item.sent..]);
                    item.sent = item.text.len();
                    assert!(
                        !slack.contains("::browser") && !slack.contains("::code"),
                        "{slack:?}"
                    );
                }
                item.ended = true;
                item.settle();
                assert!(!item.broken, "{answer:?} by {step} at its end");
                slack.push_str(&item.text[item.sent..]);
                assert_eq!(slack, shown, "by {step}");
            }
        }
    }

    #[test]
    fn the_outbox_posts_no_raw_directive_and_nothing_a_clean_stream_showed() {
        let leak = r#"::browser-complete{title="x"}"#;
        let line = |text: String| ReplyLine {
            text,
            is_result: true,
            run_id: Some("run_1".into()),
        };
        let streamed = SlackStreamedText {
            id: 1,
            thread_id: "thr".into(),
            run_id: "run_1".into(),
            text: "Done.\nAll pass.".into(),
            shown_len: 15,
            created_at_ms: 0,
        };
        let answer = line(format!("Done.\n{leak}\nAll pass."));
        assert_eq!(
            unshown(
                std::slice::from_ref(&streamed),
                std::slice::from_ref(&answer)
            ),
            (vec![], vec![1]),
            "the stream showed it"
        );
        let cut = SlackStreamedText {
            shown_len: 5,
            ..streamed
        };
        assert_eq!(
            unshown(&[cut], std::slice::from_ref(&answer)),
            (vec![(0, "All pass.".to_owned())], vec![1])
        );
        let lines = [
            answer,
            line(leak.to_owned()),
            line("  Plain.\n".to_owned()),
            line(format!("NO_REPLY\n{leak}")),
            line(format!("{leak}\nNO_REPLY")),
        ];
        assert_eq!(
            unshown(&[], &lines),
            (
                vec![
                    (0, "Done.\nAll pass.".to_owned()),
                    (2, "  Plain.\n".to_owned())
                ],
                vec![]
            ),
            "a line without words for a person is not posted"
        );
    }

    /// After a restart, a closed request's posted card that this host never claimed again comes
    /// back to be settled; one this host claimed (and so settles itself) does not.
    #[test]
    fn cards_of_requests_closed_while_down_come_back_to_be_settled() {
        let store = SlackConversationStore::open_in_memory().unwrap();
        let card = |ts: &str| SlackPostedCard {
            channel_id: "C0123456789".into(),
            ts: ts.into(),
            text: "Restart the worker?".into(),
            question: None,
        };
        for (request, ts) in [("req_down", "1.1"), ("req_live", "1.2")] {
            store.claim_card("thr_a", request, 1_000).unwrap();
            store.card_posted("thr_a", request, &card(ts)).unwrap();
        }
        store.claim_card("thr_a", "req_unknown", 1_000).unwrap();
        let agent = AgentState::default();
        assert!(agent.claim_card("req_live", "thr_a"));

        let unsettled = agent.retain_open_cards(&store, "thr_a", &[]);
        assert_eq!(unsettled, vec!["req_down".to_owned()]);
        assert_eq!(agent.card("req_down").map(|c| c.ts), Some("1.1".into()));
        assert!(agent.card("req_live").is_none());
        assert!(
            agent.retain_open_cards(&store, "thr_a", &[]).is_empty(),
            "the records went"
        );
    }

    #[test]
    fn a_result_that_drops_a_repeated_ack_is_the_streamed_texts_tail() {
        let result = |t: &str| ReplyLine {
            text: t.into(),
            is_result: true,
            run_id: None,
        };
        let ack = |t: &str| ReplyLine {
            text: t.into(),
            is_result: false,
            run_id: None,
        };
        assert!(already_shown(
            "Checking the tests. All pass.",
            &result("All pass.")
        ));
        assert!(already_shown("  All pass. ", &ack("All pass.")));
        assert!(!already_shown(
            "Checking the tests. All pass.",
            &ack("All pass.")
        ));
        assert!(!already_shown("Checking-in done", &result("in done")));
        assert!(!already_shown("Done.", &result("")));
    }
    #[test]
    fn a_stream_only_covers_lines_of_its_own_run_once() {
        let record = |id: i64, run: &str, text: &str, shown_len: usize| SlackStreamedText {
            id,
            thread_id: "thr".into(),
            run_id: run.into(),
            text: text.into(),
            shown_len,
            created_at_ms: 0,
        };
        let line = |run: Option<&str>, text: &str, is_result: bool| ReplyLine {
            text: text.into(),
            is_result,
            run_id: run.map(str::to_owned),
        };
        let records = [
            record(1, "run_1", "Checking now. All pass.", 23),
            record(2, "run_1", "Checking now.", 13),
            // Cut short: Slack confirmed "Deploying" only.
            record(3, "run_3", "Deploying now. Done", 9),
            // Nothing confirmed.
            record(4, "run_4", "Hi", 0),
        ];
        let lines = [
            // Another run says the same: posted.
            line(Some("run_2"), "Checking now.", false),
            // No run: posted.
            line(None, "Checking now.", false),
            line(Some("run_1"), "Checking now.", false),
            line(Some("run_1"), "All pass.", true),
            // Each record covers one line only.
            line(Some("run_1"), "Checking now.", false),
            line(Some("run_3"), "Deploying now. Done.", true),
            line(Some("run_4"), "Hi there.", true),
        ];
        assert_eq!(
            plan(&records, &lines),
            [
                None,
                None,
                Some((2, Covered::All)),
                Some((1, Covered::All)),
                None,
                Some((3, Covered::Rest("now. Done.".into()))),
                Some((4, Covered::Rest("Hi there.".into()))),
            ]
        );
    }
    #[test]
    fn events_map_to_their_conversation() {
        assert_eq!(
            event_conversation_key("T1", "D1", Some("1.2")).as_deref(),
            Some("T1:D1:dm")
        );
        assert_eq!(
            event_conversation_key("T1", "C1", Some("1.2")).as_deref(),
            Some("T1:C1:1.2")
        );
        assert_eq!(event_conversation_key("T1", "C1", None), None);
    }
}
