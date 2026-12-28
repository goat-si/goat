//! Phone HTTP speech and project script scope (backlog P2 "Match phone HTTP speech and project script scope
//! to host policy"): speech needs the effective `orchestration:operate` scope (GOAT 1
//! `apps/server/src/voiceTranscription.ts:446`), and project script edits need `settings:write`.

use super::*;
use crate::speech::realtime::byok::{ByokRealtimeBroker, ByokRealtimeError, ByokSessionRequest};
use crate::speech::{
    AccelerationPreference, AccelerationStateMachine, ActiveAccelerator, SpeechBackend,
    SpeechBackendError, SpeechSessionConfig,
};
use goat2_contracts::{
    LiveV2Capabilities, LiveV2Started, LiveV2Transport, LiveVoiceByokHandshake,
    LiveVoiceByokProvider,
};
use serde_json::json;

/// The host refuses a session description without a SHA-256 DTLS fingerprint.
const SDP: &str = "v=0\r\na=fingerprint:sha-256 00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF:00:11:22:33:44:55:66:77:88:99:AA:BB:CC:DD:EE:FF\r\n";

const OWNER: (&str, &str) = (
    "aaaaaaaaaaaaaaaaaaaaaaaaaa",
    "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY",
);
const READER: (&str, &str) = (
    "bbbbbbbbbbbbbbbbbbbbbbbbbb",
    "YmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmI",
);
const OPERATOR: (&str, &str) = (
    "cccccccccccccccccccccccccc",
    "iIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIg",
);
const VERIFIED_KEY: &str = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE";

fn frame(value: serde_json::Value) -> ClientFrame {
    serde_json::from_value(value).expect("decode frame")
}

fn script() -> serde_json::Value {
    json!([{ "id": "test", "name": "Test", "command": "pnpm test", "icon": "test", "runOnWorktreeCreate": false }])
}

#[test]
fn project_script_edits_need_settings_write_and_other_project_edits_do_not() {
    let operate = ["orchestration:read", "orchestration:operate"];
    let settings = [
        "orchestration:read",
        "orchestration:operate",
        "settings:write",
    ];
    let owner = goat2_contracts::AUTH_STANDARD_CLIENT_SCOPES;

    let create_with_scripts = frame(json!({
        "type": "create_project", "reqId": "r", "clientRequestId": "c",
        "title": "P", "workspaceRoot": "/repo", "scripts": script()
    }));
    let update_scripts = frame(json!({
        "type": "update_project", "reqId": "r", "clientRequestId": "c",
        "projectId": "p", "scripts": script()
    }));
    let clear_scripts = frame(json!({
        "type": "update_project", "reqId": "r", "clientRequestId": "c",
        "projectId": "p", "scripts": []
    }));
    let create_empty_scripts = frame(json!({
        "type": "create_project", "reqId": "r", "clientRequestId": "c",
        "title": "P", "workspaceRoot": "/repo", "scripts": []
    }));
    // P15-PR5: task folder members carry their own scripts, and project secrets choose what a
    // script's environment gets: both are script edits, removing secrets (null) included.
    let update_members = frame(json!({
        "type": "update_project", "reqId": "r", "clientRequestId": "c",
        "projectId": "p", "memberRoots": [{ "path": "/repo/web" }]
    }));
    let update_secrets = frame(json!({
        "type": "update_project", "reqId": "r", "clientRequestId": "c",
        "projectId": "p", "secrets": { "env": [{ "key": "API_KEY", "reference": "op://v/i/f" }] }
    }));
    let clear_secrets = frame(json!({
        "type": "update_project", "reqId": "r", "clientRequestId": "c",
        "projectId": "p", "secrets": null
    }));
    for edit in [
        &create_with_scripts,
        &create_empty_scripts,
        &update_scripts,
        &clear_scripts,
        &update_members,
        &update_secrets,
        &clear_secrets,
    ] {
        assert!(!phone_frame_allowed_for_scopes(edit, &operate), "{edit:?}");
        assert!(
            !phone_frame_allowed_for_scopes(edit, &["settings:write"]),
            "settings:write alone is not enough: {edit:?}"
        );
        assert!(phone_frame_allowed_for_scopes(edit, &settings), "{edit:?}");
        assert!(
            phone_frame_allowed_for_scopes(edit, owner),
            "owner: {edit:?}"
        );
    }

    // Edits that leave scripts alone keep the operate scope they had.
    let plain_create = frame(json!({
        "type": "create_project", "reqId": "r", "clientRequestId": "c",
        "title": "P", "workspaceRoot": "/repo"
    }));
    let rename = frame(json!({
        "type": "update_project", "reqId": "r", "clientRequestId": "c",
        "projectId": "p", "title": "Q"
    }));
    for edit in [&plain_create, &rename] {
        assert!(phone_frame_allowed_for_scopes(edit, &operate), "{edit:?}");
        assert!(
            !phone_frame_allowed_for_scopes(edit, &["orchestration:read"]),
            "{edit:?}"
        );
        assert!(
            phone_frame_allowed_for_scopes(edit, owner),
            "owner: {edit:?}"
        );
    }

    // Another machine's add stays desktop-only, scripts or not.
    let remote = frame(json!({
        "type": "create_project", "reqId": "r", "clientRequestId": "c",
        "title": "P", "workspaceRoot": "/repo", "scripts": script(),
        "machine": { "nodeId": "peer", "name": "Peer" }
    }));
    assert!(!phone_frame_allowed_for_scopes(&remote, owner));
}

#[test]
fn clear_session_and_reset_bot_memory_enforce_scopes_and_reject_remote_phone_calls() {
    let read_only = ["orchestration:read"];
    let operate = ["orchestration:read", "orchestration:operate"];
    let memory_write = ["orchestration:read", "memory:write"];
    let owner = goat2_contracts::AUTH_STANDARD_CLIENT_SCOPES;

    let clear_local = frame(json!({
        "type": "clear_session", "reqId": "r1", "clientRequestId": "c1",
        "threadId": "t-1", "reason": "user_clear"
    }));
    assert!(!phone_frame_allowed_for_scopes(&clear_local, &read_only));
    assert!(!phone_frame_allowed_for_scopes(&clear_local, &memory_write));
    assert!(phone_frame_allowed_for_scopes(&clear_local, &operate));
    assert!(phone_frame_allowed_for_scopes(&clear_local, owner));

    let clear_remote = frame(json!({
        "type": "clear_session", "reqId": "r2", "clientRequestId": "c2",
        "threadId": "t-1", "reason": "user_clear",
        "machine": { "nodeId": "peer", "name": "Peer" }
    }));
    assert!(!phone_frame_allowed_for_scopes(&clear_remote, owner));

    let reset_local = frame(json!({
        "type": "reset_bot_memory", "reqId": "r3", "clientRequestId": "c3",
        "botId": "main"
    }));
    assert!(!phone_frame_allowed_for_scopes(&reset_local, &read_only));
    assert!(!phone_frame_allowed_for_scopes(&reset_local, &operate));
    assert!(phone_frame_allowed_for_scopes(&reset_local, &memory_write));
    assert!(phone_frame_allowed_for_scopes(&reset_local, owner));

    let reset_remote = frame(json!({
        "type": "reset_bot_memory", "reqId": "r4", "clientRequestId": "c4",
        "botId": "main",
        "machine": { "nodeId": "peer", "name": "Peer" }
    }));
    assert!(!phone_frame_allowed_for_scopes(&reset_remote, owner));
}

