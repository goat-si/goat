//! Two-host integration tests for `screen.app({ host })` over Pen 2 (`PeerRpcBody::RemoteApp`,
//! `remote_app/1`): Mac A's screen cell engine routes a bound app to Mac B, and Mac B serves it on
//! its own desktop engine only within its `remoteLiveAccess.desktop` (`control` serves, `view` refuses
//! changes, `off` refuses all), while its person has computer use on, for a full peer, and never for
//! a command that names a secret.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;
use std::collections::{BTreeSet, HashSet};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use goat2_contracts::{
    HostSettings, LiveAccessMode, MachineRef, RemoteAppCommand, RemoteAppOutcome, TurnItem,
};
use goat2_host::api::{
    BotProfile, CardUpdate, Command, CommandReply, StreamingItem, ThreadLive, WsHost,
};
use goat2_host::core::Host;
use goat2_host::mcp::remote_dispatch::{PeerRpcRequest, PeerRpcResponse};
use goat2_host::providers::ProviderList;
use goat2_host::screen::app_port::fake::FakeApp;
use goat2_host::screen::app_port::{
    AppBinding, AppCallCtx, AppEngine, AppLimits, AppMethod, Effect,
};
use goat2_host::screen::remote_app::{RemoteAppSendError, RemoteAppTransport};
use goat2_host::store::ThreadStore;
use goat2_host::ws::WsOptions;
use goat2_host::ws::peer::{Peer, PeerAccess, PeerRole, peer_router, serve_peers};
use goat2_host::ws::remote_app::PenRemoteAppTransport;
use serde_json::{Value, json};
use tokio::sync::{broadcast, mpsc, watch};

mod remote_settings_support;
use remote_settings_support::{LoopbackDialer, TestHost, open_test_host_configured};

/// Mac B as its peer router sees it: the real host, with Pen bound node-a to device-a.
struct OwnerHost {
    host: Host,
}

#[async_trait]
impl WsHost for OwnerHost {
    fn watch_attention(&self) -> tokio::sync::watch::Receiver<u64> {
        WsHost::watch_attention(&self.host)
    }

    fn watch_host_status(&self) -> tokio::sync::watch::Receiver<u64> {
        WsHost::watch_host_status(&self.host)
    }

    fn watch_project_clones(
        &self,
    ) -> tokio::sync::watch::Receiver<Vec<goat2_contracts::ProjectCloneSnapshot>> {
        WsHost::watch_project_clones(&self.host)
    }

    fn watch_projects(
        &self,
    ) -> Result<tokio::sync::watch::Receiver<Vec<goat2_contracts::Project>>, String> {
        WsHost::watch_projects(&self.host)
    }

    fn ui_token(&self) -> String {
        self.host.ui_token()
    }
    fn store(&self) -> Arc<dyn ThreadStore> {
        self.host.store().clone()
    }
    fn bots(&self) -> Vec<BotProfile> {
        self.host.bots()
    }
    fn watch_cards(&self) -> broadcast::Receiver<CardUpdate> {
        self.host.watch_cards()
    }
    fn watch_thread(
        &self,
        id: &goat2_contracts::ThreadId,
    ) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
        self.host.watch_thread(id)
    }
    fn live_streams(&self, id: &goat2_contracts::ThreadId, streams: &[u64]) -> HashSet<u64> {
        WsHost::live_streams(&self.host, id, streams)
    }
    fn running_items(&self, id: &goat2_contracts::ThreadId) -> Vec<Arc<TurnItem>> {
        self.host.running_items(id)
    }
    fn item_is_running(&self, id: &goat2_contracts::ThreadId, item: &Arc<TurnItem>) -> bool {
        self.host.item_is_running(id, item)
    }
    async fn command(&self, command: Command) -> CommandReply {
        self.host.command(command).await
    }
    fn this_machine(&self) -> Option<MachineRef> {
        self.host.this_machine()
    }
    fn peer_device_id(&self, node: &str) -> Option<String> {
        (node == "node-a").then(|| "device-a".to_owned())
    }
    fn watch_settings(&self) -> watch::Receiver<HostSettings> {
        WsHost::watch_settings(&self.host)
    }
    fn watch_providers(&self) -> watch::Receiver<ProviderList> {
        WsHost::watch_providers(&self.host)
    }
    fn current_providers(&self) -> ProviderList {
        WsHost::current_providers(&self.host)
    }
    fn live_access(&self) -> Option<goat2_host_kit::live_access::LiveAccessFence> {
        WsHost::live_access(&self.host)
    }
    fn desktop_screen_supervisor(&self) -> Option<Arc<goat2_host::screen::supervisor::Supervisor>> {
        WsHost::desktop_screen_supervisor(&self.host)
    }
    async fn handle_peer_rpc(&self, peer: &Peer, request: PeerRpcRequest) -> PeerRpcResponse {
        WsHost::handle_peer_rpc(&self.host, peer, request).await
    }
    async fn handle_peer_rpc_with_access(
        &self,
        peer: &Peer,
        request: PeerRpcRequest,
        access: &Arc<PeerAccess>,
    ) -> PeerRpcResponse {
        WsHost::handle_peer_rpc_with_access(&self.host, peer, request, access).await
    }
}

