//! The hub's side of the decommission's OpenCodex cleanup ([goat2_host_ports::control::decommission_opencodex]): the
//! real Pen 2 call to the machine, and the cleanup's effects over [DecommissionHooks], this hub's recorded Home links
//! ([HomeLinkLedger]) and the decommission record, where the cleanup freezes its targets before anything changes.

use super::*;
use goat2_contracts::opencodex_child_link::{OpenCodexChildLinkRequest, OpenCodexChildLinkStatus};
use goat2_host_ports::control::decommission_opencodex::{
    self as oc, ChildLinkAnswer, CleanupEffects, Frozen,
};
use goat2_host_service::service::opencodex_home_links::{
    HomeLinkLedger, HomeLinksRead, IssuedHomeLink, LedgerError,
};

/// One `opencodex_child_link` request to the machine `device_id` over Pen 2. Nothing is sent unless the answering
/// machine is that device and advertises `opencodex.child_link/1`. Only a status (never peer text) or a known refusal
/// reason comes back.
pub async fn child_link_rpc(
    host: &Host,
    device_id: &str,
    request: OpenCodexChildLinkRequest,
) -> ChildLinkAnswer {
    use crate::mcp::remote_dispatch::{open_and_handshake_peer_rpc, rpc_round_trip};
    let dispatch = host.remote_dispatch();
    let mut client = match open_and_handshake_peer_rpc(&dispatch, device_id).await {
        Ok(client) => client,
        Err(SurfaceResult::Error { error }) if error.reason == "remote_outdated" => {
            return ChildLinkAnswer::Outdated;
        }
        Err(_) => return ChildLinkAnswer::Unreachable,
    };
    let same_machine = client.peer_device_id == device_id;
    let serves = client
        .capabilities
        .iter()
        .any(|c| c == goat2_host_peer::peer::MESH_CAP_OPENCODEX_CHILD_LINK);
    let answer = if !same_machine {
        Err(ChildLinkAnswer::Unreachable)
    } else if !serves {
        Err(ChildLinkAnswer::Outdated)
    } else {
        let deadline = client.deadline;
        Ok(rpc_round_trip(
            &mut client,
            PeerRpcBody::OpencodexChildLink { request },
            deadline,
        )
        .await)
    };
    let _ = tokio::time::timeout(Duration::from_millis(500), client.socket.close(None)).await;
    match answer {
        Err(not_sent) => not_sent,
        Ok(Ok(response)) if response.ok => response
            .value
            .and_then(|v| serde_json::from_value::<OpenCodexChildLinkStatus>(v).ok())
            .map_or(ChildLinkAnswer::Unknown, ChildLinkAnswer::Status),
        Ok(Ok(response)) => ChildLinkAnswer::Refused(oc::refusal_token(
            response.error.as_ref().map_or("", |e| e.reason.as_str()),
        )),
        Ok(Err(_)) => ChildLinkAnswer::Unknown,
    }
}

/// The links GOAT recorded on this hub's Home for the record's machine: its device id on its pinned Pen node (none
/// when the record names no Pen node).
fn recorded_for(
    host: &Host,
    rec: &MachineDecommissionRecord,
) -> Result<Vec<IssuedHomeLink>, LedgerError> {
    match rec.pen_node_id.as_deref() {
        Some(pen) => HomeLinkLedger::new(&host.options().data_dir).for_machine(&rec.node_id, pen),
        None => Ok(Vec::new()),
    }
}

struct HubEffects<'a> {
    host: &'a Host,
    hooks: Arc<dyn DecommissionHooks>,
    rec: &'a MachineDecommissionRecord,
    stage: Stage,
}

#[async_trait]
impl CleanupEffects for HubEffects<'_> {
    async fn child(&self, request: OpenCodexChildLinkRequest) -> ChildLinkAnswer {
        self.hooks
            .opencodex_child_link(self.host, &self.rec.node_id, request)
            .await
    }

    fn recorded_links(&self) -> Result<Vec<IssuedHomeLink>, LedgerError> {
        recorded_for(self.host, self.rec)
    }

    fn forget_recorded(&self, link_id: &str) {
        if let Err(e) = HomeLinkLedger::new(&self.host.options().data_dir).remove(link_id) {
            tracing::warn!(
                link_id,
                reason = e.reason(),
                "decommission: could not forget a recorded OpenCodex link"
            );
        }
    }

    fn freeze(&self, frozen: &Frozen) -> bool {
        let Ok(value) = serde_json::to_value(frozen) else {
            return false;
        };
        let stage = self.stage;
        let saved = store_for_host(self.host).update(&self.rec.node_id, |r| {
            let mut next = r?.clone();
            let receipt = next.stages.iter_mut().find(|s| s.stage == stage)?;
            receipt.data = Some(oc::with_summary(
                receipt.data.take(),
                json!({"frozen": value}),
            ));
            Some((next, ()))
        });
        matches!(saved, Ok(Some(())))
    }

    async fn home_links(&self) -> HomeLinksRead {
        self.hooks.opencodex_home_links(self.host).await
    }

    async fn home_revoke(&self, link_id: &str) -> bool {
        self.hooks.opencodex_home_revoke(self.host, link_id).await
    }
}

/// Runs the cleanup at the start of `stage` (the record's [plan::opencodex_cleanup_stage]) and answers its summary.
pub(super) async fn cleanup(host: &Host, rec: &MachineDecommissionRecord, stage: Stage) -> Value {
    let hooks = hooks_for(host);
    let previous = Frozen::from_stage_data(rec.stage(stage).and_then(|s| s.data.as_ref()));
    let (child_budget, home_budget) = hooks.opencodex_budgets();
    let effects = HubEffects {
        host,
        hooks,
        rec,
        stage,
    };
    oc::run(&effects, previous, child_budget, home_budget)
        .await
        .to_value()
}

/// What a dry run shows on the cleanup's stage.
pub(super) fn preview(host: &Host, rec: &mut MachineDecommissionRecord) {
    let Some(stage) = plan::opencodex_cleanup_stage(rec) else {
        return;
    };
    let recorded = recorded_for(host, rec).map(|links| links.len());
    let planned = json!({
        "detachChildLink": true,
        "recordedHomeLinks": recorded.as_ref().ok(),
        "ledgerUnreadable": recorded.is_err(),
    });
    if let Some(receipt) = rec.stages.iter_mut().find(|s| s.stage == stage) {
        receipt.data = Some(oc::with_summary(
            receipt.data.take(),
            json!({"planned": planned}),
        ));
    }
}
