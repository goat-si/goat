//! Only a single `phone.press('home')` may escape an unreadable foreground app (#6367). Neither
//! cached nor live evidence may show a lock or denied app. [super::live_evidence] must find no
//! security issue and may accept a device curtain only for an unreadable tree. The dispatch daemon
//! must independently confirm unlocked via `lock_state` within [`HOME_ESCAPE_LOCK_TIMEOUT`], then
//! the host privacy curtain must still be inactive. Refuse batches and all other input.

use std::time::{Duration, Instant};

use super::live_evidence::LiveEvidence;
use super::*;

pub(crate) const HOME_ESCAPE_LOCK_TIMEOUT: Duration = Duration::from_secs(3);
/// A foreground read that failed or named no app after at least this long reads as a slow app.
pub(crate) const SLOW_FOREGROUND_READ: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ForegroundUnread {
    /// The read timed out, accessibility was busy, or it took [`SLOW_FOREGROUND_READ`] or more.
    Slow,
    Unknown,
}

#[derive(Debug, Clone)]
pub(crate) struct FailedRead {
    evidence: LiveEvidence,
    unread: ForegroundUnread,
    started: Instant,
}

impl FailedRead {
    pub(super) fn unanswered(unread: ForegroundUnread, started: Instant) -> Self {
        Self {
            evidence: LiveEvidence::default(),
            unread,
            started,
        }
    }

    pub(super) fn answered(detail: &Value, unread: ForegroundUnread, started: Instant) -> Self {
        Self {
            evidence: LiveEvidence::from_payload(detail),
            unread,
            started,
        }
    }
}

impl ForegroundUnread {
    pub(crate) fn classify(
        code: Option<&str>,
        err: Option<&PhoneError>,
        elapsed: Duration,
    ) -> Self {
        let code_slow = code.is_some_and(|c| {
            matches!(
                c.trim().to_ascii_lowercase().as_str(),
                "ax_timeout"
                    | "ax_tree_timeout"
                    | "ax_tree_too_large"
                    | "accessibility_busy"
                    | "uiautomation_busy"
                    | "app_unresponsive"
            )
        });
        let err_slow = match err {
            Some(PhoneError::Busy { .. }) => true,
            Some(PhoneError::PolicyDenied { code, .. }) => matches!(
                code.trim().to_ascii_lowercase().as_str(),
                "ax_timeout"
                    | "ax_tree_timeout"
                    | "ax_tree_too_large"
                    | "accessibility_busy"
                    | "uiautomation_busy"
                    | "app_unresponsive"
            ),
            Some(PhoneError::Transport(msg)) => {
                let msg = msg.to_ascii_lowercase();
                msg.contains("timed out") || msg.contains("timeout")
            }
            _ => false,
        };
        if code_slow || err_slow || elapsed >= SLOW_FOREGROUND_READ {
            Self::Slow
        } else {
            Self::Unknown
        }
    }
}

/// Only explicit read failures can permit Home. Missing codes and security refusals cannot.
pub(crate) fn is_unreadable_foreground_code(code: Option<&str>) -> bool {
    code.is_some_and(|code| {
        matches!(
            code.trim().to_ascii_lowercase().as_str(),
            "foreground_app_unknown"
                | "foreground_unknown"
                | "ax_timeout"
                | "ax_tree_timeout"
                | "ax_tree_too_large"
                | "screen_not_readable"
                | "accessibility_busy"
                | "uiautomation_busy"
                | "window_not_ready"
                | "app_unresponsive"
        )
    })
}

/// Accessibility contention: the app's tree is busy, which says nothing about lock or policy.
pub(crate) fn is_accessibility_busy(code: &str) -> bool {
    matches!(
        code.trim().to_ascii_lowercase().as_str(),
        "accessibility_busy" | "uiautomation_busy"
    )
}

/// Accept AX contention, timeouts or read-only failures identified by daemon code before `:`. Never
/// search free text or override typed refusals.
pub(crate) fn escape_eligible_error(err: &PhoneError) -> bool {
    match err {
        PhoneError::Busy { code, .. } => is_accessibility_busy(code),
        PhoneError::PolicyDenied { code, .. } => is_unreadable_foreground_code(Some(code)),
        PhoneError::Transport(msg) => {
            msg == crate::sidecar::uds::UDS_TIMEOUT
                || msg.split_once(':').is_some_and(|(code, _)| {
                    matches!(
                        code.trim(),
                        "ax_timeout"
                            | "ax_tree_timeout"
                            | "ax_tree_too_large"
                            | "screen_not_readable"
                            | "accessibility_busy"
                            | "foreground_app_unknown"
                            | "foreground_unknown"
                            | "window_not_ready"
                            | "app_unresponsive"
                    )
                })
        }
        _ => false,
    }
}

fn refusal(method: &str, code: &str, reason: &str, elapsed: Duration) -> CommandReceipt {
    CommandReceipt {
        verdict: CommandVerdict::Refused,
        effect: ActionEffect::NotSent,
        snapshot_id: None,
        error_code: Some(code.to_owned()),
        nothing_sent: true,
        detail: json!({
            "method": method,
            "reason": reason,
            "foregroundReadMs": u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
        }),
    }
}

