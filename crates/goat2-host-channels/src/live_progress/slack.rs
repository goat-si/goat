//! Slack progress: a status text in the thread, and one message with the plan and the Stop button. The same for personal
//! bots and one-click, which differ only in [hop].

#[path = "hop_slack.rs"]
pub(crate) mod hop;
#[path = "slack_stop.rs"]
pub(crate) mod stop;
#[path = "slack_stream.rs"]
pub(crate) mod stream;

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::ThreadId;
use serde_json::{Value, json};

use super::{Cadence, LiveChange, LiveHandle, LiveTransport, Outcome};
use crate::slack_agent::cards::{button, clamp};
use crate::slack_agent::{AgentState, GOAT_ICON, SECTION_TEXT_LIMIT, Shown, Target};
use crate::slack_native::validate::is_slack_ts;
use crate::slack_transport::SlackTransportError;
use crate::unified_manager::now_ms;
use hop::SlackHop;
use stop::{ACTION_STOP, SlackTurns};

pub(crate) const PLATFORM: &str = "slack";
/// A failed call that is safe to repeat waits this long.
const RETRY: Duration = Duration::from_secs(2);
/// Slack's limit of one loading message.
const LOADING_CHARS: usize = 50;
/// The bot token no longer works.
const AUTH_ERRORS: [&str; 6] = [
    "invalid_auth",
    "not_authed",
    "account_inactive",
    "token_revoked",
    "token_expired",
    "org_login_required",
];

/// One turn's place in Slack. Its Stop button dies with it.
pub(crate) struct SlackTarget {
    pub(crate) hop: SlackHop,
    pub(crate) agent: Arc<AgentState>,
    pub(crate) turns: Arc<SlackTurns>,
    /// The turn's id in [SlackTurns].
    pub(crate) id: u64,
    pub(crate) token: String,
    pub(crate) thread: ThreadId,
    pub(crate) target: Target,
    pub(crate) shown: Mutex<Shown>,
}

impl Drop for SlackTarget {
    fn drop(&mut self) {
        self.turns.remove(self.id, now_ms());
    }
}

impl SlackTarget {
    async fn call(&self, method: &str, mut params: Value) -> Result<Value, SlackTransportError> {
        params["channelId"] = json!(self.target.channel_id);
        self.hop
            .call(&self.target.connection_id, method, params)
            .await
    }

    fn shown(&self) -> MutexGuard<'_, Shown> {
        self.shown.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The bound bot's name, and whether Slack lets the message carry it as its author.
    fn author(&self) -> (Option<String>, bool) {
        let name = {
            let inner = self.agent.lock();
            let state = inner.threads.get(self.thread.as_str());
            state.and_then(|s| s.bot_name.clone())
        };
        (name, self.agent.customize_ok(&self.target.connection_id))
    }

    /// Text and blocks of the message. The section is plain text: a plan step can neither mention, link nor format.
    /// The notification text has the first line only.
    fn body(&self, text: &str, live: bool) -> Value {
        let text = match self.author() {
            (Some(name), false) => format!("{name}: {text}"),
            _ => text.to_owned(),
        };
        let shown = clamp(&text, SECTION_TEXT_LIMIT);
        let mut blocks = vec![json!({
            "type": "section",
            "text": {"type": "plain_text", "text": shown, "emoji": false},
        })];
        if live && let Some(stop) = button(ACTION_STOP, "Stop", &json!({"t": self.token}), None) {
            blocks.push(json!({"type": "actions", "elements": [stop]}));
        }
        json!({"text": text.lines().next().unwrap_or_default(), "blocks": blocks})
    }

    async fn post(&self, text: &str) -> Result<Value, SlackTransportError> {
        let mut params = self.body(text, true);
        if let Some(ts) = self.target.thread_ts() {
            params["threadTs"] = json!(ts);
        }
        if let (Some(name), true) = self.author() {
            params["username"] = json!(name);
            params["iconUrl"] = json!(GOAT_ICON);
        }
        self.call("slack/tool_post", params).await
    }

    /// The phase text, or a mark without text where Slack has none.
    async fn show(&self, text: &str) -> Outcome {
        if !self.turns.owns_place(self.id) {
            return Outcome::Done(());
        }
        if let Some(ts) = self.target.thread_ts() {
            let status = clamp(text, LOADING_CHARS);
            let params = json!({
                "mode": "assistant", "threadTs": ts, "status": status, "loadingMessages": [status],
            });
            match outcome(self.call("slack/set_status", params).await, true) {
                Outcome::Done(_) => {
                    *self.shown() = Shown::Assistant {
                        channel_id: self.target.channel_id.clone(),
                        thread_ts: ts.to_owned(),
                    };
                    return Outcome::Done(());
                }
                Outcome::Refused => {}
                other => return other.map(|_| ()),
            }
        }
        self.mark().await;
        Outcome::Refused
    }

    /// The session's own busy sign, else an `eyes` reaction on the person's message. A slash command has no message.
    async fn mark(&self) {
        let ts = &self.target.message_ts;
        if *self.shown() != Shown::Idle || !is_slack_ts(ts) {
            return;
        }
        let (channel_id, thread) = (self.target.channel_id.clone(), self.target.thread_ts());
        // Each counts as shown from before its call until Slack refuses it: a call that never answers may have left it.
        *self.shown() = Shown::Agent {
            channel_id: channel_id.clone(),
            thread_ts: thread.map(str::to_owned),
        };
        match outcome(self.session("processing", thread).await, true) {
            Outcome::Refused => {}
            Outcome::Done(_) | Outcome::RetryAfter(_) => return,
            _ => {
                *self.shown() = Shown::Idle;
                return;
            }
        }
        *self.shown() = Shown::Eyes {
            channel_id,
            ts: ts.clone(),
        };
        let eyes = outcome(self.eyes("add", ts).await, true);
        if !matches!(eyes, Outcome::Done(_) | Outcome::RetryAfter(_)) {
            *self.shown() = Shown::Idle;
        }
    }

