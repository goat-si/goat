//! This host's side of the fenced OpenCodex Child sync (P1-03.1, GOAT 1 #3004): as a Child, it serves its Home's
//! request under its own hold of new work; as a Home, it asks each Child over Pen
//! ([goat2_host_service::service::opencodex_child_sync]).

use std::sync::{Arc, Weak};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{OpenCodexChildSyncOutcome, OpenCodexSyncDeferralKnown};
use goat2_host_service::service::fleet_updater::FleetTarget;
use goat2_host_service::service::opencodex_child_sync::{ChildSyncAnswer, ChildSyncer};

use crate::core::{Host, Inner};

/// This machine as a Child, asked by its Home: no new run starts while `ocx sync` runs, and the sync runs only when
/// nothing works here (a run, queued input, a live subagent, or a run waiting for the person).
pub async fn serve(host: &Host, link_id: &str) -> OpenCodexChildSyncOutcome {
    let Some(hold) = crate::auto_update::hold_new_work(host) else {
        let busy =
            u32::try_from(host.busy_threads().max(host.inner.sched.running())).unwrap_or(u32::MAX);
        return OpenCodexChildSyncOutcome::Deferred {
            reason: OpenCodexSyncDeferralKnown::Busy.into(),
            busy_threads: Some(busy.max(1)),
        };
    };
    host.fleet_updater()
        .run_bound_child_sync(link_id, hold)
        .await
}

/// The Home's way to its Children: the fleet target's id is the Child's device id on Pen.
pub struct PeerChildSyncer {
    inner: Weak<Inner>,
}

impl PeerChildSyncer {
    pub fn new(host: &Host) -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::downgrade(&host.inner),
        })
    }
}

#[async_trait]
impl ChildSyncer for PeerChildSyncer {
    async fn child_sync(
        &self,
        child: &FleetTarget,
        link_id: &str,
        deadline: Duration,
    ) -> ChildSyncAnswer {
        let Some(inner) = self.inner.upgrade() else {
            return ChildSyncAnswer::Unreachable("this host is shutting down".to_owned());
        };
        let host = Host { inner };
        let links = host
            .inner
            .pen_links
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        let member = links.is_some_and(|links| {
            links
                .bound_members()
                .iter()
                .any(|(_, device_id, _)| device_id == &child.id)
        });
        if !member {
            return ChildSyncAnswer::NotMember;
        }
        crate::mcp::remote_dispatch::opencodex_child_sync_rpc(&host, &child.id, link_id, deadline)
            .await
    }
}
