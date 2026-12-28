//! Granular browser credential locator diagnostics, non-secret submission diagnostics,
//! and bounded pre-release automatic retry policy.
//!
//! Security invariant: no credential plaintext, username, password, OTP, or cookie value is ever
//! stored or emitted by any type in this module.

use serde::{Deserialize, Serialize};

pub const SUBMISSION_DIAGNOSTICS_SCHEMA_VERSION: u32 = 1;
pub const MAX_AUTH_LOCATOR_AUTO_RETRIES: u32 = 1;

/// Granular browser credential locator failure reasons.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum LocatorError {
    NotUserVisible { field_id: String },
    ElementNotFound,
    UnsupportedFrame,
    FieldTypeMismatch,
    FieldInvalid,
    FieldNotEditable,
    SubmitInvalid,
}

/// Credential submission context mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubmissionMode {
    Ordinary,
    Private,
}

/// Ordered phases recorded in `SubmissionDiagnostics.attempt_events`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubmissionPhase {
    Prompt,
    Settled,
    Filling,
    BeforeSubmit,
    Submitting,
}

/// Non-secret rejection reasons recorded as `first_rejection` / `terminal_rejection`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubmissionRejectionReason {
    RequestUrlInvalid,
    RequestScheme,
    RequestOrigin,
    PausedIframe,
    IframeOrigin,
    ChildFrameOrigin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubmissionAttemptOutcome {
    Ok,
    Rejected,
    RetryScheduled,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubmissionAttemptEvent {
    pub phase: SubmissionPhase,
    pub outcome: SubmissionAttemptOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rejection: Option<SubmissionRejectionReason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub locator_error: Option<LocatorError>,
}

/// Non-secret credential fill/submission diagnostics record (`schema_version: 1`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubmissionDiagnostics {
    pub schema_version: u32,
    pub request_id: String,
    pub submission_mode: SubmissionMode,
    pub attempt_events: Vec<SubmissionAttemptEvent>,
    pub first_rejection: Option<SubmissionRejectionReason>,
    pub terminal_rejection: Option<SubmissionRejectionReason>,
}

/// Ordered builder for non-secret [SubmissionDiagnostics].
#[derive(Debug, Clone)]
pub struct SubmissionDiagnosticsBuilder {
    request_id: String,
    submission_mode: SubmissionMode,
    attempt_events: Vec<SubmissionAttemptEvent>,
    first_rejection: Option<SubmissionRejectionReason>,
    terminal_rejection: Option<SubmissionRejectionReason>,
}

impl SubmissionDiagnosticsBuilder {
    pub fn new(request_id: impl Into<String>, submission_mode: SubmissionMode) -> Self {
        Self {
            request_id: request_id.into(),
            submission_mode,
            attempt_events: Vec::new(),
            first_rejection: None,
            terminal_rejection: None,
        }
    }

    pub fn record_ok(&mut self, phase: SubmissionPhase) {
        self.attempt_events.push(SubmissionAttemptEvent {
            phase,
            outcome: SubmissionAttemptOutcome::Ok,
            rejection: None,
            locator_error: None,
        });
        self.terminal_rejection = None;
    }

    pub fn record_retry(&mut self, phase: SubmissionPhase, locator_error: LocatorError) {
        self.attempt_events.push(SubmissionAttemptEvent {
            phase,
            outcome: SubmissionAttemptOutcome::RetryScheduled,
            rejection: None,
            locator_error: Some(locator_error),
        });
    }

    pub fn record_rejection(
        &mut self,
        phase: SubmissionPhase,
        rejection: SubmissionRejectionReason,
        locator_error: Option<LocatorError>,
    ) {
        if self.first_rejection.is_none() {
            self.first_rejection = Some(rejection);
        }
        self.terminal_rejection = Some(rejection);
        self.attempt_events.push(SubmissionAttemptEvent {
            phase,
            outcome: SubmissionAttemptOutcome::Rejected,
            rejection: Some(rejection),
            locator_error,
        });
    }

    pub fn record_locator_failure(&mut self, phase: SubmissionPhase, locator_error: LocatorError) {
        self.attempt_events.push(SubmissionAttemptEvent {
            phase,
            outcome: SubmissionAttemptOutcome::Rejected,
            rejection: None,
            locator_error: Some(locator_error),
        });
    }

    pub fn build(self) -> SubmissionDiagnostics {
        SubmissionDiagnostics {
            schema_version: SUBMISSION_DIAGNOSTICS_SCHEMA_VERSION,
            request_id: self.request_id,
            submission_mode: self.submission_mode,
            attempt_events: self.attempt_events,
            first_rejection: self.first_rejection,
            terminal_rejection: self.terminal_rejection,
        }
    }
}

/// Enforces the browser auth automatic retry policy:
/// - At most 1 automatic retry with fresh element indices ONLY when `locator_error` occurred
///   prior to credential release.
/// - NEVER auto-resubmit after `credential_released`, `submit_started`, or `origin_changed`.
#[derive(Debug, Default, Clone)]
pub struct AuthRetryPolicy {
    retries_used: u32,
    credential_released: bool,
    submit_started: bool,
    origin_changed: bool,
}

impl AuthRetryPolicy {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn mark_credential_released(&mut self) {
        self.credential_released = true;
    }

    pub fn mark_submit_started(&mut self) {
        self.submit_started = true;
    }

    pub fn mark_origin_changed(&mut self) {
        self.origin_changed = true;
    }

    pub fn allow_retry_for_locator_error(&self, _locator_error: &LocatorError) -> bool {
        !self.credential_released
            && !self.submit_started
            && !self.origin_changed
            && self.retries_used < MAX_AUTH_LOCATOR_AUTO_RETRIES
    }

    pub fn record_retry(&mut self) {
        self.retries_used = self.retries_used.saturating_add(1);
    }

    pub fn retries_used(&self) -> u32 {
        self.retries_used
    }
}

/// Classifies URL/scheme/origin/iframe rejections for credential fill requests.
pub fn classify_request_origin_rejection(
    request_url: &str,
    expected_origin: Option<&str>,
    is_iframe: bool,
    is_child_frame: bool,
    iframe_paused: bool,
    iframe_url: Option<&str>,
) -> Option<SubmissionRejectionReason> {
    let parsed = match url::Url::parse(request_url) {
        Ok(url) => url,
        Err(_) => return Some(SubmissionRejectionReason::RequestUrlInvalid),
    };
    if !matches!(parsed.scheme(), "http" | "https") {
        return Some(SubmissionRejectionReason::RequestScheme);
    }
    let page_origin = parsed.origin();
    if !page_origin.is_tuple() {
        return Some(SubmissionRejectionReason::RequestUrlInvalid);
    }
    if let Some(expected) = expected_origin {
        let Some(canonical_expected) = crate::secrets::normalize_secret_origin(expected) else {
            return Some(SubmissionRejectionReason::RequestOrigin);
        };
        if !is_iframe && page_origin.ascii_serialization() != canonical_expected {
            return Some(SubmissionRejectionReason::RequestOrigin);
        }
        if is_iframe {
            if iframe_paused {
                return Some(SubmissionRejectionReason::PausedIframe);
            }
            let frame_origin = iframe_url.and_then(crate::secrets::normalize_secret_origin);
            if frame_origin.as_deref() != Some(canonical_expected.as_str()) {
                return Some(if is_child_frame {
                    SubmissionRejectionReason::ChildFrameOrigin
                } else {
                    SubmissionRejectionReason::IframeOrigin
                });
            }
        }
    } else if is_iframe && iframe_paused {
        return Some(SubmissionRejectionReason::PausedIframe);
    }
    None
}