struct Pair {
    a: TestHost,
    b: TestHost,
    a_app: Arc<FakeApp>,
    b_app: Arc<FakeApp>,
    access: Arc<PeerAccess>,
    /// Keeps Mac A's WsHost alive: the transport holds it weakly.
    _a_ws: Arc<dyn WsHost>,
    transport: Arc<PenRemoteAppTransport>,
    peer_server: tokio::task::JoinHandle<()>,
}

impl Pair {
    async fn new() -> Self {
        let a_app = Arc::new(FakeApp::new());
        let b_app = Arc::new(FakeApp::new());
        let (a_engine, b_engine) = (a_app.clone(), b_app.clone());
        let a = open_test_host_configured("device-a", "Mac A", |opts| {
            opts.app_engine = Some(a_engine);
        })
        .await;
        let b = open_test_host_configured("device-b", "Mac B", |opts| {
            opts.app_engine = Some(b_engine);
        })
        .await;
        let access = PeerAccess::new("node-b");
        access.set_members(
            ["node-a".to_string(), "node-b".to_string()]
                .into_iter()
                .collect::<BTreeSet<_>>(),
        );
        let (streams, rx) = mpsc::channel(64);
        let peer_server = tokio::spawn(serve_peers(
            rx,
            peer_router(
                Arc::new(OwnerHost {
                    host: b.host.clone(),
                }),
                access.clone(),
                WsOptions::default(),
            ),
        ));
        a.host.set_peer_dialer(Arc::new(LoopbackDialer {
            streams,
            expected_device: Mutex::new(Some("device-b".into())),
            online: std::sync::atomic::AtomicBool::new(true),
        }));
        let a_ws: Arc<dyn WsHost> = Arc::new(a.host.clone());
        let transport = Arc::new(PenRemoteAppTransport::new(&a_ws));
        a_ws.desktop_screen_supervisor()
            .unwrap()
            .set_remote_app_transport(transport.clone());
        Self {
            a,
            b,
            a_app,
            b_app,
            access,
            _a_ws: a_ws,
            transport,
            peer_server,
        }
    }

    /// The engine Mac A's screen cells call (local engine plus host routing).
    fn engine(&self) -> Arc<dyn AppEngine> {
        WsHost::desktop_screen_supervisor(&self.a.host)
            .unwrap()
            .cell_app_engine()
            .unwrap()
    }

    fn desktop(&self, mode: LiveAccessMode) {
        self.b
            .host
            .settings_store()
            .update(|s| s.remote_live_access.desktop = mode)
            .unwrap();
    }

    fn b_methods(&self) -> Vec<AppMethod> {
        self.b_app.calls().into_iter().map(|c| c.method).collect()
    }
}

impl Drop for Pair {
    fn drop(&mut self) {
        self.peer_server.abort();
    }
}