struct NullSpeechBackend;

#[async_trait::async_trait]
impl SpeechBackend for NullSpeechBackend {
    async fn transcribe_chunk(
        &self,
        _session_id: &str,
        _config: &SpeechSessionConfig,
        _pcm16: &[u8],
        _accelerator: &ActiveAccelerator,
    ) -> Result<Option<String>, SpeechBackendError> {
        Ok(None)
    }

    async fn finish_session(
        &self,
        _session_id: &str,
        _config: &SpeechSessionConfig,
        _total_bytes: u64,
        _accelerator: &ActiveAccelerator,
    ) -> Result<String, SpeechBackendError> {
        Ok(String::new())
    }

    async fn cancel_session(&self, _session_id: &str) {}
}

struct NullWsHost {
    store: Arc<dyn crate::store::ThreadStore>,
    cards_tx: tokio::sync::broadcast::Sender<crate::api::CardUpdate>,
    thread_tx: tokio::sync::broadcast::Sender<crate::api::ThreadLive>,
}

#[async_trait::async_trait]
impl WsHost for NullWsHost {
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
        self.store.clone()
    }
    fn bots(&self) -> Vec<goat2_contracts::BotProfile> {
        Vec::new()
    }
    fn watch_cards(&self) -> tokio::sync::broadcast::Receiver<crate::api::CardUpdate> {
        self.cards_tx.subscribe()
    }
    fn watch_thread(
        &self,
        _id: &goat2_contracts::ThreadId,
    ) -> (
        tokio::sync::broadcast::Receiver<crate::api::ThreadLive>,
        Vec<crate::api::StreamingItem>,
    ) {
        (self.thread_tx.subscribe(), Vec::new())
    }
    fn live_streams(
        &self,
        _id: &goat2_contracts::ThreadId,
        _streams: &[u64],
    ) -> std::collections::HashSet<u64> {
        std::collections::HashSet::new()
    }
    fn running_items(
        &self,
        _id: &goat2_contracts::ThreadId,
    ) -> Vec<Arc<goat2_contracts::TurnItem>> {
        Vec::new()
    }
    fn item_is_running(
        &self,
        _id: &goat2_contracts::ThreadId,
        _item: &Arc<goat2_contracts::TurnItem>,
    ) -> bool {
        false
    }
    async fn command(&self, _command: crate::api::Command) -> crate::api::CommandReply {
        Err(crate::api::command_error(
            crate::api::Reason::NotAvailable,
            "unused",
        ))
    }
}

fn client(id: &str, noise_pub: &str, account_verified: bool) -> Arc<PhoneDeliveryClient> {
    Arc::new(PhoneDeliveryClient::Client(ServiceClient {
        id: id.to_owned(),
        noise_pub: noise_pub.to_owned(),
        account_verified,
    }))
}

#[test]
fn only_a_listed_reader_can_request_the_hub_roster() {
    let phones = Arc::new(Phones::in_memory());
    for ((id, key), scope) in [(READER, "orchestration:read"), (OPERATOR, "settings:write")] {
        phones.add_phone_with_grant_for_test(id, key, PhoneTrustLevel::Owner, vec![scope.into()]);
    }
    let temp_web = TemporaryWebSessions::in_memory();
    let gate = PhoneGate::new();
    let mut session = PhoneSession {
        client: client(READER.0, READER.1, false),
        membership: phones.watch_membership(),
        temp_web_rev: temp_web.watch_revocations(),
        phones,
        temp_web,
        gate: gate.subscribe(),
        mobile_live_view: MobileLiveView::Off,
        seal_target: None,
        challenge: None,
        _guard: None,
        _temp_guard: None,
    };
    let mut request = json!({"type":"list_bots","reqId":"r","clientRequestId":"c"});
    assert!(!session.frame_allowed(&frame(request.clone())));
    request["machine"] = json!({"nodeId":"hub","name":"Hub"});
    let list = frame(request);
    assert!(session.frame_allowed(&list));
    assert!(!temporary_web_frame_allowed(&list));
    session.client = client(OPERATOR.0, OPERATOR.1, false);
    assert!(!session.frame_allowed(&list));
    session.client = client("web-acct:0123456789abcdef", VERIFIED_KEY, true);
    assert!(!session.frame_allowed(&list));
    session.client = client(READER.0, READER.1, false);
    gate.close_all();
    assert!(!session.frame_allowed(&list));
}

struct PhoneSpeechServer {
    addr: std::net::SocketAddr,
    phones: Arc<Phones>,
    gate: PhoneGate,
    speech: Arc<SpeechService>,
    _server: AbortOnDrop,
    _dir: tempfile::TempDir,
}

