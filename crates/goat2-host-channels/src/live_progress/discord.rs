//! Discord progress: typing, and one message with the Stop button. A slash command shows it in its own reply, which the
//! answer then takes over; a normal message gets a message of its own. The same for personal bots and one-click.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use zeroize::Zeroizing;

use super::hop_discord::DiscordHop;
use super::ledger::Posted;
use super::render::{self, Closing};
use super::telegram::StopButton;
use super::{
    Cadence, HopError, Lang, LiveChange, LiveHandle, LiveProgress, LiveTransport, Outcome,
};
use crate::discord::{
    DiscordLiveCall, DiscordReplySlot, EPHEMERAL, SILENT, SendOutcome, allowed_mentions_none,
};
use crate::telegram::TELEGRAM_STOP_CALLBACK_PREFIX;
use crate::unified_manager::now_ms;

pub(crate) const PLATFORM: &str = "discord";
/// A failed call that is safe to repeat waits this long.
const RETRY: Duration = Duration::from_secs(2);
/// An answer waits at most this long for a progress write in the same message.
const WRITE_MAX: Duration = Duration::from_secs(5);
/// A chat only the interaction reaches gets its last words this long before the token ends.
const LAST_WORDS_MS: u64 = 90_000;
const UNKNOWN_MESSAGE: &str = "10008";

/// The message a slash command is answered in ("@original"). Progress shows there until an answer takes it, and never
/// touches it again.
#[derive(Default)]
pub(crate) struct OriginalReply {
    /// Held during every write of the message.
    writing: Arc<tokio::sync::Mutex<()>>,
    state: Mutex<ReplyState>,
}

#[derive(Default)]
struct ReplyState {
    /// The progress message in it.
    progress: Option<Posted>,
    /// The answer is in it, or may be.
    answered: bool,
    /// Progress wrote its last words, or it is gone: answers go into follow-up messages.
    closed: bool,
    /// A progress write got no clear answer and may still land. Later writes do not change that.
    unsettled: bool,
    /// [clear_reply] was tried.
    cleared: bool,
}

/// Where an answer goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AnswerIn {
    Reply,
    FollowUp,
}

impl OriginalReply {
    fn state(&self) -> MutexGuard<'_, ReplyState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// No answer can go into it any more.
    pub(crate) fn spent(&self) -> bool {
        let state = self.state();
        state.answered || state.closed
    }

    pub(crate) fn shows(&self, message: &str) -> bool {
        let state = self.state();
        state
            .progress
            .as_ref()
            .is_some_and(|row| row.message == message)
    }

    /// Holds the reply for one part of an answer, after the progress write in flight.
    pub(crate) async fn hold(self: Arc<Self>, live: Arc<LiveProgress>) -> AnswerClaim {
        let writing = self.writing.clone().lock_owned().await;
        AnswerClaim {
            reply: self,
            live,
            wrote: false,
            _writing: writing,
        }
    }
}

/// While it lives, progress does not write the reply.
pub(crate) struct AnswerClaim {
    reply: Arc<OriginalReply>,
    live: Arc<LiveProgress>,
    wrote: bool,
    _writing: tokio::sync::OwnedMutexGuard<()>,
}

impl AnswerClaim {
    /// Whether the reply needs [clear_reply] before the answer: its first progress write may still land, and Discord puts
    /// the first follow-up into a reply that shows nothing yet. True once.
    pub(crate) fn needs_clearing(&self) -> bool {
        let mut state = self.reply.state();
        let needed = state.unsettled && !state.answered && state.progress.is_none();
        needed && !std::mem::replace(&mut state.cleared, true)
    }

    /// Called right before the answer is sent. If its sender is cancelled, the reply counts as answered: neither progress
    /// nor a clean-up may destroy an answer that arrived.
    pub(crate) fn begin(&mut self) -> AnswerIn {
        let mut state = self.reply.state();
        if state.unsettled && !state.answered {
            state.closed = true;
        }
        if state.answered || state.closed {
            return AnswerIn::FollowUp;
        }
        if let Some(row) = &state.progress
            && !self.live.disown(row)
        {
            state.closed = true;
            return AnswerIn::FollowUp;
        }
        state.answered = true;
        self.wrote = true;
        AnswerIn::Reply
    }

