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
