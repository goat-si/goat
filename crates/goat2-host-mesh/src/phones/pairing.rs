//! Interactive pairing approval state machine for [`super::Phones`].

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex};

use goat2_contracts::{MAX_PHONES, PhoneInviteEndReason, PhonePairingOutcome, PhoneTrustLevel};
use tokio::sync::{broadcast, watch};

use super::invite::LiveInvite;
use super::types::{
    AnswerError, Decision, ENDED_KEPT, INVITE_ENDS_KEPT, INVITE_LIFETIME_MS, InviteEnd,
    MAX_INVITE_PAIRING_STARTS, MAX_PENDING_PAIRINGS, PAIRING_REPLACE_COOLDOWN_MS, PairingEvent,
    PairingView, StartPairingError, StoredPhone, default_owner_scopes, now_ms, random_id,
    rfc3339_ms,
};
use super::{Phones, room_revocations};

pub(super) struct Pending {
    pub(super) view: PairingView,
    pub(super) noise_pub: String,
    pub(super) sign_pub: Option<String>,
    pub(super) replaces: Option<String>,
    pub(super) started_at_ms: u64,
    pub(super) decided: watch::Sender<Option<Decision>>,
}

pub(super) struct AcceptedPairing {
    pub(super) pairing_id: String,
    pub(super) noise_pub: String,
    pub(super) device_id: String,
    pub(super) replaced: Vec<StoredPhone>,
}

#[derive(Default)]
pub(super) struct PairingState {
    pub(super) invite: Option<LiveInvite>,
    pub(super) pending: BTreeMap<String, Pending>,
    /// The last pairings that ended (bounded): a second answer for one gets already_answered, not not_found.
    pub(super) ended: VecDeque<String>,
    /// Recent accepted pairings (bounded to [ENDED_KEPT]) so a phone-side cancel that races with
    /// desktop approval revokes the losing approval cleanly and restores any replaced phone (#6752).
    pub(super) accepted_by_pairing: VecDeque<AcceptedPairing>,
    /// Pairing ids whose phone cancelled while an approval was starting or in flight (#6752).
    pub(super) cancelled_by_phone: VecDeque<String>,
    /// `(pairing_id, noise_pub)` currently being processed by [Phones::answer] before commit.
    pub(super) in_flight_answer: Option<(String, String)>,
    /// How recent invites ended, with the time they ended (at most [INVITE_ENDS_KEPT], none older than an invite's
    /// lifetime): a phone feed that fell behind sends them again, so no QR stays on screen for a dead invite.
    pub(super) invite_ends: VecDeque<(u64, InviteEnd)>,
}

impl PairingState {
    fn push_bounded<T>(queue: &mut VecDeque<T>, item: T) {
        while queue.len() >= ENDED_KEPT {
            queue.pop_front();
        }
        queue.push_back(item);
    }

    /// Takes the live invite out when it is `invite` and records why it ended. None when `invite` is not live (it
    /// already ended), so every invite ends once.
    pub(super) fn take_live_invite(
        &mut self,
        invite: &str,
        reason: PhoneInviteEndReason,
        now_ms: u64,
    ) -> Option<InviteEnd> {
        if self.invite.as_ref().is_none_or(|i| i.id != invite) {
            return None;
        }
        self.invite = None;
        let end = InviteEnd {
            invite_id: invite.to_owned(),
            reason,
        };
        self.invite_ends
            .retain(|(at, _)| now_ms.saturating_sub(*at) <= INVITE_LIFETIME_MS);
        while self.invite_ends.len() >= INVITE_ENDS_KEPT {
            self.invite_ends.pop_front();
        }
        self.invite_ends.push_back((now_ms, end.clone()));
        Some(end)
    }
}

impl Phones {
    /// The pairing feed besides the list: every pairing that starts or ends from now on.
    pub fn pairing_events(&self) -> broadcast::Receiver<PairingEvent> {
        self.events.subscribe()
    }

    /// The pairings waiting now (replayed to a new subscribe_phones, after the list).
    pub fn waiting(&self) -> Vec<PairingView> {
        self.pairing
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pending
            .values()
            .filter(|p| p.decided.borrow().is_none())
            .map(|p| p.view.clone())
            .collect()
    }

