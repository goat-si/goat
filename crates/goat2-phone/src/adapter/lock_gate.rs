//! Whether the phone may be locked although its screen contents look usable.
//!
//! Two reads can be wrong about that. An accessibility snapshot can still list the last unlocked app
//! while the display is off or shows only the always-on clock: the display then decides, and the leak
//! guard refuses such a frame as `device_locked` (see [crate::guards::reports_device_locked]). And a
//! lock the host remembers from an earlier read can be over: then the driver is asked once, for a
//! bounded time. Only its clear "unlocked" ends the remembered lock. That a passcode is set says
//! nothing about either.

use std::future::Future;

use super::home_escape::HOME_ESCAPE_LOCK_TIMEOUT;
use super::*;
use crate::guards::reports_device_locked;

/// What became of a lock remembered from an earlier read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CachedLock {
    /// None was remembered.
    None,
    /// This daemon says the phone is unlocked now.
    Ended(UdsPeerIdentity),
    /// The daemon says it is still locked.
    Confirmed,
    /// No clear answer in time.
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

/// The driver could not answer because the phone is locked, or because it cannot rule that out.
fn names_lock(code: &str) -> bool {
    matches!(
        code.trim().to_ascii_lowercase().as_str(),
        "device_locked" | "device_lock_state_unknown"
    )
}

/// [names_lock] for a failed call. Not every call knows these codes: then the error text starts with
/// `"<code>:"`. The free text after it is never searched.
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
    /// Remembers the lock a live read reports, also when that read is refused and never becomes the
    /// last observation. An older, unlocked observation must not vouch for the phone after it.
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

    /// [Self::note_lock_evidence] for a call that failed.
    pub(super) fn note_error_lock(&self, device_id: &str, err: &PhoneError) {
        if error_names_lock(err) {
            self.remember_lock(device_id);
        }
    }

    /// Ends the trust in the last clean observation after a newer look was refused, whoever took it:
    /// the next input has to read the screen live. The snapshot itself stays, so refs still say what they aimed at.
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

    /// Asks the daemon once whether a remembered lock is over, and forgets the lock when it is. The
    /// lock state then counts as unknown, so the next input reads the screen live.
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

    /// Runs `check`, the live check of the screen before an input, for a phone that may be remembered
    /// as locked. The question about the lock comes first, so that the screen is read last. Without a
    /// clear answer the check still runs, because what it finds says more than the lock does, but
    /// passing it is not enough.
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

    /// Whether a quick live read shows a locked phone, for `openApp`, which checks no screen. A driver
    /// without that read, or one that does not answer, decides about the launch itself.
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
