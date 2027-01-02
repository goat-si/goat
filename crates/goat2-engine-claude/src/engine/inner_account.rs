//! Which of the account's limits a Claude refusal speaks for, from the last usage reading.

use super::*;

impl Inner {
    /// The used-up window the account's limits share, with its reset: the one that resets last. A weekly limit
    /// of one model says nothing about the others, so it never stands for the account.
    fn spent_account_window(&self) -> Option<(String, String)> {
        let now_ms = util::now_ms();
        let cache = self.usage_cache.lock().ok()?;
        cache
            .get(&self.provider_instance_id)?
            .windows
            .iter()
            .filter(|w| matches!(w.id.as_str(), "five_hour" | "seven_day"))
            .filter(|w| w.exhausted.unwrap_or(w.used_percent >= 100.0))
            .filter_map(|w| {
                let at = w.resets_at.clone()?;
                let ms = util::parse_rfc3339_ms(&at)?;
                (ms > now_ms).then(|| (ms, w.id.clone(), at))
            })
            .max_by_key(|(ms, _, _)| *ms)
            .map(|(_, id, at)| (id, at))
    }

    /// Completes the signal of a limit that names no window of its own: with the used-up window of the
    /// account when there is one, else it stays a short pause.
    pub(super) fn with_account_window(
        &self,
        mut signal: goat2_engine_api::AccountSignal,
    ) -> goat2_engine_api::AccountSignal {
        if signal.reset_at_ms.is_none()
            && signal.bucket.is_none()
            && let Some((id, reset_at)) = self.spent_account_window()
        {
            signal.code = Some(goat2_engine_api::AccountErrorCode::UsageLimit);
            return signal.with_bucket(Some(&id)).with_reset_at(Some(&reset_at));
        }
        signal
    }

    /// The reset the last usage reading gives the window id.
    pub(super) fn window_reset_at(&self, id: &str) -> Option<String> {
        let cache = self.usage_cache.lock().ok()?;
        let windows = &cache.get(&self.provider_instance_id)?.windows;
        windows
            .iter()
            .find(|w| w.id == id)
            .and_then(|w| w.resets_at.clone())
    }
}

/// Snapshot flags from a settling turn needed to emit final `AccountSignal` and `UsageLimited`.
pub(super) struct FinishAccountSignals<'a> {
    pub(super) turn_id: &'a str,
    pub(super) message: &'a Value,
    pub(super) outcome: &'a TurnOutcome,
    pub(super) quota_stop: Option<results::QuotaNotice>,
    pub(super) auth_failure: bool,
    pub(super) api_key_refused: bool,
    pub(super) account_switch_refusal: bool,
    pub(super) billing_failure: bool,
    pub(super) usage_limit: bool,
    pub(super) usage_limit_reset_at: Option<String>,
    pub(super) usage_limit_emitted: bool,
    pub(super) refused: bool,
}

impl Inner {
    /// Emits `AccountSignal` and `UsageLimited` for a failed turn result, respecting already-emitted
    /// mid-stream limits and keeping billing refusals (`enforced_spend_limit_reached`, HTTP 402,
    /// low credits) strictly non-retryable without emitting `UsageLimited`.
    pub(super) fn emit_finish_account_signals(&self, ctx: FinishAccountSignals<'_>) {
        let (mut limit_from_signal, mut limit_signal_reset_at) = (false, None);
        if !ctx.account_switch_refusal
            && !ctx.refused
            && matches!(ctx.outcome, TurnOutcome::Failed { .. })
        {
            let mut signal = results::account_signal(
                ctx.message,
                ctx.auth_failure || ctx.api_key_refused,
                ctx.billing_failure,
                util::now_ms(),
            );
            // The notice names a limit of the account, which a bare 429 does not.
            if ctx.quota_stop == Some(results::QuotaNotice::Usage)
                && let Some(signal) = signal.as_mut()
            {
                signal.code = Some(goat2_engine_api::AccountErrorCode::UsageLimit);
            }
            // A limit already reported came with its own bucket and reset: a bare 429 adds nothing.
            let limit = signal.as_ref().is_some_and(results::is_limit_signal);
            if limit {
                limit_from_signal = true;
                limit_signal_reset_at = signal
                    .as_ref()
                    .and_then(|s| s.reset_at_ms.map(util::rfc3339_ms));
            }
            if ctx.usage_limit_emitted && limit {
                signal = None;
            } else if limit || (signal.is_none() && ctx.usage_limit && !ctx.usage_limit_emitted) {
                let bare =
                    signal.unwrap_or_else(|| goat2_engine_api::AccountSignal::usage_limit(None));
                signal = Some(self.with_account_window(bare));
            }
            if let Some(signal) = signal {
                self.emit(EngineEvent::AccountSignal { signal });
            }
        }
        let status_429 = ctx.message.get("api_error_status").and_then(Value::as_u64) == Some(429);
        if !ctx.billing_failure
            && !ctx.auth_failure
            && !ctx.api_key_refused
            && !ctx.account_switch_refusal
            && !ctx.usage_limit_emitted
            && (status_429 || ctx.usage_limit || limit_from_signal)
            && let TurnOutcome::Failed { reason } = ctx.outcome
        {
            let reset_at = ctx
                .usage_limit_reset_at
                .or(limit_signal_reset_at)
                .or_else(|| self.cached_usage_limit_reset_at());
            self.emit(EngineEvent::UsageLimited {
                turn_id: Some(ctx.turn_id.to_owned()),
                message: reason.clone(),
                reset_at,
            });
        }
    }
}
