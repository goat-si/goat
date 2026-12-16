//! This host's side of the fenced OpenCodex Child sync (P1-03.1, GOAT 1 #3004): as a Child, it serves its Home's
//! request under its own hold of new work; as a Home, it asks each Child over Pen
//! ([goat2_host_service::service::opencodex_child_sync]). Also how the fleet check reaches Pen members' own update
//! reports (#4264, [goat2_host_service::service::fleet_member]).

use std::sync::{Arc, Weak};
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::{OpenCodexChildSyncOutcome, OpenCodexSyncDeferralKnown};
use goat2_host_service::service::fleet_member::{
    FleetRole, MemberApply, MemberReader, MemberReport, SelfApplying,
};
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
        let links = host.inner.mesh.pen_links();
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
    applies_itself: SelfApplying,
}

impl PeerMemberReader {
    pub fn new(host: &Host) -> Arc<Self> {
        Arc::new(Self {
            inner: Arc::downgrade(&host.inner),
            applies_itself: SelfApplying::default(),
        })
    }

    fn host(&self) -> Option<Host> {
        self.inner.upgrade().map(|inner| Host { inner })
    }

    /// Whether `target` is a Pen member this host reaches, and whether its link goes through the relay.
    fn membership(host: &Host, target: &FleetTarget) -> (bool, bool) {
        let links = host.inner.mesh.pen_links();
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
                    .mesh
                    .remote_dispatch()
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
        let links = self.host()?.inner.mesh.pen_links()?;
        links
            .cached_host_status(&target.id)
            .map(|status| status.platform)
    }

    fn applies_itself(&self, target: &FleetTarget) -> bool {
        self.applies_itself.contains(&target.id)
    }
    fn fleet_role(&self) -> FleetRole {
        use crate::pen_links::PenHubState::*;
        match self
            .host()
            .and_then(|host| host.inner.mesh.pen_links())
            .map(|links| links.pen_hub_state())
        {
            Some(LocalHub) => FleetRole::Hub,
            Some(RemoteHubBound {
                pen_node_id,
                device_id,
            }) => FleetRole::Child {
                hub_device_id: Some(device_id),
                hub_node_id: pen_node_id,
            },
            Some(RemoteHubPendingBinding { pen_node_id }) => FleetRole::Child {
                hub_device_id: None,
                hub_node_id: pen_node_id,
            },
            Some(Unknown) | None => FleetRole::Standalone,
        }
    }
    async fn report(&self, t: &FleetTarget, runtimes: bool, wait: Duration) -> MemberReport {
        let answer = self.ask(t, runtimes, wait, None).await;
        self.applies_itself.observe(&t.id, &answer);
        answer
    }
    async fn hub_report(
        &self,
        t: &FleetTarget,
        runtimes: bool,
        force: bool,
        wait: Duration,
    ) -> MemberReport {
        self.ask(t, runtimes, wait, Some(force)).await
    }
    async fn apply(
        &self,
        t: &FleetTarget,
        servers: Vec<String>,
        runtimes: Vec<String>,
        wait: Duration,
        force: bool,
    ) -> MemberApply {
        self.send_apply(t, servers, runtimes, wait, force, false)
            .await
    }
    async fn hub_apply(
        &self,
        t: &FleetTarget,
        servers: Vec<String>,
        runtimes: Vec<String>,
        wait: Duration,
        force: bool,
    ) -> MemberApply {
        self.send_apply(t, servers, runtimes, wait, force, true)
            .await
    }
}
impl PeerMemberReader {
    async fn ask(
        &self,
        t: &FleetTarget,
        runtimes: bool,
        wait: Duration,
        hub: Option<bool>,
    ) -> MemberReport {
        let Some(host) = self.host() else {
            return MemberReport::Unreachable("this host is shutting down".into());
        };
        let (member, relayed) = Self::membership(&host, t);
        if !member {
            return MemberReport::NotMember;
        }
        crate::mcp::remote_dispatch::fleet_update_report_rpc(
            &host, &t.id, runtimes, wait, relayed, hub,
        )
        .await
    }
    async fn send_apply(
        &self,
        t: &FleetTarget,
        servers: Vec<String>,
        runtimes: Vec<String>,
        wait: Duration,
        force: bool,
        hub: bool,
    ) -> MemberApply {
        let Some(host) = self.host() else {
            return MemberApply::NotRun("this host is shutting down".into());
        };
        if !Self::membership(&host, t).0 {
            return MemberApply::NotRun("it is no longer linked to this machine over Pen".into());
        }
        crate::mcp::remote_dispatch::fleet_update_apply_rpc(
            &host, &t.id, servers, runtimes, wait, force, hub,
        )
        .await
    }
}
