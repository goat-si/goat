//! Leaving an app with one `phone.press('home')` when the app cannot say what is in front
//! (#6367), and the refusal other input gets in that state.
//!
//! When the foreground app's main thread is saturated, the sidecar's accessibility reads
//! (`probe_foreground`, `observe { background: true }`) time out or answer with no app. Input
//! must still refuse then, but a single Home press is the way out of a hung app, so it may go
//! ahead when every remaining guard still holds:
//!
//! - the last observation did not show a locked device or an app the sensitive-app policy denies;
//! - the daemon's own `lock_state` (it does not read the app's accessibility tree) says unlocked
//!   within [`HOME_ESCAPE_LOCK_TIMEOUT`], over the same daemon the dispatch is bound to.
//!
//! A locked or unknown lock state, a denied app, a batch, or any other button stays refused.

use std::time::{Duration, Instant};

use super::*;

/// Bound of the daemon `lock_state` query on the home-escape path.
pub(crate) const HOME_ESCAPE_LOCK_TIMEOUT: Duration = Duration::from_secs(3);
/// A foreground read that failed or named no app after at least this long reads as a slow app.
pub(crate) const SLOW_FOREGROUND_READ: Duration = Duration::from_secs(3);

/// Why the live foreground app could not be read before a mutating action.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ForegroundUnread {
    /// The read timed out, accessibility was busy, or it took [`SLOW_FOREGROUND_READ`] or more.
    Slow,
    /// Any other failure.
    Unknown,
}

/// A foreground read that failed: why, when it started, and the lock state it still reported.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FailedRead {
    pub(crate) live_locked: Option<bool>,
    pub(crate) unread: ForegroundUnread,
    pub(crate) started: Instant,
}

impl ForegroundUnread {
    /// Classifies a failed foreground read from its error code or error and its duration.
    pub(crate) fn classify(
        code: Option<&str>,
        err: Option<&PhoneError>,
        elapsed: Duration,
    ) -> Self {
        let code_slow = code.is_some_and(|c| {
            matches!(
                c.trim().to_ascii_lowercase().as_str(),
                "ax_timeout" | "accessibility_busy" | "uiautomation_busy" | "app_unresponsive"
            )
        });
        let err_slow = match err {
            Some(PhoneError::Busy { .. }) => true,
            Some(PhoneError::PolicyDenied { code, .. }) => matches!(
                code.trim().to_ascii_lowercase().as_str(),
                "ax_timeout" | "accessibility_busy" | "uiautomation_busy" | "app_unresponsive"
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

/// The codes of a non-confirmed background observation that only say the app could not be read
/// (never a lock, secure screen, curtain or policy answer), so a Home press may still try the
/// escape. A receipt without a code proves nothing and is not one of them.
pub(crate) fn is_unreadable_foreground_code(code: Option<&str>) -> bool {
    code.is_some_and(|code| {
        matches!(
            code.trim().to_ascii_lowercase().as_str(),
            "foreground_app_unknown"
                | "foreground_unknown"
                | "ax_timeout"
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

/// A failed foreground read the Home escape may follow: accessibility contention, the request
/// timing out, or a daemon error whose code (the part before `:` of `"<code>: <message>"`) only
/// says the app could not be read. The free-form message is never searched. Every typed refusal
/// (policy, control lock, curtain, secure screen, stale snapshot, missing device) keeps its answer.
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

/// The refusal for input when the foreground app could not be read: `app_unresponsive` when the
/// read was slow (the app is likely hung), else `foreground_app_unknown`.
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
    /// Decides a single Home press whose live foreground read failed (see the module docs).
    /// `last_known_fg` is the foreground known before this read (the read may have cleared the
    /// cache).
    pub(super) async fn home_escape_without_foreground(
        &self,
        device_id: &str,
        method: &str,
        last_known_fg: Option<&str>,
        expected_peer: Option<UdsPeerIdentity>,
        read: FailedRead,
    ) -> Result<VerifiedSidecarForeground, CommandReceipt> {
        let FailedRead {
            live_locked,
            unread,
            started: read_started,
        } = read;
        let refused =
            |code: &str, reason: &str| refusal(method, code, reason, read_started.elapsed());
        if live_locked == Some(true) {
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
        if cached.as_ref().is_some_and(|obs| obs.locked == Some(true)) {
            return Err(refused(
                "device_locked",
                "device locked before mutating action",
            ));
        }
        let cached_fg = cached.and_then(|obs| obs.foreground_bundle);
        for fg in [last_known_fg, cached_fg.as_deref()]
            .into_iter()
            .flatten()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let platform = self.resolve_device_platform(device_id).await;
            if let PolicyDecision::Deny { code, reason } =
                self.policy_guard.evaluate(&PolicyContext {
                    device_id: device_id.to_owned(),
                    platform,
                    foreground_bundle: Some(fg.to_owned()),
                    allow_control: true,
                    method: method.to_owned(),
                    is_mutating: true,
                    secret_handle: None,
                })
            {
                return Err(refused(&code, &reason));
            }
        }
        let answer = tokio::time::timeout(
            HOME_ESCAPE_LOCK_TIMEOUT,
            self.sidecar.device_lock_state_bound(
                device_id,
                expected_peer,
                HOME_ESCAPE_LOCK_TIMEOUT,
            ),
        )
        .await;
        match answer {
            Ok(Ok((Some(false), peer))) => {
                if expected_peer.is_some_and(|expected| expected != peer) {
                    *self.sidecar_caps.lock().unwrap_or_else(|e| e.into_inner()) = None;
                    return Err(refused(
                        "control_locked",
                        "sidecar daemon identity changed during the lock check; retry",
                    ));
                }
                Ok(VerifiedSidecarForeground {
                    bundle: None,
                    expected_peer: Some(peer),
                })
            }
            Ok(Ok((Some(true), _))) => Err(refused(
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