    /// Discord refused the answer, so the reply still shows what it did.
    pub(crate) fn refused(&mut self) {
        if std::mem::take(&mut self.wrote) {
            let mut state = self.reply.state();
            state.answered = false;
            if let Some(row) = &state.progress {
                self.live.remember(row);
            }
        }
    }

    /// Someone deleted the reply.
    pub(crate) fn gone(&mut self) {
        self.wrote = false;
        let mut state = self.reply.state();
        (state.answered, state.closed) = (false, true);
    }
}

/// How a turn reaches the reply of its slash command.
#[derive(Clone)]
pub(crate) struct CommandReply {
    pub(crate) application: String,
    pub(crate) token: Zeroizing<String>,
    pub(crate) scope: String,
    pub(crate) expires_at_ms: u64,
    pub(crate) original: Arc<OriginalReply>,
}

impl CommandReply {
    pub(crate) fn slot(&self) -> DiscordReplySlot<'_> {
        DiscordReplySlot {
            application: &self.application,
            token: &self.token,
            scope: &self.scope,
        }
    }

    fn left_ms(&self) -> u64 {
        self.expires_at_ms.saturating_sub(now_ms())
    }
}

/// A chat, as the ledger keeps it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Place {
    pub(crate) direct: bool,
    /// The channel, thread or direct message channel.
    pub(crate) channel: String,
}

impl Place {
    pub(crate) fn address(&self) -> String {
        let kind = if self.direct { "dm:" } else { "" };
        format!("{kind}{}", self.channel)
    }

    pub(crate) fn parse(address: &str) -> Self {
        let direct = address.strip_prefix("dm:");
        Self {
            direct: direct.is_some(),
            channel: direct.unwrap_or(address).to_owned(),
        }
    }
}

pub(crate) struct DiscordTarget {
    pub(crate) hop: DiscordHop,
    pub(crate) connection: String,
    pub(crate) place: Place,
    pub(crate) reply: Option<CommandReply>,
    pub(crate) stop: Option<StopButton>,
    pub(crate) lang: Lang,
    /// The run goes on, so its answer is still to come.
    pub(crate) active: AtomicBool,
    /// Finds the reply that shows a message, for a clean-up that did not post it.
    pub(crate) find_reply: Option<FindReply>,
}

pub(crate) type FindReply = Arc<dyn Fn(&str) -> Option<CommandReply> + Send + Sync>;

impl DiscordTarget {
    async fn call(
        &self,
        call: DiscordLiveCall<'_>,
        body: &Value,
    ) -> Result<Option<String>, HopError> {
        let needs_way_in = !matches!(
            call,
            DiscordLiveCall::EditOriginal(_)
                | DiscordLiveCall::DeleteOriginal(_)
                | DiscordLiveCall::FollowUp(_)
        );
        if needs_way_in && !self.hop.reaches(&self.connection, self.place.direct) {
            return Err(HopError::Forbidden);
        }
        self.hop.call(&self.connection, call, body).await
    }

    /// Discord keeps the buttons of an edit that names none, so every text says which it has.
    fn body(&self, text: &str, live: bool) -> Value {
        let components = match &self.stop {
            Some(stop) if live => json!([{"type": 1, "components": [{
                "type": 2, "style": 2, "label": "Stop",
                "custom_id": format!("{TELEGRAM_STOP_CALLBACK_PREFIX}{}", stop.token),
            }]}]),
            _ => json!([]),
        };
        json!({"content": plain(text), "components": components, "allowed_mentions": allowed_mentions_none()})
    }

    fn ended(&self) -> Value {
        self.body(render::closing(Closing::Ended, self.lang), false)
    }

    /// The slash command's reply while its token works.
    fn open_reply(&self) -> Option<&CommandReply> {
        self.reply.as_ref().filter(|reply| reply.left_ms() > 0)
    }

    /// One write of the command's reply, whose lock the caller holds.
    async fn write_reply(
        &self,
        original: &OriginalReply,
        call: DiscordLiveCall<'_>,
        body: &Value,
    ) -> Outcome<Option<String>> {
        let before = std::mem::replace(&mut original.state().unsettled, true);
        let answer = tokio::time::timeout(WRITE_MAX, self.call(call, body))
            .await
            .unwrap_or(Err(HopError::Unknown));
        let unknown = matches!(
            &answer,
            Err(HopError::Unknown | HopError::Platform { status: 500.., .. })
        );
        original.state().unsettled = before || unknown;
        outcome(answer, true)
    }

