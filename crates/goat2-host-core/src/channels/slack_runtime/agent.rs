//! Slack's agent and AI-app surface on the host: the live status of a conversation's bot (an
//! agent session status, an Assistant thread status, or an `eyes` reaction where the workspace
//! has neither), native streaming of the bot's text, Stop pressed in Slack, suggested prompts, the
//! session title, and inline approval / question cards answered with Block Kit buttons.
//!
//! Every Slack call here is best effort: a failure is logged at debug and the durable outbox still
//! delivers every reply. Nothing here holds back an inbound handoff, and the outbox scan waits for
//! a stream only while that stream is being written ([AgentState::plan_replies]).
//!
//! Lifted from GOAT v1 (goat origin/dev 916b5ccc1b2, `apps/server/src/channels/slack/`):
//! - `slackMessageFormatting.ts:114-184` slackChoiceBlocks: one section with the text and one
//!   `actions` block of plain-text buttons (label cut to 75 characters with an ellipsis, section
//!   to 3000, value at most 2000, `emoji: false`). Adapted: the action ids are this host's
//!   `goat_request_*` and the value names the request, so a click answers the request itself.
//! - `SlackChannelAdapter.ts:295-300,410-411`: a bound bot's reply carries its name as `username`
//!   with the GOAT icon, or `<name>: ` before the text without `chat:write.customize`.

use std::collections::HashSet;

use goat2_contracts::{
    ContentStreamKind, RequestKind, RequestOpened, RequestOutcome, StoppedBy, TurnItem,
    TurnItemBody, UserInputQuestion,
};
use goat2_host_channels::slack::auth::{SlackAuthDecision, SlackAuthRequest, cap_runtime_mode};
use goat2_host_channels::slack::conversations::SlackStreamedText;

#[allow(clippy::wildcard_imports)]
use super::*;
use crate::api::ThreadLive;
use crate::core::actor::{Msg, Resolution};

