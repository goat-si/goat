//! Webhook frames on a node's uplink (goat2_pen_proto::webhook): the capability offer, the Hub's requests and answers, and
//! the deliveries the relay's webhook listener hands over. Only a relay with webhook routes reaches any of it.
//!
//! A delivery shares the uplink with client sessions, so its bytes stay out of their window and queue share, and at most
//! one delivery frame is unacknowledged at a time.

use std::sync::Arc;

use goat2_pen_proto::webhook::{
    self, Answer, CAP, MAX_TO_RELAY_BYTES, MAX_UPLINK_BODY_BYTES, PROTOCOL_OFFLINE, Refusal,
    Request, ToNode, ToRelay,
};
use goat2_pen_proto::wire::HEADER_LEN;
use goat2_pen_proto::wire::close_code::{CAPS, RELAY_PROTOCOL};
use tokio::sync::OwnedSemaphorePermit;

use super::sock::SockId;
use super::state::{Member, Room, RoomState};
use crate::webhook_ingress::link::{HubReply, Link};
use crate::webhook_ingress::{Caller, Route, UplinkState, WebhookRelay};

/// The delivery frame an uplink has not acknowledged yet.
pub(super) struct InFlight {
    /// The uplink's sent total right after the frame.
    end: u64,
    len: u64,
    _turn: OwnedSemaphorePermit,
}

impl Member {
    /// Bytes this uplink has not acknowledged that count against its client sessions.
    pub(super) fn session_unacked(&self) -> u64 {
        let webhook = self
            .webhook_in_flight
            .as_ref()
            .map_or(0, |f| f.len.min(f.end.saturating_sub(self.acked)));
        self.sent.saturating_sub(self.acked).saturating_sub(webhook)
    }

    /// The node acknowledged more bytes: the next delivery may go once the frame arrived.
    pub(super) fn webhook_acked(&mut self) {
        if self
            .webhook_in_flight
            .as_ref()
            .is_some_and(|f| self.acked >= f.end)
        {
            self.webhook_in_flight = None;
        }
    }

    pub(super) fn close_webhook_link(&mut self) {
        if let Some(link) = self.webhook.take() {
            link.close();
        }
        self.webhook_in_flight = None;
    }
}

impl Room {
    /// Offers webhook delivery to an uplink that just authenticated.
    pub(super) fn offer_webhooks(&self, st: &RoomState, k: SockId) {
        if self.env.webhooks.is_some()
            && let Some(m) = st.members.get(&k)
        {
            m.out.text(CAP);
        }
    }

    /// The verified identity behind an uplink, while its account may host webhooks: a live, unrevoked entitlement that
    /// allows this node's uplink. An uplink without one never may, also on a relay that lets it connect.
    fn webhook_caller(&self, st: &RoomState, k: SockId) -> Option<Caller> {
        let m = st.members.get(&k)?;
        let ent = m.ent.as_ref()?;
        let allowed = !m.closed
            && st.uplink == Some(k)
            && ent.can_relay()
            && ent.allows_scope(&["uplink", "relay:uplink"])
            && webhook::valid_id(&ent.account_id)
            && (ent.node_id.is_empty() || ent.node_id == self.node_id)
            && !self.env.policy.renewal_revoked(ent)
            && self
                .entitlement_remaining(st, k)
                .is_none_or(|left| left > 0);
        allowed.then_some(Caller {
            node_id: self.node_id.clone(),
            account_id: ent.account_id.clone(),
            sign_pub: m.node_key?,
        })
    }

    /// A webhook frame from the uplink. A malformed one ends it, like any other bad frame.
    pub(super) fn on_webhook_frame(
        self: &Arc<Self>,
        st: &mut RoomState,
        k: SockId,
        relay: &Arc<WebhookRelay>,
        frame: &[u8],
    ) {
        let message = if frame.len() > HEADER_LEN + MAX_TO_RELAY_BYTES {
            None
        } else {
            webhook::decode_frame::<ToRelay>(frame)
        };
        let Some((id, message)) = message else {
            self.drop_uplink(st, k, RELAY_PROTOCOL);
            return;
        };
        match message {
            ToRelay::Ready { ready: false } => {
                if let Some(m) = st.members.get_mut(&k) {
                    m.close_webhook_link();
                }
            }
            ToRelay::Ready { ready: true } => {
                let answer = match self.webhook_caller(st, k) {
                    None => ToNode::NotEntitled,
                    Some(caller) => {
                        let offline = id >= PROTOCOL_OFFLINE;
                        if let Some(m) = st.members.get_mut(&k) {
                            let link = m.webhook.get_or_insert_with(Link::new);
                            link.set_takes_kept(offline);
                        }
                        ToNode::Welcome {
                            account_id: caller.account_id,
                            public_host: relay.public_host.clone(),
                            max_body_bytes: MAX_UPLINK_BODY_BYTES,
                            offline: offline.then(|| relay.table.offline().offer()),
                        }
                    }
                };
                self.send_webhook(st, k, id, &answer);
                relay.table.offline().hub_ready();
            }
            ToRelay::Ack { ack, reason } => {
                if let Some(link) = st.members.get(&k).and_then(|m| m.webhook.as_ref()) {
                    link.answer(id, HubReply { ack, reason });
                }
            }
            ToRelay::Request { request } => {
                let caller = self.webhook_caller(st, k);
                let link = st.members.get(&k).and_then(|m| m.webhook.clone());
                let (Some(caller), Some(link)) = (caller, link) else {
                    let reason = Refusal::NotEntitled;
                    let answer = Answer::Refused { reason };
                    self.send_webhook(st, k, id, &ToNode::Answer { answer });
                    return;
                };
                let Some(slot) = link.begin_request() else {
                    self.drop_uplink(st, k, CAPS);
                    return;
                };
                // A change is saved to disk, so it runs off the room lock and off the async workers.
                let (room, relay) = (Arc::clone(self), Arc::clone(relay));
                let now = self.env.clock.now().duration_since(std::time::UNIX_EPOCH);
                let now_ms = now.map_or(0, |d| d.as_millis() as u64);
                tokio::spawn(async move {
                    let answer = tokio::task::spawn_blocking(move || {
                        run_request(&relay, &caller, request, now_ms)
                    })
                    .await
                    .unwrap_or(Answer::Refused {
                        reason: Refusal::Storage,
                    });
                    let mut st = room.lock();
                    if !st.closed(k) {
                        room.send_webhook(&mut st, k, id, &ToNode::Answer { answer });
                    }
                    drop(st);
                    drop(slot);
                });
            }
        }
    }

