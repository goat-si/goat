//! Errors of the native Slack runtime and how each one reaches the host: the Web API, auth,
//! rate-limit, lease-fence, shutdown, validation and download errors of
//! `apps/engine-helper/src/slack/{webApi,rateLimiter,fileDownload}.ts`, the IPC error codes of
//! `ipc.ts` (`toIpcError`), and the post outcome classification (`classifySlackPostFailure`).

use serde_json::{Value, json};

use super::redact::redact_slack_tokens;
use crate::slack_transport::SlackTransportError;

/// One failed Slack operation. Every message is redacted when the error is built.
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum SlackError {
    /// Slack answered `ok: false` or an HTTP error, or the request failed on the network
    /// (`network_error`) or with an unreadable body (`invalid_json`).
    #[error("{message}")]
    Api {
        method: String,
        slack_error: String,
        message: String,
        http_status: Option<u16>,
    },
    /// `auth.test` refused or failed (`SlackAuthError`).
    #[error("{message}")]
    Auth {
        slack_error: String,
        message: String,
    },
    /// HTTP 429 or `error: ratelimited` (`SlackHttp429Error`).
    #[error("{message}")]
    RateLimited {
        message: String,
        retry_after_header: Option<String>,
        retry_after_ms: Option<u64>,
        is_global: bool,
    },
    /// The rate limiter retried a 429 until its budget ran out (`SlackRateLimitExceededError`).
    #[error(
        "Slack API rate limit retries exhausted for {method} after {attempts} attempts (last Retry-After {retry_after_ms}ms)"
    )]
    RetriesExhausted {
        method: String,
        attempts: u32,
        retry_after_ms: u64,
    },
    /// The connection stopped or lost its lease while the call waited or ran.
    #[error("Slack sidecar shut down: {0}")]
    Shutdown(String),
    /// The call carried a lease that is not the active one (`SlackLeaseFenceError`).
    #[error("{message}")]
    LeaseFence { message: String },
    /// The request was refused before it reached Slack (`SlackRequestValidationError`).
    #[error("{0}")]
    Validation(String),
    /// A file download was refused or failed (`SlackDownloadError`).
    #[error("{message}")]
    Download {
        reason: &'static str,
        message: String,
    },
    /// Anything else (a local file error, an unexpected answer).
    #[error("{0}")]
    Other(String),
}

impl SlackError {
    pub fn api(method: &str, slack_error: &str, message: &str, http_status: Option<u16>) -> Self {
        Self::Api {
            method: redact_slack_tokens(method),
            slack_error: redact_slack_tokens(slack_error),
            message: redact_slack_tokens(message),
            http_status,
        }
    }

    pub fn auth(slack_error: &str, message: &str) -> Self {
        Self::Auth {
            slack_error: redact_slack_tokens(slack_error),
            message: redact_slack_tokens(message),
        }
    }

    pub fn rate_limited(message: &str, retry_after_header: Option<String>) -> Self {
        Self::RateLimited {
            message: redact_slack_tokens(message),
            retry_after_header: retry_after_header.map(|header| redact_slack_tokens(&header)),
            retry_after_ms: None,
            is_global: false,
        }
    }

    pub fn shutdown(reason: &str) -> Self {
        Self::Shutdown(redact_slack_tokens(reason))
    }

    pub fn fence(message: &str) -> Self {
        Self::LeaseFence {
            message: redact_slack_tokens(message),
        }
    }

    pub fn validation(message: impl AsRef<str>) -> Self {
        Self::Validation(redact_slack_tokens(message.as_ref()))
    }

    pub fn download(reason: &'static str, message: &str) -> Self {
        Self::Download {
            reason,
            message: redact_slack_tokens(message),
        }
    }

    pub fn other(message: impl AsRef<str>) -> Self {
        Self::Other(redact_slack_tokens(message.as_ref()))
    }

    /// Slack's own error code (`SlackApiError.slackError`), for Web API errors only.
    pub fn slack_error(&self) -> Option<&str> {
        match self {
            Self::Api { slack_error, .. } => Some(slack_error),
            _ => None,
        }
    }

    /// The message, redacted again (defence in depth: it is what leaves the runtime).
    pub fn redacted(&self) -> String {
        redact_slack_tokens(&self.to_string())
    }

