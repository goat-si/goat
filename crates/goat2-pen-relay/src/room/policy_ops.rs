//! Policy and accounting operations under the room lock: tenant isolation (`checkClientAccount`), JWT and entitlement
//! expiry timers (`armJWTExpiry`, `armEntitlementExpiry`), in-band uplink auth renewal (`renewUplinkAuth`), metering
//! (`admit`, `mayForward`, `chargeForwarded`, `finishOverCap`, `overCap`), quotas, and session traffic tallies.

use std::sync::Arc;
use std::time::Duration;

use goat2_pen_proto::wire::close_code::{CAPS, OFFLINE, OVER_CAP, RELAY_AUTH};

use super::sock::SockId;
use super::state::{Member, Room, RoomState};
use crate::accounting::meter::{Charge, Forward};
use crate::accounting::{SessionEnd, SessionTally};
use crate::contract::CODE_UNSUPPORTED;
use crate::policy::admission::Renewal;
use crate::policy::entitlement::DEFAULT_ENTITLEMENT_SKEW;
use crate::policy::gotime::{GoTime, duration_nanos};
use crate::policy::revocation::CODE_REVOKED;

impl Room {
    /// Whether this node is in the operator's `--traffic-nodes` list.
    pub(super) fn is_traffic_listed(&self) -> bool {
        self.env.traffic_nodes.contains(&self.node_id)
    }

    /// `checkClientAccount` (`relayserver.go:1540-1551`): tenant isolation between a client/tunnel and the room's
    /// uplink. Returns 4404 on mismatch (zero presence oracle).
    pub(super) fn check_client_account(&self, st: &mut RoomState, k: SockId) -> bool {
        let up_ent = st
            .uplink
            .and_then(|u| st.members.get(&u))
            .and_then(|m| m.ent.as_ref());
        let k_ent = st.members.get(&k).and_then(|m| m.ent.as_ref());
        let k_onboarding = k_ent.is_some_and(|e| e.onboarding());
        if !self.env.policy.entitlement_required()
            && !k_onboarding
            && (k_ent.is_none() || up_ent.is_none())
        {
            return true;
        }
        let ok = match (k_ent, up_ent) {
            (Some(ke), Some(ue)) => ke.account_id == ue.account_id,
            _ => false,
        };
        if !ok {
            if let Some(m) = st.members.get_mut(&k) {
                m.closed = true;
                self.hooks().on_end(m.sock.role, OFFLINE);
                m.out.close(OFFLINE);
            }
            return false;
        }
        true
    }

    /// `armJWTExpiry` (`relayserver.go:1498-1513`).
    pub(super) fn arm_jwt_expiry(self: &Arc<Self>, st: &mut RoomState, k: SockId) {
        let expires = match st.members.get(&k) {
            Some(m) if !m.sock.jwt.expires_at.is_zero() => m.sock.jwt.expires_at,
            _ => return,
        };
        let rem_ns = expires.nanos_since(self.env.policy.now());
        let rem = Duration::from_nanos(rem_ns.max(0) as u64);
        let t = self.after(rem, move |rm, st| {
            if !st.closed(k) {
                rm.fail(st, k, CODE_REVOKED);
            }
        });
        if let Some(m) = st.members.get_mut(&k) {
            if let Some(old) = m.jwt_expiry.replace(t) {
                old.abort();
            }
        } else {
            t.abort();
        }
    }

    /// Returns the remaining duration before `k`'s entitlement expires (including skew), or `None` if unlimited.
    pub(super) fn entitlement_remaining(&self, st: &RoomState, k: SockId) -> Option<i64> {
        let exp = st.members.get(&k)?.ent.as_ref()?.expires_at;
        if exp <= 0 {
            return None;
        }
        let skew = self
            .env
            .policy
            .entitlements()
            .map_or(DEFAULT_ENTITLEMENT_SKEW, |v| v.skew());
        let deadline = GoTime::unix(exp, 0).add_nanos(duration_nanos(skew));
        Some(deadline.nanos_since(self.env.policy.entitlement_now()))
    }

