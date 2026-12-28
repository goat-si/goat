//! Relay recovery: a node whose relays were retired while it slept falls back to this build's relays and learns the
//! ones members answer on, only ever onto that list, and only when one of its configured relays is on it (a node on
//! private relays, or with none, never dials a relay it was not given). config.json is never changed by it; an
//! explicit relay change forgets what was learned.
//!
//! Every change of the persisted relay state (config.json's list, `relays-learned.json`) is committed under P2-A's
//! mesh writer after checking that the node neither failed closed nor stops, so no relay change lands after the D7a
//! fail-closed transition (which takes the same writer).
//!
//! Owner: lane P2-C (links). Ports `pen/internal/daemon/relayrecovery.go` (`noteMemberRelay`,
//! `forgetLearnedRelays`, `setFallback`, `relayFallbackAfter`, `relayRecoveryLoop`).

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use goat2_pen_net::direct::DIRECT_LABEL;
use goat2_pen_proto::tokens::invite::MAX_TOKEN_RELAYS;
use goat2_pen_store::mesh_file::MeshFile;

use super::plan::{LEARNED_RELAYS_FILE, RelayPlan, relay_plan, save_learned};
use super::slots::{State, admits, lock};
use super::{Links, RECOVERY_CHECKS};
use crate::runtime::Core;
use crate::runtime::bus::StopSignal;
use crate::runtime::relays::{SOURCE_FALLBACK, SOURCE_LEARNED};

/// The mesh writer, held while a relay change commits; refused once the node failed closed or stops.
pub(super) fn commit_guard(core: &Core) -> Result<std::sync::MutexGuard<'_, MeshFile>, String> {
    let g = lock(&core.mesh);
    if let Some(why) = core.fail_closed() {
        return Err(format!("this node failed closed: {why}"));
    }
    if core.stop_signal().is_stopped() {
        return Err("the pen daemon is stopping".into());
    }
    Ok(g)
}

/// Go's `%v` of a duration as recovery logs it.
fn go_dur(d: Duration) -> String {
    if d.subsec_nanos() == 0 {
        super::go_secs(d)
    } else {
        format!("{}ms", d.as_millis())
    }
}

impl Links {
    pub(super) fn plan_locked(&self, core: &Core, st: &State) -> RelayPlan {
        relay_plan(
            &core.config().relay_list(),
            &st.learned,
            self.opts.fallback_relays.as_deref(),
        )
    }

    /// The fallback relays relay recovery opens: the plan's without the standby ones ([`super::standby`] opens those).
    pub(super) fn fallback_locked(&self, core: &Core, st: &State) -> Vec<String> {
        let mut f = self.plan_locked(core, st).fallback;
        f.retain(|u| !core.stands_by(u));
        f
    }

    /// `relayPlan`: the relays this node uses now (P2-D races member dials over them).
    pub fn relay_plan(&self, core: &Core) -> RelayPlan {
        let st = self.lock();
        self.plan_locked(core, &st)
    }

    /// `noteMemberRelay`: an authenticated member answered this node on `url`, or reached it there (P2-D calls it
    /// for inbound and outgoing sessions). A relay of this build's list the node did not use yet is learned: kept in
    /// `relays-learned.json` and given an uplink beside the configured ones. Any other URL changes nothing.
    pub fn note_member_relay(&self, url: &str) {
        if url.is_empty() || url == DIRECT_LABEL || self.opts.fallback_relays.is_none() {
            return;
        }
        let Some(core) = self.core() else {
            return;
        };
        if core.stands_by(url) {
            // Learning it would keep an uplink there; the standby uplinks open and close by themselves.
            return;
        }
        if !self.relay_plan(&core).fallback.iter().any(|u| u == url) {
            return;
        }
        let _relays = lock(&self.relays_mu);
        // Decided again under the relay-change lock, which orders it with relay changes and other learners.
        if !self.relay_plan(&core).fallback.iter().any(|u| u == url) {
            return;
        }
        {
            let Ok(_writer) = commit_guard(&core) else {
                return;
            };
            let configured = core.config().relay_list();
            let learned = {
                let mut st = self.lock();
                st.learned.retain(|u| u != url);
                st.learned.push(url.to_owned());
                if st.learned.len() > MAX_TOKEN_RELAYS {
                    let n = st.learned.len() - MAX_TOKEN_RELAYS;
                    st.learned.drain(..n);
                }
                st.learned.clone()
            };
            if let Err(e) = save_learned(core.home(), &learned, &configured) {
                core.log(&format!(
                    "{LEARNED_RELAYS_FILE}: {e} (the relay is kept until the daemon stops)"
                ));
            }
        }
        core.log(&format!(
            "{url}: a member answered on this relay; keeping an uplink on it (learned)"
        ));
        let _links = core.links_lock();
        let mut st = self.lock();
        if st.run.is_none() || !admits(&core) {
            return;
        }
        let mut found = false;
        for s in &st.slots {
            if s.url == url {
                s.set_source(SOURCE_LEARNED);
                found = true;
            }
        }
        if !found {
            self.add_slot_locked(&core, &mut st, url, SOURCE_LEARNED);
        }
        self.reopen_locked(&core, &mut st);
    }

