//! This host's side of the fenced OpenCodex Child sync (P1-03.1, GOAT 1 #3004): as a Child, it serves its Home's
//! request under its own hold of new work; as a Home, it asks each Child over Pen
//! ([goat2_host_service::service::opencodex_child_sync]). Also how the fleet check reaches Pen members' own update
//! reports (#4264, [goat2_host_service::service::fleet_member]).

use std::sync::{Arc, Weak};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{OpenCodexChildSyncOutcome, OpenCodexSyncDeferralKnown};
use goat2_host_service::service::fleet_member::{MemberApply, MemberReader, MemberReport};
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

/// Asks Pen members' own hosts for their update report (#4264) and to apply their own updates; the fleet target's id
/// is the member's device id.
pub struct PeerMemberReader {
    inner: Weak<Inner>,
    /// Members (by device id) whose last report said they apply their own updates over Pen.
    applies_itself: std::sync::Mutex<std::collections::HashSet<String>>,
}

impl PeerMemberReader {
    pub fn new(host: &Host) -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::downgrade(&host.inner),
            applies_itself: std::sync::Mutex::default(),
        })
    }

    fn host(&self) -> Option<Host> {
        self.inner.upgrade().map(|inner| Host { inner })
    }

    /// Whether `target` is a Pen member this host reaches, and whether its link goes through the relay.
    fn membership(host: &Host, target: &FleetTarget) -> (bool, bool) {
        let links = host
            .inner
            .pen_links
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone();
        // Membership: this host's Pen links, else (an in-process mesh without Pen) its dialer's bound peers.
        match links {
            Some(links) => {
                let node = links
                    .bound_members()
                    .into_iter()
                    .find(|(_, device_id, _)| device_id == &target.id)
                    .map(|(node, _, _)| node);
                let relayed = node.as_deref().is_some_and(|node| {
                    links.active_path_for_node(node) == Some(goat2_contracts::MachinePath::Relay)
                });
                (node.is_some(), relayed)
            }
            None => (
                host.inner
                    .remote_dispatch
                    .current_dialer()
                    .is_some_and(|dialer| dialer.is_bound_peer(&target.id)),
                false,
            ),
        }
    }
}

#[async_trait]
impl MemberReader for PeerMemberReader {
    fn platform(&self, target: &FleetTarget) -> Option<String> {
        let links = self
            .host()?
            .inner
            .pen_links
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clone()?;
        links
            .cached_host_status(&target.id)
            .map(|status| status.platform)
    }

    fn applies_itself(&self, target: &FleetTarget) -> bool {
        self.applies_itself
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .contains(&target.id)
    }

    async fn report(
        &self,
        target: &FleetTarget,
        include_runtimes: bool,
        wait: Duration,
    ) -> MemberReport {
        let Some(host) = self.host() else {
            return MemberReport::Unreachable("this host is shutting down".to_owned());
        };
        let (member, relayed) = Self::membership(&host, target);
        if !member {
            self.forget(target);
            return MemberReport::NotMember;
        }
        let report = crate::mcp::remote_dispatch::fleet_update_report_rpc(
            &host,
            &target.id,
            include_runtimes,
            wait,
            relayed,
        )
        .await;
        // What it said about itself (an older GOAT 2 after a downgrade included); no answer says nothing.
        match &report {
            MemberReport::AppliesItself(_) => {
                self.applies_itself
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .insert(target.id.clone());
            }
            MemberReport::Answered(_) | MemberReport::TooOld => self.forget(target),
            MemberReport::NotMember
            | MemberReport::NoAnswer { .. }
            | MemberReport::Unreachable(_) => {}
        }
        report
    }

    async fn apply(
        &self,
        target: &FleetTarget,
        server_ids: Vec<String>,
        runtime_ids: Vec<String>,
        wait: Duration,
    ) -> MemberApply {
        let Some(host) = self.host() else {
            return MemberApply::NotRun("this host is shutting down".to_owned());
        };
        if !Self::membership(&host, target).0 {
            return MemberApply::NotRun(
                "it is no longer linked to this machine over Pen".to_owned(),
            );
        }
        crate::mcp::remote_dispatch::fleet_update_apply_rpc(
            &host,
            &target.id,
            server_ids,
            runtime_ids,
            wait,
        )
        .await
    }
}

impl PeerMemberReader {
    fn forget(&self, target: &FleetTarget) {
        self.applies_itself
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .remove(&target.id);
    }
}