    /// `armEntitlementExpiry` (`relayserver.go:1555-1578`).
    pub(super) fn arm_entitlement_expiry(self: &Arc<Self>, st: &mut RoomState, k: SockId) -> bool {
        let Some(rem_ns) = self.entitlement_remaining(st, k) else {
            return true;
        };
        if rem_ns <= 0 {
            self.fail(st, k, RELAY_AUTH);
            return false;
        }
        let ent_gen = match st.members.get(&k) {
            Some(m) => m.ent_gen,
            None => return false,
        };
        let t = self.after(Duration::from_nanos(rem_ns as u64), move |rm, st| {
            let active = st
                .members
                .get(&k)
                .is_some_and(|m| !m.closed && m.ent_gen == ent_gen);
            if active {
                rm.fail(st, k, RELAY_AUTH);
            }
        });
        if let Some(m) = st.members.get_mut(&k) {
            if let Some(old) = m.ent_expiry.replace(t) {
                old.abort();
            }
            true
        } else {
            t.abort();
            false
        }
    }

    /// `renewUplinkAuth` (`authrefresh.go:43-101`).
    pub(super) fn renew_uplink_auth(self: &Arc<Self>, st: &mut RoomState, k: SockId, text: &str) {
        let Some((current, origin, mut renewal_state, route_token_hash)) =
            st.members.get(&k).and_then(|m| {
                m.ent.as_ref().map(|e| {
                    (
                        Arc::clone(e),
                        m.origin.clone(),
                        m.renewal,
                        m.sock.route_token_hash,
                    )
                })
            })
        else {
            return;
        };
        let outcome = self.env.policy.renew_uplink_auth_with_route_token(
            &mut renewal_state,
            &self.node_id,
            &current,
            &origin,
            text,
            route_token_hash,
        );
        if let Some(m) = st.members.get_mut(&k) {
            m.renewal = renewal_state;
        }
        match outcome {
            Renewal::Fail => self.fail(st, k, CODE_UNSUPPORTED),
            Renewal::No(msg) => {
                if let Some(m) = st.members.get(&k) {
                    m.out.text(&msg);
                }
            }
            Renewal::Accept { ent, ok, revoked } => {
                let sock = match st.members.get(&k) {
                    Some(m) => Arc::clone(&m.sock),
                    None => return,
                };
                let Some(host) = self.host.upgrade() else {
                    return;
                };
                let Some(new_ent) = host.swap_uplink_entitlement(&sock, &mut st.billing, *ent)
                else {
                    if let Some(m) = st.members.get(&k) {
                        m.out.text(&revoked);
                    }
                    return;
                };
                if let Some(m) = st.members.get_mut(&k) {
                    m.ent = Some(new_ent);
                    if let Some(old) = m.ent_expiry.take() {
                        old.abort();
                    }
                    m.ent_gen += 1;
                }
                if !self.arm_entitlement_expiry(st, k) {
                    return;
                }
                if let Some(m) = st.members.get(&k) {
                    m.out.text(&ok);
                }
            }
        }
    }

    /// `rm.admit(control)`: whether a new session may open under the account's meter.
    pub(super) fn admit(&self, st: &mut RoomState, control: bool) -> Result<(), u16> {
        self.env.meter.admit(&mut st.billing, control)
    }

    /// `rm.mayForward`: checks metering; if over cap, closes the session and every metered session in the room with
    /// 4430 and queues sibling rooms to close once the room lock drops.
    pub(super) fn may_forward(self: &Arc<Self>, st: &mut RoomState, c: SockId, n: usize) -> bool {
        let control = st.members.get(&c).is_some_and(|m| m.sock.control);
        match self.env.meter.may_forward(&st.billing, n, control) {
            Forward::Go => true,
            Forward::OverCap => {
                self.end_session(st, c, OVER_CAP);
                self.finish_over_cap(st);
                false
            }
        }
    }

    /// `rm.chargeForwarded`: charges `n` bytes right before pushing onto an outbound queue.
    pub(super) fn charge_forwarded(
        &self,
        st: &mut RoomState,
        c: SockId,
        n: usize,
        to_node: bool,
    ) -> bool {
        let listed = self.is_traffic_listed();
        let Some(m) = st.members.get_mut(&c) else {
            return false;
        };
        let control = m.sock.control;
        let mut session_over = m.control_over;
        let reached = self.env.meter.charge_forwarded(
            &st.billing,
            Charge {
                n,
                control,
                to_node,
                session_over: &mut session_over,
                traffic: &self.env.traffic,
                listed,
            },
        );
        if let Some(m) = st.members.get_mut(&c) {
            m.control_over = session_over;
        }
        reached
    }

