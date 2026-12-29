//! Pairing invite lifecycle: QR generation, arming, cancellation, and expiry for [`super::Phones`].

use std::sync::Arc;

use goat2_contracts::{MAX_PHONES, PhoneInvite, PhoneInviteEndReason, PhonePairingOutcome};
use goat2_mesh::pen::{
    InviteSecret, OpError, PenChannel, Registration, invite_id, invite_psk, pair_link, pair_qr,
    pair_qr_direct, qr_direct_addrs,
};

use super::types::{
    Decision, INVITE_LIFETIME_MS, InviteEnd, InviteError, PairingEvent, now_ms, rfc3339_ms,
};
use super::{Phones, relays};

pub(super) struct LiveInvite {
    pub(super) id: String,
    pub(super) expires_at_ms: u64,
    pub(super) starts: usize,
}

/// A service.invite op under way: dropped before an answer settled it (an error without an answer, or the caller's
/// future dropped while the op was out), it fails closed through [Phones::invite_outcome_unknown].
struct InviteInFlight {
    phones: Arc<Phones>,
    settled: bool,
}

impl Drop for InviteInFlight {
    fn drop(&mut self) {
        if !self.settled {
            self.phones.invite_outcome_unknown();
        }
    }
}

impl Phones {
    /// Tests: an invite of this id is this machine's live one (as create_invite leaves it), with no Pen node.
    #[cfg(any(test, feature = "test-support"))]
    pub fn live_invite_for_test(&self, id: &str) {
        self.pairing
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .invite = Some(LiveInvite {
            id: id.to_owned(),
            expires_at_ms: now_ms() + INVITE_LIFETIME_MS,
            starts: 0,
        });
    }

    /// create_phone_invite: a new Pen service invite on the current registration (it replaces this machine's live
    /// one, whose waiting pairings end as expired) and the QR text for it. The secret leaves this function only
    /// inside the QR text.
    pub async fn create_invite(self: &Arc<Self>) -> Result<PhoneInvite, InviteError> {
        let _change = self.change.lock().await;
        if self.list.lock().unwrap_or_else(|p| p.into_inner()).len() >= MAX_PHONES {
            return Err(InviteError::Full);
        }
        let registration = self
            .registration
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .ok_or(InviteError::NotAvailable)?;
        let node = self
            .node
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()
            .ok_or(InviteError::NotAvailable)?;
        // the link scheme registered by GOAT 2 Mobile for this channel
        let scheme = match node.channel {
            PenChannel::Release => "goat2",
            PenChannel::Dev => "goat2-dev",
        };
        let relays = relays::for_invite(&node);
        let direct_on = self.qr_direct();
        if relays.is_empty() && !direct_on {
            return Err(InviteError::NoRelay);
        }
        let secret = InviteSecret::random();
        let id = invite_id(node.channel, &secret);
        let psk = invite_psk(
            node.channel,
            &secret,
            &node.node_id,
            &node.noise_pub,
            crate::pen_service::SERVICE,
        );
        let expires_at_ms = now_ms() + INVITE_LIFETIME_MS;
        let qr = if direct_on {
            // Only the invite answer names the node's addresses (Pen v1.7), so the invite is armed first. A node older
            // than 1.7 names none and the QR stays version 1, which every phone reads.
            let candidates = self
                .arm_invite(&registration, &id, &psk, expires_at_ms)
                .await?;
            match pair_qr_direct(
                &node.node_id,
                &node.noise_pub,
                &secret,
                (expires_at_ms / 1000) as u32,
                &relays,
                &qr_direct_addrs(&candidates),
            ) {
                Ok(qr) => qr,
                Err(_) => {
                    // No path a phone could take. The armed invite replaced the live one at the node, so that one's
                    // waiting pairings end here, and the new one (whose secret dies with this call) is dropped there.
                    // The live QR ends as "ended", not "replaced": no newer code shows, only this call's error.
                    let live = self
                        .pairing
                        .lock()
                        .unwrap_or_else(|p| p.into_inner())
                        .invite
                        .as_ref()
                        .map(|i| i.id.clone());
                    if let Some(live) = live {
                        self.expire_invite(&live, PhoneInviteEndReason::Ended);
                    }
                    if let Err(err) = registration.cancel_invite(&id).await {
                        tracing::warn!(
                            ?err,
                            "the Pen node did not take the cancel of an invite no QR shows; it expires there"
                        );
                    }
                    return Err(if relays.is_empty() {
                        InviteError::NoPath
                    } else {
                        InviteError::NoRelay
                    });
                }
            }
        } else {
            let qr = pair_qr(
                &node.node_id,
                &node.noise_pub,
                &secret,
                (expires_at_ms / 1000) as u32,
                &relays,
            )
            .map_err(|_| InviteError::NoRelay)?;
            self.arm_invite(&registration, &id, &psk, expires_at_ms)
                .await?;
            qr
        };
        // the replaced invite cannot pair any more: its waiting pairings end
        let (replaced, replaced_invite): (Vec<String>, Option<InviteEnd>) = {
            let mut state = self.pairing.lock().unwrap_or_else(|p| p.into_inner());
            let replaced_invite = state
                .invite
                .as_ref()
                .map(|i| i.id.clone())
                .filter(|live| *live != id)
                .and_then(|live| {
                    state.take_live_invite(&live, PhoneInviteEndReason::Replaced, now_ms())
                });
            state.invite = Some(LiveInvite {
                id: id.clone(),
                expires_at_ms,
                starts: 0,
            });
            let replaced = state
                .pending
                .iter()
                .filter(|(_, p)| p.view.invite_id != id)
                .map(|(k, _)| k.clone())
                .collect();
            (replaced, replaced_invite)
        };
        for pairing in replaced {
            self.end(
                &pairing,
                Decision::Refused("expired"),
                PhonePairingOutcome::Expired,
            );
        }
        if let Some(end) = replaced_invite {
            self.announce_invite_end(end);
        }
        // the invite ends at its expiry with every pairing still waiting on it
        let deadline = tokio::time::Instant::now()
            + std::time::Duration::from_millis(expires_at_ms.saturating_sub(now_ms()));
        let phones = self.clone();
        let invite = id.clone();
        tokio::spawn(async move {
            tokio::time::sleep_until(deadline).await;
            phones.expire_invite(&invite, PhoneInviteEndReason::Expired);
        });
        Ok(PhoneInvite {
            invite_id: id,
            qr: pair_link(scheme, &qr),
            expires_at: rfc3339_ms(expires_at_ms),
        })
    }

