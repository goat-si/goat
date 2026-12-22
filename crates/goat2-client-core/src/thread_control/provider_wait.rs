//! The notice for a run that waits on its model (ThreadCard.providerWait), in the words of
//! apps/mobile/src/features/threads/providerWait.ts and apps/web/src/composer/providerWait.ts.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::resend_fold_types::{json_str_trimmed, json_u64};
use super::{MAX_MODEL_SWITCH_JSON_BYTES, ThreadControlError, check_json_size};
use crate::domains::conversation_find::parse_iso8601_timestamp_ms;

/// The host stamps since a few milliseconds before it writes the event's line, so only a change
/// later than this counts as new activity.
pub const SILENCE_ACTIVITY_MARGIN_MS: i64 = 5_000;

/// Where a time goes in [ProviderWaitDetailPart::text].
pub const PROVIDER_WAIT_TIME_PLACEHOLDER: &str = "{time}";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderWaitState {
    /// The engine is trying again.
    Retrying,
    /// The model sent nothing for a while.
    Silent,
    /// The host gave up. A person can retry or change the model.
    Exhausted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderWaitTone {
    Warning,
    Error,
}

/// One phrase of the notice's second line. Join the phrases with " · ".
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderWaitDetailPart {
    /// Holds {time} where the app puts time in the person's clock format.
    pub text: String,
    /// RFC 3339 time for the placeholder.
    pub time: Option<String>,
}

/// The notice above the composer, with the facts it is built from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderWaitPresentation {
    pub state: ProviderWaitState,
    pub tone: ProviderWaitTone,
    pub title: String,
    pub detail_parts: Vec<ProviderWaitDetailPart>,
    /// The run that waits. Retry (retry_thread) sends this run's messages again.
    pub run_id: String,
    /// Offer Retry and Change model.
    pub offer_recovery: bool,
    /// Host failure class such as usage_limit.
    pub cause: Option<String>,
    pub attempt: Option<u64>,
    pub max_attempts: Option<u64>,
    pub retry_delay_ms: Option<u64>,
    pub since: Option<String>,
    pub next_retry_at: Option<String>,
    pub gives_up_at: Option<String>,
}

/// ThreadCard.providerWait as the host sent it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ProviderWaitSignal {
    state: ProviderWaitState,
    pub(crate) run_id: String,
    cause: Option<String>,
    message: Option<String>,
    attempt: Option<u64>,
    max_attempts: Option<u64>,
    retry_delay_ms: Option<u64>,
    since: Option<String>,
    next_retry_at: Option<String>,
    gives_up_at: Option<String>,
}

impl ProviderWaitSignal {
    /// None for a state a newer host added, which no client can word yet.
    pub(crate) fn parse(wait: &Map<String, Value>) -> Option<Self> {
        let state = match json_str_trimmed(wait, "state")?.as_str() {
            "retrying" => ProviderWaitState::Retrying,
            "silent" => ProviderWaitState::Silent,
            "exhausted" => ProviderWaitState::Exhausted,
            _ => return None,
        };
        let failure = wait.get("failure").and_then(Value::as_object);
        let retry = wait.get("retry").and_then(Value::as_object);
        Some(Self {
            state,
            run_id: json_str_trimmed(wait, "runId")?,
            cause: failure.and_then(|f| json_str_trimmed(f, "class")),
            message: failure.and_then(|f| json_str_trimmed(f, "message")),
            attempt: retry.and_then(|r| json_u64(r.get("attempt"))),
            max_attempts: retry.and_then(|r| json_u64(r.get("maxAttempts"))),
            retry_delay_ms: retry.and_then(|r| json_u64(r.get("retryDelayMs"))),
            since: json_str_trimmed(wait, "since"),
            next_retry_at: json_str_trimmed(wait, "nextRetryAt"),
            gives_up_at: json_str_trimmed(wait, "givesUpAt"),
        })
    }

    pub(crate) fn outlives_its_run(&self) -> bool {
        self.state == ProviderWaitState::Exhausted
    }