    /// `forgetLearnedRelays`: drops what was learned after an explicit relay change. The caller holds the relay-change
    /// lock and the mesh writer, and restarts the uplinks afterwards.
    pub(super) fn forget_learned_relays(&self, core: &Core) {
        let had = !std::mem::take(&mut self.lock().learned).is_empty();
        if let Err(e) = core.home().remove(LEARNED_RELAYS_FILE)
            && had
        {
            core.log(&format!("{LEARNED_RELAYS_FILE}: {e}"));
        }
    }

    /// [`Self::forget_learned_relays`] for a caller that holds none of the links' locks (P2-B's `join`, `adopt` and
    /// `reconnect` after they changed the configured relays): takes the relay-change lock and the mesh writer, and
    /// changes nothing once the node failed closed or stops. The caller restarts the uplinks.
    pub fn forget_learned(&self, core: &Core) {
        let _relays = lock(&self.relays_mu);
        if let Ok(_writer) = commit_guard(core) {
            self.forget_learned_relays(core);
        }
    }

    /// Whether a relay replaced one of this node's uplinks (4409; `reconnect` restarts them then, `anyReplaced`).
    pub fn any_replaced(&self) -> bool {
        self.lock().slots.iter().any(|s| s.state() == "replaced")
    }

    /// `setFallback`: opens (on) or closes the fallback uplinks.
    pub(super) fn set_fallback(&self, core: &Arc<Core>, on: bool) {
        let _relays = lock(&self.relays_mu);
        let _links = core.links_lock();
        let mut st = self.lock();
        if st.run.is_none() {
            st.fallback_on = false;
            return;
        }
        if st.fallback_on == on || !admits(core) {
            return;
        }
        st.fallback_on = on;
        if on {
            let fallback = self.fallback_locked(core, &st);
            core.log(&format!(
                "no relay uplink up for {}; also dialing this build's relays [{}]",
                go_dur(self.opts.relay_fallback_after),
                fallback.join(" ")
            ));
            for u in &fallback {
                if !st.slots.iter().any(|s| &s.url == u) {
                    self.add_slot_locked(core, &mut st, u, SOURCE_FALLBACK);
                }
            }
        } else {
            let (gone, kept): (Vec<_>, Vec<_>) = std::mem::take(&mut st.slots)
                .into_iter()
                .partition(|s| s.source() == SOURCE_FALLBACK && !s.standby);
            st.slots = kept;
            for s in gone {
                s.retired.store(true, Ordering::SeqCst);
                s.cancel.cancel();
            }
        }
        self.reopen_locked(core, &mut st);
    }
}

/// `relayRecoveryLoop`: fallback uplinks open once no configured or learned uplink was up on
/// [`RECOVERY_CHECKS`] checks in a row over the fallback delay (so time asleep never counts), and close once one is up.
pub(super) async fn recovery_loop(links: Arc<Links>, core: Arc<Core>, mut stop: StopSignal) {
    if links.opts.fallback_relays.is_none() {
        return;
    }
    let clock = Arc::clone(&links.opts.clock);
    let every = (links.opts.relay_fallback_after / RECOVERY_CHECKS).max(Duration::from_millis(1));
    let mut down = 0u32;
    loop {
        tokio::select! {
            () = clock.sleep(every) => {}
            _ = stop.stopped() => return,
        }
        let (fallback, halted, on, primary_up) = {
            let st = links.lock();
            (
                links.fallback_locked(&core, &st),
                st.run.is_none() || !core.relays().halted().is_empty(),
                st.fallback_on,
                st.slots
                    .iter()
                    .any(|s| s.source() != SOURCE_FALLBACK && !s.standby && s.state() == "up"),
            )
        };
        if fallback.is_empty() || halted || primary_up {
            down = 0;
            if on {
                links.set_fallback(&core, false);
            }
        } else {
            down += 1;
            if down >= RECOVERY_CHECKS && !on {
                links.set_fallback(&core, true);
            }
        }
        links.recovery_ticks.send_modify(|n| *n += 1);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn durations_as_go_prints_them() {
        use std::time::Duration;
        assert_eq!(super::go_dur(Duration::from_secs(30)), "30s");
        assert_eq!(super::go_dur(Duration::from_millis(300)), "300ms");
    }
}
