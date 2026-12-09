//! Host-owned `wait_auth` handoffs on [`Goat2PhoneAdapter`] for every device it drives.
//!
//! A device on an in-process driver keeps its challenge in the engine session, which already
//! refuses input while it is pending. A device served by the `agent-iphone` sidecar has no engine
//! session, so the adapter keeps its challenge here and refuses input to it the same way
//! (`wait_auth_pending`) until the challenge is resumed with its one-time token or withdrawn.

use serde_json::json;

use super::Goat2PhoneAdapter;
use crate::guards::{WaitAuthChallenge, WaitAuthIssue};
use crate::protocol::{ActionEffect, CommandReceipt, CommandTarget, CommandVerdict, PhoneCommand};

fn refused(code: &str, detail: serde_json::Value) -> CommandReceipt {
    CommandReceipt {
        verdict: CommandVerdict::Refused,
        effect: ActionEffect::NotSent,
        snapshot_id: None,
        error_code: Some(code.to_owned()),
        nothing_sent: true,
        detail,
    }
}

fn now_epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

impl Goat2PhoneAdapter {
    /// Opens a `wait_auth` handoff on `target` and then releases the device's input session so a
    /// person can authenticate on it. Refused with `wait_auth_pending` while another handoff is
    /// open. The returned [`WaitAuthIssue`] holds the one-time resume token: the caller keeps it
    /// on the host. When the release is refused or its outcome is unknown the challenge is
    /// withdrawn and the release's receipt is returned (an unknown release taints the session).
    pub async fn begin_wait_auth_for(
        &self,
        target: CommandTarget,
        reason: &str,
        timeout_ms: u64,
    ) -> Result<WaitAuthIssue, CommandReceipt> {
        let issue = self
            .open_wait_auth(&target.device_id, reason, timeout_ms)
            .await?;
        let device_id = target.device_id.clone();
        let release = self.release_for_wait_auth(target).await;
        if let Err(receipt) = release {
            self.withdraw_wait_auth(&device_id, &issue.challenge.challenge_id)
                .await;
            return Err(receipt);
        }
        Ok(issue)
    }

    /// Releases the device's input session for an open handoff (step two of
    /// [`Self::begin_wait_auth_for`]); `Err` carries the release's receipt when it was refused or
    /// its outcome is unknown (an unknown release taints the session). The caller withdraws.
    pub async fn release_for_wait_auth(&self, target: CommandTarget) -> Result<(), CommandReceipt> {
        let release = self.act(target, PhoneCommand::ReleaseHid).await;
        if release.verdict == CommandVerdict::Confirmed && release.effect == ActionEffect::Done {
            Ok(())
        } else {
            Err(release)
        }
    }

    /// Opens a `wait_auth` handoff on `device_id` without touching the device (step one of
    /// [`Self::begin_wait_auth_for`]), so a caller can arm its own withdraw guard before the
    /// release. Refused with `wait_auth_pending` while another handoff is open. The challenge
    /// expires on its own after `timeout_ms`.
    pub async fn open_wait_auth(
        &self,
        device_id: &str,
        reason: &str,
        timeout_ms: u64,
    ) -> Result<WaitAuthIssue, CommandReceipt> {
        let device_id = device_id.to_owned();
        let method = PhoneCommand::WaitAuth {
            reason: String::new(),
            timeout_ms,
        }
        .method_name();
        let pending = || refused("wait_auth_pending", json!({ "method": method }));
        if self.use_sidecar_for(&device_id).await {
            self.note_sidecar_device(&device_id);
            let mut challenges = self
                .sidecar_wait_auth
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let controller = challenges.entry(device_id.clone()).or_default();
            if controller.is_pending() {
                return Err(pending());
            }
            Ok(controller.begin(&device_id, None, reason, timeout_ms))
        } else {
            match self
                .engine
                .try_begin_wait_auth(&device_id, reason, timeout_ms)
                .await
            {
                Ok(Some(issue)) => Ok(issue),
                Ok(None) => Err(pending()),
                Err(err) => Err(refused(
                    "device_not_found",
                    json!({ "method": method, "reason": err.to_string() }),
                )),
            }
        }
    }

    /// Withdraws the pending handoff `challenge_id` on `device_id` without resuming it (timed out
    /// or abandoned); its token can never be used afterwards. `false` when it is no longer pending.
    pub async fn withdraw_wait_auth(&self, device_id: &str, challenge_id: &str) -> bool {
        let withdrawn_here = self
            .sidecar_wait_auth
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get_mut(device_id)
            .is_some_and(|controller| controller.withdraw(challenge_id));
        withdrawn_here
            || self
                .engine
                .withdraw_wait_auth(device_id, challenge_id)
                .await
    }

    /// The handoff this adapter holds for a sidecar device, if one is open. A challenge past its
    /// own timeout is dropped here, so a host that never came back cannot block the device forever.
    pub(super) fn sidecar_wait_auth_challenge(&self, device_id: &str) -> Option<WaitAuthChallenge> {
        let mut challenges = self
            .sidecar_wait_auth
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let controller = challenges.get_mut(device_id)?;
        let challenge = controller.pending_challenge()?.clone();
        if now_epoch_ms().saturating_sub(challenge.issued_at_ms) > challenge.timeout_ms {
            controller.withdraw(&challenge.challenge_id);
            return None;
        }
        Some(challenge)
    }

    /// `wait_auth_pending` refusal for input to a sidecar device with an open handoff.
    pub(super) fn sidecar_wait_auth_refusal(
        &self,
        device_id: &str,
        method: &str,
    ) -> Option<CommandReceipt> {
        self.sidecar_wait_auth_challenge(device_id).map(|_| {
            refused(
                "wait_auth_pending",
                json!({
                    "method": method,
                    "reason": "human authentication handoff is pending",
                }),
            )
        })
    }

    /// Resumes a sidecar device's handoff with its one-time token; `None` when this adapter holds
    /// no handoff for the device (the engine's session handles it).
    pub(super) fn resume_sidecar_wait_auth(
        &self,
        device_id: &str,
        resume_token: &str,
        intent_digest: &str,
    ) -> Option<CommandReceipt> {
        let mut challenges = self
            .sidecar_wait_auth
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let controller = challenges.get_mut(device_id)?;
        let method = "phone.resumeAuth";
        Some(
            match controller.verify_and_consume(resume_token, intent_digest) {
                Ok(resumed) => CommandReceipt {
                    verdict: CommandVerdict::Confirmed,
                    effect: ActionEffect::Done,
                    snapshot_id: None,
                    error_code: None,
                    nothing_sent: false,
                    detail: json!({
                        "method": method,
                        "deviceId": device_id,
                        "challengeId": resumed.challenge_id,
                        "intentDigest": resumed.intent_digest,
                        "resumedAtMs": resumed.resumed_at_ms,
                    }),
                },
                Err(rejection) => CommandReceipt {
                    verdict: rejection.verdict(),
                    effect: rejection.effect(),
                    snapshot_id: None,
                    error_code: Some(rejection.error_code().to_owned()),
                    nothing_sent: true,
                    detail: json!({
                        "method": method,
                        "deviceId": device_id,
                        "rejection": rejection,
                    }),
                },
            },
        )
    }
}