    /// A change of the progress message in the command's reply.
    async fn change_reply(
        &self,
        reply: &CommandReply,
        message: &str,
        change: LiveChange,
    ) -> Outcome {
        let original = &*reply.original;
        let _writing = original.writing.lock().await;
        let (answered, free) = {
            let state = original.state();
            (state.answered, !state.closed && !state.unsettled)
        };
        let open = reply.left_ms() > 0;
        if answered {
            return match change {
                LiveChange::Edit(_) => Outcome::Gone,
                LiveChange::Close(text) if open => {
                    let body = self.body(&text, false);
                    let call = self.call(DiscordLiveCall::FollowUp(reply.slot()), &body);
                    match tokio::time::timeout(WRITE_MAX, call).await {
                        // It may have arrived: once is enough.
                        Err(_) | Ok(Err(HopError::Unknown)) => Outcome::Done(()),
                        Ok(answer) => outcome(answer, true).map(|_| ()),
                    }
                }
                LiveChange::Close(_) | LiveChange::Delete => Outcome::Done(()),
            };
        }
        let awaits_answer = open && free && self.active.load(Ordering::SeqCst);
        let (body, delete, last) = match change {
            LiveChange::Edit(_)
                if reply.left_ms() < LAST_WORDS_MS
                    && !self.hop.reaches(&self.connection, self.place.direct) =>
            {
                (
                    self.body(render::still_running(self.lang), false),
                    false,
                    false,
                )
            }
            LiveChange::Edit(text) => (self.body(&text, true), false, false),
            LiveChange::Close(text) => (self.body(&text, false), false, true),
            // The answer of this command may still come: leave it its place.
            LiveChange::Delete if awaits_answer => (self.ended(), false, false),
            LiveChange::Delete => (self.ended(), true, true),
        };
        let channel = &self.place.channel;
        let call = match (open, delete) {
            (true, false) => DiscordLiveCall::EditOriginal(reply.slot()),
            (true, true) => DiscordLiveCall::DeleteOriginal(reply.slot()),
            (false, false) => DiscordLiveCall::Edit { channel, message },
            (false, true) => DiscordLiveCall::Delete { channel, message },
        };
        let changed = self.write_reply(original, call, &body).await.map(|_| ());
        if changed == Outcome::Gone || (last && changed == Outcome::Done(())) {
            original.state().closed = true;
        }
        changed
    }
}

#[async_trait]
impl LiveTransport for DiscordTarget {
    fn cadence(&self) -> Cadence {
        self.hop.cadence(&self.connection, self.place.direct)
    }

    fn set_active(&self, active: bool) {
        self.active.store(active, Ordering::SeqCst);
        if let Some(stop) = &self.stop {
            stop.turns.set_active(stop.turn, active);
        }
    }

    fn shows_progress(&self, handle: &LiveHandle) -> bool {
        let reply = self.reply.as_ref();
        !reply
            .is_some_and(|reply| reply.original.shows(&handle.0) && reply.original.state().answered)
    }

    async fn send_typing(&self) -> Outcome {
        let channel = &self.place.channel;
        let answer = self
            .call(DiscordLiveCall::Typing { channel }, &Value::Null)
            .await;
        outcome(answer, true).map(|_| ())
    }

    async fn post_or_stream(&self, text: &str) -> Outcome<LiveHandle> {
        let mut body = self.body(text, true);
        let posted = if let Some(reply) = self.open_reply() {
            let _writing = reply.original.writing.lock().await;
            if reply.original.spent() {
                return Outcome::Refused;
            }
            let call = DiscordLiveCall::EditOriginal(reply.slot());
            let posted = self.write_reply(&reply.original, call, &body).await;
            if let Outcome::Done(Some(id)) = &posted {
                reply.original.state().progress = Some(Posted {
                    platform: PLATFORM,
                    connection: self.connection.clone(),
                    channel: self.place.address(),
                    message: id.clone(),
                });
            }
            posted
        } else {
            body["flags"] = json!(SILENT);
            let channel = &self.place.channel;
            outcome(
                self.call(DiscordLiveCall::Post { channel }, &body).await,
                false,
            )
        };
        match posted {
            Outcome::Done(Some(id)) => Outcome::Done(LiveHandle(id)),
            // Accepted without an id: it cannot be edited or deleted.
            Outcome::Done(None) => Outcome::Ambiguous,
            other => other.map(|_| LiveHandle(String::new())),
        }
    }