    /// A phone's POST /api/pen/pair on the current invite: a pairing waits for the person (phone_pairing).
    /// Fails with [StartPairingError::Expired] when the invite is not this machine's active live invite
    /// or has already expired, or [StartPairingError::QueueFull] when [MAX_PENDING_PAIRINGS] are already waiting.
    pub fn start_pairing(
        &self,
        invite: &str,
        noise_pub: &str,
        code: String,
        name: String,
        platform: String,
        replaces: Option<String>,
    ) -> Result<(String, watch::Receiver<Option<Decision>>), StartPairingError> {
        self.start_pairing_with_sign_pub(invite, noise_pub, None, code, name, platform, replaces)
    }

    /// Starts a pairing carrying an already-verified optional Ed25519 approval `sign_pub`
    /// (`PhoneBindPairV1` proved over this Noise pairing handshake).
    // discipline-allow: suppression-reason mirrors existing start_pairing_at signature with optional verified sign_pub
    #[allow(clippy::too_many_arguments)]
    pub fn start_pairing_with_sign_pub(
        &self,
        invite: &str,
        noise_pub: &str,
        sign_pub: Option<String>,
        code: String,
        name: String,
        platform: String,
        replaces: Option<String>,
    ) -> Result<(String, watch::Receiver<Option<Decision>>), StartPairingError> {
        self.start_pairing_with_sign_pub_at(
            invite,
            noise_pub,
            sign_pub,
            code,
            name,
            platform,
            replaces,
            now_ms(),
        )
    }

    /// Fail-closed pairing start checked against an explicit wall-clock timestamp `now_ms`.
    #[allow(clippy::too_many_arguments)] // reason: test helper mirroring start_pairing_with_sign_pub_at (moved from phones.rs)
    #[cfg(test)]
    pub(super) fn start_pairing_at(
        &self,
        invite: &str,
        noise_pub: &str,
        code: String,
        name: String,
        platform: String,
        replaces: Option<String>,
        now_ms: u64,
    ) -> Result<(String, watch::Receiver<Option<Decision>>), StartPairingError> {
        self.start_pairing_with_sign_pub_at(
            invite, noise_pub, None, code, name, platform, replaces, now_ms,
        )
    }

    // discipline-allow: suppression-reason mirrors existing start_pairing_at signature with optional verified sign_pub
    #[allow(clippy::too_many_arguments)]
    fn start_pairing_with_sign_pub_at(
        &self,
        invite: &str,
        noise_pub: &str,
        sign_pub: Option<String>,
        code: String,
        name: String,
        platform: String,
        replaces: Option<String>,
        now_ms: u64,
    ) -> Result<(String, watch::Receiver<Option<Decision>>), StartPairingError> {
        let (view, rx, replaced_prev) = {
            let mut state = self.pairing.lock().unwrap_or_else(|p| p.into_inner());
            let (expires_at_ms, starts) = state
                .invite
                .as_ref()
                .filter(|i| i.id == invite && i.expires_at_ms > now_ms)
                .map(|i| (i.expires_at_ms, i.starts))
                .ok_or(StartPairingError::Expired)?;
            if starts >= MAX_INVITE_PAIRING_STARTS {
                return Err(StartPairingError::QueueFull);
            }
            // Deduplicate retries from the same phone key: enforce a per-peer cooldown before
            // replacing its existing pending prompt so an attacker cannot flood approval cards.
            let prev_entry = state
                .pending
                .iter()
                .find(|(_, p)| p.noise_pub == noise_pub)
                .map(|(id, p)| (id.clone(), p.started_at_ms));
            if let Some((_, prev_started_at_ms)) = prev_entry
                && now_ms < prev_started_at_ms.saturating_add(PAIRING_REPLACE_COOLDOWN_MS)
            {
                return Err(StartPairingError::QueueFull);
            }
            let replaced_prev = prev_entry.and_then(|(id, _)| state.pending.remove(&id));
            if state.pending.len() >= MAX_PENDING_PAIRINGS {
                if let Some(prev) = replaced_prev {
                    state.pending.insert(prev.view.pairing_id.clone(), prev);
                }
                return Err(StartPairingError::QueueFull);
            }
            if let Some(live) = state.invite.as_mut() {
                live.starts = live.starts.saturating_add(1);
            }
            let view = PairingView {
                pairing_id: random_id(),
                invite_id: invite.to_owned(),
                code,
                name,
                platform,
                expires_at: rfc3339_ms(expires_at_ms),
            };
            let (decided, rx) = watch::channel(None);
            state.pending.insert(
                view.pairing_id.clone(),
                Pending {
                    view: view.clone(),
                    noise_pub: noise_pub.to_owned(),
                    sign_pub,
                    replaces,
                    started_at_ms: now_ms,
                    decided,
                },
            );
            (view, rx, replaced_prev)
        };
        if let Some(prev) = replaced_prev {
            let _ = prev.decided.send(Some(Decision::Refused("replaced")));
            let _ = self.events.send(PairingEvent::Ended {
                pairing_id: prev.view.pairing_id,
                outcome: PhonePairingOutcome::Expired,
            });
        }
        let id = view.pairing_id.clone();
        let _ = self.events.send(PairingEvent::Started(view));
        Ok((id, rx))
    }