/// How long streamed text gathers before one append (Slack's chat.appendStream is Tier 4).
pub(crate) const COALESCE: Duration = Duration::from_millis(400);
/// A watcher with nothing to stream ends after this once the bot is idle; the next run starts one.
const WATCH_IDLE: Duration = Duration::from_secs(120);
/// How long a finished stream waits for the line of its run that repeats it.
const STREAMED_KEEP_MS: u64 = 24 * 60 * 60 * 1000;
/// The Assistant thread status line and its rotating loading messages.
pub(crate) const LOADING_MESSAGES: [&str; 3] = ["Thinking…", "Working on it…", "Wrapping up…"];
/// v1 SlackChannelAdapter.ts:295 SLACK_GOAT_ICON (verbatim).
pub(crate) const GOAT_ICON: &str = "https://raw.githubusercontent.com/goat-si/goat/3afb4afcc06deb0e7702ac843187f6e6cafec975/apps/web/public/icon-192x192.png";
/// Button action ids of a request card. Option buttons are numbered (`goat_request_option_1`,
/// ...) because Slack wants the action ids of one block to be unique.
pub(crate) const ACTION_OPTION: &str = "goat_request_option";
pub(crate) const ACTION_APPROVE: &str = "goat_request_approve";
pub(crate) const ACTION_APPROVE_SESSION: &str = "goat_request_approve_session";
pub(crate) const ACTION_DENY: &str = "goat_request_deny";
/// v1 slackMessageFormatting.ts:115-118.
const BUTTON_TEXT_LIMIT: usize = 75;
const SECTION_TEXT_LIMIT: usize = 3000;
const BUTTON_VALUE_LIMIT: usize = 2000;
/// Slack's limit of elements in one actions block.
const MAX_BUTTONS: usize = 25;
/// Per-`(connection_id, user_id)` cooldown before enqueuing another unlinked/link-rejected notice.
pub(super) const AUTH_NOTICE_COOLDOWN: Duration = Duration::from_secs(60);
/// Hard cap on tracked cooldown entries so unlinked-user floods cannot exhaust memory.
pub(super) const AUTH_NOTICE_COOLDOWN_MAX_ENTRIES: usize = 4_096;
/// Starter prompts for the agent's Messages tab and a new Assistant thread.
pub(crate) const SUGGESTED_PROMPTS: [(&str, &str); 4] = [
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
pub(crate) struct Target {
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
    /// The thread a status, stream or card goes to: the conversation's root in a channel, the
    /// message's own thread in a DM (an agent or Assistant thread). None = a plain DM message,
    /// which Slack cannot stream into.
    pub(crate) fn thread_ts(&self) -> Option<&str> {
        if self.is_dm {
            self.inbound_thread_ts.as_deref()
        } else {
            self.conversation_thread_ts.as_deref()
        }
    }
}

/// What the bot's status shows in Slack now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) enum Shown {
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
struct ThreadState {
    target: Option<Target>,
    /// A bound bot's name (none for the main bot): the replies' `username`.
    bot_name: Option<String>,
    /// The bot works on the conversation (a run started and has not finished).
    want_busy: bool,
    shown: Shown,
    /// One status change at a time per conversation.
    ops: Arc<tokio::sync::Mutex<()>>,
    /// A Slack stream of this conversation is open or being stopped: the outbox scan waits.
    stream_active: bool,
    watching: bool,
}

/// A request card this host posted (until it is settled).
#[derive(Debug, Clone)]
pub(crate) struct Card {
    pub channel_id: String,
    pub ts: String,
    pub text: String,
    /// A question card's question (its buttons are this question's options).
    pub question: Option<UserInputQuestion>,
}

#[derive(Default)]
struct Inner {
    threads: HashMap<String, ThreadState>,
    /// Connections whose workspace cannot stream (not_allowed, missing_scope, ...).
    no_stream: HashSet<String>,
    /// Connections without chat:write.customize: a bound bot's name goes before the text.
    no_customize: HashSet<String>,
    cards: HashMap<String, Card>,
    /// Requests a card was posted (or is being posted) for, with their thread. A post that surely
    /// did not reach Slack leaves the map, so the next scan's reconcile posts it again; a scan
    /// drops the requests it read as closed.
    carded: HashMap<String, String>,
    /// Requests a click is resolving now: a second click meanwhile does nothing.
    resolving: HashSet<String>,
    /// Posts of a request's card that surely never left (with its thread), for the backoff.
    card_attempts: HashMap<String, (String, u32)>,
    /// Bounded per-`(connection_id, user_id)` cooldown timestamps for `AccountNotLinked` /
    /// `LinkCodeRejected` notices so unlinked users cannot flood `slack_outbox`.
    auth_notice_cooldown: HashMap<(String, String), Instant>,
}

/// The agent-surface state of one host's Slack runtime. In memory: a restart starts clean, and
/// the durable outbox still has every reply.
#[derive(Default)]
pub(crate) struct AgentState {
    inner: Mutex<Inner>,
}

impl AgentState {
    /// Returns `true` when an auth/link notice may be enqueued for `(connection_id, user_id)` and
    /// records the cooldown timestamp; returns `false` when still within cooldown or when the
    /// bounded table is saturated by active cooldowns (fail-closed against OOM/flooding).
    pub(super) fn allow_auth_notice(&self, connection_id: &str, user_id: &str) -> bool {
        self.allow_auth_notice_at(
            connection_id,
            user_id,
            Instant::now(),
            AUTH_NOTICE_COOLDOWN,
            AUTH_NOTICE_COOLDOWN_MAX_ENTRIES,
        )
    }

    pub(super) fn allow_auth_notice_at(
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

    pub(super) fn clear_auth_notice_cooldown(&self, connection_id: &str, user_id: &str) {
        let mut inner = self.lock();
        inner
            .auth_notice_cooldown
            .remove(&(connection_id.to_owned(), user_id.to_owned()));
    }
}

/// A reply line of a conversation thread, as the outbox scan sees it.
#[derive(Debug, Clone)]
pub(crate) struct ReplyLine {
    pub text: String,
    /// A run's result (`NotifyKind::Result`): may be the streamed answer without its repeated ack.
    pub is_result: bool,
    /// The run that wrote it: only a stream of the same run can have shown it.
    pub run_id: Option<String>,
}

/// True when the streamed text already showed this notified line. guards::final_text drops an ack
/// the final answer repeats, so a result may be the streamed text's tail after a whitespace.
fn already_shown(streamed: &str, line: &ReplyLine) -> bool {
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
pub(crate) enum Covered {
    /// Slack confirmed all of it: the outbox posts nothing.
    All,
    /// The stream was cut short (a refused part, or a crash before its progress was saved):
    /// the outbox posts the line past what Slack confirmed. It may repeat the last uncertain
    /// chunk; it never repeats what Slack confirmed and never drops what it did not.
    Rest(String),
}

fn covered(record: &SlackStreamedText, line: &ReplyLine) -> Option<Covered> {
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
    let rest = text[shown.len()..].trim_start();
    Some(if rest.is_empty() {
        Covered::All
    } else {
        Covered::Rest(rest.to_owned())
    })
}

/// For each reply line, the stream record of its own run that covers it, and how (each record
/// covers one line at most; a full match wins over a partial one). A line of another run, or of
/// no run, is never covered.
pub(crate) fn plan(
    records: &[SlackStreamedText],
    lines: &[ReplyLine],
) -> Vec<Option<(i64, Covered)>> {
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

impl AgentState {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The message a conversation's bot is about to work on.
    pub(crate) fn note_inbound(&self, thread_id: &str, target: Target) {
        self.lock()
            .threads
            .entry(thread_id.to_owned())
            .or_default()
            .target = Some(target);
    }

    pub(crate) fn set_bot_name(&self, thread_id: &str, name: Option<String>) {
        self.lock()
            .threads
            .entry(thread_id.to_owned())
            .or_default()
            .bot_name = name;
    }

    /// The bound bot's name for an outbox row (`notify:<threadId>:<seq>`); none for notices and the
    /// main bot.
    pub(crate) fn bot_name_for_key(&self, idempotency_key: &str) -> Option<String> {
        let thread_id = idempotency_key.strip_prefix("notify:")?.rsplit_once(':')?.0;
        self.lock()
            .threads
            .get(thread_id)
            .and_then(|t| t.bot_name.clone())
    }

    pub(crate) fn customize_ok(&self, connection_id: &str) -> bool {
        !self.lock().no_customize.contains(connection_id)
    }

    pub(crate) fn mark_no_customize(&self, connection_id: &str) {
        self.lock().no_customize.insert(connection_id.to_owned());
    }

    pub(crate) fn stream_ok(&self, connection_id: &str) -> bool {
        !self.lock().no_stream.contains(connection_id)
    }

    /// A stream of the conversation is being written: the outbox scan leaves its reply lines for
    /// later (the watcher scans again when the stream ends), so a line never goes out beside the
    /// stream that shows it. A finished stream is recorded durably before this turns false.
    pub(crate) fn stream_open(&self, thread_id: &str) -> bool {
        self.lock()
            .threads
            .get(thread_id)
            .is_some_and(|t| t.stream_active)
    }

    fn set_stream_active(&self, thread_id: &str, active: bool) {
        self.lock()
            .threads
            .entry(thread_id.to_owned())
            .or_default()
            .stream_active = active;
    }

    fn target(&self, thread_id: &str) -> Option<Target> {
        self.lock()
            .threads
            .get(thread_id)
            .and_then(|t| t.target.clone())
    }

    #[cfg(test)]
    pub(crate) fn shown(&self, thread_id: &str) -> Shown {
        self.lock()
            .threads
            .get(thread_id)
            .map(|t| t.shown.clone())
            .unwrap_or_default()
    }

    #[cfg(test)]
    pub(crate) fn card(&self, request_id: &str) -> Option<Card> {
        self.lock().cards.get(request_id).cloned()
    }
}

async fn call(
    rt: &SlackRuntime,
    method: &str,
    params: Value,
) -> Result<Value, SlackTransportError> {
    rt.slot.request(method, params, REQUEST_TIMEOUT).await
}

fn debug_failure(what: &str, rt: &SlackRuntime, connection_id: &str, err: &SlackTransportError) {
    let err = rt.manager.redact_error(connection_id, &err.to_string());
    tracing::debug!(connection = %connection_id, %err, "Slack {what} failed (best effort)");
}

// ---------------------------------------------------------------------------------------------
// Live status

/// A run of the conversation's bot started (`busy`) or the bot is idle again: the Slack status
/// follows, and a started run gets a stream watcher.
pub(crate) fn run_changed(host: &Host, rt: &Arc<SlackRuntime>, thread_id: &str, busy: bool) {
    rt.agent
        .lock()
        .threads
        .entry(thread_id.to_owned())
        .or_default()
        .want_busy = busy;
    if busy {
        ensure_watcher(host, rt, thread_id);
    }
    respin_status(rt, thread_id);
}

/// Runs [reconcile_status] on its own task (it waits on the helper).
pub(crate) fn respin_status(rt: &Arc<SlackRuntime>, thread_id: &str) {
    let owner = rt.clone();
    let id = thread_id.to_owned();
    rt.spawn_owned(async move { reconcile_status(&owner, &id).await });
}

/// Brings what Slack shows in line with what the bot does, one change at a time per
/// conversation. A failed change is not retried until the next run event.
pub(crate) async fn reconcile_status(rt: &Arc<SlackRuntime>, thread_id: &str) {
    let ops = rt
        .agent
        .lock()
        .threads
        .entry(thread_id.to_owned())
        .or_default()
        .ops
        .clone();
    let _one = ops.lock().await;
    for _ in 0..4 {
        let (want, shown, target) = {
            let inner = rt.agent.lock();
            let Some(state) = inner.threads.get(thread_id) else {
                return;
            };
            (state.want_busy, state.shown.clone(), state.target.clone())
        };
        let Some(target) = target else {
            return;
        };
        let Some(lease_seq) = rt.running_lease(&target.connection_id) else {
            return;
        };
        let next = match (want, &shown) {
            (true, Shown::Idle) => show_busy(rt, lease_seq, &target).await,
            (false, Shown::Idle) | (true, _) => return,
            (false, shown) => {
                show_idle(rt, lease_seq, &target.connection_id, shown).await;
                Shown::Idle
            }
        };
        let failed = want && next == Shown::Idle;
        if let Some(state) = rt.agent.lock().threads.get_mut(thread_id) {
            state.shown = next;
        }
        if failed {
            return;
        }
    }
}

/// Shows that the bot is working: the agent session status, else (in a thread) the Assistant
/// thread status with its loading messages, else an `eyes` reaction on the message. Only a
/// workspace that lacks the method falls back; another failure shows nothing.
async fn show_busy(rt: &SlackRuntime, lease_seq: u64, target: &Target) -> Shown {
    let connection_id = &target.connection_id;
    let thread_ts = target.thread_ts().map(str::to_owned);
    let mut agent = json!({
        "connectionId": connection_id,
        "leaseSeq": lease_seq,
        "mode": "agent",
        "channelId": target.channel_id,
        "status": "processing",
    });
    if let Some(ts) = &thread_ts {
        agent["threadTs"] = json!(ts);
    }
    match call(rt, "slack/set_status", agent).await {
        Ok(_) => {
            return Shown::Agent {
                channel_id: target.channel_id.clone(),
                thread_ts,
            };
        }
        Err(err) if !err.native_unavailable() => {
            debug_failure("agent status", rt, connection_id, &err);
            return Shown::Idle;
        }
        Err(_) => {}
    }
    if let Some(ts) = &thread_ts {
        let assistant = json!({
            "connectionId": connection_id,
            "leaseSeq": lease_seq,
            "mode": "assistant",
            "channelId": target.channel_id,
            "threadTs": ts,
            "status": LOADING_MESSAGES[0],
            "loadingMessages": LOADING_MESSAGES,
        });
        match call(rt, "slack/set_status", assistant).await {
            Ok(_) => {
                return Shown::Assistant {
                    channel_id: target.channel_id.clone(),
                    thread_ts: ts.clone(),
                };
            }
            Err(err) if !err.native_unavailable() => {
                debug_failure("assistant status", rt, connection_id, &err);
                return Shown::Idle;
            }
            Err(_) => {}
        }
    }
    let react = json!({
        "connectionId": connection_id,
        "leaseSeq": lease_seq,
        "action": "add",
        "channelId": target.channel_id,
        "timestamp": target.message_ts,
        "name": "eyes",
    });
    match call(rt, "slack/react", react).await {
        Ok(_) => Shown::Eyes {
            channel_id: target.channel_id.clone(),
            ts: target.message_ts.clone(),
        },
        Err(err) => {
            debug_failure("eyes reaction", rt, connection_id, &err);
            Shown::Idle
        }
    }
}

/// Settles what [show_busy] showed: the session back to `active`, the Assistant status
/// cleared, the reaction removed.
async fn show_idle(rt: &SlackRuntime, lease_seq: u64, connection_id: &str, shown: &Shown) {
    let (method, params) = match shown {
        Shown::Idle => return,
        Shown::Agent {
            channel_id,
            thread_ts,
        } => {
            let mut params = json!({
                "connectionId": connection_id,
                "leaseSeq": lease_seq,
                "mode": "agent",
                "channelId": channel_id,
                "status": "active",
            });
            if let Some(ts) = thread_ts {
                params["threadTs"] = json!(ts);
            }
            ("slack/set_status", params)
        }
        Shown::Assistant {
            channel_id,
            thread_ts,
        } => (
            "slack/set_status",
            json!({
                "connectionId": connection_id,
                "leaseSeq": lease_seq,
                "mode": "assistant",
                "channelId": channel_id,
                "threadTs": thread_ts,
                "status": "",
            }),
        ),
        Shown::Eyes { channel_id, ts } => (
            "slack/react",
            json!({
                "connectionId": connection_id,
                "leaseSeq": lease_seq,
                "action": "remove",
                "channelId": channel_id,
                "timestamp": ts,
                "name": "eyes",
            }),
        ),
    };
    if let Err(err) = call(rt, method, params).await {
        debug_failure("status settle", rt, connection_id, &err);
    }
}

// ---------------------------------------------------------------------------------------------
// Native streaming

fn ensure_watcher(host: &Host, rt: &Arc<SlackRuntime>, thread_id: &str) {
    {
        let mut inner = rt.agent.lock();
        let state = inner.threads.entry(thread_id.to_owned()).or_default();
        if state.watching {
            return;
        }
        state.watching = true;
    }
    let spawned = rt.spawn_owned(watch(host.clone(), rt.clone(), thread_id.to_owned()));
    if !spawned && let Some(state) = rt.agent.lock().threads.get_mut(thread_id) {
        state.watching = false;
    }
}

/// One assistant message streaming into Slack.
struct LiveText {
    item_id: goat2_contracts::ItemId,
    stream: u64,
    /// The run the item belongs to (the thread's active run when its stream started).
    run_id: Option<String>,
    /// The stream's durable record ([SlackStreamedText]).
    record: Option<i64>,
    /// UTF-16 units of the item received: the next delta's offset.
    units: u64,
    text: String,
    /// Bytes of `text` already in the Slack stream.
    sent: usize,
    /// The Slack stream's message ts once started.
    ts: Option<String>,
    channel_id: String,
    /// Text was missed (a lagged receiver, a gap): the stream (if any) is stopped as it is and the
    /// outbox posts the whole answer.
    broken: bool,
    /// No stream for this item (unsupported, or it ended before the first flush): the outbox has it.
    skip: bool,
    due: Option<tokio::time::Instant>,
}

impl LiveText {
    fn new(item_id: goat2_contracts::ItemId, stream: u64, offset: u64) -> Self {
        Self {
            item_id,
            stream,
            run_id: None,
            record: None,
            units: offset,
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

    fn push(&mut self, offset: u64, text: &str) {
        if self.broken {
            return;
        }
        if offset != self.units {
            self.broken = true;
            return;
        }
        self.text.push_str(text);
        self.units += text.encode_utf16().count() as u64;
        if self.due.is_none() && !self.skip {
            self.due = Some(tokio::time::Instant::now() + COALESCE);
        }
    }
}

/// Follows a conversation thread's live text and streams each assistant message into Slack
/// (chat.startStream, appends at most every [COALESCE], chat.stopStream). Ends after
/// [WATCH_IDLE] with nothing to do once the bot is idle.
///
/// It also scans the thread for the outbox on every `user.notified` line: the store publishes a
/// card only when the card changes, and a run's result usually repeats the answer excerpt its
/// final item already put on the card, so that line alone may never reach the outbound loop.
async fn watch(host: Host, rt: Arc<SlackRuntime>, thread_id: String) {
    let tid = ThreadId::new(thread_id.clone());
    let (mut rx, snapshot) = host.watch(&tid);
    let mut item: Option<LiveText> = snapshot
        .into_iter()
        .rev()
        .find(|s| s.stream_kind == ContentStreamKind::AssistantText)
        .map(|s| {
            let mut live = LiveText::new(s.item_id, s.stream, s.base);
            live.push(s.base, &s.text);
            live
        });
    loop {
        let due = item.as_ref().and_then(|i| i.due);
        let event = match due {
            Some(at) => tokio::select! {
                event = rx.recv() => Some(event),
                () = tokio::time::sleep_until(at) => None,
            },
            None => match tokio::time::timeout(WATCH_IDLE, rx.recv()).await {
                Ok(event) => Some(event),
                Err(_) => {
                    if item.is_none() {
                        let mut inner = rt.agent.lock();
                        let state = inner.threads.entry(thread_id.clone()).or_default();
                        if !state.want_busy {
                            state.watching = false;
                            // Nothing shown, nothing open: the next message notes it again.
                            if state.shown == Shown::Idle && !state.stream_active {
                                inner.threads.remove(&thread_id);
                            }
                            return;
                        }
                    }
                    continue;
                }
            },
        };
        match event {
            None => {
                if let Some(live) = item.as_mut() {
                    flush(&host, &rt, &thread_id, live).await;
                }
            }
            Some(Ok(ThreadLive::Text {
                item_id,
                stream,
                offset,
                stream_kind: ContentStreamKind::AssistantText,
                text,
            })) => {
                if item.as_ref().is_some_and(|i| i.item_id != item_id)
                    && let Some(done) = item.take()
                {
                    finish(&host, &rt, &thread_id, done).await;
                }
                item.get_or_insert_with(|| LiveText::new(item_id, stream, offset))
                    .push(offset, &text);
            }
            Some(Ok(ThreadLive::TextDone { item_id })) => {
                if item.as_ref().is_some_and(|i| i.item_id == item_id)
                    && let Some(done) = item.take()
                {
                    finish(&host, &rt, &thread_id, done).await;
                }
            }
            Some(Ok(ThreadLive::Line(line))) => {
                if matches!(line.event, goat2_contracts::LogEvent::UserNotified(_)) {
                    rescan(&host, &rt, &thread_id);
                }
            }
            Some(
                Ok(ThreadLive::Reset { .. })
                | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)),
            ) => {
                if let Some(mut done) = item.take() {
                    done.broken = true;
                    finish(&host, &rt, &thread_id, done).await;
                }
            }
            Some(Err(tokio::sync::broadcast::error::RecvError::Closed)) => {
                if let Some(done) = item.take() {
                    finish(&host, &rt, &thread_id, done).await;
                }
                if let Some(state) = rt.agent.lock().threads.get_mut(&thread_id) {
                    state.watching = false;
                }
                return;
            }
            Some(Ok(_)) => {}
        }
    }
}

/// Starts the item's stream (once its text gathered for [COALESCE]) or appends what is new.
async fn flush(host: &Host, rt: &Arc<SlackRuntime>, thread_id: &str, live: &mut LiveText) {
    live.due = None;
    if live.broken || live.skip || live.sent >= live.text.len() {
        return;
    }
    let Some(target) = rt.agent.target(thread_id) else {
        live.skip = true;
        return;
    };
    let Some(lease_seq) = rt.running_lease(&target.connection_id) else {
        live.skip = true;
        return;
    };
    let pending = live.text[live.sent..].to_owned();
    if let Some(ts) = live.ts.clone() {
        // What is about to be sent is saved first, what Slack confirmed right after.
        save_progress(rt, live.record, &live.text, live.sent).await;
        let append = json!({
            "connectionId": target.connection_id,
            "leaseSeq": lease_seq,
            "channelId": live.channel_id,
            "ts": ts,
            "markdownText": pending,
        });
        match call(rt, "slack/stream_append", append).await {
            Ok(_) => {
                live.sent = live.text.len();
                save_progress(rt, live.record, &live.text, live.sent).await;
            }
            Err(err) => {
                // The outbox posts what Slack did not confirm once the item ends ([finish]).
                debug_failure("stream append", rt, &target.connection_id, &err);
                live.broken = true;
            }
        }
        return;
    }
    let Some(thread_ts) = target.thread_ts().map(str::to_owned) else {
        live.skip = true;
        return;
    };
    if !rt.agent.stream_ok(&target.connection_id) {
        live.skip = true;
        return;
    }
    // Opened only while the host still streams the item: its item.completed (and the result line
    // that may repeat it) comes after, so the outbox scan that reads that line sees this stream
    // as active and waits for it. Checked and marked under the lock the scan reads it under.
    {
        let mut inner = rt.agent.lock();
        let tid = ThreadId::new(thread_id.to_owned());
        if !host
            .live_streams(&tid, &[live.stream])
            .contains(&live.stream)
        {
            live.skip = true;
            return;
        }
        inner
            .threads
            .entry(thread_id.to_owned())
            .or_default()
            .stream_active = true;
    }
    live.run_id = host
        .inner
        .store
        .card(&ThreadId::new(thread_id.to_owned()))
        .and_then(|c| c.active_run_id)
        .map(|run| run.as_str().to_owned());
    // A stream needs its durable record (run and progress) first; without one the outbox has it.
    live.record = match live.run_id.clone() {
        Some(run_id) => {
            let store = rt.conversations.clone();
            let (id, text) = (thread_id.to_owned(), live.text.clone());
            tokio::task::spawn_blocking(move || {
                store.begin_streamed(&id, &run_id, &text, 0, now_ms(), STREAMED_KEEP_MS)
            })
            .await
            .ok()
            .and_then(Result::ok)
        }
        None => None,
    };
    if live.record.is_none() {
        live.skip = true;
        rt.agent.set_stream_active(thread_id, false);
        rescan(host, rt, thread_id);
        return;
    }
    let bot_name = rt
        .agent
        .lock()
        .threads
        .get(thread_id)
        .and_then(|t| t.bot_name.clone());
    let mut start = json!({
        "connectionId": target.connection_id,
        "leaseSeq": lease_seq,
        "channelId": target.channel_id,
        "threadTs": thread_ts,
        "markdownText": pending,
    });
    // An app DM needs no recipient; in a channel the stream names the person it answers.
    if !target.is_dm {
        start["recipientTeamId"] = json!(target.team_id);
        start["recipientUserId"] = json!(target.user_id);
    }
    let customized = bot_name.is_some() && rt.agent.customize_ok(&target.connection_id);
    if let (true, Some(name)) = (customized, &bot_name) {
        start["username"] = json!(name);
        start["iconUrl"] = json!(GOAT_ICON);
    }
    let mut started = call(rt, "slack/stream_start", start.clone()).await;
    if customized
        && let Err(err) = &started
        && err.slack_error() == Some("missing_scope")
    {
        rt.agent.mark_no_customize(&target.connection_id);
        if let Some(fields) = start.as_object_mut() {
            fields.remove("username");
            fields.remove("iconUrl");
        }
        started = call(rt, "slack/stream_start", start).await;
    }
    match started {
        Ok(answer) => {
            if let Some(ts) = answer.get("ts").and_then(Value::as_str) {
                live.ts = Some(ts.to_owned());
                live.channel_id = answer
                    .get("channelId")
                    .and_then(Value::as_str)
                    .unwrap_or(&target.channel_id)
                    .to_owned();
                live.sent = live.text.len();
                save_progress(rt, live.record, &live.text, live.sent).await;
                return;
            }
            live.skip = true;
        }
        Err(err) => {
            if err.native_unavailable() {
                rt.agent
                    .lock()
                    .no_stream
                    .insert(target.connection_id.clone());
            }
            debug_failure("stream start", rt, &target.connection_id, &err);
            live.skip = true;
        }
    }
    // No stream after all: the outbox delivers the item.
    rt.agent.set_stream_active(thread_id, false);
    rescan(host, rt, thread_id);
}

/// Saves a stream's progress (best effort: a stale record only makes the outbox repeat a chunk).
async fn save_progress(rt: &SlackRuntime, record: Option<i64>, text: &str, shown_len: usize) {
    let Some(id) = record else {
        return;
    };
    let store = rt.conversations.clone();
    let text = text.to_owned();
    let saved =
        tokio::task::spawn_blocking(move || store.progress_streamed(id, &text, shown_len)).await;
    if !matches!(saved, Ok(Ok(()))) {
        tracing::debug!("Slack stream progress not saved");
    }
}

/// The item ended. Its last text goes out as an append Slack confirms (never inside the stop),
/// then the stream stops. The stream's record holds what Slack confirmed (saved around every
/// send), so the outbox posts only what Slack did not confirm, whatever happened in between.
async fn finish(host: &Host, rt: &Arc<SlackRuntime>, thread_id: &str, mut live: LiveText) {
    let Some(ts) = live.ts.clone() else {
        return;
    };
    if !live.broken && live.sent < live.text.len() {
        flush(host, rt, thread_id, &mut live).await;
    }
    stop_stream(rt, thread_id, &live, &ts).await;
    rt.agent.set_stream_active(thread_id, false);
    rescan(host, rt, thread_id);
}

/// Ends the stream in Slack (best effort: its text is already there, or the outbox posts it).
async fn stop_stream(rt: &Arc<SlackRuntime>, thread_id: &str, live: &LiveText, ts: &str) {
    let Some(target) = rt.agent.target(thread_id) else {
        return;
    };
    let Some(lease_seq) = rt.running_lease(&target.connection_id) else {
        return;
    };
    let stop = json!({
        "connectionId": target.connection_id,
        "leaseSeq": lease_seq,
        "channelId": live.channel_id,
        "ts": ts,
    });
    if let Err(err) = call(rt, "slack/stream_stop", stop).await {
        debug_failure("stream stop", rt, &target.connection_id, &err);
    }
}

/// Lines the outbox scan left while a stream was open go out now.
fn rescan(host: &Host, rt: &Arc<SlackRuntime>, thread_id: &str) {
    let host = host.clone();
    let owner = rt.clone();
    let id = thread_id.to_owned();
    rt.spawn_owned(async move { super::flow::scan_thread(&host, &owner, &id).await });
}

// ---------------------------------------------------------------------------------------------
// Session title

/// The first message of a new conversation names its Slack session (best effort: a channel
/// thread that is no agent session refuses it).
pub(crate) fn rename_session(rt: &Arc<SlackRuntime>, target: &Target, lease_seq: u64, text: &str) {
    let title = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .map(|l| goat2_contracts::text::clamp_chars(l, 80))
        .unwrap_or_default();
    if title.is_empty() {
        return;
    }
    let mut params = json!({
        "connectionId": target.connection_id,
        "leaseSeq": lease_seq,
        "channelId": target.channel_id,
        "title": title,
    });
    if let Some(ts) = target.thread_ts() {
        params["threadTs"] = json!(ts);
    }
    let owner = rt.clone();
    let connection_id = target.connection_id.clone();
    rt.spawn_owned(async move {
        if let Err(err) = call(&owner, "slack/rename_session", params).await {
            debug_failure("session title", &owner, &connection_id, &err);
        }
    });
}

// ---------------------------------------------------------------------------------------------
// Slack events: Stop, surfaces, button clicks

fn text_of<'a>(event: &'a Value, key: &str) -> Option<&'a str> {
    event
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
}

/// The conversation a Slack event is about: one per DM channel, else the thread's root.
pub(crate) fn event_conversation_key(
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

/// The event came from the bridge this host runs now (an older lease's event acts on nothing).
fn current_lease(rt: &SlackRuntime, connection_id: &str, event: &Value) -> Option<u64> {
    let running = rt.running_lease(connection_id)?;
    (event.get("leaseSeq").and_then(Value::as_u64) == Some(running)).then_some(running)
}

async fn conversation_by_key(
    rt: &SlackRuntime,
    connection_id: &str,
    key: String,
) -> Option<SlackConversation> {
    let store = rt.conversations.clone();
    let id = connection_id.to_owned();
    tokio::task::spawn_blocking(move || store.by_key(&id, &key))
        .await
        .ok()
        .and_then(Result::ok)
        .flatten()
}

/// A person the Slack auth guard allows in a channel (the same rules as their messages:
/// workspace, channel scope, `linked` policy).
pub(crate) struct Actor {
    pub linked: bool,
    pub ceiling: goat2_contracts::RuntimeMode,
}

async fn authorize(
    rt: &SlackRuntime,
    connection_id: &str,
    team_id: &str,
    channel_id: &str,
    user_id: &str,
) -> Option<Actor> {
    let manager = rt.manager.clone();
    let id = connection_id.to_owned();
    let (team, channel, user) = (
        team_id.to_owned(),
        channel_id.to_owned(),
        user_id.to_owned(),
    );
    let decision = blocking(move || {
        let config = manager
            .get_connection(&id, now_ms())?
            .ok_or_else(|| SlackManagerError::ConnectionNotFound(id.clone()))?;
        Ok(manager.auth().authorize(
            &config,
            &SlackAuthRequest {
                team_id: &team,
                channel_id: &channel,
                slack_user_id: &user,
                is_direct_message: channel.starts_with('D'),
                // Request FullAccess so `effective_runtime_mode` reports the actor's true
                // configured ceiling (`linked_ceiling` or `unlinked_runtime_mode_ceiling`).
                requested_runtime_mode: Some(goat2_contracts::RuntimeMode::FullAccess),
            },
        )?)
    })
    .await;
    match decision {
        Ok(SlackAuthDecision::Allowed {
            linked,
            effective_runtime_mode,
            ..
        }) => Some(Actor {
            linked,
            ceiling: effective_runtime_mode,
        }),
        Ok(SlackAuthDecision::Denied { reason }) => {
            tracing::debug!(connection = %connection_id, ?reason, "Slack action refused");
            None
        }
        Err(err) => {
            let err = rt.manager.redact_error(connection_id, &err.to_string());
            tracing::debug!(connection = %connection_id, %err, "Slack action not checked");
            None
        }
    }
}

/// The person pressed Stop on the agent session: the conversation's run is interrupted (its queue
/// goes on) and the status settles. Only a person the auth guard allows in that channel stops
/// anything; Slack ending a session on its own stops nothing here.
pub(crate) async fn agent_session_stopped(
    host: &Host,
    rt: &Arc<SlackRuntime>,
    connection_id: &str,
    event: &Value,
) {
    if current_lease(rt, connection_id, event).is_none() {
        return;
    }
    let (Some(team), Some(channel), Some(user)) = (
        text_of(event, "teamId"),
        text_of(event, "channelId"),
        text_of(event, "userId"),
    ) else {
        return;
    };
    let Some(key) = event_conversation_key(team, channel, text_of(event, "threadTs")) else {
        return;
    };
    let Some(conversation) = conversation_by_key(rt, connection_id, key).await else {
        return;
    };
    let Some(actor) = authorize(rt, connection_id, team, channel, user).await else {
        return;
    };
    // Match `resolve_click`: enforce the actor's ceiling atomically inside the target thread actor
    // and never let an unlinked Workspace user interrupt an elevated `full-access` session.
    let stop_ceiling = if !actor.linked && actor.ceiling == goat2_contracts::RuntimeMode::FullAccess
    {
        goat2_contracts::RuntimeMode::Auto
    } else {
        actor.ceiling
    };
    let stopped = host
        .interrupt_thread_with_ceiling(
            crate::api::InterruptArgs {
                thread_id: ThreadId::new(conversation.thread_id.clone()),
                run_id: None,
                reason: Some("Stopped in Slack".into()),
                stopped_by: Some(StoppedBy::Person),
                stop_cascade: false,
                client_request_id: None,
            },
            false,
            stop_ceiling,
        )
        .await;
    if let Err(refusal) = stopped {
        tracing::debug!(thread = %conversation.thread_id, message = %refusal.message, "Slack Stop interrupted nothing");
        if refusal.code == Reason::RuntimeModeEscalationDenied || refusal.code == Reason::NotAllowed
        {
            return;
        }
    }
    rt.agent
        .lock()
        .threads
        .entry(conversation.thread_id.clone())
        .or_default()
        .want_busy = false;
    reconcile_status(rt, &conversation.thread_id).await;
}

/// The agent's Messages tab opened, or an Assistant thread started: four starter prompts (in the
/// thread for an Assistant thread, on the tab otherwise), for a person the auth guard allows.
pub(crate) async fn surface_opened(rt: &Arc<SlackRuntime>, connection_id: &str, event: &Value) {
    let Some(lease_seq) = current_lease(rt, connection_id, event) else {
        return;
    };
    let (Some(team), Some(channel), Some(user)) = (
        text_of(event, "teamId"),
        text_of(event, "channelId"),
        text_of(event, "userId"),
    ) else {
        return;
    };
    if authorize(rt, connection_id, team, channel, user)
        .await
        .is_none()
    {
        return;
    }
    let prompts: Vec<Value> = SUGGESTED_PROMPTS
        .iter()
        .map(|(title, message)| json!({ "title": title, "message": message }))
        .collect();
    let mut params = json!({
        "connectionId": connection_id,
        "leaseSeq": lease_seq,
        "channelId": channel,
        "title": "Try asking",
        "prompts": prompts,
    });
    if text_of(event, "surface") == Some("assistant_thread")
        && let Some(ts) = text_of(event, "threadTs")
    {
        params["threadTs"] = json!(ts);
    }
    if let Err(err) = call(rt, "slack/set_suggested_prompts", params).await {
        debug_failure("suggested prompts", rt, connection_id, &err);
    }
}

// ---------------------------------------------------------------------------------------------
// Request cards

fn clamp(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max - 1).collect();
    out.push('…');
    out
}

/// Slack mrkdwn control characters (`&`, `<`, `>`).
fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn button(action_id: &str, label: &str, value: &Value, style: Option<&str>) -> Option<Value> {
    let value = value.to_string();
    if label.trim().is_empty() || value.len() > BUTTON_VALUE_LIMIT {
        return None;
    }
    let mut button = json!({
        "type": "button",
        "action_id": action_id,
        "value": value,
        "text": { "type": "plain_text", "text": clamp(label.trim(), BUTTON_TEXT_LIMIT), "emoji": false },
    });
    if let Some(style) = style {
        button["style"] = json!(style);
    }
    Some(button)
}

fn section(text: &str) -> Value {
    json!({ "type": "section", "text": { "type": "mrkdwn", "text": clamp(text, SECTION_TEXT_LIMIT) } })
}

fn questions_in(item: &TurnItem) -> Option<Vec<UserInputQuestion>> {
    match &item.body {
        TurnItemBody::UserInputRequest { questions, .. } => Some(questions.clone()),
        _ => None,
    }
}

/// All questions a request asks, from the request itself, the waiting item filed just before it
/// (`filed`, an `item.completed` line the scan read), a running item, or its restart copy.
fn questions_of(
    host: &Host,
    thread_id: &ThreadId,
    request: &RequestOpened,
    filed: Option<&TurnItem>,
) -> Option<Vec<UserInputQuestion>> {
    request
        .item
        .as_deref()
        .and_then(questions_in)
        .or_else(|| filed.and_then(questions_in))
        .or_else(|| {
            request
                .item_id
                .as_ref()
                .and_then(|id| host.running_item(thread_id, id))
                .and_then(|item| questions_in(&item))
        })
        .or_else(|| request.restart_questions.clone())
}

/// The single-choice question a request asks, when it can be answered with one row of Slack
/// buttons; multi-question, multi-select, and free-text questions return `None` here and post a
/// safe `"Needs you in GOAT"` fallback card instead.
fn question_of(
    host: &Host,
    thread_id: &ThreadId,
    request: &RequestOpened,
    filed: Option<&TurnItem>,
) -> Option<UserInputQuestion> {
    single_choice(questions_of(host, thread_id, request, filed)?)
}

fn single_choice(questions: Vec<UserInputQuestion>) -> Option<UserInputQuestion> {
    // One single-choice question maps to one row of buttons; anything else is answered in GOAT.
    match questions.as_slice() {
        [only] if !only.options.is_empty() && only.multi_select != Some(true) => Some(only.clone()),
        _ => None,
    }
}

/// Safe button-less `"Needs you in GOAT"` fallback copy for `RequestKind::Question` requests that
/// cannot be rendered as one row of Slack buttons (multi-question, multi-select, or free-text).
fn question_fallback_text(
    summary: &str,
    context: &str,
    questions: Option<&[UserInputQuestion]>,
) -> String {
    let detail = match questions {
        Some([only]) => {
            let prompt = escape(only.question.trim());
            if !prompt.is_empty() && prompt != summary {
                if summary.is_empty() {
                    prompt
                } else {
                    format!("{summary}\n{prompt}")
                }
            } else {
                summary.to_owned()
            }
        }
        Some(many) if many.len() > 1 => {
            let count = many.len();
            let first = many
                .first()
                .map(|q| escape(q.question.trim()))
                .unwrap_or_default();
            if summary.is_empty() {
                if first.is_empty() {
                    format!("{count} questions need your input.")
                } else {
                    format!("{first} (+{} more)", count - 1)
                }
            } else {
                format!("{summary} ({count} questions)")
            }
        }
        _ => summary.to_owned(),
    };
    let body = if detail.is_empty() {
        if context.is_empty() {
            "A question needs your input.".to_owned()
        } else {
            context.trim_start_matches('\n').to_owned()
        }
    } else {
        format!("{detail}{context}")
    };
    format!("*Needs you in GOAT*\n{body}\nOpen GOAT to answer and continue.")
}

/// A request's waiting item in the thread's log (a click on a card posted before a restart),
/// read backwards a page at a time like get_turn_item, at most [ITEM_SEARCH_PAGES] pages.
fn stored_item(
    store: &Arc<dyn crate::store::ThreadStore>,
    thread_id: &ThreadId,
    item_id: &goat2_contracts::ItemId,
) -> Option<TurnItem> {
    let mut before = store.last_seq(thread_id)?.saturating_add(1);
    for _ in 0..ITEM_SEARCH_PAGES {
        let (lines, more, first) = store.read_page_cursor(thread_id, before, 200).ok()?;
        if let Some(item) = lines.into_iter().rev().find_map(|line| match line.event {
            goat2_contracts::LogEvent::ItemCompleted(done) if &done.item.id == item_id => {
                Some(done.item)
            }
            _ => None,
        }) {
            return Some(item);
        }
        if !more {
            return None;
        }
        before = first.filter(|seq| *seq < before)?;
    }
    None
}

/// How far back a click looks for its question's item (pages of 200 lines).
const ITEM_SEARCH_PAGES: usize = 50;

/// Whether a request kind is posted to Slack as a safe button-less "Needs you in GOAT" notice
/// rather than interactive Slack buttons (secrets/credentials/handoffs/sign-ins must stay in GOAT).
fn is_goat_only_fallback_kind(kind: &RequestKind) -> bool {
    matches!(
        kind,
        RequestKind::Secret | RequestKind::Handoff | RequestKind::Signin | RequestKind::Resend
    )
}

/// Whether the approval request allows a session-scoped grant (`AcceptForSession`). Fails closed
/// (`false`) for code-cell approvals (`goat_call`/`goat_run`) and whenever `item` or `options` is
/// absent (e.g., CUA sensitive actions, human-pause resumes, or TCC permission asks) — only
/// exposing `AcceptForSession` when explicitly offered in the request's options.
fn approval_allows_session(request: &RequestOpened, filed: Option<&TurnItem>) -> bool {
    if request.code_cell_approval.is_some() {
        return false;
    }
    let item = request.item.as_deref().or(filed);
    match item.map(|item| &item.body) {
        Some(TurnItemBody::ApprovalRequest {
            options: Some(options),
            ..
        }) => options
            .iter()
            .any(|opt| opt.decision == goat2_contracts::ApprovalDecision::AcceptForSession),
        _ => false,
    }
}

/// The card for an open request: its text, buttons and (a question card) question. None = Slack
/// cannot post a card for it.
pub(crate) fn card_of(
    host: &Host,
    thread_id: &ThreadId,
    request: &RequestOpened,
    filed: Option<&TurnItem>,
) -> Option<(String, Vec<Value>, Option<UserInputQuestion>)> {
    let id = request.request_id.as_str();
    let context = request
        .context
        .as_deref()
        .filter(|c| !c.trim().is_empty())
        .map(|c| format!("\n{}", escape(c.trim())))
        .unwrap_or_default();
    let summary = escape(request.summary.trim());
    let mut asked = None;
    let (text, buttons): (String, Vec<Option<Value>>) = match &request.kind {
        RequestKind::Approval => {
            let mut btns = vec![button(
                ACTION_APPROVE,
                "Approve",
                &json!({ "r": id }),
                Some("primary"),
            )];
            if approval_allows_session(request, filed) {
                btns.push(button(
                    ACTION_APPROVE_SESSION,
                    "Allow for session",
                    &json!({ "r": id }),
                    None,
                ));
            }
            btns.push(button(
                ACTION_DENY,
                "Deny",
                &json!({ "r": id }),
                Some("danger"),
            ));
            (format!("*Approval needed*\n{summary}{context}"), btns)
        }
        RequestKind::Decision => (
            format!("*{summary}*{context}"),
            request
                .options
                .iter()
                .flatten()
                .enumerate()
                .map(|(n, option)| {
                    button(
                        &format!("{ACTION_OPTION}_{}", n + 1),
                        &option.label,
                        &json!({ "r": id, "c": option.id }),
                        None,
                    )
                })
                .collect(),
        ),
        RequestKind::Question => {
            let questions = questions_of(host, thread_id, request, filed);
            let interactive = questions
                .as_deref()
                .and_then(|qs| single_choice(qs.to_vec()))
                .and_then(|question| {
                    let btns: Vec<Value> = question
                        .options
                        .iter()
                        .enumerate()
                        .filter_map(|(n, option)| {
                            button(
                                &format!("{ACTION_OPTION}_{}", n + 1),
                                &option.label,
                                &json!({ "r": id, "q": question.id, "c": n }),
                                None,
                            )
                        })
                        .take(MAX_BUTTONS)
                        .collect();
                    if btns.is_empty() {
                        None
                    } else {
                        let heading = if question.header.trim().is_empty() {
                            summary.clone()
                        } else {
                            escape(question.header.trim())
                        };
                        let text = format!("*{heading}*\n{}", escape(question.question.trim()));
                        Some((text, btns, question))
                    }
                });
            match interactive {
                Some((text, btns, question)) => {
                    asked = Some(question);
                    (text, btns.into_iter().map(Some).collect())
                }
                None => (
                    question_fallback_text(&summary, &context, questions.as_deref()),
                    Vec::new(),
                ),
            }
        }
        // Safe fallback notices for requests that must be answered directly in GOAT (never solicit
        // passwords, 2FA codes, or credentials in Slack).
        RequestKind::Secret => (
            "*Needs you in GOAT*\nA secret or credential is needed to continue. Open GOAT to enter it securely — never share passwords, 2FA codes, or secrets in Slack.".to_owned(),
            Vec::new(),
        ),
        RequestKind::Handoff => (
            format!("*Needs you in GOAT*\n{summary}{context}\nOpen GOAT to take over and continue."),
            Vec::new(),
        ),
        RequestKind::Signin => (
            format!("*Needs you in GOAT*\nSign-in is required to continue: {summary}\nOpen GOAT to complete sign-in."),
            Vec::new(),
        ),
        RequestKind::Resend => (
            format!("*Needs you in GOAT*\n{summary}{context}\nOpen GOAT to review and confirm."),
            Vec::new(),
        ),
        _ => return None,
    };
    let buttons: Vec<Value> = buttons.into_iter().flatten().take(MAX_BUTTONS).collect();
    if buttons.is_empty()
        && !is_goat_only_fallback_kind(&request.kind)
        && request.kind != RequestKind::Question
    {
        return None;
    }
    Some((text, buttons, asked))
}

/// Posts a card for each open request of the conversation that has none yet: one opened now, one
/// whose earlier post surely never reached Slack, or one still open after a restart (the bridge
/// start scans every conversation). `filed` holds the waiting items the scan read.
pub(crate) fn reconcile_cards(
    host: &Host,
    rt: &Arc<SlackRuntime>,
    conversation: &SlackConversation,
    lease_seq: u64,
    open: &[RequestOpened],
    filed: &HashMap<goat2_contracts::ItemId, TurnItem>,
) {
    rt.agent.lock().carded.retain(|request_id, thread| {
        thread != &conversation.thread_id
            || open.iter().any(|r| r.request_id.as_str() == request_id)
    });
    {
        let mut inner = rt.agent.lock();
        inner.card_attempts.retain(|request_id, (thread, _)| {
            thread != &conversation.thread_id
                || open.iter().any(|r| r.request_id.as_str() == request_id)
        });
    }
    for request in open {
        if matches!(
            request.kind,
            RequestKind::Approval
                | RequestKind::Question
                | RequestKind::Decision
                | RequestKind::Secret
                | RequestKind::Handoff
                | RequestKind::Signin
                | RequestKind::Resend
        ) {
            let item = request
                .item_id
                .as_ref()
                .and_then(|id| filed.get(id))
                .cloned();
            request_opened(host, rt, conversation, lease_seq, request.clone(), item);
        }
    }
}

/// One open request's card goes to the conversation, at most once at a time.
fn request_opened(
    host: &Host,
    rt: &Arc<SlackRuntime>,
    conversation: &SlackConversation,
    lease_seq: u64,
    request: RequestOpened,
    filed: Option<TurnItem>,
) {
    let request_id = request.request_id.as_str().to_owned();
    {
        let mut inner = rt.agent.lock();
        if inner.carded.contains_key(&request_id) {
            return;
        }
        inner
            .carded
            .insert(request_id.clone(), conversation.thread_id.clone());
    }
    let (bot_name, target) = {
        let inner = rt.agent.lock();
        let state = inner.threads.get(&conversation.thread_id);
        (
            state.and_then(|s| s.bot_name.clone()),
            state.and_then(|s| s.target.clone()),
        )
    };
    let mut address = conversation.reply_address.clone();
    // In a DM the card goes to the thread the person wrote in (an agent or Assistant thread).
    if let Some(ts) = target
        .as_ref()
        .filter(|t| t.is_dm)
        .and_then(|t| t.inbound_thread_ts.clone())
    {
        address.thread_ts = Some(ts);
    }
    let host = host.clone();
    let owner = rt.clone();
    let connection_id = conversation.connection_id.clone();
    let thread_id = ThreadId::new(conversation.thread_id.clone());
    rt.spawn_owned(async move {
        let posted = post_card(
            &host,
            &owner,
            &connection_id,
            &thread_id,
            lease_seq,
            &request,
            filed,
            &address,
            bot_name,
        )
        .await;
        match posted {
            CardPost::Posted(card) => {
                {
                    let mut inner = owner.agent.lock();
                    inner.cards.insert(request_id.clone(), card.clone());
                    inner.card_attempts.remove(&request_id);
                }
                // Closed while the post was on its way (and no click is resolving it): the card
                // loses its buttons now, since the scan that read the close found no card.
                if !request_open(&host, &owner, &thread_id, &request_id).await {
                    request_resolved(&owner, &connection_id, lease_seq, &request_id);
                }
            }
            // Surely not in Slack: a scan of the conversation posts it again (any card change,
            // or this backoff, as Slack's retry-after asks), while the request is open.
            CardPost::NotSent { retry_after_ms } => {
                let attempt = {
                    let mut inner = owner.agent.lock();
                    inner.carded.remove(&request_id);
                    let entry = inner
                        .card_attempts
                        .entry(request_id.clone())
                        .or_insert_with(|| (thread_id.as_str().to_owned(), 0));
                    entry.1 += 1;
                    entry.1
                };
                let backoff = CARD_RETRY_BASE
                    .saturating_mul(1 << (attempt - 1).min(6))
                    .min(CARD_RETRY_MAX);
                let delay = retry_after_ms
                    .map(Duration::from_millis)
                    .map_or(backoff, |after| after.min(RETRY_AFTER_MAX));
                let rescan_host = host.clone();
                let rescan_rt = owner.clone();
                let id = thread_id.as_str().to_owned();
                owner.spawn_owned(async move {
                    tokio::time::sleep(delay).await;
                    super::flow::scan_thread(&rescan_host, &rescan_rt, &id).await;
                });
            }
            // Slack refused it for good, the outcome is unknown (never posted twice), or the
            // request needs GOAT to answer it.
            CardPost::Settled => {}
        }
    });
}

/// A card that surely never reached Slack is tried again on its own while its request is open
/// (and the bridge runs): 1 s doubling to at most a minute apart, or when Slack's retry-after says.
const CARD_RETRY_BASE: Duration = Duration::from_secs(1);
const CARD_RETRY_MAX: Duration = Duration::from_secs(60);
/// A safety bound on Slack's retry-after only.
const RETRY_AFTER_MAX: Duration = Duration::from_secs(60 * 60);

/// The request is still open in the thread (a fresh read of its fold).
async fn request_open(
    host: &Host,
    rt: &SlackRuntime,
    thread_id: &ThreadId,
    request_id: &str,
) -> bool {
    let reading = rt.reading_store(host.inner.store.clone());
    let tid = thread_id.clone();
    tokio::task::spawn_blocking(move || reading.store().fold(&tid))
        .await
        .ok()
        .flatten()
        .is_some_and(|fold| {
            fold.open_requests
                .iter()
                .any(|r| r.request_id.as_str() == request_id)
        })
}

pub(crate) enum CardPost {
    Posted(Card),
    NotSent { retry_after_ms: Option<u64> },
    Settled,
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn post_card(
    host: &Host,
    rt: &SlackRuntime,
    connection_id: &str,
    thread_id: &ThreadId,
    lease_seq: u64,
    request: &RequestOpened,
    filed: Option<TurnItem>,
    address: &goat2_contracts::ReplyAddress,
    bot_name: Option<String>,
) -> CardPost {
    let mut filed = filed;
    if filed.is_none()
        && request.item.is_none()
        && (request.kind == RequestKind::Question
            || (request.kind == RequestKind::Approval && request.code_cell_approval.is_none()))
        && let Some(item_id) = request.item_id.clone()
    {
        let reading = rt.reading_store(host.inner.store.clone());
        let tid = thread_id.clone();
        let lookup_id = item_id.clone();
        filed = tokio::task::spawn_blocking(move || stored_item(reading.store(), &tid, &lookup_id))
            .await
            .ok()
            .flatten()
            .or_else(|| {
                host.running_item(thread_id, &item_id)
                    .map(|item| (*item).clone())
            });
    }
    let Some((text, buttons, question)) = card_of(host, thread_id, request, filed.as_ref()) else {
        return CardPost::Settled;
    };
    let blocks = if buttons.is_empty() {
        json!([section(&text)])
    } else {
        json!([
            section(&text),
            { "type": "actions", "block_id": "goat_request", "elements": buttons },
        ])
    };
    let lead = if request.kind == RequestKind::Approval {
        "Approval needed:"
    } else if is_goat_only_fallback_kind(&request.kind)
        || (request.kind == RequestKind::Question && buttons.is_empty())
    {
        "Needs you in GOAT:"
    } else {
        "Question:"
    };
    let fallback = if request.kind == RequestKind::Secret {
        clamp(
            "Needs you in GOAT: Open GOAT to enter the requested secret securely.",
            SECTION_TEXT_LIMIT,
        )
    } else {
        clamp(
            &format!("{lead} {}", request.summary.trim()),
            SECTION_TEXT_LIMIT,
        )
    };
    let params = |text: String, username: Option<&str>| {
        let mut params = json!({
            "connectionId": connection_id,
            "leaseSeq": lease_seq,
            "replyAddress": {
                "channelId": address.channel_id,
                "threadTs": address.thread_ts,
                "teamId": address.team_id,
                "replyBroadcast": false,
            },
            "text": text,
            "blocks": blocks,
        });
        if let Some(name) = username {
            params["username"] = json!(name);
            params["iconUrl"] = json!(GOAT_ICON);
        }
        params
    };
    let customized = bot_name.is_some() && rt.agent.customize_ok(connection_id);
    let mut answer = call(
        rt,
        "slack/post",
        params(fallback.clone(), bot_name.as_deref().filter(|_| customized)),
    )
    .await;
    let refused_scope = |answer: &Result<Value, SlackTransportError>| {
        answer.as_ref().is_ok_and(|a| {
            a.get("outcome").and_then(Value::as_str) == Some("permanent")
                && a.get("code").and_then(Value::as_str) == Some("missing_scope")
        })
    };
    if customized
        && refused_scope(&answer)
        && let Some(name) = &bot_name
    {
        // No chat:write.customize: the name goes before the text (Slack posted nothing).
        rt.agent.mark_no_customize(connection_id);
        answer = call(
            rt,
            "slack/post",
            params(format!("{name}: {fallback}"), None),
        )
        .await;
    }
    match answer {
        Ok(answer) => match answer.get("outcome").and_then(Value::as_str) {
            Some("delivered") => match answer.get("ts").and_then(Value::as_str) {
                Some(ts) => CardPost::Posted(Card {
                    channel_id: address.channel_id.clone(),
                    ts: ts.to_owned(),
                    text,
                    question,
                }),
                None => CardPost::Settled,
            },
            Some("retryable") => CardPost::NotSent {
                retry_after_ms: answer.get("retryAfterMs").and_then(Value::as_u64),
            },
            outcome => {
                tracing::debug!(connection = %connection_id, ?outcome, "Slack request card not posted");
                CardPost::Settled
            }
        },
        Err(
            SlackTransportError::NotSent(_)
            | SlackTransportError::Unavailable(_)
            | SlackTransportError::Refused(_),
        ) => CardPost::NotSent {
            retry_after_ms: None,
        },
        Err(err) => {
            debug_failure("request card", rt, connection_id, &err);
            CardPost::Settled
        }
    }
}

/// A request a card was posted for closed without a click here (answered in GOAT, expired,
/// withdrawn): the card loses its buttons. A request a click is resolving is left to the click,
/// which shows its own outcome.
pub(crate) fn request_resolved(
    rt: &Arc<SlackRuntime>,
    connection_id: &str,
    lease_seq: u64,
    request_id: &str,
) {
    let card = {
        let mut inner = rt.agent.lock();
        if inner.resolving.contains(request_id) {
            return;
        }
        inner.cards.remove(request_id)
    };
    let Some(card) = card else {
        return;
    };
    let owner = rt.clone();
    let connection_id = connection_id.to_owned();
    rt.spawn_owned(async move {
        settle_card(
            &owner,
            &connection_id,
            lease_seq,
            &card.channel_id,
            &card.ts,
            Some(&card.text),
            "This request was settled in GOAT.",
        )
        .await;
    });
}

async fn settle_card(
    rt: &SlackRuntime,
    connection_id: &str,
    lease_seq: u64,
    channel_id: &str,
    ts: &str,
    card_text: Option<&str>,
    outcome: &str,
) {
    let body = match card_text {
        Some(text) => format!("{text}\n\n{outcome}"),
        None => outcome.to_owned(),
    };
    let params = json!({
        "connectionId": connection_id,
        "leaseSeq": lease_seq,
        "channelId": channel_id,
        "ts": ts,
        "text": clamp(outcome, SECTION_TEXT_LIMIT),
        "blocks": [section(&body)],
    });
    if let Err(err) = call(rt, "slack/update_message", params).await {
        debug_failure("card update", rt, connection_id, &err);
    }
}

fn is_option_action(action_id: &str) -> bool {
    action_id.strip_prefix(ACTION_OPTION).is_some_and(|rest| {
        rest.strip_prefix('_')
            .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    })
}

fn resolution(request: &RequestOpened, outcome: RequestOutcome, user: &str) -> Resolution {
    Resolution {
        request_id: request.request_id.clone(),
        outcome,
        option_id: None,
        text: None,
        answers: None,
        answered_by: Some(format!("Slack user <@{user}>")),
    }
}

/// What a click asks for, checked against the request it names. None = the click does not fit
/// the request (an approve on a question, an option the request does not offer).
fn resolution_of(
    request: &RequestOpened,
    question: Option<&UserInputQuestion>,
    action_id: &str,
    value: &Value,
    user: &str,
) -> Option<(Resolution, String)> {
    match &request.kind {
        RequestKind::Approval if action_id == ACTION_APPROVE => Some((
            resolution(request, RequestOutcome::Accept, user),
            format!("✅ Approved by <@{user}>."),
        )),
        RequestKind::Approval if action_id == ACTION_APPROVE_SESSION => Some((
            resolution(request, RequestOutcome::AcceptForSession, user),
            format!("✅ Approved for this session by <@{user}>."),
        )),
        RequestKind::Approval if action_id == ACTION_DENY => Some((
            resolution(request, RequestOutcome::Decline, user),
            format!("❌ Denied by <@{user}>."),
        )),
        RequestKind::Decision if is_option_action(action_id) => {
            let chosen = value.get("c").and_then(Value::as_str)?;
            let option = request.options.iter().flatten().find(|o| o.id == chosen)?;
            let mut decided = resolution(request, RequestOutcome::Decided, user);
            decided.option_id = Some(option.id.clone());
            Some((
                decided,
                format!("☑️ <@{user}> chose *{}*.", escape(&option.label)),
            ))
        }
        RequestKind::Question if is_option_action(action_id) => {
            let question = question?;
            if value.get("q").and_then(Value::as_str) != Some(question.id.as_str()) {
                return None;
            }
            let index = usize::try_from(value.get("c").and_then(Value::as_u64)?).ok()?;
            let option = question.options.get(index)?;
            let mut answers = serde_json::Map::new();
            answers.insert(question.id.clone(), json!(option.label));
            let mut answered = resolution(request, RequestOutcome::Answered, user);
            answered.answers = Some(answers);
            Some((
                answered,
                format!("☑️ <@{user}> answered *{}*.", escape(&option.label)),
            ))
        }
        _ => None,
    }
}

/// A Block Kit button was clicked on a request card. The click acts only when the person may act
/// in that conversation (auth guard and `linked` policy; approving needs a linked account), the
/// card's channel and thread are the conversation that owns the request, the request is still
/// open, and the conversation runs with no more access than the person's ceiling. It resolves the
/// request once, and the card then shows the outcome instead of its buttons.
pub(crate) async fn interaction(
    host: &Host,
    rt: &Arc<SlackRuntime>,
    connection_id: &str,
    event: &Value,
) {
    let Some(lease_seq) = current_lease(rt, connection_id, event) else {
        return;
    };
    let (Some(team), Some(channel), Some(user), Some(message_ts), Some(action_id), Some(raw)) = (
        text_of(event, "teamId"),
        text_of(event, "channelId"),
        text_of(event, "userId"),
        text_of(event, "messageTs"),
        text_of(event, "actionId"),
        text_of(event, "value"),
    ) else {
        return;
    };
    if action_id != ACTION_APPROVE
        && action_id != ACTION_APPROVE_SESSION
        && action_id != ACTION_DENY
        && !is_option_action(action_id)
    {
        return;
    }
    let Ok(value) = serde_json::from_str::<Value>(raw) else {
        return;
    };
    let Some(request_id) = value.get("r").and_then(Value::as_str).map(str::to_owned) else {
        return;
    };
    let Some(key) = event_conversation_key(team, channel, text_of(event, "threadTs")) else {
        return;
    };
    let Some(conversation) = conversation_by_key(rt, connection_id, key).await else {
        return;
    };
    let Some(actor) = authorize(rt, connection_id, team, channel, user).await else {
        return;
    };
    if !rt.agent.lock().resolving.insert(request_id.clone()) {
        return;
    }
    let click = Click {
        request_id: &request_id,
        action_id,
        value: &value,
        user,
    };
    let outcome = resolve_click(host, rt, &conversation, &actor, &click).await;
    let refused = matches!(outcome, Clicked::Refused);
    let (card, text) = {
        let mut inner = rt.agent.lock();
        inner.resolving.remove(&request_id);
        match outcome {
            Clicked::Resolved(text) => (inner.cards.remove(&request_id), text),
            // Settled elsewhere while a card of this host still showed buttons: the card says so.
            // A card this host already settled keeps its outcome.
            Clicked::Stale if inner.cards.contains_key(&request_id) => (
                inner.cards.remove(&request_id),
                "This request is no longer open.".to_owned(),
            ),
            Clicked::Stale | Clicked::Refused => (None, String::new()),
        }
    };
    if text.is_empty() {
        // A scan that read the request closed while this click was resolving left the card to
        // the click; a refused click hands it back.
        let thread_id = ThreadId::new(conversation.thread_id.clone());
        if refused && !request_open(host, rt, &thread_id, &request_id).await {
            request_resolved(rt, connection_id, lease_seq, &request_id);
        }
        return;
    }
    settle_card(
        rt,
        connection_id,
        lease_seq,
        channel,
        message_ts,
        card.as_ref().map(|c| c.text.as_str()),
        &text,
    )
    .await;
}

struct Click<'a> {
    request_id: &'a str,
    action_id: &'a str,
    value: &'a Value,
    user: &'a str,
}

enum Clicked {
    Resolved(String),
    Stale,
    Refused,
}

async fn resolve_click(
    host: &Host,
    rt: &SlackRuntime,
    conversation: &SlackConversation,
    actor: &Actor,
    click: &Click<'_>,
) -> Clicked {
    let thread_id = ThreadId::new(conversation.thread_id.clone());
    let reading = rt.reading_store(host.inner.store.clone());
    let tid = thread_id.clone();
    let read = tokio::task::spawn_blocking(move || {
        let store = reading.store();
        (store.card(&tid), store.fold(&tid))
    })
    .await;
    let Ok((Some(card), Some(fold))) = read else {
        return Clicked::Refused;
    };
    // The same rule as a message: no answer into a conversation that runs with more access than
    // this person's ceiling.
    let mode = card.engine.runtime_mode.clone();
    if cap_runtime_mode(&mode, &actor.ceiling) != mode {
        tracing::debug!(thread = %thread_id, "Slack click refused: the conversation runs above the person's ceiling");
        return Clicked::Refused;
    }
    let Some(request) = fold
        .open_requests
        .iter()
        .find(|r| r.request_id.as_str() == click.request_id)
    else {
        return Clicked::Stale;
    };
    if matches!(click.action_id, ACTION_APPROVE | ACTION_APPROVE_SESSION) && !actor.linked {
        tracing::debug!(thread = %thread_id, "Slack approve refused: only a linked account approves");
        return Clicked::Refused;
    }
    if click.action_id == ACTION_APPROVE_SESSION {
        if request.kind != RequestKind::Approval || request.code_cell_approval.is_some() {
            tracing::debug!(
                thread = %thread_id,
                "Slack session approve refused: request does not allow AcceptForSession"
            );
            return Clicked::Refused;
        }
        let filed = if request.item.is_none() {
            if let Some(item_id) = request.item_id.clone() {
                let reading = rt.reading_store(host.inner.store.clone());
                let tid = thread_id.clone();
                let lookup_id = item_id.clone();
                tokio::task::spawn_blocking(move || stored_item(reading.store(), &tid, &lookup_id))
                    .await
                    .ok()
                    .flatten()
                    .or_else(|| {
                        host.running_item(&thread_id, &item_id)
                            .map(|item| (*item).clone())
                    })
            } else {
                None
            }
        } else {
            None
        };
        if !approval_allows_session(request, filed.as_ref()) {
            tracing::debug!(
                thread = %thread_id,
                "Slack session approve refused: request options omit AcceptForSession"
            );
            return Clicked::Refused;
        }
    }
    let question = if request.kind == RequestKind::Question {
        question_for_click(host, rt, &thread_id, request, click.request_id).await
    } else {
        None
    };
    let Some((resolution, text)) = resolution_of(
        request,
        question.as_ref(),
        click.action_id,
        click.value,
        click.user,
    ) else {
        return Clicked::Refused;
    };
    match ask(host, &thread_id, |tx| Msg::Resolve(resolution, tx)).await {
        Ok(()) => Clicked::Resolved(text),
        Err(refusal)
            if refusal.code == Reason::RequestNotFound || refusal.code == Reason::NotAllowed =>
        {
            Clicked::Stale
        }
        Err(refusal) => {
            tracing::debug!(thread = %thread_id, message = %refusal.message, "Slack click not resolved");
            Clicked::Refused
        }
    }
}

/// The question a click answers: the one its card was posted with, else (a card from before a
/// restart) the request's own copy or its waiting item in the log.
async fn question_for_click(
    host: &Host,
    rt: &SlackRuntime,
    thread_id: &ThreadId,
    request: &RequestOpened,
    request_id: &str,
) -> Option<UserInputQuestion> {
    let posted = rt
        .agent
        .lock()
        .cards
        .get(request_id)
        .and_then(|c| c.question.clone());
    if posted.is_some() {
        return posted;
    }
    if let Some(question) = question_of(host, thread_id, request, None) {
        return Some(question);
    }
    let item_id = request.item_id.clone()?;
    let reading = rt.reading_store(host.inner.store.clone());
    let tid = thread_id.clone();
    let filed = tokio::task::spawn_blocking(move || stored_item(reading.store(), &tid, &item_id))
        .await
        .ok()
        .flatten()?;
    single_choice(questions_in(&filed)?)
}

#[cfg(test)]
mod unit {
    use super::*;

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
    fn button_labels_and_values_are_bounded_like_v1() {
        let long = "x".repeat(200);
        let b = button(ACTION_APPROVE, &long, &json!({ "r": "req" }), None).unwrap();
        let label = b["text"]["text"].as_str().unwrap();
        assert_eq!(label.chars().count(), BUTTON_TEXT_LIMIT);
        assert!(label.ends_with('…'));
        assert_eq!(b["text"]["emoji"], false);
        assert!(
            button(
                ACTION_APPROVE,
                "ok",
                &json!({ "r": "x".repeat(2100) }),
                None
            )
            .is_none()
        );
        assert_eq!(escape("a <b> & c"), "a &lt;b&gt; &amp; c");
        assert!(is_option_action("goat_request_option_3"));
        assert!(!is_option_action("goat_request_option"));
        assert!(!is_option_action("goat_request_option_x"));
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

    #[test]
    fn slack_fallback_cards_and_accept_for_session_resolution() {
        let make_req = |kind: &str, summary: &str| -> RequestOpened {
            serde_json::from_value(json!({
                "requestId": "req-1",
                "runId": "run-1",
                "itemId": null,
                "kind": kind,
                "summary": summary,
                "context": "ctx details",
            }))
            .unwrap()
        };
        let approval = make_req("approval", "Run cargo test");
        let (res, msg) =
            resolution_of(&approval, None, ACTION_APPROVE_SESSION, &json!({}), "U1").unwrap();
        assert_eq!(res.outcome, RequestOutcome::AcceptForSession);
        assert!(msg.contains("session"), "{msg}");

        for (kind_str, kind) in [
            ("secret", RequestKind::Secret),
            ("handoff", RequestKind::Handoff),
            ("signin", RequestKind::Signin),
            ("resend", RequestKind::Resend),
        ] {
            assert!(is_goat_only_fallback_kind(&kind));
            assert!(
                resolution_of(
                    &make_req(kind_str, "Sensitive"),
                    None,
                    ACTION_APPROVE,
                    &json!({}),
                    "U1"
                )
                .is_none(),
                "fallback kinds must never accept Slack approve clicks"
            );
        }

        let suppressed_item = TurnItem {
            id: goat2_contracts::ItemId::new("it-1"),
            thread_id: ThreadId::new("t-1"),
            run_id: None,
            provider_thread_id: None,
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 0,
            status: goat2_contracts::TurnItemStatus::Waiting,
            title: None,
            started_at: None,
            completed_at: None,
            updated_at: "2026-12-06T00:00:00Z".into(),
            body: TurnItemBody::ApprovalRequest {
                request_id: goat2_contracts::RequestId::new("req-1"),
                request_kind: goat2_contracts::ProviderRequestKind::Command,
                prompt: Some("goat_call".into()),
                reason: None,
                options: Some(vec![
                    goat2_contracts::ApprovalOption {
                        decision: goat2_contracts::ApprovalDecision::Accept,
                        label: "Approve".into(),
                        warning: None,
                    },
                    goat2_contracts::ApprovalOption {
                        decision: goat2_contracts::ApprovalDecision::Decline,
                        label: "Decline".into(),
                        warning: None,
                    },
                ]),
            },
        };
        assert!(!approval_allows_session(&approval, Some(&suppressed_item)));
        // Fail closed when item or options is None (CUA sensitive actions, human-pause resumes,
        // TCC permission asks, or item-less approvals).
        assert!(!approval_allows_session(&approval, None));

        let mut no_options_item = suppressed_item.clone();
        no_options_item.body = TurnItemBody::ApprovalRequest {
            request_id: goat2_contracts::RequestId::new("req-1"),
            request_kind: goat2_contracts::ProviderRequestKind::Command,
            prompt: Some("cua_action".into()),
            reason: None,
            options: None,
        };
        assert!(!approval_allows_session(&approval, Some(&no_options_item)));

        let mut session_allowed_item = suppressed_item.clone();
        session_allowed_item.body = TurnItemBody::ApprovalRequest {
            request_id: goat2_contracts::RequestId::new("req-1"),
            request_kind: goat2_contracts::ProviderRequestKind::Command,
            prompt: Some("Run cargo test".into()),
            reason: None,
            options: Some(vec![
                goat2_contracts::ApprovalOption {
                    decision: goat2_contracts::ApprovalDecision::Accept,
                    label: "Approve".into(),
                    warning: None,
                },
                goat2_contracts::ApprovalOption {
                    decision: goat2_contracts::ApprovalDecision::AcceptForSession,
                    label: "Allow for session".into(),
                    warning: None,
                },
                goat2_contracts::ApprovalOption {
                    decision: goat2_contracts::ApprovalDecision::Decline,
                    label: "Decline".into(),
                    warning: None,
                },
            ]),
        };
        assert!(approval_allows_session(
            &approval,
            Some(&session_allowed_item)
        ));

        let mut code_cell_req = approval.clone();
        code_cell_req.code_cell_approval = Some(Box::new(goat2_contracts::CodeCellApprovalMeta {
            cell_id: "cell-1".into(),
            lineage_id: "lin-1".into(),
            blocked_step: 1,
            blocked_path: "goat_run".into(),
            blocked_line: None,
            blocked_args_summary: None,
            completed_steps: Vec::new(),
            script_blob_id: None,
        }));
        assert!(!approval_allows_session(&code_cell_req, None));
        assert!(!approval_allows_session(
            &code_cell_req,
            Some(&session_allowed_item)
        ));
    }
}
