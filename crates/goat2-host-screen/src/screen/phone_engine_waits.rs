//! `phone.pressKey`, `phone.waitFor`, `phone.waitGone`, `phone.waitStable` and `phone.releaseHid`.
//!
//! Waits only observe the device. Every wait is clamped to the cell's deadline (less a margin)
//! and also bounded from outside, so a hung driver cannot hold the cell. A wait that fails,
//! times out or cannot confirm its result reports `Effect::NotSent` and never taints the cell.

use std::time::Duration;

use goat2_phone::{
    ActionEffect, CommandReceipt, CommandVerdict, PhoneCommand, WaitStableChangingNode,
    WaitStableIgnore,
};
use serde_json::Value;

use super::{
    Effect, Goat2PhoneEngine, PhoneBinding, PhoneCallCtx, PhoneError, PhoneReply, invalid_arg,
    map_receipt, parse_nonempty_str, refusal,
};

/// Default and largest wait a call may ask for.
const DEFAULT_WAIT_TIMEOUT_MS: u64 = 5_000;
const MAX_WAIT_TIMEOUT_MS: u64 = 60_000;
/// Default and allowed quiet period for `waitStable`.
const DEFAULT_STABLE_MS: u64 = 250;
const MIN_STABLE_MS: u64 = 50;
const MAX_STABLE_MS: u64 = 10_000;
/// Time kept back from the cell's deadline so the reply still reaches the cell.
const DEADLINE_MARGIN: Duration = Duration::from_millis(500);
/// Shortest wait worth starting.
const MIN_WAIT_MS: u64 = 100;
/// Extra time the outer bound gives the adapter's own deadline before cutting it off.
const OUTER_GRACE: Duration = Duration::from_millis(250);
const MAX_WAIT_TEXT_CHARS: usize = 256;
const MAX_KEY_CHARS: usize = 64;

/// Checks a wait's arguments without starting it, so a batch refuses them before its first step.
pub(super) fn check_wait_args(args: &Value, stable: bool) -> Result<(), PhoneError> {
    let timeout = parse_ms(
        args,
        "timeoutMs",
        DEFAULT_WAIT_TIMEOUT_MS,
        1,
        MAX_WAIT_TIMEOUT_MS,
    )?;
    if stable {
        let quiet = parse_ms(
            args,
            "stableMs",
            DEFAULT_STABLE_MS,
            MIN_STABLE_MS,
            MAX_STABLE_MS,
        )?;
        if quiet > timeout {
            return Err(invalid_arg(
                "waitStable stableMs must not exceed timeoutMs.",
            ));
        }
        parse_wait_stable_ignore(args)?;
    } else if parse_nonempty_str(args, "text", "text")?.chars().count() > MAX_WAIT_TEXT_CHARS {
        return Err(invalid_arg("Wait text must be at most 256 characters."));
    }
    Ok(())
}

impl Goat2PhoneEngine {
    pub(super) async fn handle_press_key(
        &self,
        binding: &PhoneBinding,
        args: &Value,
    ) -> Result<PhoneReply, PhoneError> {
        self.check_privacy_curtain(&binding.device_id)?;
        let key = parse_nonempty_str(args, "key", "key")?;
        if key.chars().count() > MAX_KEY_CHARS {
            return Err(invalid_arg(
                "phone.pressKey(key) takes a key name of at most 64 characters.",
            ));
        }
        let receipt = self
            .adapter
            .act(
                Self::command_target(binding),
                PhoneCommand::PressKey { key },
            )
            .await;
        map_receipt(receipt, true)
    }

    pub(super) async fn handle_release_hid(
        &self,
        binding: &PhoneBinding,
    ) -> Result<PhoneReply, PhoneError> {
        let receipt = self
            .adapter
            .act(Self::command_target(binding), PhoneCommand::ReleaseHid)
            .await;
        map_receipt(receipt, true)
    }

    pub(super) async fn handle_wait_text(
        &self,
        ctx: &PhoneCallCtx,
        binding: &PhoneBinding,
        args: &Value,
        appear: bool,
    ) -> Result<PhoneReply, PhoneError> {
        self.check_explicit_privacy_curtain(&binding.device_id)?;
        let text = parse_nonempty_str(args, "text", "text")?;
        if text.chars().count() > MAX_WAIT_TEXT_CHARS {
            return Err(invalid_arg("Wait text must be at most 256 characters."));
        }
        let requested = parse_ms(
            args,
            "timeoutMs",
            DEFAULT_WAIT_TIMEOUT_MS,
            1,
            MAX_WAIT_TIMEOUT_MS,
        )?;
        let (timeout_ms, hard_stop) = clamp_to_cell(ctx, requested)?;
        let command = if appear {
            PhoneCommand::WaitFor { text, timeout_ms }
        } else {
            PhoneCommand::WaitGone { text, timeout_ms }
        };
        let receipt = tokio::time::timeout_at(
            hard_stop,
            self.adapter.act(Self::command_target(binding), command),
        )
        .await
        .map_err(|_| refusal("wait_timeout"))?;
        map_wait_receipt(receipt)
    }

