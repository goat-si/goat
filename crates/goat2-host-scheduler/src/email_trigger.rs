//! H-35(c): Scheduler bridge for inbound email triggers (`goat2_host_channels::email_trigger`).
//!
//! Wires inbound email payloads into scheduled task dispatch in two ways:
//! 1. [`Runner::accept_email_trigger`]: direct policy-gated admission of raw RFC 5322 or JSON
//!    email triggers into a scheduled task (honoring `gate_script` pre-checks and nonce framing).
//! 2. [`adapt_email_webhook_delivery`]: automatically classifies inbound webhook deliveries with
//!    `content-type: message/rfc822` or `x-goat-trigger: email` inside `Runner::accept_webhook`,
//!    enforcing auto-responder/loop protection, strict RFC 5322 parsing, linear-time HTML strip,
//!    and full nonce-delimited untrusted framing before rendering the scheduled task prompt.

use goat2_host_channels::email_trigger::{
    EmailRejectReason, EmailTriggerAdapter, EmailTriggerDecision, EmailTriggerMessage,
    EmailTriggerRule, format_untrusted_email_frame, parse_email_trigger_json,
    parse_raw_rfc5322_email,
};
use goat2_host_ports::scheduled_tasks::{RunNowOutcome, ScheduleError};

use crate::core::Host;
use crate::runner::Runner;

/// Header name that classifies a webhook delivery as an inbound email trigger.
pub const EMAIL_TRIGGER_HEADER: &str = "x-goat-trigger";

/// Returns `true` when a gateway webhook delivery carries an inbound email trigger payload.
pub fn is_email_webhook_delivery(delivery: &crate::gateway::store::PendingWebhook) -> bool {
    let ct_email = delivery
        .headers
        .get("content-type")
        .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("message/rfc822"));
    let hdr_email = delivery
        .headers
        .get(EMAIL_TRIGGER_HEADER)
        .is_some_and(|v| v.trim().eq_ignore_ascii_case("email"));
    ct_email || hdr_email
}

/// Outcome of adapting an inbound email webhook delivery inside `Runner::accept_webhook`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EmailWebhookOutcome {
    /// Email passed parsing and loop guards; append `framed_block` to the task prompt.
    Admitted {
        message: EmailTriggerMessage,
        framed_block: String,
    },
    /// Email was rejected/dropped safely (malformed, auto-responder loop, etc.).
    Rejected { reason: String },
}

/// Parses and validates an email webhook delivery (RFC 5322 or normalized JSON), applying
/// auto-responder/loop guards and nonce-delimited untrusted framing.
pub fn adapt_email_webhook_delivery(
    delivery: &crate::gateway::store::PendingWebhook,
    nonce: &str,
) -> EmailWebhookOutcome {
    let is_rfc822 = delivery
        .headers
        .get("content-type")
        .is_some_and(|ct| ct.to_ascii_lowercase().starts_with("message/rfc822"));
    let parsed = if is_rfc822 {
        parse_raw_rfc5322_email(&delivery.body, true)
    } else {
        parse_email_trigger_json(&delivery.body)
    };
    let msg = match parsed {
        Ok(m) => m,
        Err(reason) => {
            return EmailWebhookOutcome::Rejected {
                reason: format!("email trigger rejected: {reason:?}"),
            };
        }
    };
    // Enforce auto-responder / loop protection even before allowlist rules.
    let mut adapter = EmailTriggerAdapter::new();
    let permissive_rule = EmailTriggerRule {
        allowed_senders: vec![msg.sender_address.clone()],
        recipient_filter: None,
        subject_contains: None,
        self_address: None,
        require_verified_auth: false,
    };
    match adapter.evaluate(&permissive_rule, msg, nonce) {
        EmailTriggerDecision::Admit {
            message,
            framed_prompt_block,
        } => EmailWebhookOutcome::Admitted {
            message,
            framed_block: framed_prompt_block,
        },
        EmailTriggerDecision::Reject(reason) => EmailWebhookOutcome::Rejected {
            reason: format!("email trigger rejected: {reason:?}"),
        },
    }
}

/// Outcome of [`Runner::accept_email_trigger`].
#[derive(Debug)]
pub enum EmailDispatchOutcome {
    Dispatched(RunNowOutcome),
    Rejected(EmailRejectReason),
}

impl Runner {
    /// Evaluates a raw RFC 5322 or JSON email payload against `rule` and `adapter`, and if
    /// admitted, dispatches `task_id` with the nonce-framed untrusted email block appended
    /// (preserving `gate_script` 0-token pre-checks).
    pub async fn accept_email_trigger(
        &self,
        host: &Host,
        task_id: &str,
        rule: &EmailTriggerRule,
        adapter: &mut EmailTriggerAdapter,
        raw_payload: &[u8],
        is_rfc5322: bool,
        auth_verified: bool,
    ) -> Result<EmailDispatchOutcome, ScheduleError> {
        let parsed = if is_rfc5322 {
            parse_raw_rfc5322_email(raw_payload, auth_verified)
        } else {
            parse_email_trigger_json(raw_payload).map(|mut m| {
                m.auth_verified = m.auth_verified && auth_verified;
                m
            })
        };
        let msg = match parsed {
            Ok(m) => m,
            Err(reason) => return Ok(EmailDispatchOutcome::Rejected(reason)),
        };
        let nonce = uuid::Uuid::new_v4().simple().to_string();
        let framed = match adapter.evaluate(rule, msg, &nonce) {
            EmailTriggerDecision::Admit {
                message,
                framed_prompt_block,
            } => {
                let _ = message;
                framed_prompt_block
            }
            EmailTriggerDecision::Reject(reason) => {
                return Ok(EmailDispatchOutcome::Rejected(reason));
            }
        };

        let mut task = self.get_task(task_id)?.ok_or_else(|| {
            ScheduleError::NotFound(format!("scheduled task '{task_id}' not found"))
        })?;
        if !task.enabled {
            return Err(ScheduleError::PermissionDenied(
                "scheduled task is disabled".to_owned(),
            ));
        }
        task.prompt = format!("{}\n\n{framed}", task.prompt);
        let outcome = self
            .dispatch_task_inner(host, task, self.now_ms(), None, false)
            .await?;
        Ok(EmailDispatchOutcome::Dispatched(outcome))
    }
}

/// Helper re-export for formatting a framed email block cleanly in tests/callers.
pub fn frame_email_for_prompt(msg: &EmailTriggerMessage, nonce: &str) -> String {
    format_untrusted_email_frame(msg, nonce)
}