    /// cancel_phone_invite (R-E's Cancel, and leaving the pairing dialog): the live invite stops pairing at once and
    /// every pairing still waiting on it ends as expired. It ends here first, so this host refuses a pairing on it
    /// even when the Pen node cannot be told (fails toward revoking); then the node forgets it (service.invite.cancel).
    /// An id that is not the live invite (expired, replaced or cancelled already) changes nothing and succeeds.
    /// The host is the authority (as in GOAT 1, penPhonePairing.ts:323-325): when the node does not take the cancel the
    /// invite is still dead here, so that is logged and the cancel succeeds; the node drops the invite at its expiry.
    pub async fn cancel_invite(self: &Arc<Self>, invite: &str) -> Result<(), InviteError> {
        let _change = self.change.lock().await;
        let live = self
            .pairing
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .invite
            .as_ref()
            .is_some_and(|i| i.id == invite);
        if !live {
            return Ok(());
        }
        self.expire_invite(invite, PhoneInviteEndReason::Cancelled);
        let registration = self
            .registration
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        if let Some(registration) = registration
            && let Err(err) = registration.cancel_invite(invite).await
        {
            tracing::warn!(%invite, ?err, "the Pen node did not take the invite cancel; it is refused here and expires at the node");
        }
        Ok(())
    }

    /// `invite` stops pairing: its waiting pairings end, then (when it was the live invite) phone_invite_ended says why.
    pub(super) fn expire_invite(&self, invite: &str, reason: PhoneInviteEndReason) {
        if let Some(end) = self.expire_invite_inner(invite, reason) {
            self.announce_invite_end(end);
        }
    }

    /// The local UI hears that an invite ended (sent after the pairing lock is released).
    pub(super) fn announce_invite_end(&self, end: InviteEnd) {
        let _ = self.events.send(PairingEvent::InviteEnded(end));
    }

    /// The invite ends the host still keeps (the last [super::types::INVITE_ENDS_KEPT], none older than an invite's lifetime), oldest
    /// first: a phone feed that fell behind sends them again (phone_invite_ended).
    pub fn recent_invite_ends(&self) -> Vec<InviteEnd> {
        let now = now_ms();
        self.pairing
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .invite_ends
            .iter()
            .filter(|(at, _)| now.saturating_sub(*at) <= INVITE_LIFETIME_MS)
            .map(|(_, end)| end.clone())
            .collect()
    }

    /// service.invite on the node, failing closed when its outcome is unknown. The node replaces its live invite when
    /// it takes the op, so an op that ended without an answer (no answer in time, a broken or ended registration, an
    /// answer that is not this op's, or this future dropped while the op was out) may have replaced it: the live invite
    /// ends here too, with every pairing still waiting on it, and the Pen service registers again (a broken
    /// registration takes no more ops). A refusal is an answer: nothing changed at the node, so nothing changes here.
    /// Review of decc187b1, P2.
    async fn arm_invite(
        self: &Arc<Self>,
        registration: &Registration,
        id: &str,
        psk: &[u8; 32],
        expires_at_ms: u64,
    ) -> Result<Vec<String>, InviteError> {
        let mut in_flight = InviteInFlight {
            phones: self.clone(),
            settled: false,
        };
        let result = registration.invite(id, psk, expires_at_ms).await;
        in_flight.settled = matches!(result, Ok(_) | Err(OpError::Refused | OpError::Invalid(_)));
        result.map_err(|_| InviteError::Node)
    }

    /// The live invite ends here as if replaced, and the Pen service registers again (see [Phones::arm_invite]).
    fn invite_outcome_unknown(&self) {
        let live = self
            .pairing
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .invite
            .as_ref()
            .map(|i| i.id.clone());
        if let Some(live) = live {
            // Ended, not replaced: the host does not know whether the node took the newer invite.
            self.expire_invite(&live, PhoneInviteEndReason::Ended);
        }
        tracing::warn!(
            "a phone invite op on the Pen node ended without an answer; its live invite ended here and the registration starts again"
        );
        self.rejoin.notify_one();
    }

    /// Ends `invite`'s waiting pairings and takes it out when it is live; returns its end for the caller to announce
    /// after any further pairing end (burn-on-accept announces after the accepted pairing's own end).
    pub(super) fn expire_invite_inner(
        &self,
        invite: &str,
        reason: PhoneInviteEndReason,
    ) -> Option<InviteEnd> {
        let (ended, invite_end): (Vec<String>, Option<InviteEnd>) = {
            let mut state = self.pairing.lock().unwrap_or_else(|p| p.into_inner());
            let invite_end = state.take_live_invite(invite, reason, now_ms());
            let ended = state
                .pending
                .iter()
                .filter(|(_, p)| p.view.invite_id == invite)
                .map(|(k, _)| k.clone())
                .collect();
            (ended, invite_end)
        };
        for id in ended {
            self.end(
                &id,
                Decision::Refused("expired"),
                PhonePairingOutcome::Expired,
            );
        }
        invite_end
    }
}
