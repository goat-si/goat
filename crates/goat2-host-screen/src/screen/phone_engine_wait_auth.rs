//! `phone.waitAuth(reason, { timeoutMs? })`: a host-owned human authentication handoff.
//!
//! The host opens a `wait_auth` challenge on the bound phone (input is refused with
//! `wait_auth_pending` while it is open), releases GOAT's input session so the person can use the
//! phone, and keeps the challenge's one-time resume token itself: the cell never sees it, so an
//! agent cannot resume its own handoff. The host spends the token only after it watched the
//! person unlock the phone: two observations in a row showing the lock screen, then two in a row
//! showing it unlocked, with no secure screen and no privacy curtain. A secure field alone (a
//! password prompt in an unlocked app) is no evidence: the person may simply dismiss it. A timeout,
//! a cancelled cell or a dropped call withdraws the challenge (the withdraw guard is armed before
//! the release), and the challenge also expires on its own, so the phone is never left blocked.
//! Once the release went out, every failure reports `effectStarted`: GOAT's input session is gone.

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
    /// The lock screen (explicitly `locked: true`).
    Locked,
    /// Explicitly unlocked, no secure screen and no privacy curtain.
    Clear,
    /// Anything else (a secure field on an unlocked phone, a failed or partial read) proves
    /// nothing either way.
    Unknown,
}

fn auth_view(detail: &Value) -> AuthView {
    let flag = |key: &str| detail.get(key).and_then(Value::as_bool);
    if flag("locked") == Some(true) {
        AuthView::Locked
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
        let receipt_error = |receipt| {
            map_receipt(receipt, true)
                .err()
                .unwrap_or_else(|| refusal("phone_refused"))
        };
        let issue = self
            .adapter
            .open_wait_auth(&binding.device_id, &reason, timeout_ms + CHALLENGE_GRACE_MS)
            .await
            .map_err(receipt_error)?;
        let handoff = OpenHandoff {
            adapter: Arc::clone(&self.adapter),
            device_id: binding.device_id.clone(),
            challenge_id: issue.challenge.challenge_id.clone(),
            open: true,
        };
        if let Err(receipt) = self.adapter.release_for_wait_auth(target.clone()).await {
            handoff.withdraw().await;
            return Err(receipt_error(receipt));
        }
        // Published while the person is asked to authenticate: the host shows it as a thread
        // request and closes that request when this slot drops, on every way out of this call.
        let _published = self.wait_auths.open(super::super::ActivePhoneWaitAuth {
            thread_id: ctx.thread.clone(),
            run_id: ctx.run_id.clone(),
            device_id: binding.device_id.clone(),
            challenge_id: issue.challenge.challenge_id.clone(),
            reason: reason.clone(),
        });
        let mut watch = UnlockWatch::default();
        loop {
            let view = match tokio::time::timeout_at(deadline, self.adapter.observe(target.clone()))
                .await
            {
                Ok(receipt) if receipt.verdict == CommandVerdict::Confirmed => {
                    Some(auth_view(&receipt.detail))
                }
                _ => None,
            };
            if watch.feed(view) {
                break;
            }
            if tokio::time::Instant::now() + POLL_INTERVAL >= deadline {
                handoff.withdraw().await;
                return Err(released_refusal(if watch.saw_locked {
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
            return Err(released_refusal("wait_auth_expired"));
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
/// Consecutive observations needed to believe the lock screen, and then the unlocked screen.
const FRAMES_TO_TRUST: u32 = 2;

/// Tracks the person's unlock across observations: the lock screen seen twice in a row, later the
/// unlocked screen seen twice in a row. One glitched frame either way proves nothing.
#[derive(Debug, Default)]
struct UnlockWatch {
    locked_run: u32,
    clear_run: u32,
    saw_locked: bool,
}

impl UnlockWatch {
    /// Feeds one observation (`None` for a failed read); true once the unlock is proven.
    fn feed(&mut self, view: Option<AuthView>) -> bool {
        match view {
            Some(AuthView::Locked) => {
                self.locked_run += 1;
                self.clear_run = 0;
                if self.locked_run >= FRAMES_TO_TRUST {
                    self.saw_locked = true;
                }
            }
            Some(AuthView::Clear) => {
                self.locked_run = 0;
                if self.saw_locked {
                    self.clear_run += 1;
                }
            }
            Some(AuthView::Unknown) | None => {
                self.locked_run = 0;
                self.clear_run = 0;
            }
        }
        self.saw_locked && self.clear_run >= FRAMES_TO_TRUST
    }
}

/// A refusal after GOAT released the phone's input session: no input was sent, but the session
/// is gone, so the call reports `effectStarted` (never `nothingSent`).
fn released_refusal(raw: &str) -> PhoneError {
    let plain = refusal(raw);
    let mut error = PhoneError::new(plain.code(), plain.message(), Effect::Started);
    if let Some(next_step) = plain.next_step() {
        error = error.with_next_step(next_step);
    }
    if let Some(raw_code) = plain.raw_code() {
        error = error.with_raw_code(raw_code.clone());
    }
    if let Some(detail) = plain.detail() {
        error = error.with_detail(detail.clone());
    }
    error
}