fn ctx(call_id: u64, binding: Option<AppBinding>) -> AppCallCtx {
    AppCallCtx {
        thread: goat2_contracts::ThreadId::new("thr_on_a"),
        run_id: goat2_contracts::RunId::new("run_on_a"),
        turn_id: "turn_1".into(),
        cell_id: "cell_1".into(),
        call_id,
        binding,
        target_ref: None,
        limits: AppLimits::default(),
        binding_hints: Default::default(),
        secret_requests: None,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(20),
    }
}

/// Binds TextEdit on Mac B from Mac A and answers the synthetic binding Mac A's cell would keep.
async fn bind_on_b(pair: &Pair) -> AppBinding {
    pair.b_app.reply(
        AppMethod::BindApp,
        json!({"pid": 77, "windowId": 5, "app_name": "TextEdit"}),
        Effect::NotSent,
    );
    let bound = pair
        .engine()
        .call(
            ctx(1, None),
            AppMethod::BindApp,
            json!({"host": "device-b", "name": "TextEdit", "window_id": 5}),
        )
        .await
        .expect("bind on Mac B");
    assert_eq!(bound.value["host"], "device-b", "{}", bound.value);
    serde_json::from_value(bound.value).unwrap()
}

#[tokio::test]
async fn control_serves_a_bound_remote_app_on_the_owner_only() {
    let pair = Pair::new().await;
    let binding = bind_on_b(&pair).await;
    assert!(binding.pid < 0, "Mac A keeps a synthetic pid");
    assert_eq!(binding.window_id, 5);
    pair.b_app
        .reply(AppMethod::Click, json!({"clicked": true}), Effect::Started);
    let clicked = pair
        .engine()
        .call(
            ctx(2, Some(binding)),
            AppMethod::Click,
            json!({"x": 3, "y": 4}),
        )
        .await
        .expect("click on Mac B");
    assert_eq!(clicked.value, json!({"clicked": true}));
    assert_eq!(clicked.effect, Effect::Started);
    let calls = pair.b_app.calls();
    assert_eq!(calls.len(), 2, "{calls:?}");
    for call in &calls {
        assert_eq!(
            call.ctx.thread.as_str(),
            "remote_app:node-a:thr_on_a",
            "Mac B acts under its own namespaced identity, never the caller's asserted thread"
        );
        assert_eq!(call.ctx.run_id.as_str(), "remote_app:node-a:run_on_a");
    }
    assert_eq!(
        calls[0].args,
        json!({"name": "TextEdit", "window_id": 5}),
        "host never reaches the engine"
    );
    assert_eq!(
        calls[1].ctx.binding,
        Some(AppBinding {
            pid: 77,
            window_id: 5
        }),
        "Mac B's real pid"
    );
    assert!(
        pair.a_app.calls().is_empty(),
        "Mac A's own desktop is untouched"
    );
    // Local calls still reach Mac A's engine.
    pair.engine()
        .call(ctx(3, None), AppMethod::ListApps, json!({}))
        .await
        .unwrap();
    assert_eq!(pair.a_app.calls().len(), 1);
}

#[tokio::test]
async fn view_serves_reads_and_refuses_every_change() {
    let pair = Pair::new().await;
    let binding = bind_on_b(&pair).await;
    pair.desktop(LiveAccessMode::View);
    pair.engine()
        .call(ctx(2, Some(binding)), AppMethod::GetWindowState, json!({}))
        .await
        .expect("a read is served under view");
    for (method, args) in [
        (AppMethod::Click, json!({"x": 1, "y": 1})),
        (AppMethod::TypeText, json!({"text": "hi"})),
        (AppMethod::PressKey, json!({"key": "Enter"})),
    ] {
        let error = pair
            .engine()
            .call(ctx(3, Some(binding)), method, args)
            .await
            .unwrap_err();
        assert_eq!(error.code(), "live_access_view_only", "{method:?}");
        assert!(error.nothing_sent());
    }
    let error = pair
        .engine()
        .call(
            ctx(4, None),
            AppMethod::LaunchApp,
            json!({"host": "device-b", "name": "Notes"}),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code(), "live_access_view_only");
    assert_eq!(
        pair.b_methods(),
        vec![AppMethod::BindApp, AppMethod::GetWindowState],
        "no change reached Mac B's engine"
    );
}

