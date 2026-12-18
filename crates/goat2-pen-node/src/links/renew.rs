//! Uplink renewal after an entitlement change (P2-G's refresh calls [`Links::renew_uplinks`]).
//!
//! One relay at a time, in slot order. A relay that offers in-band renewal (`cap:1:auth-refresh`) gets the new token on
//! the live socket (at most 10 s for its answer), so its sessions go on. Otherwise the renewal is make-before-break: a
//! fresh uplink to the same relay dials with the new token while the old one keeps serving, and the old one is retired
//! only once the relay took the fresh one (its first pong, or the 4409 the relay sends the old socket). Until then the
//! old slot's drop is not reported (the relay replacing it is the handover) and the fresh slot's state stays its own.
//! The settlement rechecks the takeover, swaps the slots and publishes the fresh slot's state, round trip and the old
//! slot's current source in one step under the slot state lock, which every callback takes too. A later renewal
//! supersedes one still running before its next relay, and starts only once that one ended; a fresh uplink already
//! waiting for its relay is never cut short by it. A renewal given up is remembered for 30 s: a 4409 on that relay then
//! is the given-up socket's late authentication, and the live slot dials again at once.
//!
//! Owner: lane P2-C (links). Ports `pen/internal/daemon/uplink_renew.go`.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use goat2_pen_net::clock::{Cancel, timeout};
use goat2_pen_net::uplink::AuthRefreshError;
use tokio::sync::watch;

use super::Links;
use super::slots::{Slot, digest, lock};
use crate::runtime::Core;

/// `inBandRenewTimeout`.
pub const IN_BAND_RENEW_TIMEOUT: Duration = Duration::from_secs(10);
/// `abandonedRenewalWindow`.
pub const ABANDONED_RENEWAL_WINDOW: Duration = Duration::from_secs(30);

async fn flag(rx: &mut watch::Receiver<bool>) {
    let _ = rx.wait_for(|v| *v).await;
}

impl Links {
    /// `renewUplinks`: moves every uplink to the current entitlement token (see the module docs).
    pub fn renew_uplinks(&self) {
        let Some(run) = self.lock().run.clone() else {
            return;
        };
        let Some(me) = self.me.upgrade() else {
            return;
        };
        let ctx = run.child();
        let (done_tx, done_rx) = watch::channel(false);
        let prev = {
            let mut r = lock(&self.renew);
            if let Some(c) = r.cancel.replace(ctx.clone()) {
                c.cancel();
            }
            r.done.replace(done_rx)
        };
        let started = self.spawn(async move {
            if let Some(mut prev) = prev {
                flag(&mut prev).await;
            }
            me.renew_run(&run, &ctx).await;
            done_tx.send_replace(true);
        });
        if !started {
            // the shutdown closed the tracker: nothing to wait for
            lock(&self.renew).done = None;
        }
    }

    /// `renewUplinksRun`: `ctx` ends when a later renewal supersedes this one, `run` when the uplinks stop.
    async fn renew_run(&self, run: &Cancel, ctx: &Cancel) {
        let Some(core) = self.core() else {
            return;
        };
        if ctx.is_cancelled() {
            return;
        }
        let tok = self.token();
        let want = digest(&tok);
        if !core.relays().halted().is_empty() {
            return;
        }
        let slots = self.lock().slots.clone();
        // A slot that is not up has no socket to lose: it dials with the new token now instead of after its backoff.
        self.redial(&core, |s| {
            slots.iter().any(|x| Arc::ptr_eq(x, s)) && s.state() != "up"
        });
        let mut renewed = 0;
        for s in &slots {
            if ctx.is_cancelled() {
                return;
            }
            if s.state() != "up" || s.dialed() == want {
                continue;
            }
            if self.renew_in_band(&core, ctx, s, &tok, want).await {
                continue;
            }
            if renewed > 0 {
                tokio::select! {
                    () = self.opts.clock.sleep(self.opts.renew_gap) => {}
                    () = ctx.cancelled() => return,
                }
            }
            if self.renew_slot(&core, run, s).await {
                renewed += 1;
            }
        }
    }

    /// `renewInBand`: true once the relay took `tok` on the live socket.
    async fn renew_in_band(
        &self,
        core: &Core,
        ctx: &Cancel,
        s: &Arc<Slot>,
        tok: &str,
        want: [u8; 32],
    ) -> bool {
        if !s.up.auth_refresh_offered() {
            return false;
        }
        let r = tokio::select! {
            r = timeout(&*self.opts.net.clock, IN_BAND_RENEW_TIMEOUT, s.up.refresh_auth(tok)) => r,
            () = ctx.cancelled() => return false,
        };
        match r {
            Some(Ok(())) => {
                s.set_dialed(want);
                core.log(&format!(
                    "{}: uplink renewed in band with the refreshed entitlement",
                    s.url
                ));
                true
            }
            Some(Err(AuthRefreshError::Unsupported)) => false,
            Some(Err(e)) => {
                core.log(&format!(
                    "{}: in-band entitlement renewal failed ({e}); renewing the uplink socket",
                    s.url
                ));
                false
            }
            None => {
                core.log(&format!(
                    "{}: in-band entitlement renewal failed (no answer in {}); renewing the uplink socket",
                    s.url,
                    super::go_secs(IN_BAND_RENEW_TIMEOUT)
                ));
                false
            }
        }
    }