async fn phone_speech_server() -> PhoneSpeechServer {
    let phones = Arc::new(Phones::in_memory());
    phones.add_phone_for_test(OWNER.0, OWNER.1);
    phones.add_phone_with_grant_for_test(
        READER.0,
        READER.1,
        goat2_contracts::PhoneTrustLevel::Owner,
        vec!["orchestration:read".into()],
    );
    phones.add_phone_with_grant_for_test(
        OPERATOR.0,
        OPERATOR.1,
        goat2_contracts::PhoneTrustLevel::Owner,
        vec!["orchestration:read".into(), "orchestration:operate".into()],
    );
    let clients: std::collections::HashMap<&'static str, Arc<PhoneDeliveryClient>> = [
        ("owner", client(OWNER.0, OWNER.1, false)),
        ("wrong-key", client(OWNER.0, OPERATOR.1, false)),
        ("reader", client(READER.0, READER.1, false)),
        ("operator", client(OPERATOR.0, OPERATOR.1, false)),
        (
            "verified",
            client("web-acct:0123456789abcdef", VERIFIED_KEY, true),
        ),
        (
            "verified-new-key",
            client("web-acct:0123456789abcdef", OWNER.1, true),
        ),
        (
            "verified-other-id",
            client("web-acct:fedcba9876543210", VERIFIED_KEY, true),
        ),
    ]
    .into_iter()
    .collect();
    let clients = Arc::new(clients);

    let tmp = tempfile::tempdir().unwrap();
    let store: Arc<dyn crate::store::ThreadStore> = Arc::new(
        crate::store::LaneAStore::open_unsynced(tmp.path())
            .unwrap()
            .0,
    );
    let (cards_tx, _) = tokio::sync::broadcast::channel(4);
    let (thread_tx, _) = tokio::sync::broadcast::channel(4);
    let host: Arc<dyn WsHost> = Arc::new(NullWsHost {
        store,
        cards_tx,
        thread_tx,
    });
    let speech = SpeechService::with_components(
        tmp.path().to_path_buf(),
        "tok".into(),
        Arc::new(NullSpeechBackend),
        AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "cpu"),
    );
    speech
        .live_voice()
        .set_byok_broker(Arc::new(PhoneLiveBroker));
    let services = PhoneServices {
        speech: Some(speech.clone()),
        ..PhoneServices::default()
    };
    let gate = PhoneGate::new();
    let router = phone_router_with_services(
        host,
        phones.clone(),
        gate.clone(),
        WsOptions::default(),
        services,
    )
    .layer(axum::middleware::from_fn(
        move |mut req: axum::extract::Request, next: axum::middleware::Next| {
            let clients = clients.clone();
            async move {
                let who = req
                    .headers()
                    .get("x-test-phone")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default()
                    .to_owned();
                let client = clients.get(who.as_str()).expect("known test phone").clone();
                req.extensions_mut().insert(ConnectInfo(PhoneAddr(client)));
                next.run(req).await
            }
        },
    ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    PhoneSpeechServer {
        addr,
        phones,
        gate,
        speech,
        _server: AbortOnDrop(srv),
        _dir: tmp,
    }
}

#[tokio::test]
async fn phone_speech_routes_need_the_operate_scope_and_owners_keep_them() {
    let server = phone_speech_server().await;
    let addr = server.addr;
    let http = reqwest::Client::new();

    let prewarm = |who: &'static str| {
        http.post(format!("http://{addr}{PHONE_VOICE_PREWARM_PATH}"))
            .header("x-test-phone", who)
            .send()
    };
    let transcribe = |who: &'static str| {
        http.post(format!("http://{addr}{PHONE_VOICE_TRANSCRIBE_PATH}"))
            .header("x-test-phone", who)
            .header("content-type", "application/json")
            .body("{}")
            .send()
    };
    let speech_ws = |who: &'static str| {
        use axum::http::header::{CONNECTION, SEC_WEBSOCKET_KEY, SEC_WEBSOCKET_VERSION, UPGRADE};
        http.get(format!("http://{addr}/ws/speech/scope-{who}"))
            .header("x-test-phone", who)
            .header(CONNECTION, "Upgrade")
            .header(UPGRADE, "websocket")
            .header(SEC_WEBSOCKET_VERSION, "13")
            .header(SEC_WEBSOCKET_KEY, "dGhlIHNhbXBsZSBub25jZQ==")
            .send()
    };
    let live_caps = |who: &'static str| {
        http.get(format!(
            "http://{addr}{}",
            crate::speech::realtime::LIVE_VOICE_CAPABILITIES_PATH
        ))
        .header("x-test-phone", who)
        .send()
    };
    let live_start = |who: &'static str| {
        http.post(format!(
            "http://{addr}{}",
            crate::speech::realtime::LIVE_VOICE_SESSIONS_PATH
        ))
        .header("x-test-phone", who)
        .json(&serde_json::json!({
            "mode": "thread_live",
            "transport": "composable_pipeline",
            "threadId": "thr-mobile-live",
            "remoteAudio": false
        }))
        .send()
    };

    // A pairing without orchestration:operate is refused on every speech route (including Live Voice).
    let denied = prewarm("reader").await.unwrap();
    assert_eq!(denied.status(), reqwest::StatusCode::FORBIDDEN);
    assert!(
        denied
            .text()
            .await
            .unwrap()
            .contains("orchestration:operate"),
        "the refusal names the missing scope"
    );
    assert_eq!(
        transcribe("reader").await.unwrap().status(),
        reqwest::StatusCode::FORBIDDEN
    );
    assert_eq!(
        speech_ws("reader").await.unwrap().status(),
        reqwest::StatusCode::FORBIDDEN
    );
    assert_eq!(
        live_caps("reader").await.unwrap().status(),
        reqwest::StatusCode::FORBIDDEN
    );
    assert_eq!(
        live_start("reader").await.unwrap().status(),
        reqwest::StatusCode::FORBIDDEN
    );

    // Operate pairings, default owner pairings and same-account clients keep speech + Live Voice.
    for who in ["operator", "owner", "verified"] {
        assert_eq!(
            prewarm(who).await.unwrap().status(),
            reqwest::StatusCode::OK,
            "{who} prewarm"
        );
        // Past the scope check the handler answers the empty body as a bad request.
        assert_eq!(
            transcribe(who).await.unwrap().status(),
            reqwest::StatusCode::BAD_REQUEST,
            "{who} transcribe"
        );
        assert_eq!(
            speech_ws(who).await.unwrap().status(),
            reqwest::StatusCode::SWITCHING_PROTOCOLS,
            "{who} speech ws"
        );
        assert_eq!(
            live_caps(who).await.unwrap().status(),
            reqwest::StatusCode::OK,
            "{who} live capabilities"
        );
    }

    // Paired phone Live Voice forces remote_audio = true (never contends with local host mic lock),
    // supports Composable Live WS upgrade, and stops cleanly.
    let started = live_start("owner").await.unwrap();
    assert_eq!(started.status(), reqwest::StatusCode::CREATED);
    let started_body: serde_json::Value = started.json().await.unwrap();
    let sid = started_body["sessionId"]
        .as_str()
        .expect("sessionId")
        .to_owned();
    // Starting a second paired-phone session concurrently must succeed (remote_audio forced true).
    let second = live_start("operator").await.unwrap();
    assert_eq!(second.status(), reqwest::StatusCode::CREATED);
    let second_sid = second.json::<serde_json::Value>().await.unwrap()["sessionId"]
        .as_str()
        .expect("second sessionId")
        .to_owned();
    let live_ws = {
        use axum::http::header::{CONNECTION, SEC_WEBSOCKET_KEY, SEC_WEBSOCKET_VERSION, UPGRADE};
        http.get(format!("http://{addr}/ws/speech/live/{sid}"))
            .header("x-test-phone", "owner")
            .header(CONNECTION, "Upgrade")
            .header(UPGRADE, "websocket")
            .header(SEC_WEBSOCKET_VERSION, "13")
            .header(SEC_WEBSOCKET_KEY, "dGhlIHNhbXBsZSBub25jZQ==")
            .send()
            .await
            .unwrap()
    };
    assert_eq!(live_ws.status(), reqwest::StatusCode::SWITCHING_PROTOCOLS);
    assert_eq!(
        http.post(format!(
            "http://{addr}{}/{sid}/stop",
            crate::speech::realtime::LIVE_VOICE_SESSIONS_PATH
        ))
        .header("x-test-phone", "owner")
        .send()
        .await
        .unwrap()
        .status(),
        reqwest::StatusCode::OK
    );
    assert_eq!(
        http.post(format!(
            "http://{addr}{}/{second_sid}/stop",
            crate::speech::realtime::LIVE_VOICE_SESSIONS_PATH
        ))
        .header("x-test-phone", "operator")
        .send()
        .await
        .unwrap()
        .status(),
        reqwest::StatusCode::OK
    );
}

struct PhoneLiveBroker;

#[async_trait::async_trait]
impl ByokRealtimeBroker for PhoneLiveBroker {
    fn configured_providers(&self) -> Vec<LiveVoiceByokProvider> {
        vec![LiveVoiceByokProvider::Openai]
    }