/// Slow reads yield `app_unresponsive`, others `foreground_app_unknown`.
pub(crate) fn foreground_unread_refusal(
    method: &str,
    unread: ForegroundUnread,
    elapsed: Duration,
) -> CommandReceipt {
    match unread {
        ForegroundUnread::Slow => refusal(
            method,
            "app_unresponsive",
            "the foreground app did not answer accessibility queries in time; it may be hung",
            elapsed,
        ),
        ForegroundUnread::Unknown => refusal(
            method,
            "foreground_app_unknown",
            "could not verify live foreground app before mutating",
            elapsed,
        ),
    }
}

impl Goat2PhoneAdapter {
    async fn denied_bundle(
        &self,
        device_id: &str,
        method: &str,
        bundle: &str,
    ) -> Option<(String, String)> {
        let platform = self.resolve_device_platform(device_id).await;
        match self.policy_guard.evaluate(&PolicyContext {
            device_id: device_id.to_owned(),
            platform,
            foreground_bundle: Some(bundle.to_owned()),
            allow_control: true,
            method: method.to_owned(),
            is_mutating: true,
            secret_handle: None,
        }) {
            PolicyDecision::Deny { code, reason } => Some((code, reason)),
            _ => None,
        }
    }

    /// Keep the first denied app until the next observation so a hung read cannot bypass policy.
    pub(super) async fn remember_denied_bundle(
        &self,
        device_id: &str,
        method: &str,
        bundles: &[String],
    ) -> Option<(String, String)> {
        for bundle in bundles {
            if let Some(denied) = self.denied_bundle(device_id, method, bundle).await {
                self.note_live_foreground(device_id, bundle);
                return Some(denied);
            }
        }
        None
    }

    /// Remember a denied foreground before other checks can refuse input.
    pub(super) async fn remember_denied_foreground(
        &self,
        device_id: &str,
        method: &str,
        detail: &Value,
    ) {
        let foreground: Vec<String> = ["foregroundBundle", "foreground_bundle"]
            .iter()
            .filter_map(|key| detail.get(*key)?.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect();
        self.remember_denied_bundle(device_id, method, &foreground)
            .await;
    }

    /// `last_known_fg` predates the failed read, which may have cleared the cache.
    pub(super) async fn home_escape_without_foreground(
        &self,
        device_id: &str,
        method: &str,
        last_known_fg: Option<&str>,
        expected_peer: Option<UdsPeerIdentity>,
        read: FailedRead,
    ) -> Result<VerifiedSidecarForeground, CommandReceipt> {
        let FailedRead {
            evidence,
            unread,
            started: read_started,
        } = read;
        let refused =
            |code: &str, reason: &str| refusal(method, code, reason, read_started.elapsed());
        // First, so that a denied app is remembered whatever refuses this press.
        let denied = self
            .remember_denied_bundle(device_id, method, &evidence.bundles)
            .await;
        if evidence.locked == Some(true) {
            return Err(refused(
                "device_locked",
                "device locked before mutating action",
            ));
        }
        let cached = self
            .last_observed
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(device_id)
            .cloned();
        // This lock survived the earlier check in [super::lock_gate].
        let still_locked = cached.as_ref().is_some_and(|obs| obs.locked == Some(true));
        if let Some((code, reason)) = denied {
            return Err(refused(&code, &reason));
        }
        if let Some((code, reason)) = &evidence.finding {
            return Err(refused(code, reason));
        }
        let cached_fg = cached.and_then(|obs| obs.foreground_bundle);
        for fg in [last_known_fg, cached_fg.as_deref()]
            .into_iter()
            .flatten()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if let Some((code, reason)) = self.denied_bundle(device_id, method, fg).await {
                return Err(refused(&code, &reason));
            }
        }
        if still_locked {
            return Err(refused(
                "device_locked",
                "device locked before mutating action",
            ));
        }
        match self.live_lock_answer(device_id, expected_peer).await {
            Some((Some(false), peer)) => {
                if expected_peer.is_some_and(|expected| expected != peer) {
                    *self.sidecar_caps.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    return Err(refused(
                        "control_locked",
                        "sidecar daemon identity changed during the lock check; retry",
                    ));
                }
                // An emergency stop or a protected step may have begun during the query.
                if self.privacy_curtain.is_active(device_id) {
                    return Err(refused(
                        "privacy_curtain_active",
                        "privacy curtain active before mutating action",
                    ));
                }
                Ok(VerifiedSidecarForeground {
                    bundle: None,
                    expected_peer: Some(peer),
                })
            }
            Some((Some(true), _)) => Err(refused(
                "device_locked",
                "device locked before mutating action",
            )),
            _ => Err(foreground_unread_refusal(
                method,
                unread,
                read_started.elapsed(),
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn huge_tree_and_unreadable_codes_allow_unlocked_home_escape() {
        for code in [
            "ax_timeout",
            "ax_tree_timeout",
            "ax_tree_too_large",
            "screen_not_readable",
            "foreground_app_unknown",
        ] {
            assert!(
                is_unreadable_foreground_code(Some(code)),
                "expected {code} to allow unlocked home escape"
            );
        }
        for blocked in [
            "device_locked",
            "privacy_curtain_active",
            "secure_screen_detected",
            "sensitive_app_blocked",
        ] {
            assert!(
                !is_unreadable_foreground_code(Some(blocked)),
                "expected {blocked} to stay refused"
            );
        }
        assert_eq!(
            ForegroundUnread::classify(Some("ax_tree_timeout"), None, Duration::from_millis(50)),
            ForegroundUnread::Slow
        );
        assert_eq!(
            ForegroundUnread::classify(Some("ax_tree_too_large"), None, Duration::from_millis(50)),
            ForegroundUnread::Slow
        );
    }
}
