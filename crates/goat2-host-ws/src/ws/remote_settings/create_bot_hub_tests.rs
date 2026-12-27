//! Regression tests for #6827: `CreateBot` without an explicit `machine` on a non-Hub peer
//! auto-forwards to the ready Fleet Hub for local UI connections only (never for paired phones,
//! never silently redirecting an explicit `machine: Some(...)`, and staying local on the Hub or
//! standalone hosts).
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use goat2_contracts::{
    BotFace, BotId, BotProfile, ClientFrame, CommandError, FleetSnapshot, HostFrame, MachineRef,
    ModelSelection, PoolMainBot, PoolOwner, PoolOwnerPhase, ThreadCard, ThreadId, TurnItem,
};
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc};

use super::*;
use crate::api::{CardUpdate, Command, CommandReply, HostStatusValue, StreamingItem, ThreadLive};
use crate::provider_oauth_relay::ProviderOAuthRelay;
use crate::ws::{Body, Tx};

type ForwardedCalls = Arc<Mutex<Vec<(MachineRef, ClientFrame)>>>;

struct HubForwardTestHost {
    local: MachineRef,
    status: Option<HostStatusValue>,
    fleet: Option<FleetSnapshot>,
    forwarded: ForwardedCalls,
}

#[async_trait::async_trait]
impl WsHost for HubForwardTestHost {
    fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
        tokio::sync::watch::channel(0).1
    }
    fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
        tokio::sync::watch::channel(0).1
    }
    fn watch_settings(&self) -> tokio::sync::watch::Receiver<goat2_contracts::HostSettings> {
        tokio::sync::watch::channel(goat2_contracts::HostSettings::default()).1
    }
    fn watch_project_clones(
        &self,
    ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
        tokio::sync::watch::channel(Vec::new()).1
    }
    fn watch_projects(
        &self,
    ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
        Ok(tokio::sync::watch::channel(Vec::new()).1)
    }
    fn ui_token(&self) -> String {
        "tok".into()
    }
    fn store(&self) -> Arc<dyn crate::store::ThreadStore> {
        unimplemented!("not used")
    }
    fn bots(&self) -> Vec<BotProfile> {
        Vec::new()
    }
    fn watch_cards(&self) -> broadcast::Receiver<CardUpdate> {
        broadcast::channel(1).1
    }
    fn watch_thread(
        &self,
        _thread_id: &ThreadId,
    ) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
        (broadcast::channel(1).1, Vec::new())
    }
    fn live_streams(&self, _thread_id: &ThreadId, _streams: &[u64]) -> HashSet<u64> {
        HashSet::new()
    }
    fn running_items(&self, _thread_id: &ThreadId) -> Vec<Arc<TurnItem>> {
        Vec::new()
    }
    fn item_is_running(&self, _thread_id: &ThreadId, _item: &Arc<TurnItem>) -> bool {
        false
    }
    async fn command(&self, _command: Command) -> CommandReply {
        unimplemented!("not used")
    }
    fn serve_card(&self, card: ThreadCard) -> ThreadCard {
        card
    }
    fn this_machine(&self) -> Option<MachineRef> {
        Some(self.local.clone())
    }
    fn host_status(&self) -> Option<HostStatusValue> {
        self.status.clone()
    }
    fn fleet(&self) -> Option<Result<FleetSnapshot, String>> {
        self.fleet.clone().map(Ok)
    }
    async fn remote_settings_rpc(
        &self,
        machine: &MachineRef,
        frame: ClientFrame,
    ) -> Result<(Value, MachineRef), CommandError> {
        self.forwarded
            .lock()
            .unwrap()
            .push((machine.clone(), frame));
        Ok((
            json!({ "botId": "bot-hub", "threadId": "thr-hub" }),
            machine.clone(),
        ))
    }
}

fn status_with(pool_owner: Option<PoolOwner>, pool_main: Option<PoolMainBot>) -> HostStatusValue {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../goat2-contracts/tests/fixtures/host_frame/host_status.json"
    ))
    .unwrap();
    HostStatusValue {
        pressure: serde_json::from_value(fixture["pressure"].clone()).unwrap(),
        disk: serde_json::from_value(fixture["disk"].clone()).unwrap(),
        admission: serde_json::from_value(fixture["admission"].clone()).unwrap(),
        screen_relay_ready: false,
        provider_routes: Vec::new(),
        git_text_generation: false,
        folders_not_responding: Vec::new(),
        pool_owner,
        pool_main,
        pool_brain: None,
        vault_fence: None,
    }
}

fn ready_owner(node_id: &str) -> PoolOwner {
    PoolOwner {
        v: 1,
        cluster_id: "cluster-1".into(),
        node_id: node_id.into(),
        generation: 2,
        roster_revision: 3,
        phase: PoolOwnerPhase::Ready,
        roster: [(format!("{node_id}/goat"), "goat".into())].into(),
    }
}

fn create_bot_frame(machine: Option<MachineRef>) -> ClientFrame {
    ClientFrame::CreateBot {
        req_id: "req-create-1".into(),
        client_request_id: "cid-create-1".into(),
        name: "Helper".into(),
        purpose: "Assist".into(),
        face: BotFace {
            shape: "round".into(),
            color: "goat".into(),
            goat: false,
            image_url: None,
            image_crop: None,
        },
        model_selection: ModelSelection {
            instance_id: "codex".into(),
            model: "gpt-6".into(),
            options: None,
        },
        approved_fallbacks: None,
        runtime_mode: None,
        final_confirm: None,
        machine,
    }
}