#[tokio::test]
async fn off_refuses_every_call() {
    let pair = Pair::new().await;
    pair.desktop(LiveAccessMode::Off);
    for method in [
        AppMethod::ListApps,
        AppMethod::ListWindows,
        AppMethod::BindApp,
    ] {
        let error = pair
            .engine()
            .call(ctx(1, None), method, json!({"host": "device-b"}))
            .await
            .unwrap_err();
        assert_eq!(error.code(), "live_access_off", "{method:?}");
        assert!(error.nothing_sent());
    }
    assert!(pair.b_methods().is_empty());
}

#[tokio::test]
async fn untrusted_peers_and_switched_off_computer_use_are_refused() {
    let pair = Pair::new().await;
    for role in [PeerRole::Worker, PeerRole::Voter] {
        pair.access.set_member_role("node-a", role);
        let error = pair
            .engine()
            .call(
                ctx(1, None),
                AppMethod::ListApps,
                json!({"host": "device-b"}),
            )
            .await
            .unwrap_err();
        assert!(
            matches!(error.code(), "remote_app_not_allowed" | "peer_unreachable"),
            "{role:?}: {}",
            error.code()
        );
        assert!(error.nothing_sent());
    }
    pair.access.set_member_role("node-a", PeerRole::Worker);
    let error = pair
        .engine()
        .call(
            ctx(2, None),
            AppMethod::ListApps,
            json!({"host": "device-b"}),
        )
        .await
        .unwrap_err();
    assert_eq!(
        error.code(),
        "remote_app_not_allowed",
        "a worker gets a definite refusal"
    );
    pair.access.set_member_role("node-a", PeerRole::Peer);

    pair.b
        .host
        .settings_store()
        .update(|s| s.computer_use_enabled = false)
        .unwrap();
    let error = pair
        .engine()
        .call(
            ctx(3, None),
            AppMethod::ListApps,
            json!({"host": "device-b"}),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code(), "computer_use_disabled");
    assert!(pair.b_methods().is_empty());

    let error = pair
        .engine()
        .call(
            ctx(4, None),
            AppMethod::ListApps,
            json!({"host": "device-zz"}),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code(), "peer_unreachable");
}

#[tokio::test]
async fn secrets_never_cross_hosts() {
    let pair = Pair::new().await;
    // Mac A refuses before anything is sent.
    let error = pair
        .engine()
        .call(
            ctx(1, None),
            AppMethod::BindApp,
            json!({"host": "device-b", "name": "1Password", "secretRef": "ref_1"}),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code(), "remote_secret_refused");
    assert!(error.nothing_sent());
    // Mac B refuses a command that names one even if a caller sends it anyway.
    let command: RemoteAppCommand = serde_json::from_value(json!({
        "callerThreadId": "thr_on_a", "runId": "run_on_a", "turnId": "turn_1", "method": "list_apps",
        "args": {"filter": {"password": "hunter2"}},
        "treeBytes": 1000, "returnBytes": 1000, "imageBytes": 1000, "timeoutMs": 5000
    }))
    .unwrap();
    let outcome = pair
        .transport
        .send(
            "device-b",
            command,
            tokio::time::Instant::now() + std::time::Duration::from_secs(10),
        )
        .await;
    let Ok(RemoteAppOutcome::Refused(refusal)) = outcome else {
        panic!("expected a refusal: {outcome:?}");
    };
    assert_eq!(refusal.code, "remote_secret_refused");
    assert!(
        pair.b_methods().is_empty(),
        "nothing reached Mac B's engine"
    );
    // And the unreachable path stays NotSent.
    let lost: Result<RemoteAppOutcome, RemoteAppSendError> = pair
        .transport
        .send(
            "device-zz",
            serde_json::from_value(json!({"callerThreadId": "t", "runId": "r", "turnId": "u",
                "method": "list_apps", "treeBytes": 1, "returnBytes": 1, "imageBytes": 1, "timeoutMs": 1}))
            .unwrap(),
            tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        )
        .await;
    assert_eq!(lost.unwrap_err(), RemoteAppSendError::Unreachable);
    let _: Value = json!(null);
}