    /// `rm.finishOverCap` (`meter.go`): closes all metered sessions in this room and schedules sibling rooms of the
    /// same account to be closed once the room lock is dropped.
    pub(super) fn finish_over_cap(self: &Arc<Self>, st: &mut RoomState) {
        self.over_cap_locked(st);
        if let Some(acct) = st.billing.acct.as_ref() {
            st.pending_over_cap = Some(Arc::clone(acct));
        }
    }

    /// `rm.overCap`: closes every metered session in this room with 4430 (`OVER_CAP`).
    pub(super) fn over_cap_locked(self: &Arc<Self>, st: &mut RoomState) {
        let targets: Vec<SockId> = st.metered.values().copied().collect();
        for c in targets {
            self.end_session(st, c, OVER_CAP);
        }
    }

    /// External sibling-room over-cap kick (called outside any other room's lock). Verifies under `rm.mu` that
    /// the room is still billed to `expected` so a concurrent uplink replacement/rebind cannot evict a different
    /// billing account's metered sessions.
    pub(crate) fn over_cap_for_account(
        self: &Arc<Self>,
        expected: &Arc<crate::accounting::Account>,
    ) {
        let mut st = self.lock();
        if !st
            .billing
            .acct
            .as_ref()
            .is_some_and(|cur| Arc::ptr_eq(cur, expected))
        {
            return;
        }
        self.over_cap_locked(&mut st);
        st.reap_dead_streams();
    }

    /// Quota check on session promotion (`allowQuotaSession`).
    pub(super) fn allow_quota_session(&self, st: &mut RoomState) -> bool {
        self.env.quota.allow_session(&mut st.billing)
    }

    /// Quota check on forwarded frame (`allowQuotaFrame`).
    pub(super) fn allow_quota_frame(&self, st: &mut RoomState, payload_len: usize) -> bool {
        self.env.quota.allow_frame(&mut st.billing, payload_len)
    }

    /// Starts traffic logging (lazily) and attaches a [`SessionTally`] to a newly admitted plain client session.
    pub(super) fn track_client_session(&self, st: &mut RoomState, c: SockId, up: SockId, sid: u32) {
        if !self.env.traffic_enabled {
            return;
        }
        if let Some(host) = self.host.upgrade() {
            host.start_traffic();
        }
        let tally = SessionTally::new(&self.env.traffic, &self.node_id, self.is_traffic_listed());
        if let Some(m) = st.members.get(&c) {
            m.out.set_own(Arc::clone(&tally));
        }
        let up_q = st
            .members
            .get(&up)
            .filter(|u| u.out.track(sid, Arc::clone(&tally)))
            .map(|u| Arc::clone(&u.out));
        if let Some(m) = st.members.get_mut(&c) {
            m.tally = Some(tally);
            m.tally_q = up_q;
        }
    }

    /// Completes a plain client's traffic tally (called after `Core::release`, matching Go's defer order).
    pub(crate) fn finish_client_tally(&self, m: Member) {
        if m.sid == 0 {
            return;
        }
        let Some(tally) = m.tally else {
            return;
        };
        let ended = if m.ended_at.is_zero() {
            self.env.policy.now()
        } else {
            m.ended_at
        };
        tally.finish(SessionEnd {
            answered: m.answered,
            admitted: m.admitted,
            ended,
            by: if m.ended_by.is_empty() {
                "relay".to_owned()
            } else {
                m.ended_by
            },
            code: m.end_code,
        });
    }

    /// Quota/cap refusal helper when `allow_quota_session` or `allow_quota_frame` fails.
    pub(super) fn quota_end(self: &Arc<Self>, st: &mut RoomState, c: SockId) {
        self.end_session(st, c, CAPS);
    }

    /// Releases the room's meter and quota references once `refs == 0` and the room was removed from the server map.
    pub(crate) fn release_billing(&self) {
        let (acct_id, acct, quota) = {
            let mut st = self.lock();
            let id = if st.billing.account_id.is_empty() {
                crate::accounting::meter::node_billing_key(&self.node_id)
            } else {
                st.billing.account_id.clone()
            };
            (id, st.billing.acct.take(), st.billing.quota.take())
        };
        if let Some(a) = acct {
            self.env
                .meter
                .drop_account(&acct_id, Some(self.room_id), &a);
        }
        if let Some(q) = quota {
            self.env.quota.release(&q);
        }
    }
}