    /// Ends a waiting pairing once: its phone gets the decision, the local UI phone_pairing_ended.
    pub(super) fn end(
        &self,
        pairing_id: &str,
        decision: Decision,
        outcome: PhonePairingOutcome,
    ) -> bool {
        let pending = self
            .pairing
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .pending
            .remove(pairing_id);
        let Some(pending) = pending else { return false };
        self.finish(pairing_id, pending, decision, outcome);
        true
    }

    /// A pairing taken out of the waiting set ends: its phone's answer, phone_pairing_ended, remembered as answered.
    fn finish(
        &self,
        pairing_id: &str,
        pending: Pending,
        decision: Decision,
        outcome: PhonePairingOutcome,
    ) {
        {
            let mut state = self.pairing.lock().unwrap_or_else(|p| p.into_inner());
            if state.ended.len() >= ENDED_KEPT {
                state.ended.pop_front();
            }
            state.ended.push_back(pairing_id.to_owned());
        }
        pending.decided.send_replace(Some(decision));
        let _ = self.events.send(PairingEvent::Ended {
            pairing_id: pairing_id.to_owned(),
            outcome,
        });
    }

    /// Phone-side cancel for a pairing started on `noise_pub`'s Noise session (#6752).
    ///
    /// Serialized with [Phones::answer] under `self.change`:
    /// - If the pairing is still waiting, removes it from `pending`, marks it ended so any later
    ///   approval is refused with [AnswerError::AlreadyAnswered], and notifies the desktop UI.
    /// - If an approval raced and won `self.change` right before this cancel, revokes the stored
    ///   phone created by that exact `(pairing_id, noise_pub)` so no orphaned entry remains.
    pub async fn cancel_pairing(self: &Arc<Self>, pairing_id: &str, noise_pub: &str) -> bool {
        {
            let mut state = self.pairing.lock().unwrap_or_else(|p| p.into_inner());
            let matches_pending = state
                .pending
                .get(pairing_id)
                .is_some_and(|p| p.noise_pub == noise_pub);
            let matches_in_flight = state
                .in_flight_answer
                .as_ref()
                .is_some_and(|(id, np)| id == pairing_id && np == noise_pub);
            if (matches_pending || matches_in_flight)
                && !state.cancelled_by_phone.iter().any(|id| id == pairing_id)
            {
                PairingState::push_bounded(&mut state.cancelled_by_phone, pairing_id.to_owned());
            }
        }
        let _change = self.change.lock().await;
        enum CancelAction {
            Pending(Box<Pending>),
            RevokeAccepted(Box<AcceptedPairing>),
            None,
        }
        let action = {
            let mut state = self.pairing.lock().unwrap_or_else(|p| p.into_inner());
            if state
                .pending
                .get(pairing_id)
                .is_some_and(|p| p.noise_pub == noise_pub)
            {
                match state.pending.remove(pairing_id) {
                    Some(pending) => CancelAction::Pending(Box::new(pending)),
                    None => CancelAction::None,
                }
            } else if let Some(pos) = state
                .accepted_by_pairing
                .iter()
                .position(|a| a.pairing_id == pairing_id && a.noise_pub == noise_pub)
            {
                match state.accepted_by_pairing.remove(pos) {
                    Some(accepted) => CancelAction::RevokeAccepted(Box::new(accepted)),
                    None => CancelAction::None,
                }
            } else {
                CancelAction::None
            }
        };
        match action {
            CancelAction::Pending(pending) => {
                self.finish(
                    pairing_id,
                    *pending,
                    Decision::Refused("cancelled"),
                    PhonePairingOutcome::Expired,
                );
                true
            }
            CancelAction::RevokeAccepted(accepted) => {
                let removed_at = now_ms();
                let (removed, revoke_noise_pub) = {
                    let mut list = self.list.lock().unwrap_or_else(|p| p.into_inner());
                    let before = list.len();
                    list.retain(|p| {
                        !(p.id == accepted.device_id && p.noise_pub == accepted.noise_pub)
                    });
                    let removed = list.len() != before;
                    if removed {
                        for prior in &accepted.replaced {
                            if list.len() < MAX_PHONES
                                && !list
                                    .iter()
                                    .any(|p| p.id == prior.id || p.noise_pub == prior.noise_pub)
                            {
                                list.push(prior.clone());
                            }
                        }
                    }
                    let still_listed_pub = list.iter().any(|p| p.noise_pub == accepted.noise_pub);
                    (removed, removed && !still_listed_pub)
                };
                if !removed {
                    return false;
                }
                if revoke_noise_pub {
                    let revoked: room_revocations::RoomRevocations =
                        [(accepted.noise_pub.clone(), removed_at)]
                            .into_iter()
                            .collect();
                    if let Err(e) = self.journal_room_revocations(&revoked) {
                        tracing::warn!(%e, "cancelled pairing's raced revocation could not be journaled");
                    }
                }
                let _ = self.tombstone_offline_trust_with_retry(
                    vec![accepted.device_id.clone()],
                    removed_at,
                );
                {
                    let mut binds = self
                        .sign_key_binds
                        .lock()
                        .unwrap_or_else(|p| p.into_inner());
                    let before_binds = binds.len();
                    binds.retain(|_, b| b.phone_id != accepted.device_id);
                    if binds.len() != before_binds {
                        drop(binds);
                        self.notify_sign_key_binds_changed();
                    }
                }
                if revoke_noise_pub {
                    self.flush_room_revocations_later();
                }
                // Fail toward revoking (matching Phones::remove): keep memory & Pen revoked even
                // if persisting phones.json fails.
                self.list_changed();
                self.feed.send_replace(self.rows());
                if !self.send().await {
                    self.resend_later();
                }
                if let Err(e) = self.save() {
                    tracing::warn!(%e, "cancelled pairing's raced revocation could not be saved; it stays revoked in memory and at Pen");
                }
                true
            }
            CancelAction::None => false,
        }
    }

