//! Op \`relays\` (\`setRelays\`) and the reload P2-B's \`reconnect\` calls: a new relay list is cleaned, checked, saved
//! with Go's disk merge (a \`downloadRelay\` written meanwhile by \`relay download\` is kept), forgets what relay recovery
//! learned, and restarts the uplinks. An empty list is direct / Tailscale-only mode and sets \`relaysOff\`. The list and
//! the marker are told apart: only a changed list forgets learned relays and restarts the uplinks.
//!
//! Owner: lane P2-C (links; coordinator decision 2026-12-18 moved op \`relays\` here from P2-B). Ports
//! \`pen/internal/daemon/shared.go:163-193\` (\`setRelays\`), \`ops.go:379-391\` (\`saveConfig\`), the \`relays\` and
//! \`reconnect\` cases of \`control.go:410-436,516-517\` (\`anyReplaced\`).

use std::sync::Arc;

use goat2_pen_proto::control::error_line;
use goat2_pen_proto::control::goencode::encoder_line;

use super::Links;
use super::plan::{clean_relays, valid_relays};
use super::recovery::commit_guard;
use super::slots::lock;
use crate::control::registry::{OpCall, OpFuture, OpHandler};
use crate::control::status::base_status;
use crate::runtime::{Core, check_config};

/// The op.
pub const RELAYS_OP: &str = "relays";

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
            let line = match links.set_relays(&core, &list) {
                Ok(()) => encoder_line(&base_status(&core)),
                Err(e) => error_line(&e),
            };
            let _ = conn.write(&line).await;
        })
    })
}

/// \`saveConfig\`: the held config over the disk's, keeping a download relay the disk has.
fn save_config(core: &Core) -> Result<(), String> {
    let cfg = core.config();
    core.home()
        .update_config(|disk| {
            let dl = std::mem::take(&mut disk.download_relay);
            *disk = cfg;
            if !dl.is_empty() {
                disk.download_relay = dl;
            }
        })
        .map_err(|e| e.to_string())
}

impl Links {
    /// \`setRelays\` (op \`relays\`, and P2-B's mesh replacement): saves \`list\` and restarts the uplinks.
    pub fn set_relays(&self, core: &Arc<Core>, list: &[String]) -> Result<(), String> {
        let list = clean_relays(list);
        if !list.is_empty() {
            valid_relays(&list)?;
        }
        let changed = {
            let _relays = lock(&self.relays_mu);
            let _writer = commit_guard(core)?;
            let off = list.is_empty();
            let (changed, marked) = core.update_config(|c| {
                let changed = c.relay_list() != list;
                let marked = c.relays_off != off;
                c.set_relays(&list);
                c.relays_off = off;
                (changed, marked)
            });
            if changed {
                self.forget_learned_relays(core);
            }
            if changed || marked {
                save_config(core)?;
            }
            changed
        };
        if changed {
            core.start_uplinks();
        }
        Ok(())
    }

    /// The relay half of \`reconnect\` (P2-B serves the op): config.json's relays, when the file exists and passes
    /// \`CheckConfig\`, replace the held ones (forgetting learned relays when they changed); the uplinks restart when the
    /// list changed or any uplink is \`replaced\` (4409). Ok(true) when the list changed.
    pub fn reload_relays(&self, core: &Arc<Core>) -> Result<bool, String> {
        let (cfg, found) = core.home().load_config_found().map_err(|e| e.to_string())?;
        let mut changed = false;
        if found {
            check_config(&cfg).map_err(|e| e.to_string())?;
            let _relays = lock(&self.relays_mu);
            let _writer = commit_guard(core)?;
            changed = core.update_config(|c| {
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
        }
        let replaced = core
            .relays()
            .states(&core.config().relay_list())
            .iter()
            .any(|r| r.uplink == "replaced");
        if changed || replaced {
            core.start_uplinks();
        }
        Ok(changed)
    }
}
