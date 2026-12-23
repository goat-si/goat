use super::*;
use goat2_contracts::MachineRef;
use goat2_host_mesh::caller_authority::{CallerOrigin, with_origin};
use reqwest::Method;

const ROUTES: [(&str, &str); 3] = [
    ("POST", "/api/account/replace-device/arm"),
    ("GET", "/api/account/replace-device/status"),
    ("POST", "/api/account/replace-device/cancel"),
];

struct NoPen;

#[async_trait]
impl PenAccountClient for NoPen {
    async fn call(&self, _: Value, _: Duration) -> Result<Value, PenAccountError> {
        Ok(json!({}))
    }
}

struct Machine {
    store: Arc<dyn goat2_host_store::ThreadStore>,
    fleet: FleetSnapshot,
}

#[async_trait]
impl crate::api::WsHost for Machine {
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
    fn store(&self) -> Arc<dyn goat2_host_store::ThreadStore> {
        self.store.clone()
    }
    fn bots(&self) -> Vec<goat2_contracts::BotProfile> {
        Vec::new()
    }
    fn watch_cards(&self) -> tokio::sync::broadcast::Receiver<crate::api::CardUpdate> {
        tokio::sync::broadcast::channel(1).1
    }
    fn watch_thread(
        &self,
        _: &goat2_contracts::ThreadId,
    ) -> (
        tokio::sync::broadcast::Receiver<crate::api::ThreadLive>,
        Vec<crate::api::StreamingItem>,
    ) {
        (tokio::sync::broadcast::channel(1).1, Vec::new())
    }
    fn live_streams(
        &self,
        _: &goat2_contracts::ThreadId,
        _: &[u64],
    ) -> std::collections::HashSet<u64> {
        std::collections::HashSet::new()
    }
    fn running_items(&self, _: &goat2_contracts::ThreadId) -> Vec<Arc<goat2_contracts::TurnItem>> {
        Vec::new()
    }
    fn item_is_running(
        &self,
        _: &goat2_contracts::ThreadId,
        _: &Arc<goat2_contracts::TurnItem>,
    ) -> bool {
        false
    }
    fn this_machine(&self) -> Option<MachineRef> {
        Some(MachineRef {
            node_id: "laptop-c".into(),
            name: "Laptop C".into(),
        })
    }
    fn fleet(&self) -> Option<Result<FleetSnapshot, String>> {
        Some(Ok(self.fleet.clone()))
    }
    async fn command(&self, _: crate::api::Command) -> crate::api::CommandReply {
        unreachable!()
    }
}

fn fleet(hub: &str, voters: &[&str], learners: &[&str]) -> FleetSnapshot {
    serde_json::from_value(json!({
        "machines": [], "alerts": [],
        "controlPlane": {"state": "healthy", "homeNodeId": hub, "voterNodeIds": voters,
            "learnerNodeIds": learners},
    }))
    .unwrap()
}

fn machine(dir: &Path, fleet: FleetSnapshot) -> Arc<dyn crate::api::WsHost> {
    let (store, _) = goat2_host_store::LaneAStore::open(dir).unwrap();
    Arc::new(Machine {
        store: Arc::new(store),
        fleet,
    })
}

fn env() -> AccountHttpEnv {
    AccountHttpEnv::for_test(false, false, DEFAULT_LOGIN_URL)
}

async fn serve(app: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (base, task)
}

async fn desktop(dir: &Path, fleet: FleetSnapshot) -> (String, tokio::task::JoinHandle<()>) {
    serve(router_with_client_and_host(
        Arc::new(NoPen),
        Some(dir.to_path_buf()),
        Some(machine(dir, fleet)),
        env(),
        "tok".into(),
        HttpGuard::for_server(0),
    ))
    .await
}

async fn call(
    base: &str,
    (method, path): (&str, &str),
    token: Option<&str>,
    body: &str,
) -> (u16, Value) {
    let method = Method::from_bytes(method.as_bytes()).unwrap();
    let mut request = reqwest::Client::new()
        .request(method, format!("{base}{path}"))
        .body(body.to_owned());
    if let Some(token) = token {
        request = request.bearer_auth(token);
    }
    let response = request.send().await.unwrap();
    let status = response.status().as_u16();
    (status, response.json().await.unwrap_or(Value::Null))
}