    /// `renewSlot`: replaces `old` with a fresh uplink to the same relay once the relay took it; false when `old` is
    /// no longer current or the relay did not take the fresh one in time (`old` keeps running).
    async fn renew_slot(&self, core: &Arc<Core>, run: &Cancel, old: &Arc<Slot>) -> bool {
        let fresh = {
            let _relays = lock(&self.relays_mu);
            let _links = core.links_lock();
            let mut st = self.lock();
            if !core.relays().halted().is_empty() || st.run.is_none() || !st.current(old) {
                return false;
            }
            let source = old.source();
            let Some(fresh) = self.new_slot_locked(core, &mut st, &old.url, &source, Some(old))
            else {
                return false;
            };
            st.renewing.push(Arc::clone(&fresh));
            fresh
        };
        let (mut taken, mut dropped) = (fresh.taken.subscribe(), fresh.dropped.subscribe());
        tokio::select! {
            () = flag(&mut taken) => {}
            () = self.opts.clock.sleep(self.opts.renew_timeout) => {}
            () = flag(&mut dropped) => {}
            () = run.cancelled() => {}
        }
        let relays = lock(&self.relays_mu);
        let links = core.links_lock();
        let mut st = self.lock();
        // Rechecked here: the takeover marks are set under this lock. A fresh uplink the relay already took is kept
        // even when the wait ended for another reason: the relay has dropped the old socket for it.
        let taken = *fresh.taken.borrow();
        let tracked = st.renewing.iter().any(|s| Arc::ptr_eq(s, &fresh));
        st.renewing.retain(|s| !Arc::ptr_eq(s, &fresh));
        let i = st.slots.iter().position(|s| Arc::ptr_eq(s, old));
        *lock(&old.renewal) = None;
        let Some(i) = i.filter(|_| taken && tracked && core.relays().halted().is_empty()) else {
            fresh.retired.store(true, Ordering::SeqCst);
            fresh.cancel.cancel();
            st.abandoned.insert(old.url.clone(), Instant::now());
            let current = i.is_some();
            let replaced = old.replaced_during_renewal.load(Ordering::SeqCst);
            // The old slot's drops were held back while the renewal ran: report what it is now.
            let went_down = current && !old.connected.load(Ordering::SeqCst) && old.state() == "up";
            if went_down {
                self.report_locked(core, &st, old, "connecting");
            }
            drop(st);
            drop(links);
            drop(relays);
            if went_down {
                self.write_daemon_json();
            }
            if replaced && current {
                // The relay took the fresh uplink and dropped the old one, then the fresh one went: dial again now.
                self.redial(core, |s| Arc::ptr_eq(s, old));
            }
            if !taken && !run.is_cancelled() {
                core.log(&format!(
                    "{}: the relay did not take the renewed uplink in time; keeping the current one",
                    old.url
                ));
            }
            return false;
        };
        old.retired.store(true, Ordering::SeqCst);
        // A learner may have promoted the old slot meanwhile: the fresh one keeps its current source.
        fresh.set_source(&old.source());
        st.slots[i] = Arc::clone(&fresh);
        old.cancel.cancel();
        *lock(&fresh.renews) = None;
        // The fresh slot's own callbacks kept its state since it dialed; the swap publishes it with its round trip.
        let state = fresh.state();
        self.report_locked(core, &st, &fresh, &state);
        let (rtt_ms, rtt_at) = fresh.rtt();
        if rtt_at != 0 {
            core.set_rtt(&fresh.url, st.generation, rtt_ms, rtt_at);
        }
        drop(st);
        drop(links);
        drop(relays);
        self.write_daemon_json();
        core.log(&format!(
            "{}: uplink renewed with the refreshed entitlement",
            old.url
        ));
        true
    }

    /// `takeAbandonedRenewal`: once, whether a renewal uplink to `url` was given up within the window.
    pub(super) fn take_abandoned_renewal(&self, url: &str) -> bool {
        self.lock()
            .abandoned
            .remove(url)
            .is_some_and(|at| at.elapsed() < ABANDONED_RENEWAL_WINDOW)
    }

    /// `uplinksRenewedTo`: every slot is up on `tok`.
    pub fn uplinks_renewed_to(&self, tok: &str) -> bool {
        let want = digest(tok);
        let st = self.lock();
        !st.slots.is_empty()
            && st
                .slots
                .iter()
                .all(|s| s.state() == "up" && s.dialed() == want)
    }
}