    pub(super) async fn handle_wait_stable(
        &self,
        ctx: &PhoneCallCtx,
        binding: &PhoneBinding,
        args: &Value,
    ) -> Result<PhoneReply, PhoneError> {
        self.check_privacy_curtain(&binding.device_id)?;
        let stable_ms = parse_ms(
            args,
            "stableMs",
            DEFAULT_STABLE_MS,
            MIN_STABLE_MS,
            MAX_STABLE_MS,
        )?;
        let requested = parse_ms(
            args,
            "timeoutMs",
            DEFAULT_WAIT_TIMEOUT_MS,
            1,
            MAX_WAIT_TIMEOUT_MS,
        )?;
        if stable_ms > requested {
            return Err(invalid_arg(
                "waitStable stableMs must not exceed timeoutMs.",
            ));
        }
        let ignore = parse_wait_stable_ignore(args)?;
        let (timeout_ms, hard_stop) = clamp_to_cell(ctx, requested)?;
        if stable_ms > timeout_ms {
            return Err(refusal("deadline_exceeded"));
        }
        let curtain_before = self.adapter.privacy_curtain().snapshot(&binding.device_id);
        if curtain_before.active {
            return Err(refusal("privacy_curtain_active"));
        }
        let receipt = tokio::time::timeout_at(
            hard_stop,
            self.adapter.act(
                Self::command_target(binding),
                PhoneCommand::WaitStable {
                    stable_ms,
                    timeout_ms,
                    ignore,
                },
            ),
        )
        .await
        .map_err(|_| refusal("wait_timeout"))?;
        let curtain_after = self.adapter.privacy_curtain().snapshot(&binding.device_id);
        if curtain_after.active
            || curtain_after != curtain_before
            || (receipt.verdict == CommandVerdict::Confirmed
                && goat2_phone::wait_stable_receipt_is_curtained(&receipt.detail))
        {
            return Err(refusal("privacy_curtain_active"));
        }
        map_wait_receipt(receipt)
    }
}

/// Parses an optional `ignore` filter for `waitStable`.
fn parse_wait_stable_ignore(args: &Value) -> Result<WaitStableIgnore, PhoneError> {
    match args.get("ignore") {
        None | Some(Value::Null) => Ok(WaitStableIgnore::default()),
        Some(value) => WaitStableIgnore::from_json(value).map_err(invalid_arg),
    }
}

/// Reads an optional whole number of milliseconds in `min..=max`.
pub(super) fn parse_ms(
    args: &Value,
    key: &str,
    default: u64,
    min: u64,
    max: u64,
) -> Result<u64, PhoneError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => value
            .as_u64()
            .filter(|ms| (min..=max).contains(ms))
            .ok_or_else(|| {
                invalid_arg("Wait times must be whole milliseconds within the documented range.")
            }),
    }
}

/// The wait the cell can afford: the request, cut to the cell's deadline less a margin, and the
/// instant past which the call is abandoned.
pub(super) fn clamp_to_cell(
    ctx: &PhoneCallCtx,
    requested_ms: u64,
) -> Result<(u64, tokio::time::Instant), PhoneError> {
    let now = tokio::time::Instant::now();
    let budget = ctx
        .deadline
        .saturating_duration_since(now)
        .saturating_sub(DEADLINE_MARGIN);
    let budget_ms = u64::try_from(budget.as_millis()).unwrap_or(u64::MAX);
    let timeout_ms = requested_ms.min(budget_ms);
    if timeout_ms < MIN_WAIT_MS {
        return Err(refusal("deadline_exceeded"));
    }
    Ok((
        timeout_ms,
        now + Duration::from_millis(timeout_ms) + OUTER_GRACE,
    ))
}

/// A wait's receipt as a cell reply. A wait sends no input, so even an outcome the device could not
/// confirm is reported as not sent (`wait_unverified`) instead of an unknown effect that would
/// taint the cell.
pub(super) fn map_wait_receipt(receipt: CommandReceipt) -> Result<PhoneReply, PhoneError> {
    match (receipt.verdict, receipt.effect) {
        (CommandVerdict::Confirmed, ActionEffect::Done) => Ok(PhoneReply {
            value: receipt.detail,
            effect: Effect::NotSent,
            image: None,
        }),
        (CommandVerdict::Unverifiable, _)
        | (_, ActionEffect::Unknown)
        | (CommandVerdict::Refused, ActionEffect::Done) => Err(refusal("wait_unverified")),
        (CommandVerdict::Refused | CommandVerdict::Confirmed, ActionEffect::NotSent) => {
            let raw = match receipt.error_code.as_deref() {
                Some("policy_denied") => super::support::policy_code(
                    receipt
                        .detail
                        .get("code")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .or_else(|| goat2_phone::extract_embedded_policy_subcode(&receipt.detail))
                        .unwrap_or_default(),
                ),
                Some(code) => code,
                None => "phone_refused",
            };
            let mut err = super::refusals::surface_refusal(raw, &receipt.detail);
            if raw == "wait_timeout"
                && let Some(nodes) = receipt.detail.get("changingNodes").and_then(|v| {
                    serde_json::from_value::<Vec<WaitStableChangingNode>>(v.clone()).ok()
                })
            {
                err = err.with_changing_nodes(nodes);
            }
            Err(err)
        }
    }
}

#[cfg(test)]
#[path = "phone_engine_waits_tests.rs"]
mod tests;