    /// `ok: false` codes and 4xx answers other than 429: nothing was posted and a retry cannot
    /// help (`isSlackRejection`).
    pub fn is_rejection(&self) -> bool {
        let Self::Api {
            slack_error,
            http_status,
            ..
        } = self
        else {
            return false;
        };
        if slack_error == "network_error" || slack_error == "invalid_json" {
            return false;
        }
        match http_status {
            Some(status) => (400..500).contains(status) && *status != 429,
            None => true,
        }
    }
}

/// Slack answers that mean the workspace or app cannot use a native agent method
/// (`SLACK_NATIVE_UNAVAILABLE_ERRORS`).
pub const NATIVE_UNAVAILABLE_ERRORS: [&str; 9] = [
    "unknown_method",
    "method_not_supported",
    "not_allowed",
    "missing_scope",
    "feature_not_enabled",
    "feature_disabled",
    "method_deprecated",
    "deprecated_endpoint",
    "method_not_supported_for_channel_type",
];

pub fn is_native_unavailable(error: &SlackError) -> bool {
    error
        .slack_error()
        .is_some_and(|code| NATIVE_UNAVAILABLE_ERRORS.contains(&code))
}

/// The error codes of the JSONL protocol the host reads (`IpcErrorCode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IpcCode {
    BadRequest,
    Unavailable,
    Refused,
    Transport,
    SlackError,
    RateLimited,
}

impl IpcCode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::BadRequest => "bad_request",
            Self::Unavailable => "unavailable",
            Self::Refused => "refused",
            Self::Transport => "transport",
            Self::SlackError => "slack_error",
            Self::RateLimited => "ratelimited",
        }
    }
}

/// A `slack/*` request's failure as the helper writes it: code, redacted message, extras.
#[derive(Debug, Clone, PartialEq)]
pub struct IpcError {
    pub code: IpcCode,
    pub message: String,
    pub slack_error: Option<String>,
    pub retry_after_ms: Option<u64>,
}

impl IpcError {
    pub fn new(code: IpcCode, message: impl AsRef<str>) -> Self {
        Self {
            code,
            message: redact_slack_tokens(message.as_ref()),
            slack_error: None,
            retry_after_ms: None,
        }
    }

    pub fn bad_request(message: impl AsRef<str>) -> Self {
        Self::new(IpcCode::BadRequest, message)
    }

    pub fn with_slack_error(mut self, slack_error: &str) -> Self {
        self.slack_error = Some(redact_slack_tokens(slack_error));
        self
    }

    pub fn with_retry_after(mut self, retry_after_ms: Option<u64>) -> Self {
        self.retry_after_ms = retry_after_ms;
        self
    }

    /// The `error` object of the helper's answer frame.
    pub fn to_frame(&self) -> Value {
        let mut frame = json!({ "code": self.code.as_str(), "message": self.message });
        if let Some(slack_error) = &self.slack_error {
            frame["slackError"] = json!(slack_error);
        }
        if let Some(ms) = self.retry_after_ms {
            frame["retryAfterMs"] = json!(ms);
        }
        frame
    }

    /// What the host's transport makes of this frame (the same mapping as for the helper).
    pub fn into_transport(self) -> SlackTransportError {
        crate::slack_transport::transport_error(&self.to_frame())
    }
}

impl From<SlackError> for IpcError {
    /// `toIpcError` of ipc.ts.
    fn from(error: SlackError) -> Self {
        let message = error.redacted();
        match &error {
            SlackError::Validation(_) => Self::new(IpcCode::BadRequest, message),
            SlackError::LeaseFence { .. } => Self::new(IpcCode::Refused, message),
            SlackError::Shutdown(_) => Self::new(IpcCode::Unavailable, message),
            SlackError::RateLimited { retry_after_ms, .. } => {
                Self::new(IpcCode::RateLimited, message).with_retry_after(*retry_after_ms)
            }
            SlackError::RetriesExhausted { retry_after_ms, .. } => {
                Self::new(IpcCode::RateLimited, message).with_retry_after(Some(*retry_after_ms))
            }
            SlackError::Download { reason, .. } if *reason == "network_error" => {
                Self::new(IpcCode::Transport, message)
            }
            SlackError::Download { reason, .. } => {
                Self::new(IpcCode::SlackError, message).with_slack_error(reason)
            }
            SlackError::Api { slack_error, .. } if error.is_rejection() => {
                Self::new(IpcCode::SlackError, message).with_slack_error(slack_error)
            }
            _ => Self::new(IpcCode::Transport, message),
        }
    }
}

