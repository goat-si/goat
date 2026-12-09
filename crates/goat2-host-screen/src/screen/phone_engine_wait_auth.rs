//! `phone.waitAuth(reason, { timeoutMs? })`: a host-owned human authentication handoff.
//!
//! The host opens a `wait_auth` challenge on the bound phone (input is refused with
//! `wait_auth_pending` while it is open), releases GOAT's input session so the person can use the
//! phone, and keeps the challenge's one-time resume token itself: the cell never sees it, so an
//! agent cannot resume its own handoff. The host spends the token only after it watched the
//! person do it: an observation showing the phone locked or on a secure screen, followed by one
//! showing it unlocked, with no secure screen and no privacy curtain. A timeout, a cancelled cell
//! or a dropped call withdraws the challenge, so the phone is never left blocked.

use std::sync::Arc;
use std::time::Duration;

use goat2_phone::{CommandVerdict, Goat2PhoneAdapter};
use serde_json::{Value, json};

use super::waits::{clamp_to_cell, parse_ms};
use super::{
    Effect, Goat2PhoneEngine, PhoneBinding, PhoneCallCtx, PhoneError, PhoneReply, invalid_arg,
    map_receipt, refusal,
};

/// Default and longest handoff a call may ask for, and the shortest worth starting.
const DEFAULT_WAIT_AUTH_MS: u64 = 60_000;
const MAX_WAIT_AUTH_MS: u64 = 120_000;
const MIN_WAIT_AUTH_MS: u64 = 1_000;
const MAX_REASON_CHARS: usize = 200;
/// Extra life the challenge gets past the host's own deadline, so a resume at the very end of
/// the wait is not refused as expired.
const CHALLENGE_GRACE_MS: u64 = 5_000;
/// Pause between two observations of the phone while the person authenticates.
const POLL_INTERVAL: Duration = Duration::from_millis(400);

/// What one observation says about the authentication the host is waiting for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AuthView {
    /// Locked, or a secure screen (passcode, password field) is up.
    Blocked,
    /// Explicitly unlocked, no secure screen and no privacy curtain.
    Clear,
    /// Anything else: a failed or partial read proves nothing either way.
    Unknown,
}

fn auth_view(detail: &Value) -> AuthView {
    let flag = |key: &str| detail.get(key).and_then(Value::as_bool);
    if flag("locked") == Some(true) || flag("secureScreenDetected") == Some(true) {
        AuthView::Blocked
    } else if flag("locked") == Some(false)
        && flag("secureScreenDetected") == Some(false)
        && flag("privacyCurtainActive") == Some(false)
    {
        AuthView::Clear
    } else {
        AuthView::Unknown
    }
}

/// An open handoff that is withdrawn unless it was resumed: on every early return, and from
/// `Drop` when the call is cancelled (the cell ended or its deadline cut the call off).
struct OpenHandoff {
    adapter: Arc<Goat2PhoneAdapter>,
    device_id: String,
    challenge_id: String,
    open: bool,
}

impl OpenHandoff {
    async fn withdraw(mut self) {
        self.open = false;
        self.adapter
            .withdraw_wait_auth(&self.device_id, &self.challenge_id)
            .await;
    }

    fn resumed(mut self) {
        self.open = false;
    }
}

impl Drop for OpenHandoff {
    fn drop(&mut self) {
        if !self.open {
            return;
        }
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let adapter = Arc::clone(&self.adapter);
            let (device_id, challenge_id) = (self.device_id.clone(), self.challenge_id.clone());
            runtime.spawn(async move {
                adapter.withdraw_wait_auth(&device_id, &challenge_id).await;
            });
        }
    }
}

fn parse_reason(args: &Value) -> Result<String, PhoneError> {
    let reason = args
        .get("reason")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or("");
    if reason.is_empty()
        || reason.chars().count() > MAX_REASON_CHARS
        || reason.chars().any(char::is_control)
    {
        return Err(invalid_arg(
            "phone.waitAuth(reason) needs a one-line reason of 1 to 200 characters.",
        ));
    }
    Ok(reason.to_owned())
}

impl Goat2PhoneEngine {
    pub(super) async fn handle_wait_auth(
        &self,
        ctx: &PhoneCallCtx,
        binding: &PhoneBinding,
        args: &Value,
    ) -> Result<PhoneReply, PhoneError> {
        self.check_explicit_privacy_curtain(&binding.device_id)?;
        let reason = parse_reason(args)?;
        let requested = parse_ms(
            args,
            "timeoutMs",
            DEFAULT_WAIT_AUTH_MS,
            MIN_WAIT_AUTH_MS,
            MAX_WAIT_AUTH_MS,
        )?;
        let (timeout_ms, _) = clamp_to_cell(ctx, requested)?;
        let started = tokio::time::Instant::now();
        let deadline = started + Duration::from_millis(timeout_ms);
        let target = Self::command_target(binding);
        let issue = match self
            .adapter
            .begin_wait_auth_for(target.clone(), &reason, timeout_ms + CHALLENGE_GRACE_MS)
            .await
        {
            Ok(issue) => issue,
            Err(receipt) => {
                return Err(map_receipt(receipt, true)
                    .err()
                    .unwrap_or_else(|| refusal("phone_refused")));
            }
        };
        let handoff = OpenHandoff {
            adapter: Arc::clone(&self.adapter),
            device_id: binding.device_id.clone(),
            challenge_id: issue.challenge.challenge_id.clone(),
            open: true,
        };
        let mut saw_blocked = false;
        loop {
            if let Ok(receipt) =
                tokio::time::timeout_at(deadline, self.adapter.observe(target.clone())).await
                && receipt.verdict == CommandVerdict::Confirmed
            {
                match auth_view(&receipt.detail) {
                    AuthView::Blocked => saw_blocked = true,
                    AuthView::Clear if saw_blocked => break,
                    AuthView::Clear | AuthView::Unknown => {}
                }
            }
            if tokio::time::Instant::now() + POLL_INTERVAL >= deadline {
                handoff.withdraw().await;
                return Err(refusal(if saw_blocked {
                    "wait_auth_timeout"
                } else {
                    "wait_auth_unverified"
                }));
            }
            tokio::time::sleep(POLL_INTERVAL).await;
        }
        let resumed = self
            .adapter
            .resume_wait_auth(
                &binding.device_id,
                issue.host_resume_token.as_str(),
                &issue.challenge.intent_digest,
            )
            .await;
        if resumed.verdict != CommandVerdict::Confirmed {
            handoff.withdraw().await;
            return Err(refusal("wait_auth_expired"));
        }
        handoff.resumed();
        Ok(PhoneReply {
            value: json!({
                "deviceId": binding.device_id,
                "challengeId": issue.challenge.challenge_id,
                "authenticated": true,
                "elapsedMs": u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
            }),
            // GOAT's input session was released for the person; no input was sent.
            effect: Effect::Started,
            image: None,
        })
    }
}

#[cfg(test)]
#[path = "phone_engine_wait_auth_tests.rs"]
mod tests;