    /// The host ends silence with any event, so work the phone can see means the notice is stale.
    fn contradicted(&self, item_running: bool, last_activity_at_ms: Option<i64>) -> bool {
        if self.state != ProviderWaitState::Silent {
            return false;
        }
        let since = self.since.as_deref().and_then(parse_iso8601_timestamp_ms);
        item_running
            || since.zip(last_activity_at_ms).is_some_and(|(since, last)| {
                last > since.saturating_add(SILENCE_ACTIVITY_MARGIN_MS)
            })
    }

    fn title(&self) -> &'static str {
        let cause = self.cause.as_deref();
        match (self.state, cause) {
            (ProviderWaitState::Silent, _) => "No response from the model",
            (_, Some("permission_error")) => "The provider refused the request",
            (ProviderWaitState::Retrying, Some("transport_error")) => "Reconnecting to the model",
            (ProviderWaitState::Retrying, Some("usage_limit")) => "The provider is rate limiting",
            (ProviderWaitState::Retrying, _) => "The provider is failing; retrying",
            (ProviderWaitState::Exhausted, Some("transport_error")) => {
                "Lost the connection to the model"
            }
            (ProviderWaitState::Exhausted, Some("usage_limit")) => {
                "Still rate limited by the provider"
            }
            (ProviderWaitState::Exhausted, _) => "The provider did not recover",
        }
    }

    fn detail_parts(&self) -> Vec<ProviderWaitDetailPart> {
        let at = |text: &str, time: &Option<String>| {
            time.as_ref().map(|time| ProviderWaitDetailPart {
                text: text.to_owned(),
                time: Some(time.clone()),
            })
        };
        let plain = |text: String| ProviderWaitDetailPart { text, time: None };
        let message = self.message.clone().map(plain);
        match self.state {
            ProviderWaitState::Silent => {
                at("Nothing since {time}. Stop ends the turn.", &self.since)
                    .into_iter()
                    .collect()
            }
            ProviderWaitState::Exhausted => message.into_iter().collect(),
            ProviderWaitState::Retrying => {
                let attempt = self.attempt.map(|attempt| {
                    plain(match self.max_attempts {
                        Some(max) => format!("Attempt {attempt} of {max}"),
                        None => format!("Attempt {attempt}"),
                    })
                });
                [
                    attempt,
                    at("next try at {time}", &self.next_retry_at),
                    at("gives up at {time}", &self.gives_up_at),
                    message,
                ]
                .into_iter()
                .flatten()
                .collect()
            }
        }
    }

    pub(crate) fn present(
        &self,
        item_running: bool,
        last_activity_at_ms: Option<i64>,
    ) -> Option<ProviderWaitPresentation> {
        if self.contradicted(item_running, last_activity_at_ms) {
            return None;
        }
        let gave_up = self.state == ProviderWaitState::Exhausted;
        Some(ProviderWaitPresentation {
            state: self.state,
            tone: if gave_up {
                ProviderWaitTone::Error
            } else {
                ProviderWaitTone::Warning
            },
            title: self.title().to_owned(),
            detail_parts: self.detail_parts(),
            run_id: self.run_id.clone(),
            offer_recovery: gave_up,
            cause: self.cause.clone(),
            attempt: self.attempt,
            max_attempts: self.max_attempts,
            retry_delay_ms: self.retry_delay_ms,
            since: self.since.clone(),
            next_retry_at: self.next_retry_at.clone(),
            gives_up_at: self.gives_up_at.clone(),
        })
    }
}

/// Words a ThreadCard.providerWait object. item_running is whether a tool of the run is running
/// now, and last_activity_at_ms the newest message the phone holds: either can show that a
/// silence notice is stale. A null wait and an unknown state give None.
pub fn present_provider_wait_json(
    wait_json: &str,
    item_running: bool,
    last_activity_at_ms: Option<i64>,
) -> Result<Option<ProviderWaitPresentation>, ThreadControlError> {
    check_json_size(wait_json, MAX_MODEL_SWITCH_JSON_BYTES)?;
    let value: Value =
        serde_json::from_str(wait_json).map_err(|err| ThreadControlError::InvalidJson {
            field: "wait_json".to_owned(),
            reason: err.to_string(),
        })?;
    Ok(value
        .as_object()
        .and_then(ProviderWaitSignal::parse)
        .and_then(|wait| wait.present(item_running, last_activity_at_ms)))
}