#[tokio::test]
async fn a_request_is_saved_reported_and_withdrawn() {
    let dir = tempfile::tempdir().unwrap();
    let (base, task) = desktop(dir.path(), fleet("laptop-a", &["laptop-a"], &["laptop-c"])).await;
    let [arm, status, cancel] = ROUTES;
    let idle = json!({"active": false, "phase": null, "targetNodeId": null,
        "currentHubNodeId": "laptop-a", "replacingNodeId": null, "canRetirePrevious": false,
        "error": null});
    assert_eq!(call(&base, status, Some("tok"), "").await, (200, idle));

    let body = r#"{"preferMakeHub":true,"replacingNodeId":"laptop-a"}"#;
    let armed = json!({"active": true, "phase": "armed", "targetNodeId": "laptop-c",
        "currentHubNodeId": "laptop-a", "replacingNodeId": "laptop-a",
        "canRetirePrevious": false, "error": null});
    assert_eq!(
        call(&base, arm, Some("tok"), body).await,
        (200, armed.clone())
    );
    assert_eq!(call(&base, status, Some("tok"), "").await, (200, armed));
    let saved = intent::load(dir.path()).unwrap().unwrap();
    assert!(saved.prefer_make_hub);
    assert_eq!(
        saved.expected_previous_hub_node_id.as_deref(),
        Some("laptop-a")
    );

    // Withdrawn while the Hub is already moving: the answer says that the move goes on.
    assert!(intent::advance(dir.path(), &saved.operation_id, Phase::SwitchingHub, None).unwrap());
    let (code, reply) = call(&base, cancel, Some("tok"), "").await;
    assert_eq!(
        (code, &reply["active"], &reply["phase"]),
        (200, &json!(false), &json!("cancelled"))
    );
    assert_eq!(reply["error"], intent::MOVE_CONTINUES);
    task.abort();
}

#[tokio::test]
async fn bad_requests_change_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (base, task) = desktop(dir.path(), fleet("laptop-a", &["laptop-a"], &["laptop-c"])).await;
    for route in ROUTES {
        for token in [None, Some("wrong")] {
            let body = r#"{"preferMakeHub":true}"#;
            assert_eq!(call(&base, route, token, body).await.0, 401, "{route:?}");
        }
    }
    for (body, error) in [
        ("{}", "invalid_json"),
        (r#"{"preferMakeHub":true,"force":true}"#, "invalid_json"),
        (
            r#"{"preferMakeHub":true,"replacingNodeId":"laptop-c"}"#,
            "invalid_node_id",
        ),
        (
            r#"{"preferMakeHub":true,"expectedPreviousHubNodeId":""}"#,
            "invalid_node_id",
        ),
    ] {
        let (code, reply) = call(&base, ROUTES[0], Some("tok"), body).await;
        assert_eq!((code, &reply["error"]), (400, &json!(error)), "{body}");
    }
    assert_eq!(intent::load(dir.path()).unwrap(), None);
    task.abort();
}

#[tokio::test]
async fn remote_callers_and_phones_cannot_reach_the_request() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = AccountHttpState::new_for_phone(
        Arc::new(NoPen),
        Some(dir.path().to_path_buf()),
        env(),
        Some(machine(dir.path(), fleet("laptop-a", &["laptop-a"], &[]))),
        HttpGuard::for_server(0),
    );
    state.ui_token = "tok".into();
    let mut headers = HeaderMap::new();
    headers.insert(
        header::AUTHORIZATION,
        HeaderValue::from_static("Bearer tok"),
    );
    let body = || Body::from(r#"{"preferMakeHub":true}"#);
    let remote = CallerOrigin::Remote;
    let refused = with_origin(
        remote,
        post_arm(State(state.clone()), headers.clone(), body()),
    )
    .await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert_eq!(intent::load(dir.path()).unwrap(), None);

    // The same request from the person at this computer works, and a remote caller can't withdraw it.
    let saved = post_arm(State(state.clone()), headers.clone(), body()).await;
    assert_eq!(saved.status(), StatusCode::OK);
    let refused = with_origin(remote, post_cancel(State(state), headers, Body::empty())).await;
    assert_eq!(refused.status(), StatusCode::FORBIDDEN);
    assert_eq!(
        intent::load(dir.path()).unwrap().unwrap().phase,
        Phase::Armed
    );

    let phone = phone_account_router_with_client(
        Arc::new(NoPen),
        Some(dir.path().to_path_buf()),
        env(),
        None,
    );
    let (base, task) = serve(phone).await;
    for route in ROUTES {
        assert_eq!(
            call(&base, route, Some("tok"), "{}").await.0,
            404,
            "{route:?}"
        );
    }
    task.abort();
}

#[tokio::test]
async fn signing_out_withdraws_the_request() {
    let dir = tempfile::tempdir().unwrap();
    let (base, task) = desktop(dir.path(), fleet("laptop-a", &["laptop-a"], &["laptop-c"])).await;
    let body = r#"{"preferMakeHub":true}"#;
    assert_eq!(call(&base, ROUTES[0], Some("tok"), body).await.0, 200);
    let logout = ("POST", "/api/account/logout");
    assert_eq!(call(&base, logout, Some("tok"), "{}").await.0, 200);
    assert_eq!(
        intent::load(dir.path()).unwrap().unwrap().phase,
        Phase::Cancelled
    );
    task.abort();
}