/// The outcome of one `slack/post` that the host's outbox records (`SlackPostOutcome`).
pub fn classify_post_failure(error: &SlackError, request_started: bool) -> Value {
    let message = error.redacted();
    match error {
        SlackError::RateLimited { retry_after_ms, .. } => {
            let mut out = json!({ "outcome": "retryable", "message": message });
            if let Some(ms) = retry_after_ms {
                out["retryAfterMs"] = json!(ms);
            }
            out
        }
        SlackError::RetriesExhausted { retry_after_ms, .. } => {
            json!({ "outcome": "retryable", "message": message, "retryAfterMs": retry_after_ms })
        }
        _ if !request_started => json!({ "outcome": "retryable", "message": message }),
        SlackError::Api { slack_error, .. } if error.is_rejection() => {
            json!({ "outcome": "permanent", "code": slack_error, "message": message })
        }
        _ => json!({ "outcome": "ambiguous", "message": message }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_api_failures_map_to_the_helper_codes() {
        let rejected: IpcError =
            SlackError::api("chat.update", "not_in_channel", "no", None).into();
        assert_eq!(rejected.to_frame()["code"], "slack_error");
        assert_eq!(rejected.to_frame()["slackError"], "not_in_channel");
        let http_500: IpcError =
            SlackError::api("chat.update", "http_500", "boom", Some(500)).into();
        assert_eq!(http_500.code, IpcCode::Transport);
        let network: IpcError = SlackError::api("x", "network_error", "down", None).into();
        assert_eq!(network.code, IpcCode::Transport);
        let fenced: IpcError = SlackError::fence("stale").into();
        assert_eq!(fenced.code, IpcCode::Refused);
        let stopped: IpcError = SlackError::shutdown("stopped").into();
        assert_eq!(stopped.code, IpcCode::Unavailable);
        let exhausted: IpcError = SlackError::RetriesExhausted {
            method: "chat.update".into(),
            attempts: 4,
            retry_after_ms: 1500,
        }
        .into();
        assert_eq!(exhausted.to_frame()["retryAfterMs"], 1500);
        let login: IpcError = SlackError::download("login_page", "html").into();
        assert_eq!(login.to_frame()["slackError"], "login_page");
        assert!(matches!(
            login.into_transport(),
            SlackTransportError::Slack { ref slack_error, .. } if slack_error == "login_page"
        ));
    }

    #[test]
    fn a_post_is_retryable_only_before_it_left() {
        let network = SlackError::api("chat.postMessage", "network_error", "reset", None);
        assert_eq!(
            classify_post_failure(&network, false)["outcome"],
            "retryable"
        );
        assert_eq!(
            classify_post_failure(&network, true)["outcome"],
            "ambiguous"
        );
        let rejected = SlackError::api("chat.postMessage", "channel_not_found", "x", None);
        let permanent = classify_post_failure(&rejected, true);
        assert_eq!(permanent["outcome"], "permanent");
        assert_eq!(permanent["code"], "channel_not_found");
        let limited = SlackError::RetriesExhausted {
            method: "chat.postMessage".into(),
            attempts: 4,
            retry_after_ms: 30_000,
        };
        assert_eq!(
            classify_post_failure(&limited, true)["retryAfterMs"],
            30_000
        );
    }

    #[test]
    fn messages_are_redacted_when_built() {
        let error = SlackError::api(
            "auth.test",
            "xoxb-1-abc",
            "token xoxb-1-abc ghp_0123456789abcdefghij sk-abcdefghijklmnop",
            None,
        );
        let shown = error.redacted();
        assert!(!shown.contains("xoxb-1-abc"));
        assert!(!shown.contains("ghp_0123456789abcdefghij"));
        assert!(!shown.contains("sk-abcdefghijklmnop"));
        assert_eq!(error.slack_error(), Some("[redacted-slack-token]"));

        let limited =
            SlackError::rate_limited("429", Some("30 ghp_0123456789abcdefghij".to_owned()));
        assert!(matches!(
            limited,
            SlackError::RateLimited {
                retry_after_header: Some(ref hdr),
                ..
            } if !hdr.contains("ghp_0123456789abcdefghij")
        ));
    }
}