    async fn negotiate(
        &self,
        _request: ByokSessionRequest,
    ) -> Result<LiveVoiceByokHandshake, ByokRealtimeError> {
        Ok(LiveVoiceByokHandshake::WebrtcSdp {
            sdp_answer: format!("{SDP}a=phone-answer\r\n"),
        })
    }
}

impl PhoneSpeechServer {
    async fn start_v2(&self, who: &str) -> LiveV2Started {
        let response = reqwest::Client::new()
            .post(format!("http://{}/api/speech/live/v2/sessions", self.addr))
            .header("x-test-phone", who)
            .json(&json!({
                "targetRef": "thread:thr-mobile-live",
                "media": {"kind":"openai_webrtc", "offer":SDP}
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::CREATED);
        response.json().await.unwrap()
    }

    fn ws_v2(&self, who: &'static str, id: &str) -> axum::http::Request<()> {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let mut request = format!("ws://{}/ws/speech/live/v2/{id}", self.addr)
            .into_client_request()
            .unwrap();
        request
            .headers_mut()
            .insert("x-test-phone", who.parse().unwrap());
        request
    }

    async fn expect_ws_denied(&self, who: &'static str, id: &str, status: StatusCode) {
        use tokio_tungstenite::tungstenite::Error;
        let result = tokio_tungstenite::connect_async(self.ws_v2(who, id)).await;
        let Err(Error::Http(response)) = result else {
            panic!("expected HTTP rejection for {who}");
        };
        assert_eq!(response.status(), status);
    }

    async fn attach_owner(
        &self,
        started: &LiveV2Started,
    ) -> tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>
    {
        use futures_util::StreamExt;
        let request = self.ws_v2("owner", started.session_id.as_str());
        let (mut socket, _) = tokio_tungstenite::connect_async(request).await.unwrap();
        let first = tokio::time::timeout(Duration::from_secs(5), socket.next())
            .await
            .unwrap()
            .expect("initial snapshot")
            .unwrap();
        let frame: goat2_contracts::LiveV2ServerFrame =
            serde_json::from_str(first.to_text().unwrap()).unwrap();
        assert_eq!(frame.session_id, started.session_id);
        assert!(matches!(
            frame.payload,
            goat2_contracts::LiveV2Payload::Snapshot(_)
        ));
        assert!(
            self.phones
                .rows()
                .iter()
                .any(|p| p.id == OWNER.0 && p.connected)
        );
        socket
    }

    async fn wait_for_teardown(&self) {
        tokio::time::timeout(Duration::from_secs(5), async {
            while self.speech.live_voice().active_session_count() != 0
                || self.gate.closed.receiver_count() != 0
                || self.phones.rows().iter().any(|p| p.connected)
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("call, grant watchers and connection guard released");
    }
}

#[tokio::test]
async fn phone_live_v2_requires_a_current_speech_grant_on_all_routes() {
    let server = phone_speech_server().await;
    let http = reqwest::Client::new();
    let base = format!("http://{}/api/speech/live/v2", server.addr);
    for who in ["reader", "wrong-key"] {
        for request in [
            http.get(format!("{base}/capabilities")),
            http.post(format!("{base}/sessions")).body("{}"),
        ] {
            let response = request.header("x-test-phone", who).send().await.unwrap();
            assert_eq!(response.status(), StatusCode::FORBIDDEN);
        }
        server
            .expect_ws_denied(who, "unknown", StatusCode::FORBIDDEN)
            .await;
    }
    for who in ["operator", "owner", "verified"] {
        let response = http
            .get(format!("{base}/capabilities"))
            .header("x-test-phone", who)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        let caps: LiveV2Capabilities = response.json().await.unwrap();
        assert!(caps.transports.contains(&LiveV2Transport::OpenaiWebrtc));
    }
}

#[tokio::test]
async fn phone_live_v2_revocation_interrupts_an_unfinished_post_body() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let server = phone_speech_server().await;
    let mut stream = tokio::net::TcpStream::connect(server.addr).await.unwrap();
    stream
        .write_all(
            concat!(
                "POST /api/speech/live/v2/sessions HTTP/1.1\r\n",
                "Host: localhost\r\nx-test-phone: owner\r\nContent-Length: 2\r\n\r\n{"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while server.gate.closed.receiver_count() == 0 {
            tokio::task::yield_now().await;
        }
        server.gate.close_all();
        let mut status = String::new();
        BufReader::new(stream).read_line(&mut status).await.unwrap();
        assert!(status.starts_with("HTTP/1.1 403 "));
    })
    .await
    .expect("revocation must not wait for the rest of the body");
    server.wait_for_teardown().await;
}

#[tokio::test]
async fn phone_live_v2_wrong_device_cannot_consume_attachment_and_gate_closes_the_call() {
    let server = phone_speech_server().await;
    let started = server.start_v2("owner").await;
    let id = started.session_id.as_str();
    server
        .expect_ws_denied("operator", id, StatusCode::NOT_FOUND)
        .await;
    server
        .expect_ws_denied("verified", id, StatusCode::NOT_FOUND)
        .await;
    let _socket = server.attach_owner(&started).await;
    server.gate.close_all();
    server.wait_for_teardown().await;
    server
        .expect_ws_denied("owner", id, StatusCode::SERVICE_UNAVAILABLE)
        .await;
}

#[tokio::test]
async fn phone_live_v2_verified_clients_must_match_both_device_and_key() {
    let server = phone_speech_server().await;
    let started = server.start_v2("verified").await;
    for who in ["verified-new-key", "verified-other-id"] {
        server
            .expect_ws_denied(who, started.session_id.as_str(), StatusCode::NOT_FOUND)
            .await;
    }
    server.gate.close_all();
    server.wait_for_teardown().await;
}

#[tokio::test]
async fn phone_live_v2_scope_loss_before_attachment_reaps_the_call_even_if_regranted() {
    let server = phone_speech_server().await;
    let started = server.start_v2("operator").await;
    assert_eq!(server.speech.live_voice().active_session_count(), 1);
    assert!(!server.phones.rows().iter().any(|p| p.connected));
    server.phones.add_phone_with_grant_for_test(
        OPERATOR.0,
        OPERATOR.1,
        PhoneTrustLevel::Owner,
        vec!["orchestration:read".into()],
    );
    server.wait_for_teardown().await;
    server.phones.add_phone_for_test(OPERATOR.0, OPERATOR.1);
    server
        .expect_ws_denied(
            "operator",
            started.session_id.as_str(),
            StatusCode::NOT_FOUND,
        )
        .await;
}

#[tokio::test]
async fn phone_live_v2_noise_key_replacement_revokes_an_attached_call() {
    let server = phone_speech_server().await;
    let started = server.start_v2("owner").await;
    let id = started.session_id.as_str();
    let _socket = server.attach_owner(&started).await;
    server.phones.add_phone_for_test(OWNER.0, OPERATOR.1);
    server.wait_for_teardown().await;
    server
        .expect_ws_denied("owner", id, StatusCode::FORBIDDEN)
        .await;
    server
        .expect_ws_denied("wrong-key", id, StatusCode::NOT_FOUND)
        .await;
}

#[tokio::test]
async fn phone_account_routes_require_listed_owner_with_scopes_and_reject_verified_browser() {
    struct MockAccountPen;
    #[async_trait::async_trait]
    impl crate::account_http::PenAccountClient for MockAccountPen {
        async fn call(
            &self,
            request: serde_json::Value,
            _timeout: std::time::Duration,
        ) -> Result<serde_json::Value, crate::account_http::PenAccountError> {
            match request.get("op").and_then(serde_json::Value::as_str) {
                Some("account.status") => Ok(serde_json::json!({
                    "bound": true,
                    "signedIn": true,
                    "accountId": "acct_mobile_1",
                    "provider": "google",
                    "account_identities": [{ "provider": "google", "email": "owner@trygoat.ai", "displayName": "Owner" }]
                })),
                Some("account.logout") => Ok(serde_json::json!({ "signedOut": true })),
                other => Err(crate::account_http::PenAccountError::Refused(format!(
                    "unexpected {other:?}"
                ))),
            }
        }
    }

    let phones = Arc::new(Phones::in_memory());
    phones.add_phone_for_test(OWNER.0, OWNER.1);
    phones.add_phone_with_grant_for_test(
        READER.0,
        READER.1,
        goat2_contracts::PhoneTrustLevel::Owner,
        vec!["orchestration:read".into()],
    );
    phones.add_phone_with_grant_for_test(
        OPERATOR.0,
        OPERATOR.1,
        goat2_contracts::PhoneTrustLevel::Owner,
        vec!["orchestration:read".into(), "orchestration:operate".into()],
    );
    let clients: std::collections::HashMap<&'static str, Arc<PhoneDeliveryClient>> = [
        ("owner", client(OWNER.0, OWNER.1, false)),
        ("reader", client(READER.0, READER.1, false)),
        ("operator", client(OPERATOR.0, OPERATOR.1, false)),
        (
            "verified",
            client("web-acct:0123456789abcdef", VERIFIED_KEY, true),
        ),
    ]
    .into_iter()
    .collect();
    let clients = Arc::new(clients);

    let tmp = tempfile::tempdir().unwrap();
    let store: Arc<dyn crate::store::ThreadStore> = Arc::new(
        crate::store::LaneAStore::open_unsynced(tmp.path())
            .unwrap()
            .0,
    );
    let (cards_tx, _) = tokio::sync::broadcast::channel(4);
    let (thread_tx, _) = tokio::sync::broadcast::channel(4);
    let host: Arc<dyn WsHost> = Arc::new(NullWsHost {
        store,
        cards_tx,
        thread_tx,
    });
    let account_router = crate::account_http::phone_account_router_with_client(
        Arc::new(MockAccountPen),
        Some(tmp.path().to_path_buf()),
        crate::account_http::AccountHttpEnv::for_test(
            false,
            false,
            crate::account_http::DEFAULT_LOGIN_URL,
        ),
        Some(host.clone()),
    );
    let router = phone_router_with_services(
        host,
        phones,
        PhoneGate::new(),
        WsOptions::default(),
        PhoneServices {
            account_router: Some(account_router),
            ..PhoneServices::default()
        },
    )
    .layer(axum::middleware::from_fn(
        move |mut req: axum::extract::Request, next: axum::middleware::Next| {
            let clients = clients.clone();
            async move {
                let who = req
                    .headers()
                    .get("x-test-phone")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default()
                    .to_owned();
                let client = clients.get(who.as_str()).expect("known test phone").clone();
                req.extensions_mut().insert(ConnectInfo(PhoneAddr(client)));
                next.run(req).await
            }
        },
    ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let http = reqwest::Client::new();

    // P0-1: Unlisted account_verified browser, read-only pairing, and operator without settings:write MUST get 403!
    for denied_who in ["verified", "reader", "operator"] {
        let resp = http
            .get(format!("http://{addr}/api/account/status"))
            .header("x-test-phone", denied_who)
            .send()
            .await
            .unwrap();
        assert_eq!(
            resp.status(),
            reqwest::StatusCode::FORBIDDEN,
            "{denied_who} must be refused on /api/account/status"
        );
        let del = http
            .post(format!("http://{addr}/api/account/delete"))
            .header("x-test-phone", denied_who)
            .header("content-type", "application/json")
            .body(r#"{"confirm":true,"confirmPhrase":"DELETE ACCOUNT","confirmEmail":"owner@trygoat.ai"}"#)
            .send()
            .await
            .unwrap();
        assert_eq!(
            del.status(),
            reqwest::StatusCode::FORBIDDEN,
            "{denied_who} must be refused on /api/account/delete"
        );
    }

    // Listed Owner with default owner scopes (includes settings:write + orchestration:operate) -> 200 OK!
    let ok_resp = http
        .get(format!("http://{addr}/api/account/status"))
        .header("x-test-phone", "owner")
        .send()
        .await
        .unwrap();
    assert_eq!(ok_resp.status(), reqwest::StatusCode::OK);
    let body: serde_json::Value = ok_resp.json().await.unwrap();
    assert_eq!(body["authenticated"], true);
    assert_eq!(body["account"]["accountId"], "acct_mobile_1");
    assert!(body["activeRunsCount"].is_null());

    // Phone router must NEVER expose login/handoff or oauth/callback -> 404.
    let no_oauth = http
        .get(format!("http://{addr}/api/account/oauth/callback"))
        .header("x-test-phone", "owner")
        .send()
        .await
        .unwrap();
    assert_eq!(no_oauth.status(), reqwest::StatusCode::NOT_FOUND);
    srv.abort();
}

#[tokio::test]
async fn temporary_web_session_is_strictly_read_only_across_ws_and_http_and_revokes_immediately() {
    let temp_web = TemporaryWebSessions::in_memory();
    let future_exp = u64::try_from(now_unix_ms() + 3_600_000).unwrap();
    let temp_client = ServiceTempWeb {
        session_id: "tws_0123456789abcdef".into(),
        noise_pub: VERIFIED_KEY.into(),
        origin: "https://app.trygoat.ai".into(),
        approver_phone_id: OWNER.0.into(),
        expires_at_ms: future_exp,
        idle_timeout_ms: 1_800_000,
    };

    // 1. Frame policy: read-only frames allowed; ALL agent execution, terminal, file write,
    //    settings, mesh, live-view, and account mutation frames MUST be denied!
    for allowed in [
        serde_json::json!({ "type": "subscribe_cards", "subId": "s1" }),
        serde_json::json!({ "type": "subscribe_thread", "subId": "s2", "threadId": "thr_1" }),
        serde_json::json!({ "type": "subscribe_projects", "subId": "s3" }),
        serde_json::json!({ "type": "subscribe_host_status", "subId": "s4" }),
        serde_json::json!({ "type": "subscribe_memory", "subId": "s5" }),
        serde_json::json!({ "type": "read_page", "reqId": "r1", "threadId": "thr_1", "before": 10, "limit": 20 }),
        serde_json::json!({ "type": "unsubscribe", "subId": "s1" }),
        serde_json::json!({ "type": "pong", "at": "2026-12-12T00:00:00Z" }),
    ] {
        let frame: ClientFrame = serde_json::from_value(allowed.clone()).unwrap();
        assert!(
            temporary_web_frame_allowed(&frame),
            "expected read-only frame allowed: {allowed}"
        );
    }

    for denied in [
        // Agent execution & turn control (Terra R1 P1 #1)
        serde_json::json!({ "type": "start_thread", "reqId": "r1", "clientRequestId": "c1", "kind": "bot", "modelSelection": { "instanceId": "codex", "model": "example" }, "runtimeMode": "auto" }),
        serde_json::json!({ "type": "send_input", "reqId": "r2", "clientRequestId": "c2", "threadId": "thr_1", "mode": "steer", "text": "run shell" }),
        // Terminals, settings, phones, mesh, live-view
        serde_json::json!({ "type": "terminal_input", "terminalId": "t1", "data": "ls\n" }),
        serde_json::json!({ "type": "create_phone_invite", "reqId": "r5", "clientRequestId": "c5" }),
        serde_json::json!({ "type": "remove_phones", "reqId": "r6", "clientRequestId": "c6", "phoneIds": [OWNER.0] }),
        serde_json::json!({ "type": "update_settings", "reqId": "r7", "clientRequestId": "c7", "newWorktreesStartFromOrigin": false }),
        serde_json::json!({ "type": "update_settings", "reqId": "r7", "clientRequestId": "c7", "vaultFenceEnabled": true }),
        serde_json::json!({ "type": "update_settings", "reqId": "r7", "clientRequestId": "c7", "enforceWorkspaceTransferInFullAccess": true }),
        serde_json::json!({ "type": "account_join_answer", "reqId": "r8", "clientRequestId": "c8", "id": "0123456789ABCDEF", "accept": true }),
        serde_json::json!({ "type": "workspace_write_file", "reqId": "r9", "clientRequestId": "c9", "cwd": "/work/repo", "relativePath": "a.txt", "contents": "x", "expectedVersion": "v1:abc", "textFormat": { "encoding": "utf-8", "bom": false, "lineEnding": "lf" }, "threadId": "thr_1" }),
        serde_json::json!({ "type": "subscribe_preview_frames", "subId": "p1", "threadId": "thr_1", "bundleId": "com.apple.Notes", "frameIntervalMs": 500, "maxWidth": 480, "target": "Notes" }),
    ] {
        let frame: ClientFrame = serde_json::from_value(denied.clone()).unwrap();
        assert!(
            !temporary_web_frame_allowed(&frame),
            "temporary web session MUST deny frame: {denied}"
        );
    }

    // 2. HTTP routes on phone_router: account, speech, uploads, and POST artifacts MUST be 403!
    let _active_guard = temp_web
        .connect(TempWebAdmission {
            session_id: temp_client.session_id.clone(),
            noise_pub: temp_client.noise_pub.clone(),
            origin: temp_client.origin.clone(),
            browser_label: Some("Chrome on macOS".into()),
            ip_region: Some("Seoul, KR".into()),
            approver_phone_id: temp_client.approver_phone_id.clone(),
            expires_at_ms: i64::try_from(temp_client.expires_at_ms).unwrap(),
            idle_timeout_ms: i64::try_from(temp_client.idle_timeout_ms).unwrap(),
        })
        .expect("initial temp web admission");

    let phones = Arc::new(Phones::in_memory());
    let tmp = tempfile::tempdir().unwrap();
    let store: Arc<dyn crate::store::ThreadStore> = Arc::new(
        crate::store::LaneAStore::open_unsynced(tmp.path())
            .unwrap()
            .0,
    );
    let (cards_tx, _) = tokio::sync::broadcast::channel(4);
    let (thread_tx, _) = tokio::sync::broadcast::channel(4);
    let host: Arc<dyn WsHost> = Arc::new(NullWsHost {
        store,
        cards_tx,
        thread_tx,
    });
    let speech = SpeechService::with_components(
        tmp.path().to_path_buf(),
        "tok".into(),
        Arc::new(NullSpeechBackend),
        AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "cpu"),
    );
    let artifacts = axum::Router::new().route(
        "/api/artifacts/render",
        axum::routing::get(|| async { axum::http::StatusCode::OK })
            .post(|| async { axum::http::StatusCode::OK }),
    );
    let delivery = Arc::new(PhoneDeliveryClient::TemporaryWeb(temp_client.clone()));
    let router = phone_router_with_services(
        host,
        phones,
        PhoneGate::new(),
        WsOptions::default(),
        PhoneServices {
            speech: Some(speech),
            artifacts: Some(artifacts),
            account_data_dir: Some(tmp.path().to_path_buf()),
            temp_web_sessions: Some(temp_web.clone()),
            ..PhoneServices::default()
        },
    )
    .layer(axum::middleware::from_fn(
        move |mut req: axum::extract::Request, next: axum::middleware::Next| {
            let delivery = delivery.clone();
            async move {
                req.extensions_mut()
                    .insert(ConnectInfo(PhoneAddr(delivery)));
                next.run(req).await
            }
        },
    ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let srv = tokio::spawn(async move {
        let _ = axum::serve(listener, router).await;
    });
    let http = reqwest::Client::new();

    // GET /api/artifacts/render allowed while active
    assert_eq!(
        http.get(format!("http://{addr}/api/artifacts/render"))
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::OK
    );
    // POST /api/artifacts/render denied (read-only HTTP)
    assert_eq!(
        http.post(format!("http://{addr}/api/artifacts/render"))
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::FORBIDDEN
    );
    // Account, QR, and speech routes MUST all return 403 for TemporaryWeb
    for (method, path) in [
        ("GET", "/api/account/status"),
        ("GET", "/api/account/room-key"),
        ("GET", "/api/account/web-sessions"),
        ("POST", "/api/account/web-sessions/revoke"),
        ("POST", "/api/account/qr/mesh-join/approve"),
        ("POST", "/api/account/devices/revoke"),
        ("POST", "/api/account/delete"),
        ("POST", PHONE_VOICE_PREWARM_PATH),
        ("POST", PHONE_VOICE_TRANSCRIBE_PATH),
        ("GET", "/api/speech/live/v2/capabilities"),
        ("POST", "/api/speech/live/v2/sessions"),
        ("GET", "/ws/speech/live/v2/unknown"),
    ] {
        let req = match method {
            "GET" => http.get(format!("http://{addr}{path}")),
            _ => http
                .post(format!("http://{addr}{path}"))
                .header("content-type", "application/json")
                .body("{}"),
        };
        assert_eq!(
            req.send().await.unwrap().status(),
            reqwest::StatusCode::FORBIDDEN,
            "TemporaryWeb MUST get 403 on {method} {path}"
        );
    }

    // 3. Instant revocation flips GET /api/artifacts/render from 200 to 403 immediately.
    let outcome = temp_web.revoke(&temp_client.session_id);
    assert!(outcome.was_active);
    assert_eq!(
        http.get(format!("http://{addr}/api/artifacts/render"))
            .send()
            .await
            .unwrap()
            .status(),
        reqwest::StatusCode::FORBIDDEN
    );
    srv.abort();
}

#[test]
fn phones_read_the_appearance_and_answer_a_review_only_under_their_scopes() {
    let read_only = ["orchestration:read"];
    let full = [
        "orchestration:read",
        "orchestration:operate",
        "settings:write",
    ];
    let none: [&str; 0] = [];
    let read = frame(json!({"type": "read_appearance", "reqId": "r", "clientRequestId": "c"}));
    assert!(phone_frame_allowed_for_scopes(&read, &read_only));
    assert!(!phone_frame_allowed_for_scopes(&read, &none));

    let keep = frame(
        json!({"type": "update_appearance", "reqId": "r", "clientRequestId": "c",
        "themeAction": {"kind": "keep", "generation": 1}}),
    );
    let reset = frame(
        json!({"type": "update_appearance", "reqId": "r", "clientRequestId": "c",
        "themeAction": {"kind": "resetToDefault"}}),
    );
    for action in [&keep, &reset] {
        assert!(phone_frame_allowed_for_scopes(action, &full), "{action:?}");
        assert!(
            !phone_frame_allowed_for_scopes(action, &read_only),
            "{action:?}"
        );
        assert!(!phone_frame_allowed_for_scopes(action, &none), "{action:?}");
    }
    // The palette, mode and theme list stay with the desktop, with or without an action beside them.
    for desktop_only in [
        json!({"type": "update_appearance", "reqId": "r", "clientRequestId": "c", "themeId": "grove"}),
        json!({"type": "update_appearance", "reqId": "r", "clientRequestId": "c", "themeMode": "dark"}),
        json!({"type": "update_appearance", "reqId": "r", "clientRequestId": "c", "customThemes": []}),
        json!({"type": "update_appearance", "reqId": "r", "clientRequestId": "c", "themeId": "grove",
            "themeAction": {"kind": "resetToDefault"}}),
        json!({"type": "update_appearance", "reqId": "r", "clientRequestId": "c"}),
        json!({"type": "update_appearance", "reqId": "r", "clientRequestId": "c",
            "layout": {"sidebarRowSlots": {"top": ["title"]}}}),
        json!({"type": "update_appearance", "reqId": "r", "clientRequestId": "c",
            "layout": {"sidebarRowSlots": {"top": ["title"]}},
            "themeAction": {"kind": "keep", "generation": 1}}),
    ] {
        let desktop_only = frame(desktop_only);
        assert_eq!(
            phone_frame_policy(&desktop_only),
            PhoneFramePolicy::LocalUiOnly
        );
        assert!(!phone_frame_allowed_for_scopes(&desktop_only, &full));
    }
}

mod live_port {
    use super::*;
    use crate::speech::live_action::*;
    use goat2_contracts::{
        LiveV2Code, LiveV2Features, LiveV2Id, LiveV2Input, LiveV2Scope, LiveV2Work, LiveV2WorkState,
    };
    use goat2_host_mesh::caller_authority::{self, CallerAuthority, CallerOrigin};
    use std::sync::Mutex;
    use tokio::time::timeout;

    #[derive(Default)]
    struct TestPort {
        calls: Mutex<Vec<(String, bool)>>,
        authority: Mutex<Option<CallerAuthority>>,
        updates: Mutex<Option<mpsc::Sender<LiveUpdate>>>,
        ended: Mutex<Option<LivePrincipal>>,
    }
    impl TestPort {
        fn record(&self, name: &str) {
            let scoped = caller_authority::current().is_some()
                && caller_authority::origin() == CallerOrigin::Remote;
            self.calls
                .lock()
                .unwrap()
                .push((name.to_owned(), scoped && caller_authority::still_allowed()));
        }
    }
    #[async_trait::async_trait]
    impl LiveActionPort for TestPort {
        fn may_send_page_text(&self, _: &str, _: bool) -> bool {
            true
        }
        async fn resolve(
            &self,
            principal: &LivePrincipal,
            revision: u32,
            target: &LiveV2Id,
        ) -> LiveResult<LiveScope> {
            self.record("resolve");
            Ok(LiveScope {
                principal: principal.clone(),
                revision,
                selected: target.clone(),
                target: target.clone(),
                host: LiveV2Id::new("local").unwrap(),
                project: None,
                kind: LiveV2Scope::Thread,
            })
        }
        async fn authorize(&self, _: &LiveScope, _: LivePermission) -> LiveResult<()> {
            self.record("authorize");
            Ok(())
        }
        async fn capabilities(&self, _: &LiveScope) -> LiveResult<LiveV2Features> {
            self.record("capabilities");
            Ok(LiveV2Features {
                work_scopes: vec![LiveV2Scope::Thread],
                can_type: false,
                can_save_summary: false,
                observations: vec![],
                playback_feedback: false,
            })
        }
        async fn subscribe(&self, _: &LiveScope) -> LiveResult<LiveSubscription> {
            self.record("subscribe");
            let (tx, rx) = LiveSubscription::channel();
            *self.updates.lock().unwrap() = Some(tx);
            Ok(rx)
        }
        async fn read(&self, _: &LiveScope, _: LiveRead) -> LiveResult<LiveV2Work> {
            panic!("read proposals use propose")
        }
        async fn propose(
            &self,
            scope: &LiveScope,
            event: &LiveV2Id,
            goal: &LiveV2Input,
        ) -> LiveResult<LiveV2Work> {
            tokio::task::yield_now().await;
            self.record(goal.as_str());
            *self.authority.lock().unwrap() = caller_authority::current();
            Ok(LiveV2Work {
                job_id: event.clone(),
                revision: 1,
                state: LiveV2WorkState::Proposed,
                target_ref: scope.target.clone(),
                title: goal.clone(),
                activity: None,
                summary: None,
                links: vec![],
                request_id: None,
                approval: None,
                actions: vec![],
                notice_id: None,
                result_code: None,
            })
        }
        async fn decide(
            &self,
            _: &LiveScope,
            _: &LiveV2Id,
            _: &LiveV2Id,
            _: LiveDecision,
        ) -> LiveResult<LiveV2Work> {
            Err(LiveV2Code::NotAllowed)
        }
        async fn cancel(
            &self,
            _: &LiveScope,
            _: &LiveV2Id,
            _: &LiveV2Id,
        ) -> LiveResult<LiveV2Work> {
            Err(LiveV2Code::NotAllowed)
        }
        async fn disconnect(&self, p: &LivePrincipal) {
            self.record("disconnect");
            *self.ended.lock().unwrap() = Some(p.clone());
        }
    }

    #[tokio::test]
    async fn phone_live_account_grant_cannot_bind_a_paired_action_port() {
        let server = phone_speech_server().await;
        let port = Arc::new(TestPort::default());
        assert!(server.speech.attach_live_action_port(port.clone()).is_ok());
        let response = reqwest::Client::new()
            .post(format!(
                "http://{}/api/speech/live/v2/sessions",
                server.addr
            ))
            .header("x-test-phone", "verified")
            .json(&json!({
                "targetRef": "thread:thr-mobile-live",
                "media": {"kind":"openai_webrtc","offer":SDP}
            }))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        server.wait_for_teardown().await;
        assert!(
            !port
                .calls
                .lock()
                .unwrap()
                .iter()
                .any(|(name, _)| name == "resolve")
        );
    }

    #[tokio::test]
    async fn phone_live_authority_follows_spawned_proposals_and_revokes_on_read_loss() {
        use futures_util::StreamExt;
        use tokio_tungstenite::tungstenite::Message;
        let server = phone_speech_server().await;
        let port = Arc::new(TestPort::default());
        assert!(server.speech.attach_live_action_port(port.clone()).is_ok());
        let started = server.start_v2("owner").await;
        use goat2_contracts::{LiveV2Notice, LiveV2Payload, LiveV2ServerFrame};
        let mut socket = server.attach_owner(&started).await;
        for (n, path) in [
            "thread.list",
            "repo.map",
            "host.status",
            "memory.search",
            "pull_request.list",
            "device.screenshot",
            "mcp_server.list",
        ]
        .into_iter()
        .enumerate()
        {
            let frame = json!({"sessionId":started.session_id,"epoch":started.epoch,"scopeRevision":1,"clientEventId":format!("event-{n}"),
                "kind":"provider_event","args":{"type":"tool_proposal","targetRef":"thread:thr-mobile-live","goal":path,"callId":format!("call-{n}")}});
            socket.send(Message::text(frame.to_string())).await.unwrap();
            let msg = timeout(Duration::from_secs(3), socket.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            let frame = LiveV2ServerFrame::decode(&msg.into_data()).unwrap();
            let LiveV2Payload::Work(mut work) = frame.payload else {
                panic!("expected a work proposal")
            };
            assert_eq!(work.state, LiveV2WorkState::Proposed);
            assert_eq!(work.title.as_str(), path);
            if path == "host.status" {
                // Only a port update may mark this proposal successful.
                let updates = port.updates.lock().unwrap().clone().unwrap();
                work.revision += 1;
                work.state = LiveV2WorkState::Succeeded;
                updates.send(LiveUpdate::Work(work.clone())).await.unwrap();
                let notice = LiveV2Notice {
                    notice_id: LiveV2Id::new("notice").unwrap(),
                    job_id: work.job_id.clone(),
                    text: LiveV2Input::new("status ready").unwrap(),
                };
                updates
                    .send(LiveUpdate::Notice(notice.clone()))
                    .await
                    .unwrap();
                for n in 0..2 {
                    let data = timeout(Duration::from_secs(3), socket.next())
                        .await
                        .unwrap()
                        .unwrap()
                        .unwrap()
                        .into_data();
                    let payload = LiveV2ServerFrame::decode(&data).unwrap().payload;
                    if n == 0 {
                        assert_eq!(payload, LiveV2Payload::Work(work.clone()));
                    } else {
                        assert!(
                            matches!(payload, LiveV2Payload::Snapshot(s) if s.notices.as_slice() == std::slice::from_ref(&notice) && s.jobs.contains(&work))
                        );
                    }
                }
            }
        }
        assert!(
            port.calls
                .lock()
                .unwrap()
                .iter()
                .all(|(_, allowed)| *allowed)
        );
        let authority = port
            .authority
            .lock()
            .unwrap()
            .take()
            .expect("scoped proposal");
        server.phones.add_phone_with_grant_for_test(
            OWNER.0,
            OWNER.1,
            PhoneTrustLevel::Owner,
            vec!["orchestration:operate".into()],
        );
        assert!(
            !authority
                .clone()
                .sync_scope(caller_authority::still_allowed)
        );
        server.wait_for_teardown().await;
        assert!(port.updates.lock().unwrap().as_ref().unwrap().is_closed());
        let principal = port.ended.lock().unwrap().clone().unwrap();
        assert_eq!(principal.subject.as_str(), format!("phone:{}", OWNER.0));
        assert_eq!(principal.session, started.session_id);
        assert_eq!(
            port.calls.lock().unwrap().last(),
            Some(&("disconnect".to_owned(), false))
        );
        server.phones.add_phone_for_test(OWNER.0, OWNER.1);
        assert!(!authority.sync_scope(caller_authority::still_allowed));
    }
}

/// `window.goat.ai` spends the owner's model budget: a device that may only read sees its state and
/// nothing more.
#[tokio::test]
async fn artifact_ai_needs_the_right_to_act_and_only_its_state_is_open_to_a_reader() {
    use axum::routing::post;
    let phones = Arc::new(Phones::in_memory());
    for (who, scopes) in [
        (READER, vec!["orchestration:read".into()]),
        (
            OPERATOR,
            vec!["orchestration:read".into(), "orchestration:operate".into()],
        ),
    ] {
        let owner = goat2_contracts::PhoneTrustLevel::Owner;
        phones.add_phone_with_grant_for_test(who.0, who.1, owner, scopes);
    }
    let tmp = tempfile::tempdir().unwrap();
    let store: Arc<dyn crate::store::ThreadStore> = Arc::new(
        crate::store::LaneAStore::open_unsynced(tmp.path())
            .unwrap()
            .0,
    );
    let host: Arc<dyn WsHost> = Arc::new(NullWsHost {
        store,
        cards_tx: tokio::sync::broadcast::channel(4).0,
        thread_tx: tokio::sync::broadcast::channel(4).0,
    });
    let artifacts = Router::new()
        .route("/api/artifacts/ai/{op}", post(|| async { "reached" }))
        .route("/api/artifacts/storage/{op}", post(|| async { "reached" }));
    let services = PhoneServices {
        artifacts: Some(artifacts),
        ..PhoneServices::default()
    };
    let gate = PhoneGate::new();
    let router = phone_router_with_services(host, phones, gate, WsOptions::default(), services)
        .layer(axum::middleware::from_fn(
            |mut req: axum::extract::Request, next: axum::middleware::Next| async move {
                let reads = req
                    .headers()
                    .get("x-test-phone")
                    .is_some_and(|v| v == "reader");
                let who = if reads { READER } else { OPERATOR };
                req.extensions_mut()
                    .insert(ConnectInfo(PhoneAddr(client(who.0, who.1, false))));
                next.run(req).await
            },
        ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let ask = async |who: &str, route: &str| {
        reqwest::Client::new()
            .post(format!("http://{addr}/api/artifacts/{route}"))
            .header("x-test-phone", who)
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    };
    for op in [
        "allow", "stop", "pause", "resume", "complete", "json", "anything",
    ] {
        assert_eq!(ask("reader", &format!("ai/{op}")).await, 403, "{op}");
        assert_eq!(ask("operator", &format!("ai/{op}")).await, 200, "{op}");
    }
    for route in ["ai/status", "ai/limits", "storage/get"] {
        assert_eq!(ask("reader", route).await, 200, "{route}");
    }
    server.abort();
}
