//! Phone HTTP speech and project script scope (backlog P2 "Match phone HTTP speech and project script scope
//! to host policy"): speech needs the effective `orchestration:operate` scope (GOAT 1
//! `apps/server/src/voiceTranscription.ts:446`), and project script edits need `settings:write`.

use super::*;
use crate::speech::{
    AccelerationPreference, AccelerationStateMachine, ActiveAccelerator, SpeechBackend,
    SpeechBackendError, SpeechSessionConfig,
};
use serde_json::json;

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
    for edit in [
        &create_with_scripts,
        &create_empty_scripts,
        &update_scripts,
        &clear_scripts,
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

fn client(id: &str, noise_pub: &str, account_verified: bool) -> Arc<ServiceClient> {
    Arc::new(ServiceClient {
        id: id.to_owned(),
        noise_pub: noise_pub.to_owned(),
        account_verified,
    })
}

#[tokio::test]
async fn phone_speech_routes_need_the_operate_scope_and_owners_keep_them() {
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
    let clients: std::collections::HashMap<&'static str, Arc<ServiceClient>> = [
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
    let speech = SpeechService::with_components(
        tmp.path().to_path_buf(),
        "tok".into(),
        Arc::new(NullSpeechBackend),
        AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "cpu"),
    );
    let services = PhoneServices {
        speech: Some(speech),
        ..PhoneServices::default()
    };
    let router = phone_router_with_services(
        host,
        phones,
        PhoneGate::new(),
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

    // A pairing without orchestration:operate is refused on every speech route.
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

    // Operate pairings, default owner pairings and same-account clients keep speech.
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
    }
    srv.abort();
}
