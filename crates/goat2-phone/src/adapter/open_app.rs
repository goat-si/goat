//! `phone.openApp` settles from the live foreground app (#6349).
//!
//! On a physical iPhone an app switch can outlast the daemon's own call, so `openApp` came back
//! as a transport error (`unknown_outcome`, session tainted) even when the app had come to the
//! front. When the launch outcome is uncertain, the host reads the foreground app once, bounded by
//! [`OPEN_APP_VERIFY_TIMEOUT`]: the requested app in front of a device that explicitly reports
//! unlocked, read from the same daemon instance the launch went to, settles the call as done (with
//! the activation time); anything else (no lock answer, another daemon, another app) keeps the
//! uncertain outcome and its taint.
//! A launch that answered done reports its activation time too.

use std::time::{Duration, Instant};

use super::live_evidence::LiveEvidence;
use super::*;

/// Bound of the foreground read that settles an uncertain `openApp`.
pub(crate) const OPEN_APP_VERIFY_TIMEOUT: Duration = Duration::from_secs(8);

fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

fn nonempty(bundle: Option<String>) -> Option<String> {
    bundle
        .map(|b| b.trim().to_owned())
        .filter(|b| !b.is_empty())
}

impl Goat2PhoneAdapter {
    /// Settles the sidecar's answer to `openApp(bundle_id)` sent at `started` to the daemon
    /// `dispatch_peer` (see module docs).
    pub(super) async fn settle_open_app(
        &self,
        target: &CommandTarget,
        bundle_id: &str,
        started: Instant,
        dispatch_peer: Option<UdsPeerIdentity>,
        result: Result<CommandReceipt, PhoneError>,
    ) -> Result<CommandReceipt, PhoneError> {
        let uncertain = match &result {
            Ok(r) => r.effect.is_tainting() || r.verdict == CommandVerdict::Unverifiable,
            Err(err) => matches!(err, PhoneError::Transport(_)),
        };
        if !uncertain {
            return result.map(|mut r| {
                if r.verdict == CommandVerdict::Confirmed
                    && r.effect == ActionEffect::Done
                    && let Some(detail) = r.detail.as_object_mut()
                {
                    detail
                        .entry("activationMs")
                        .or_insert(json!(millis(started.elapsed())));
                }
                r
            });
        }
        let Some(dispatch_peer) = dispatch_peer else {
            return result;
        };
        let live = tokio::time::timeout(OPEN_APP_VERIFY_TIMEOUT, self.read_live_foreground(target))
            .await
            .ok()
            .flatten();
        match live {
            Some((fg, locked, peer))
                if fg.eq_ignore_ascii_case(bundle_id)
                    && locked == Some(false)
                    && peer == dispatch_peer =>
            {
                Ok(CommandReceipt {
                    verdict: CommandVerdict::Confirmed,
                    effect: ActionEffect::Done,
                    snapshot_id: None,
                    error_code: None,
                    nothing_sent: false,
                    detail: json!({
                        "method": "phone.openApp",
                        "bundleId": bundle_id,
                        "foregroundBundle": fg,
                        "activationMs": millis(started.elapsed()),
                        "verifiedBy": "foreground",
                        "recoveredFrom": "transport_error",
                    }),
                })
            }
            _ => result,
        }
    }

    /// The live foreground app, lock flag and answering daemon, from `probe_foreground` when the
    /// daemon offers it, else from a background observe. `None` when neither names an app.
    async fn read_live_foreground(
        &self,
        target: &CommandTarget,
    ) -> Option<(String, Option<bool>, UdsPeerIdentity)> {
        if self.sidecar_capabilities().await.probe_foreground
            && let Ok((probe, raw, peer)) = self
                .sidecar
                .probe_foreground_with_identity(&target.device_id)
                .await
            && let Some(fg) = nonempty(probe.foreground_bundle)
        {
            return Some((fg, LiveEvidence::from_payload(&raw).locked, peer));
        }
        let (receipt, peer) = self
            .sidecar
            .observe_background_with_identity(target)
            .await
            .ok()?;
        if receipt.verdict != CommandVerdict::Confirmed {
            return None;
        }
        let locked = LiveEvidence::from_payload(&receipt.detail).locked;
        nonempty(parse_cached_observation(&receipt).foreground_bundle).map(|fg| (fg, locked, peer))
    }
}