    async fn session(
        &self,
        status: &str,
        thread_ts: Option<&str>,
    ) -> Result<Value, SlackTransportError> {
        let mut params = json!({"mode": "agent", "status": status});
        if let Some(ts) = thread_ts {
            params["threadTs"] = json!(ts);
        }
        self.call("slack/set_status", params).await
    }

    async fn eyes(&self, action: &str, ts: &str) -> Result<Value, SlackTransportError> {
        let params = json!({"action": action, "timestamp": ts, "name": "eyes"});
        self.call("slack/react", params).await
    }

    /// Takes away what this turn showed, unless a newer turn shows its own there.
    async fn clear(&self) -> Outcome {
        let shown = std::mem::take(&mut *self.shown());
        let answer = match &shown {
            Shown::Idle => return Outcome::Done(()),
            Shown::Eyes { ts, .. } if self.turns.owns_message(self.id) => {
                self.eyes("remove", ts).await
            }
            Shown::Agent { thread_ts, .. } if self.turns.owns_place(self.id) => {
                self.session("active", thread_ts.as_deref()).await
            }
            Shown::Assistant { thread_ts, .. } if self.turns.owns_place(self.id) => {
                let params = json!({"mode": "assistant", "threadTs": thread_ts, "status": ""});
                self.call("slack/set_status", params).await
            }
            _ => return Outcome::Done(()),
        };
        let cleared = outcome(answer, true).map(|_| ());
        if matches!(cleared, Outcome::RetryAfter(_) | Outcome::HopUnavailable) {
            *self.shown() = shown;
        }
        cleared
    }
}

#[async_trait]
impl LiveTransport for SlackTarget {
    /// Slack's limits are per workspace, so both modes write at the same pace.
    fn cadence(&self) -> Cadence {
        Cadence {
            typing: Duration::from_secs(90),
            typing_with_message: false,
            first_message: Duration::from_secs(1),
            edit: Duration::from_secs(3),
        }
    }

    fn set_active(&self, active: bool) {
        self.turns.set_active(self.id, active);
    }

    /// Slack has no typing sign for bots: the status text takes its place.
    async fn send_typing(&self) -> Outcome {
        Outcome::Refused
    }

    fn shows_status(&self) -> bool {
        true
    }

    async fn set_status(&self, text: Option<&str>) -> Outcome {
        let Some(place) = self.turns.place(self.id) else {
            return Outcome::Refused;
        };
        let _one = place.lock().await;
        match text {
            Some(text) => self.show(text).await,
            None => self.clear().await,
        }
    }

    fn asks_here(&self) -> bool {
        self.hop.answers_here()
    }

    async fn post_or_stream(&self, text: &str) -> Outcome<LiveHandle> {
        let mut answer = self.post(text).await;
        let named = matches!(self.author(), (Some(_), true));
        if named && matches!(&answer, Err(err) if err.slack_error() == Some("missing_scope")) {
            self.agent.mark_no_customize(&self.target.connection_id);
            answer = self.post(text).await;
        }
        match outcome(answer, false) {
            Outcome::Done(answer) => match answer["ts"].as_str() {
                Some(ts) => {
                    self.turns.set_message(self.id, ts);
                    Outcome::Done(LiveHandle(ts.to_owned()))
                }
                // Accepted without an id: it cannot be edited or deleted.
                None => Outcome::Ambiguous,
            },
            other => other.map(|_| LiveHandle(String::new())),
        }
    }

    async fn edit_or_delete(&self, handle: &LiveHandle, change: LiveChange) -> Outcome {
        let (method, mut params) = match change {
            LiveChange::Edit(text) => ("slack/update_message", self.body(&text, true)),
            LiveChange::Close(text) => ("slack/update_message", self.body(&text, false)),
            LiveChange::Delete => ("slack/delete_message", json!({})),
        };
        params["ts"] = json!(handle.0);
        outcome(self.call(method, params).await, true).map(|_| ())
    }
}

/// What a call's answer means. `repeatable`: sending it twice does no harm.
fn outcome(answer: Result<Value, SlackTransportError>, repeatable: bool) -> Outcome<Value> {
    use SlackTransportError as E;
    let err = match answer {
        Ok(value) => return Outcome::Done(value),
        Err(err) => err,
    };
    match err {
        E::NotSent(_) | E::Unavailable(_) | E::Refused(_) => Outcome::HopUnavailable,
        E::RateLimited { retry_after_ms, .. } => {
            Outcome::RetryAfter(retry_after_ms.map_or(RETRY, Duration::from_millis))
        }
        E::Slack { slack_error, .. } => match slack_error.as_str() {
            code if AUTH_ERRORS.contains(&code) => Outcome::AuthRejected,
            "message_not_found" => Outcome::Gone,
            _ => Outcome::Refused,
        },
        E::Failed { code, .. } if code == "bad_request" => Outcome::Refused,
        _ if repeatable => Outcome::RetryAfter(RETRY),
        _ => Outcome::Ambiguous,
    }
}

#[cfg(test)]
#[path = "slack_tests.rs"]
mod tests;