fn hub_on(node_id: &str, bots: &[&str], phase: PoolOwnerPhase) -> Option<PoolOwner> {
    Some(PoolOwner {
        v: 1,
        cluster_id: "cluster-1".into(),
        node_id: node_id.into(),
        generation: 2,
        roster_revision: 3,
        phase,
        roster: bots
            .iter()
            .map(|key| (key.to_string(), "goat".into()))
            .collect(),
    })
}

#[test]
fn only_a_computer_whose_bots_moved_is_cleared_for_removal() {
    use PoolOwnerPhase::{Preparing, Ready};
    let dir = tempfile::tempdir().unwrap();
    let asked = intent::Request {
        target_node_id: "laptop-c".into(),
        prefer_make_hub: true,
        replacing_node_id: Some("laptop-a".into()),
        expected_previous_hub_node_id: Some("studio-b".into()),
    };
    let now = intent::now_ms();
    let saved = intent::arm(dir.path(), asked, now).unwrap();
    let done = DeviceReplacementIntent {
        phase: Phase::Completed,
        ..saved.clone()
    };
    let show = |request: &DeviceReplacementIntent, live: &Live, at| {
        describe(Ok(Some(request.clone())), live, at)
    };
    let live = |fleet: FleetSnapshot, owner| Live {
        fleet: Some(fleet),
        owner,
    };
    let bots = ["laptop-a/goat", "laptop-a/planner"];
    let record = || fleet("laptop-c", &["laptop-c"], &["laptop-a", "studio-b"]);
    let moved = live(record(), hub_on("laptop-c", &bots, Ready));
    let result = show(&done, &moved, now + intent::TTL_MS);
    assert!(
        result.can_retire_previous,
        "a finished request does not run out"
    );
    // The Hub came from B. Only the computer the person replaces is named.
    assert_eq!(result.replacing_node_id.as_deref(), Some("laptop-a"));
    assert!(!result.active);

    let refused = |request: &DeviceReplacementIntent, live: Live, why: &str| {
        assert!(!show(request, &live, now).can_retire_previous, "{why}");
    };
    refused(&saved, moved, "still running");
    refused(&done, Live::default(), "no live record");
    refused(&done, live(record(), None), "no Hub in sight");
    let own = hub_on("laptop-c", &["laptop-c/goat", "laptop-a/later"], Ready);
    refused(
        &done,
        live(record(), own),
        "its own bots stayed on its disk",
    );
    let preparing = hub_on("laptop-c", &bots, Preparing);
    refused(
        &done,
        live(record(), preparing),
        "the new Hub does not answer yet",
    );
    let back = fleet("laptop-a", &["laptop-c"], &["laptop-a"]);
    refused(
        &done,
        live(back, hub_on("laptop-a", &bots, Ready)),
        "the Hub went back to it",
    );
    let torn = fleet("studio-b", &["studio-b"], &["laptop-a", "laptop-c"]);
    refused(
        &done,
        live(torn, hub_on("laptop-c", &bots, Ready)),
        "the two reads disagree",
    );
    for voters in [&["laptop-a"][..], &["laptop-a", "laptop-c"]] {
        let voting = fleet("laptop-c", voters, &["studio-b"]);
        let owner = hub_on("laptop-c", &bots, Ready);
        refused(&done, live(voting, owner), "the others are no majority");
    }
    for state in ["no_leader", "quorum_lost", "reconnecting", "failed"] {
        let mut old = record();
        old.control_plane.as_mut().unwrap().state = serde_json::from_value(json!(state)).unwrap();
        refused(&done, live(old, hub_on("laptop-c", &bots, Ready)), state);
    }
    let warned = DeviceReplacementIntent {
        last_error: Some("Chat channels still connect through it.".into()),
        ..done.clone()
    };
    let owner = hub_on("laptop-c", &bots, Ready);
    refused(&warned, live(record(), owner), "something still runs there");
    let nobody = DeviceReplacementIntent {
        replacing_node_id: None,
        ..done
    };
    let owner = hub_on("laptop-c", &bots, Ready);
    refused(&nobody, live(record(), owner), "nobody named");

    let late = show(&saved, &Live::default(), now + intent::TTL_MS);
    assert_eq!((late.active, late.phase), (false, Some(Phase::Failed)));
    assert_eq!(late.error.as_deref(), Some(intent::EXPIRED));
}
