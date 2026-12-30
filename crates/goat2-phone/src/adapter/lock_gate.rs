//! Off and always-on displays override stale unlocked accessibility trees
//! ([crate::guards::reports_device_locked]). Only an explicit unlocked reply to one bounded driver
//! query clears a remembered lock. A configured passcode says nothing about current lock state.

use std::future::Future;

use super::home_escape::HOME_ESCAPE_LOCK_TIMEOUT;
use super::*;
use crate::guards::reports_device_locked;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CachedLock {
    None,
    Ended(UdsPeerIdentity),
    Confirmed,
    Unconfirmed,
}

fn refused(method: &str, code: &str, reason: &str) -> CommandReceipt {
    CommandReceipt {
        verdict: CommandVerdict::Refused,
        effect: ActionEffect::NotSent,
        snapshot_id: None,
        error_code: Some(code.to_owned()),
        nothing_sent: true,
        detail: json!({ "method": method, "reason": reason }),
    }
}

fn names_lock(code: &str) -> bool {
    matches!(
        code.trim().to_ascii_lowercase().as_str(),
        "device_locked" | "device_lock_state_unknown"
    )
}

/// Match [names_lock] codes or a leading `<code>:` only. Never search free text.
pub(super) fn error_names_lock(err: &PhoneError) -> bool {
    match err {
        PhoneError::PolicyDenied { code, .. } => names_lock(code),
        PhoneError::Transport(text) => text
            .split_once(':')
            .is_some_and(|(code, _)| names_lock(code)),
        _ => false,
    }
}

pub(super) fn locked_refusal(method: &str) -> CommandReceipt {
    refused(
        method,
        "device_locked",
        "device locked before mutating action",
    )
}

impl Goat2PhoneAdapter {
    /// A refused frame's lock overrides an older unlocked observation.
    pub(super) fn note_lock_evidence(&self, device_id: &str, detail: &Value) {
        if reports_device_locked(detail) {
            self.remember_lock(device_id);
        }
    }

    /// [Self::note_lock_evidence] for a whole answer: a refusal can name the lock without a frame.
    pub(super) fn note_receipt_lock(&self, device_id: &str, receipt: &CommandReceipt) {
        let code = match receipt.error_code.as_deref() {
            // Some answers give the reason only inside.
            Some("policy_denied") => {
                crate::refusal::extract_embedded_policy_subcode(&receipt.detail)
            }
            code => code,
        };
        if code.is_some_and(names_lock) {
            self.remember_lock(device_id);
        } else {
            self.note_lock_evidence(device_id, &receipt.detail);
        }
    }

    pub(super) fn note_error_lock(&self, device_id: &str, err: &PhoneError) {
        if error_names_lock(err) {
            self.remember_lock(device_id);
        }
    }

    /// Force a live check after a refused read, retaining the snapshot for ref resolution.
    pub(super) fn distrust_last_observation(&self, device_id: &str) {
        if let Some(seen) = self
            .last_observed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(device_id)
        {
            seen.surface_screened = false;
            seen.observed_at = None;
            seen.foreground_verified_at = None;
        }
    }

    pub(super) fn remembers_lock(&self, device_id: &str) -> bool {
        self.last_observed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(device_id)
            .is_some_and(|seen| seen.locked == Some(true))
    }

    fn remember_lock(&self, device_id: &str) {
        self.last_observed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(device_id.to_owned())
            .or_insert_with(CachedObservationGuard::unobserved)
            .locked = Some(true);
    }

    /// The daemon's own lock answer and who gave it. `None` when it failed or took too long.
    pub(super) async fn live_lock_answer(
        &self,
        device_id: &str,
        expected_peer: Option<UdsPeerIdentity>,
    ) -> Option<(Option<bool>, UdsPeerIdentity)> {
        let answer = self.sidecar.device_lock_state_bound(
            device_id,
            expected_peer,
            HOME_ESCAPE_LOCK_TIMEOUT,
        );
        tokio::time::timeout(HOME_ESCAPE_LOCK_TIMEOUT, answer)
            .await
            .ok()?
            .ok()
    }

    /// A confirmed unlock resets cached state to unknown, forcing live input checks.
    pub(super) async fn confirm_cached_lock(&self, device_id: &str) -> CachedLock {
        if !self.remembers_lock(device_id) {
            return CachedLock::None;
        }
        match self.live_lock_answer(device_id, None).await {
            Some((Some(false), peer)) => {
                if let Some(seen) = self
                    .last_observed
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get_mut(device_id)
                {
                    seen.locked = None;
                }
                CachedLock::Ended(peer)
            }
            Some((Some(true), _)) => CachedLock::Confirmed,
            _ => CachedLock::Unconfirmed,
        }
    }

    /// Ask about a remembered lock first so the live screen check runs last. An ambiguous lock
    /// answer still allows a more specific refusal but never authorizes input.
    pub(super) async fn behind_lock_gate<T>(
        &self,
        device_id: &str,
        method: &str,
        check: impl Future<Output = Result<T, CommandReceipt>>,
        peer_of: impl Fn(&T) -> Option<UdsPeerIdentity>,
    ) -> Result<T, CommandReceipt> {
        let cached = self.confirm_cached_lock(device_id).await;
        match cached {
            CachedLock::Confirmed => return Err(locked_refusal(method)),
            // An emergency stop or a protected step may have begun during the question.
            CachedLock::Ended(_) if self.privacy_curtain.is_active(device_id) => {
                return Err(refused(
                    method,
                    "privacy_curtain_active",
                    "privacy curtain active before mutating action",
                ));
            }
            _ => {}
        }
        let checked = check.await;
        if checked.is_err() {
            self.distrust_last_observation(device_id);
        }
        // Another read may have seen the phone lock during the check.
        if checked.is_ok() && self.remembers_lock(device_id) {
            return Err(locked_refusal(method));
        }
        match cached {
            CachedLock::None | CachedLock::Confirmed => checked,
            CachedLock::Unconfirmed => {
                // The check may have replaced it with what the snapshot says.
                self.remember_lock(device_id);
                checked.and(Err(locked_refusal(method)))
            }
            CachedLock::Ended(peer) => {
                let checked = checked?;
                if peer_of(&checked).is_some_and(|other| other != peer) {
                    *self.sidecar_caps.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    return Err(refused(
                        method,
                        "control_locked",
                        "sidecar daemon identity changed during the lock check; retry",
                    ));
                }
                Ok(checked)
            }
        }
    }

    /// For `openApp`, defer to the driver if a quick live lock check is unavailable.
    pub(super) async fn probe_shows_lock(&self, device_id: &str) -> bool {
        if !self.sidecar_capabilities().await.probe_foreground {
            return false;
        }
        let probe = self.sidecar.probe_foreground_with_identity(device_id);
        let shows_lock = match tokio::time::timeout(HOME_ESCAPE_LOCK_TIMEOUT, probe).await {
            Ok(Ok((_, raw, _))) => reports_device_locked(&raw),
            Ok(Err(err)) => error_names_lock(&err),
            Err(_) => false,
        };
        if shows_lock {
            self.remember_lock(device_id);
        }
        shows_lock
    }
}

#[cfg(all(test, unix))]
#[path = "lock_gate_tests.rs"]
mod tests;
