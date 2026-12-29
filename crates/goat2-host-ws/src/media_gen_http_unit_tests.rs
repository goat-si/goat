use super::*;
use goat2_host_ports::api::{CardUpdate, Command, CommandReply, StreamingItem, ThreadLive};

struct DummyWsHost {
    assets: Arc<AssetService>,
    store: Arc<dyn goat2_host_store::ThreadStore>,
    data_dir: PathBuf,
    is_plan_mode: bool,
}

#[async_trait::async_trait]
impl WsHost for DummyWsHost {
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
        "secret-tok".into()
    }
    fn store(&self) -> Arc<dyn goat2_host_store::ThreadStore> {
        self.store.clone()
    }
    fn bots(&self) -> Vec<goat2_contracts::BotProfile> {
        Vec::new()
    }
    fn watch_cards(&self) -> tokio::sync::broadcast::Receiver<CardUpdate> {
        tokio::sync::broadcast::channel(1).1
    }
    fn watch_thread(
        &self,
        _: &ThreadId,
    ) -> (
        tokio::sync::broadcast::Receiver<ThreadLive>,
        Vec<StreamingItem>,
    ) {
        (tokio::sync::broadcast::channel(1).1, Vec::new())
    }
    fn live_streams(&self, _: &ThreadId, _: &[u64]) -> std::collections::HashSet<u64> {
        std::collections::HashSet::new()
    }
    fn running_items(&self, _: &ThreadId) -> Vec<Arc<goat2_contracts::TurnItem>> {
        Vec::new()
    }
    fn item_is_running(&self, _: &ThreadId, _: &Arc<goat2_contracts::TurnItem>) -> bool {
        false
    }
    fn asset_service(&self) -> Option<Arc<AssetService>> {
        Some(self.assets.clone())
    }
    async fn thread_media_context(
        &self,
        thread_id: &ThreadId,
    ) -> Option<crate::api::MediaCallerContext> {
        if thread_id.as_str() != "thr_1" {
            return None;
        }
        Some(crate::api::MediaCallerContext {
            workspace_root: Some(self.data_dir.join("ws")),
            runtime_mode: goat2_contracts::RuntimeMode::AutoAcceptEdits,
            is_plan_mode: self.is_plan_mode,
        })
    }
    fn storage_measure_dir(&self) -> Option<PathBuf> {
        Some(self.data_dir.clone())
    }
    async fn command(&self, _command: Command) -> CommandReply {
        unreachable!()
    }
}

fn make_state_with_plan(
    is_phone_caller: bool,
    is_plan_mode: bool,
) -> (tempfile::TempDir, MediaGenHttpState) {
    let tmp = tempfile::tempdir().unwrap();
    let data_dir = tmp.path().join("data");
    std::fs::create_dir_all(data_dir.join("ws")).unwrap();
    let (store, _) = goat2_host_store::LaneAStore::open(&data_dir).unwrap();
    let store: Arc<dyn goat2_host_store::ThreadStore> = Arc::new(store);
    let assets = Arc::new(AssetService::new(
        data_dir.join("threads"),
        store.clone(),
        Some(data_dir.clone()),
    ));
    let host: Arc<dyn WsHost> = Arc::new(DummyWsHost {
        assets: assets.clone(),
        store,
        data_dir: data_dir.clone(),
        is_plan_mode,
    });
    let state = MediaGenHttpState {
        host,
        assets_override: Some(assets),
        data_dir,
        ui_token: if is_phone_caller {
            None
        } else {
            Some("secret-tok".into())
        },
        http_guard: None,
        is_phone_caller,
        allow_peer_proxy: true,
    };
    (tmp, state)
}

pub(super) fn make_state(is_phone_caller: bool) -> (tempfile::TempDir, MediaGenHttpState) {
    make_state_with_plan(is_phone_caller, false)
}

