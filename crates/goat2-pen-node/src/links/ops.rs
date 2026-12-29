//! Op `relays` (`setRelays`) and the reload P2-B's `reconnect` calls: a new relay list is cleaned, checked, saved
//! with Go's disk merge (a `downloadRelay` written meanwhile by `relay download` is kept), forgets what relay recovery
//! learned, and restarts the uplinks. An empty list is direct / Tailscale-only mode and sets `relaysOff`. The list and
//! the marker are told apart: only a changed list forgets learned relays and restarts the uplinks.
//!
//! The change is staged: config.json is written first and the held config changes (and learned relays are forgotten)
//! only once that write succeeded, so a failed save changes nothing and the same request can be retried. The save runs
//! under P2-A's mesh writer (so no relay change lands after the D7a fail-closed transition) and takes `state.lock`
//! without waiting: while another process holds it, every guard is released and the change is tried again shortly,
//! until it succeeds, the node fails closed or the node stops.
//!
//! Owner: lane P2-C (links; coordinator decision 2026-12-18 moved op `relays` here from P2-B). Ports
//! `pen/internal/daemon/shared.go:163-193` (`setRelays`), `ops.go:379-391` (`saveConfig`), the `relays` and
//! `reconnect` cases of `control.go:410-436,516-517` (`anyReplaced`).

use std::sync::Arc;
use std::time::Duration;

use goat2_pen_proto::control::error_line;
use goat2_pen_proto::control::goencode::encoder_line;
use goat2_pen_store::StoreError;
use goat2_pen_store::config::Config;
use goat2_pen_store::dirs::STATE_LOCK;

use super::Links;
use super::plan::{clean_relays, valid_relays};
use super::recovery::commit_guard;
use super::slots::lock;
use crate::control::registry::{OpCall, OpFuture, OpHandler};
use crate::control::status::base_status;
use crate::runtime::{Core, check_config};

/// The op.
pub const RELAYS_OP: &str = "relays";

/// How long a relay change waits before it tries `state.lock` again.
const STATE_LOCK_RETRY: Duration = Duration::from_millis(50);

pub(super) fn handler(links: Arc<Links>) -> Arc<dyn OpHandler> {
    Arc::new(move |call: OpCall| -> OpFuture {
        let links = Arc::clone(&links);
        Box::pin(async move {
            let OpCall {
                core,
                request,
                mut conn,
                ..
            } = call;
            let list = request.relays.items().to_vec();
            let line = match links.set_relays(&core, &list).await {
                Ok(()) => encoder_line(&base_status(&core)),
                Err(e) => error_line(&e),
            };
            let _ = conn.write(&line).await;
        })
    })
}

/// What one attempt of a relay change did.
enum Attempt {
    /// Saved (or nothing to save) and committed; whether the list changed.
    Done(bool),
    /// `state.lock` is held by another process.
    Busy,
}

impl Links {
    /// `setRelays` (op `relays`, and P2-B's mesh replacement): saves `list` and restarts the uplinks.
    pub async fn set_relays(&self, core: &Arc<Core>, list: &[String]) -> Result<(), String> {
        let list = clean_relays(list);
        if !list.is_empty() {
            valid_relays(&list)?;
        }
        loop {
            match self.try_set_relays(core, &list)? {
                Attempt::Done(changed) => {
                    if changed {
                        core.start_uplinks();
                    }
                    return Ok(());
                }
                Attempt::Busy => tokio::time::sleep(STATE_LOCK_RETRY).await,
            }
        }
    }

    fn try_set_relays(&self, core: &Core, list: &[String]) -> Result<Attempt, String> {
        let _relays = lock(&self.relays_mu);
        let _writer = commit_guard(core)?;
        let off = list.is_empty();
        let held = core.config();
        let relisted = held.relay_list() != list;
        // `relay add` records a role before it sends the list: the same list with another role is a change too.
        let changed = relisted || core.standby().reload(core.home(), &|m| core.log(m));
        let marked = held.relays_off != off;
        if !relisted && !marked {
            return Ok(Attempt::Done(changed));
        }
        let mut next = held;
        next.set_relays(list);
        next.relays_off = off;
        // saveConfig: the held config over the disk's, keeping a download relay the disk has
        let _state = match goat2_pen_store::lock::try_lock(&core.home().path(STATE_LOCK)) {
            Ok(g) => g,
            Err(StoreError::Locked) => return Ok(Attempt::Busy),
            Err(e) => return Err(e.to_string()),
        };
        let disk = core.home().load_config().map_err(|e| e.to_string())?;
        let saved = Config {
            download_relay: if disk.download_relay.is_empty() {
                next.download_relay.clone()
            } else {
                disk.download_relay
            },
            ..next.clone()
        };
        core.home().save_config(&saved).map_err(|e| e.to_string())?;
        core.update_config(|c| {
            c.set_relays(list);
            c.relays_off = off;
        });
        if relisted {
            core.standby().reload(core.home(), &|m| core.log(m));
            self.forget_learned_relays(core);
        }
        Ok(Attempt::Done(changed))
    }

    /// The relay half of `reconnect` (P2-B serves the op): config.json's relays, when the file exists and passes
    /// `CheckConfig`, replace the held ones (forgetting learned relays when they changed); the uplinks restart when the
    /// list changed or any uplink is `replaced` (4409). Ok(true) when the list changed. The file is read under the
    /// relay-change lock, so it is never older than a relay change that finished before.
    pub fn reload_relays(&self, core: &Arc<Core>) -> Result<bool, String> {
        let roles_changed = core.standby().reload(core.home(), &|m| core.log(m));
        let changed = {
            let _relays = lock(&self.relays_mu);
            let (cfg, found) = core.home().load_config_found().map_err(|e| e.to_string())?;
            if found {
                check_config(&cfg).map_err(|e| e.to_string())?;
                let _writer = commit_guard(core)?;
                let changed = core.update_config(|c| {
                    let changed = c.relay_list() != cfg.relay_list();
                    if changed {
                        c.set_relays(&cfg.relay_list());
                    }
                    c.relays_off = cfg.relays_off;
                    changed
                });
                if changed {
                    self.forget_learned_relays(core);
                }
                changed
            } else {
                false
            }
        };
        let replaced = core
            .relays()
            .states(&core.config().relay_list())
            .iter()
            .any(|r| r.uplink == "replaced");
        if changed || roles_changed || replaced {
            core.start_uplinks();
        } else {
            self.redial_disconnected(core);
        }
        Ok(changed)
    }
}