    async fn edit_or_delete(&self, handle: &LiveHandle, change: LiveChange) -> Outcome {
        let message = handle.0.as_str();
        let found = self.find_reply.as_ref().and_then(|find| find(message));
        if let Some(reply) = self.reply.as_ref().or(found.as_ref())
            && reply.original.shows(message)
        {
            return self.change_reply(reply, message, change).await;
        }
        let channel = &self.place.channel;
        let (call, body) = match change {
            LiveChange::Edit(text) => (
                DiscordLiveCall::Edit { channel, message },
                self.body(&text, true),
            ),
            LiveChange::Close(text) => (
                DiscordLiveCall::Edit { channel, message },
                self.body(&text, false),
            ),
            LiveChange::Delete => (DiscordLiveCall::Delete { channel, message }, self.ended()),
        };
        outcome(self.call(call, &body).await, true).map(|_| ())
    }
}

fn note(text: &str) -> Value {
    json!({"content": text, "components": [], "allowed_mentions": allowed_mentions_none()})
}

/// Deletes a reply that shows nothing yet, or writes the closing text where the bridge cannot delete.
pub(crate) async fn clear_reply(hop: &DiscordHop, connection: &str, reply: &CommandReply) {
    let body = note(render::closing(Closing::Ended, Lang::default()));
    let call = hop.call(
        connection,
        DiscordLiveCall::DeleteOriginal(reply.slot()),
        &body,
    );
    if !matches!(tokio::time::timeout(WRITE_MAX, call).await, Ok(Ok(_))) {
        tracing::debug!(connection, "slash command reply not cleared");
    }
}

/// A private answer to the person who pressed a button.
pub(crate) async fn whisper(hop: &DiscordHop, connection: &str, reply: &CommandReply, text: &str) {
    let mut body = note(text);
    body["flags"] = json!(EPHEMERAL);
    let call = DiscordLiveCall::FollowUp(reply.slot());
    if let Err(err) = hop.call(connection, call, &body).await {
        tracing::debug!(connection, ?err, "stop answer not delivered");
    }
}

/// Step text is the model's: it must not format, mention or link.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | '*' | '_' | '~' | '`' | '|' | '[' | ']' | '<') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// What Discord answered a direct call with.
pub(super) fn read_direct(answer: SendOutcome) -> Result<Option<String>, HopError> {
    match answer {
        SendOutcome::Delivered { message_id } => Ok((!message_id.is_empty()).then_some(message_id)),
        SendOutcome::Retryable { retry_after_ms, .. } => Err(HopError::NotSent(Some(
            Duration::from_millis(retry_after_ms),
        ))),
        SendOutcome::Permanent { status, code, .. } => Err(HopError::Platform {
            status,
            detail: code.unwrap_or_default().to_string(),
            retry_after: None,
        }),
        SendOutcome::Ambiguous { .. } => Err(HopError::Unknown),
    }
}

/// What a call's answer means. `repeatable`: sending it twice does no harm.
fn outcome(answer: Result<Option<String>, HopError>, repeatable: bool) -> Outcome<Option<String>> {
    let unknown = if repeatable {
        Outcome::RetryAfter(RETRY)
    } else {
        Outcome::Ambiguous
    };
    match answer {
        Ok(id) => Outcome::Done(id),
        Err(HopError::NotSent(None)) => Outcome::HopUnavailable,
        Err(HopError::NotSent(Some(wait))) => Outcome::RetryAfter(wait),
        Err(HopError::Forbidden) => Outcome::Refused,
        Err(HopError::Unknown) => unknown,
        Err(HopError::Platform {
            status,
            detail,
            retry_after,
        }) => match (status, retry_after) {
            (429, wait) => Outcome::RetryAfter(wait.unwrap_or(RETRY)),
            (500.., _) => unknown,
            (_, Some(wait)) => Outcome::RetryAfter(wait),
            (401, _) => Outcome::AuthRejected,
            _ if detail == UNKNOWN_MESSAGE => Outcome::Gone,
            _ => Outcome::Refused,
        },
    }
}

#[cfg(test)]
#[path = "discord_tests.rs"]
mod tests;