#[tokio::test]
async fn http_disconnect_drops_pending_handler_after_request_body() {
    use std::time::Duration;
    struct Guard(Arc<tokio::sync::Notify>);
    impl Drop for Guard {
        fn drop(&mut self) {
            self.0.notify_one();
        }
    }
    let entered = Arc::new(tokio::sync::Notify::new());
    let dropped = Arc::new(tokio::sync::Notify::new());
    let app = Router::new().route(
        "/probe",
        post({
            let entered = entered.clone();
            let dropped = dropped.clone();
            move |body: Body| async move {
                axum::body::to_bytes(body, 1024).await.unwrap();
                let _guard = Guard(dropped);
                entered.notify_one();
                std::future::pending::<()>().await;
                StatusCode::OK
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let client = tokio::spawn(async move {
        reqwest::Client::new()
            .post(format!("http://{addr}/probe"))
            .body("{}")
            .send()
            .await
    });
    tokio::time::timeout(Duration::from_secs(5), entered.notified())
        .await
        .unwrap();
    client.abort();
    let released = tokio::time::timeout(Duration::from_secs(2), dropped.notified()).await;
    server.abort();
    assert!(released.is_ok(), "disconnect did not drop handler future");
}

#[tokio::test]
async fn local_router_enforces_bearer_token_and_returns_capabilities() {
    let (_tmp, state) = make_state(false);
    let unauth = handle_capabilities(State(state.clone()), RawQuery(None), HeaderMap::new()).await;
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    let mut headers = HeaderMap::new();
    headers.insert("authorization", "Bearer secret-tok".parse().unwrap());
    let ok = handle_capabilities(State(state), RawQuery(None), headers).await;
    assert_eq!(ok.status(), StatusCode::OK);
    let body = axum::body::to_bytes(ok.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let parsed: serde_json::Value = serde_json::from_slice(&body).unwrap();
    let models = parsed["models"].as_array().unwrap();
    assert!(
        models
            .iter()
            .any(|m| m["modelId"] == "gemini-nano-banana-3")
    );
    assert!(
        models
            .iter()
            .any(|m| m["modelId"] == "grok-imagine-video-1.5")
    );
    assert!(
        !models
            .iter()
            .any(|m| m["modelId"].as_str().unwrap_or("").starts_with("sora"))
    );
}

#[tokio::test]
async fn phone_router_rejects_arbitrary_host_output_path_writes() {
    let (_tmp, state) = make_state(true);
    let mut headers = HeaderMap::new();
    headers.insert("content-type", "application/json".parse().unwrap());
    let body = Body::from(
        serde_json::to_vec(&json!({
            "threadId": "thr_1",
            "attachmentId": "att_1",
            "outputPath": "/tmp/escape.png"
        }))
        .unwrap(),
    );
    let res = handle_save_output(State(state), headers, body).await;
    assert_eq!(res.status(), StatusCode::FORBIDDEN);
    let bytes = axum::body::to_bytes(res.into_body(), 64 * 1024)
        .await
        .unwrap();
    let parsed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(parsed["error"]["code"], "path_denied");
}

#[tokio::test]
async fn rejects_traversal_unknown_thread_and_plan_mode_output_path() {
    let (_tmp, state) = make_state(false);
    let mut headers = HeaderMap::new();
    headers.insert("authorization", "Bearer secret-tok".parse().unwrap());
    headers.insert("content-type", "application/json".parse().unwrap());

    // Traversal threadId -> 400 invalid_request before any input read or vendor call.
    let res_trav = handle_generate_image(
        State(state.clone()),
        RawQuery(None),
        headers.clone(),
        Body::from(
            serde_json::to_vec(&json!({
                "threadId": "../escape",
                "prompt": "clean mark"
            }))
            .unwrap(),
        ),
    )
    .await;
    assert_eq!(res_trav.status(), StatusCode::BAD_REQUEST);

    // Unknown threadId -> 400 invalid_request.
    let res_unknown = handle_generate_image(
        State(state),
        RawQuery(None),
        headers.clone(),
        Body::from(
            serde_json::to_vec(&json!({
                "threadId": "thr_does_not_exist",
                "prompt": "clean mark"
            }))
            .unwrap(),
        ),
    )
    .await;
    assert_eq!(res_unknown.status(), StatusCode::BAD_REQUEST);

    // Plan mode thread blocks even relative outputPath writes -> 403 path_denied.
    let (_tmp2, plan_state) = make_state_with_plan(false, true);
    let res_plan = handle_save_output(
        State(plan_state),
        headers,
        Body::from(
            serde_json::to_vec(&json!({
                "threadId": "thr_1",
                "attachmentId": "att_1",
                "outputPath": "assets/out.png"
            }))
            .unwrap(),
        ),
    )
    .await;
    assert_eq!(res_plan.status(), StatusCode::FORBIDDEN);
    let bytes = axum::body::to_bytes(res_plan.into_body(), 64 * 1024)
        .await
        .unwrap();
    let parsed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(parsed["error"]["code"], "path_denied");
}

#[tokio::test]
async fn provider_toggle_and_inline_vault_key_routes_enforce_auth_and_never_leak_key() {
    let (_tmp, state) = make_state(false);
    let mut headers = HeaderMap::new();
    headers.insert("content-type", "application/json".parse().unwrap());

    // Missing Bearer token -> 401.
    let unauth = handle_set_provider_pref(
        State(state.clone()),
        AxumPath("openai".into()),
        headers.clone(),
        Body::from(r#"{"enabled":false}"#),
    )
    .await;
    assert_eq!(unauth.status(), StatusCode::UNAUTHORIZED);

    headers.insert("authorization", "Bearer secret-tok".parse().unwrap());

    // Save OpenAI key into Vault -> 200, ready=true, hasStoredKey=true, zero plaintext echo.
    let put_res = handle_set_provider_key(
        State(state.clone()),
        AxumPath("openai".into()),
        headers.clone(),
        Body::from(r#"{"apiKey":"sk-http-secret-999"}"#),
    )
    .await;
    assert_eq!(put_res.status(), StatusCode::OK);
    let put_bytes = axum::body::to_bytes(put_res.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let put_text = String::from_utf8_lossy(&put_bytes);
    assert!(!put_text.contains("sk-http-secret-999"));
    let put_json: serde_json::Value = serde_json::from_slice(&put_bytes).unwrap();
    let openai = put_json["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["provider"] == "openai")
        .unwrap();
    assert_eq!(openai["hasStoredKey"], true);
    assert_eq!(openai["ready"], true);

    // Toggle OpenAI OFF -> enabled=false, ready=false, openai models configured=false.
    let patch_res = handle_set_provider_pref(
        State(state.clone()),
        AxumPath("openai".into()),
        headers.clone(),
        Body::from(r#"{"enabled":false}"#),
    )
    .await;
    assert_eq!(patch_res.status(), StatusCode::OK);
    let patch_bytes = axum::body::to_bytes(patch_res.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let patch_json: serde_json::Value = serde_json::from_slice(&patch_bytes).unwrap();
    let openai_off = patch_json["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["provider"] == "openai")
        .unwrap();
    assert_eq!(openai_off["enabled"], false);
    assert_eq!(openai_off["ready"], false);
    assert!(
        patch_json["models"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["provider"] == "openai")
            .all(|m| m["configured"] == false)
    );

    // Delete key -> hasStoredKey=false.
    let del_res =
        handle_delete_provider_key(State(state), AxumPath("openai".into()), headers).await;
    assert_eq!(del_res.status(), StatusCode::OK);
    let del_bytes = axum::body::to_bytes(del_res.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let del_json: serde_json::Value = serde_json::from_slice(&del_bytes).unwrap();
    let openai_del = del_json["providers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["provider"] == "openai")
        .unwrap();
    assert_eq!(openai_del["hasStoredKey"], false);
}

#[tokio::test]
async fn circuit_open_error_maps_to_503_with_retry_after_header_and_ms() {
    let (_tmp, state) = make_state(false);
    let headers = HeaderMap::new();
    let resp = error_response(
        &state,
        &headers,
        MediaGenError::CircuitOpen(Box::new(goat2_host_media_gen::ByokCircuitOpen {
            provider: "openai".into(),
            state: goat2_contracts::MediaProviderCircuitState::Open,
            failure_count: 3,
            retry_after_ms: 42_500,
            last_error_code: Some("provider_error".into()),
            last_error_summary: Some("HTTP 503".into()),
        })),
    );
    assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        resp.headers()
            .get(axum::http::header::RETRY_AFTER)
            .and_then(|v| v.to_str().ok()),
        Some("43")
    );
    let bytes = axum::body::to_bytes(resp.into_body(), 64 * 1024)
        .await
        .unwrap();
    let parsed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(parsed["error"]["code"], "circuit_open");
    assert_eq!(parsed["error"]["retryAfterMs"], 42_500);
}