    fn send_webhook(&self, st: &mut RoomState, k: SockId, id: u32, message: &ToNode) {
        let Some(frame) = webhook::encode_frame(id, message) else {
            return;
        };
        if let Some(m) = st.members.get_mut(&k) {
            let len = frame.len() as u64;
            if m.out.offer_webhook(frame.into_boxed_slice()) {
                m.sent += len;
            }
        }
    }

    /// Whether a delivery for this route can be handed over now, and if not, whether its Hub is just away.
    pub(crate) fn webhook_state(&self, route: &Route) -> UplinkState {
        let st = self.lock();
        let Some(k) = st.uplink else {
            return UplinkState::Offline;
        };
        let Some(caller) = self.webhook_caller(&st, k) else {
            return UplinkState::Refused;
        };
        if caller.account_id != route.account_id || caller.node_id != route.hub_node_id {
            return UplinkState::Refused;
        }
        match st.members.get(&k).and_then(|m| m.webhook.as_ref()) {
            Some(_) => UplinkState::Online,
            None => UplinkState::Offline,
        }
    }

    /// The link of the uplink that serves this route now: a ready host whose account still may host it.
    pub(crate) fn webhook_link(&self, route: &Route) -> Option<(SockId, Arc<Link>)> {
        let st = self.lock();
        let k = st.uplink?;
        let caller = self.webhook_caller(&st, k)?;
        if caller.account_id != route.account_id || caller.node_id != route.hub_node_id {
            return None;
        }
        let link = st.members.get(&k)?.webhook.clone()?;
        Some((k, link))
    }

    /// Writes one delivery frame on the uplink its link belongs to. False when that link ended meanwhile; Err when the
    /// relay has no memory left for it.
    pub(crate) fn send_delivery(
        &self,
        k: SockId,
        link: &Arc<Link>,
        frame: Vec<u8>,
        turn: OwnedSemaphorePermit,
    ) -> Result<bool, ()> {
        let mut st = self.lock();
        if st.uplink != Some(k) || self.webhook_caller(&st, k).is_none() {
            return Ok(false);
        }
        let Some(m) = st.members.get_mut(&k) else {
            return Ok(false);
        };
        if !m.webhook.as_ref().is_some_and(|now| Arc::ptr_eq(now, link)) {
            return Ok(false);
        }
        let len = frame.len() as u64;
        if !m.out.offer_webhook(frame.into_boxed_slice()) {
            return Err(());
        }
        m.sent += len;
        m.webhook_in_flight = Some(InFlight {
            end: m.sent,
            len,
            _turn: turn,
        });
        Ok(true)
    }
}

/// Carries a Hub's request out on the route table.
fn run_request(relay: &WebhookRelay, caller: &Caller, request: Request, now_ms: u64) -> Answer {
    let table = &relay.table;
    let done = match request {
        Request::Register { registration } => {
            table.register(caller, &registration, &relay.public_host)
        }
        Request::Hold {
            webhook_id,
            target_node_id,
            proof,
        } => table.hold(caller, &webhook_id, &target_node_id, &proof),
        Request::Release {
            webhook_id,
            hub_epoch,
        } => table.release(caller, &webhook_id, hub_epoch),
        Request::PublishBindUpdate { update } => table.publish_bind_update(caller, &update),
        Request::Revoke {
            webhook_id,
            hub_epoch,
        } => table.revoke(caller, &webhook_id, hub_epoch),
        Request::Rotate {
            registration,
            grace_secs,
        } => table.rotate(
            caller,
            &registration,
            &relay.public_host,
            grace_secs,
            now_ms,
        ),
        Request::Offline { webhook_id } => {
            return match table.waiting(caller, &webhook_id) {
                None => Answer::Unknown,
                Some((ttl_secs, waiting)) => Answer::Offline {
                    ttl_secs,
                    items: u32::try_from(waiting.items).unwrap_or(u32::MAX),
                    bytes: waiting.bytes,
                    oldest_received_at_ms: waiting.oldest_received_at_ms,
                },
            };
        }
        Request::Binding { webhook_id } => {
            return match table.binding(caller, &webhook_id) {
                None => Answer::Unknown,
                Some(b) => Answer::Binding {
                    hub_epoch: b.hub_epoch,
                    hub_node_id: b.hub_node_id,
                    migrating: b.migrating,
                },
            };
        }
    };
    match done {
        Ok(()) => {
            // A move or a new registration may be what kept deliveries waited for.
            table.offline().hub_ready();
            Answer::Done
        }
        Err(reason) => Answer::Refused { reason },
    }
}