    /// answer_phone_pairing: decline ends the pairing; accept lists the phone (durable write first; it replaces the
    /// phone its pairing named), sends the list to the node and answers the phone 200 with this machine's
    /// environment id and label (the same values the phone router's first frame carries).
    pub async fn answer(
        self: &Arc<Self>,
        pairing_id: &str,
        accept: bool,
    ) -> Result<(), AnswerError> {
        let _change = self.change.lock().await;
        struct ClearInFlight<'a>(&'a Mutex<PairingState>);
        impl Drop for ClearInFlight<'_> {
            fn drop(&mut self) {
                self.0
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .in_flight_answer = None;
            }
        }
        // claimed out of the waiting set, so an expiry, a replaced invite or a detach meanwhile cannot end it under
        // this answer (it would list the phone and tell it "expired")
        let pending = {
            let mut state = self.pairing.lock().unwrap_or_else(|p| p.into_inner());
            match state.pending.remove(pairing_id) {
                Some(pending) => {
                    state.in_flight_answer =
                        Some((pairing_id.to_owned(), pending.noise_pub.clone()));
                    pending
                }
                None if state.ended.iter().any(|e| e == pairing_id) => {
                    return Err(AnswerError::AlreadyAnswered);
                }
                None => return Err(AnswerError::NotFound),
            }
        };
        let _clear_in_flight = ClearInFlight(&self.pairing);
        let (noise_pub, sign_pub, view, replaces) = (
            pending.noise_pub.clone(),
            pending.sign_pub.clone(),
            pending.view.clone(),
            pending.replaces.clone(),
        );
        if !accept {
            self.finish(
                pairing_id,
                pending,
                Decision::Refused("declined"),
                PhonePairingOutcome::Declined,
            );
            return Ok(());
        }
        // If the phone cancelled right as this approval started, refuse without storing the phone.
        if self
            .pairing
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .cancelled_by_phone
            .iter()
            .any(|id| id == pairing_id)
        {
            self.finish(
                pairing_id,
                pending,
                Decision::Refused("cancelled"),
                PhonePairingOutcome::Expired,
            );
            return Err(AnswerError::AlreadyAnswered);
        }
        let previous = self.list.lock().unwrap_or_else(|p| p.into_inner()).clone();
        let mut next = Vec::with_capacity(previous.len() + 1);
        let mut replaced = Vec::new();
        for p in &previous {
            if replaces.as_deref() == Some(p.id.as_str()) || p.noise_pub == noise_pub {
                replaced.push(p.clone());
            } else {
                next.push(p.clone());
            }
        }
        if next.len() >= MAX_PHONES {
            self.finish(
                pairing_id,
                pending,
                Decision::Refused("full"),
                PhonePairingOutcome::Full,
            );
            return Err(AnswerError::Full);
        }
        let id = random_id();
        next.push(StoredPhone {
            id: id.clone(),
            noise_pub: noise_pub.clone(),
            sign_pub,
            name: view.name,
            platform: view.platform,
            paired_at: rfc3339_ms(now_ms()),
            last_seen_at: None,
            trust_level: PhoneTrustLevel::Owner.into(),
            scopes: default_owner_scopes(),
            newer_fields: serde_json::Map::new(),
        });
        *self.list.lock().unwrap_or_else(|p| p.into_inner()) = next;
        if let Err(e) = self.save() {
            // a phone that would vanish at a restart is not added: memory goes back, the pairing keeps waiting (or
            // ends as expired when its invite went meanwhile)
            *self.list.lock().unwrap_or_else(|p| p.into_inner()) = previous;
            tracing::warn!(%e, "a paired phone could not be saved; not added");
            let gone = {
                let mut state = self.pairing.lock().unwrap_or_else(|p| p.into_inner());
                if state
                    .invite
                    .as_ref()
                    .is_some_and(|i| i.id == view.invite_id)
                {
                    state.pending.insert(pairing_id.to_owned(), pending);
                    None
                } else {
                    Some(pending)
                }
            };
            if let Some(pending) = gone {
                self.finish(
                    pairing_id,
                    pending,
                    Decision::Refused("expired"),
                    PhonePairingOutcome::Expired,
                );
            }
            return Err(AnswerError::NotSaved);
        }
        {
            let mut state = self.pairing.lock().unwrap_or_else(|p| p.into_inner());
            PairingState::push_bounded(
                &mut state.accepted_by_pairing,
                AcceptedPairing {
                    pairing_id: pairing_id.to_owned(),
                    noise_pub,
                    device_id: id.clone(),
                    replaced,
                },
            );
        }
        // Single-use invite burn-on-accept: invalidate the live invite and expire any remaining
        // pending pairings on that invite locally first so the invite cannot be replayed even if
        // the Pen node is unreachable, then best-effort cancel the invite at the node after the
        // updated client list is sent.
        let was_live = {
            let state = self.pairing.lock().unwrap_or_else(|p| p.into_inner());
            state
                .invite
                .as_ref()
                .is_some_and(|i| i.id == view.invite_id)
        };
        let used = self.expire_invite_inner(&view.invite_id, PhoneInviteEndReason::Used);
        self.list_changed();
        self.feed.send_replace(self.rows());
        if !self.send().await {
            self.resend_later();
        }
        self.finish(
            pairing_id,
            pending,
            Decision::Accepted { device_id: id },
            PhonePairingOutcome::Accepted,
        );
        if let Some(end) = used {
            self.announce_invite_end(end);
        }
        if was_live {
            let registration = self
                .registration
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .clone();
            if let Some(registration) = registration
                && let Err(err) = registration.cancel_invite(&view.invite_id).await
            {
                tracing::warn!(
                    invite = %view.invite_id,
                    ?err,
                    "the Pen node did not take the invite cancel after pairing accept; it is refused here and expires at the node"
                );
            }
        }
        Ok(())
    }
}