fn non_hub_host(phase: PoolOwnerPhase) -> (Arc<dyn WsHost>, ForwardedCalls) {
    let forwarded = Arc::new(Mutex::new(Vec::new()));
    let mut owner = ready_owner("linux-hub");
    owner.phase = phase;
    let host: Arc<dyn WsHost> = Arc::new(HubForwardTestHost {
        local: MachineRef {
            node_id: "win-peer".into(),
            name: "Windows Peer".into(),
        },
        status: Some(status_with(
            Some(owner),
            PoolMainBot::new("goat", "linux-hub"),
        )),
        fleet: Some(
            serde_json::from_value(json!({
                "machines": [{
                    "status": {
                        "machine": { "nodeId": "linux-hub", "name": "Linux Hub" },
                        "state": "online"
                    },
                    "cached": false
                }]
            }))
            .unwrap(),
        ),
        forwarded: forwarded.clone(),
    });
    (host, forwarded)
}

#[tokio::test]
async fn create_bot_without_machine_auto_forwards_to_ready_hub_for_local_ui() {
    let (host, forwarded) = non_hub_host(PoolOwnerPhase::Ready);
    let (raw_tx, mut rx) = mpsc::unbounded_channel();
    let tx = Tx::new(raw_tx, 1024 * 1024);
    let mut conn = RemoteSettingsConn::default();
    let mut subs = HashMap::new();
    let relay = Arc::new(ProviderOAuthRelay::default());

    let leftover = handle_ui_frame(
        create_bot_frame(None),
        &host,
        &tx,
        &mut conn,
        &mut subs,
        1,
        true,
        &relay,
    );
    assert!(
        leftover.is_none(),
        "local UI CreateBot without machine on a non-Hub peer must auto-forward to Hub"
    );

    let reply = tokio::time::timeout(std::time::Duration::from_secs(5), rx.recv())
        .await
        .expect("forwarded reply timed out")
        .expect("channel closed");
    let Body::Text(text) = reply.body else {
        panic!("expected text frame, got {:?}", reply.body);
    };
    let frame: HostFrame = serde_json::from_str(&text).unwrap();
    match frame {
        HostFrame::CommandResult {
            req_id,
            ok: true,
            value: Some(val),
            ..
        } => {
            assert_eq!(req_id, "req-create-1");
            assert_eq!(val.bot_id, Some(BotId::new("bot-hub")));
        }
        other => panic!("unexpected reply frame: {other:?}"),
    }

    let calls = forwarded.lock().unwrap();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0.node_id, "linux-hub");
    assert_eq!(calls[0].0.name, "Linux Hub");
}

#[tokio::test]
async fn create_bot_without_machine_does_not_auto_forward_for_phone_or_explicit_local() {
    let (host, forwarded) = non_hub_host(PoolOwnerPhase::Ready);
    let (raw_tx, _rx) = mpsc::unbounded_channel();
    let tx = Tx::new(raw_tx, 1024 * 1024);
    let mut conn = RemoteSettingsConn::default();
    let mut subs = HashMap::new();
    let relay = Arc::new(ProviderOAuthRelay::default());

    // Paired phone (local_ui = false) must NOT acquire secondary remote_settings forwarding.
    assert!(
        handle_ui_frame(
            create_bot_frame(None),
            &host,
            &tx,
            &mut conn,
            &mut subs,
            1,
            false,
            &relay,
        )
        .is_some()
    );

    // Explicit local machine target must NOT be silently redirected to a different host.
    let explicit_local = MachineRef {
        node_id: "win-peer".into(),
        name: "Windows Peer".into(),
    };
    assert!(
        handle_ui_frame(
            create_bot_frame(Some(explicit_local)),
            &host,
            &tx,
            &mut conn,
            &mut subs,
            1,
            true,
            &relay,
        )
        .is_some()
    );

    assert!(forwarded.lock().unwrap().is_empty());
}

#[tokio::test]
async fn create_bot_without_machine_stays_local_when_hub_not_ready_or_local_owner() {
    let (not_ready_host, not_ready_forwarded) = non_hub_host(PoolOwnerPhase::Preparing);
    let (raw_tx, _rx) = mpsc::unbounded_channel();
    let tx = Tx::new(raw_tx, 1024 * 1024);
    let mut conn = RemoteSettingsConn::default();
    let mut subs = HashMap::new();
    let relay = Arc::new(ProviderOAuthRelay::default());
    assert!(
        handle_ui_frame(
            create_bot_frame(None),
            &not_ready_host,
            &tx,
            &mut conn,
            &mut subs,
            1,
            true,
            &relay,
        )
        .is_some()
    );
    assert!(not_ready_forwarded.lock().unwrap().is_empty());

    // Local Hub owner stays local.
    let local_forwarded = Arc::new(Mutex::new(Vec::new()));
    let hub_host: Arc<dyn WsHost> = Arc::new(HubForwardTestHost {
        local: MachineRef {
            node_id: "linux-hub".into(),
            name: "Linux Hub".into(),
        },
        status: Some(status_with(Some(ready_owner("linux-hub")), None)),
        fleet: None,
        forwarded: local_forwarded.clone(),
    });
    assert!(
        handle_ui_frame(
            create_bot_frame(None),
            &hub_host,
            &tx,
            &mut conn,
            &mut subs,
            1,
            true,
            &relay,
        )
        .is_some()
    );
    assert!(local_forwarded.lock().unwrap().is_empty());
}
