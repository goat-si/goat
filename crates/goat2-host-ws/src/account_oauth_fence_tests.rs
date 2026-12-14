//! Fencing the loopback OAuth callback against sign-out and deletion, and sharing the handoff
//! caches between the desktop and phone account routers of one data dir.

use super::*;

/// Answers /v1/device/complete-handoff only after `release` fires; `entered` is signalled when
/// a request arrives.
async fn spawn_gated_auth_server() -> (
    String,
    Arc<Notify>,
    tokio::sync::oneshot::Sender<()>,
    tokio::task::JoinHandle<()>,
) {
    let entered = Arc::new(Notify::new());
    let (release, gate) = tokio::sync::oneshot::channel::<()>();
    let gate = Arc::new(tokio::sync::Mutex::new(Some(gate)));
    let signal = entered.clone();
    let app = Router::new().route(
        "/v1/device/complete-handoff",
        post(move || {
            let signal = signal.clone();
            let gate = gate.clone();
            async move {
                signal.notify_one();
                if let Some(gate) = gate.lock().await.take() {
                    let _ = gate.await;
                }
                axum::Json(json!({ "ok": true }))
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (
        format!("http://127.0.0.1:{}", addr.port()),
        entered,
        release,
        handle,
    )
}

async fn serve_router(app: Router) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
    (format!("http://127.0.0.1:{}", addr.port()), handle)
}

async fn desktop_app(
    pen: Arc<dyn PenAccountClient>,
    data_dir: Option<&std::path::Path>,
    auth_base: &str,
) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr: SocketAddr = listener.local_addr().unwrap();
    let guard = HttpGuard::for_server(addr.port());
    let app = crate::account_http::router_with_client_and_host(
        pen,
        data_dir.map(std::path::Path::to_path_buf),
        None,
        AccountHttpEnv::for_test(false, false, auth_base.to_owned()),
        "secret-ui-token".to_owned(),
        guard.clone(),
    )
    .layer(axum::middleware::from_fn_with_state(
        guard,
        crate::http_guard::middleware,
    ));
    let handle = tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await;
    });
    (format!("http://127.0.0.1:{}", addr.port()), handle)
}

/// Starts a direct sign-in and returns the callback state the browser would bring back.
async fn start_direct(base: &str) -> String {
    let start: Value = test_http()
        .post(format!("{base}/api/account/login"))
        .bearer_auth("secret-ui-token")
        .json(&json!({ "provider": "google", "localCallbackOrigin": "http://127.0.0.1:4100" }))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let direct = start["directOAuthUrl"].as_str().expect("direct OAuth URL");
    url::Url::parse(direct)
        .unwrap()
        .query_pairs()
        .find(|(k, _)| k == "state")
        .map(|(_, v)| v.into_owned())
        .expect("state")
}

fn recording_pen(calls: &Arc<Mutex<Vec<Value>>>) -> Arc<RecordingPenClient> {
    Arc::new(RecordingPenClient {
        calls: calls.clone(),
        complete_notify: Arc::new(Notify::new()),
        device_code: "dev-fence-1".to_owned(),
        user_code: "FENC-0001".to_owned(),
    })
}

fn completions(calls: &Arc<Mutex<Vec<Value>>>) -> usize {
    calls
        .lock()
        .unwrap()
        .iter()
        .filter(|c| c.get("op").and_then(Value::as_str) == Some("account.login.complete"))
        .count()
}

/// A paired phone is a remote caller. It must not log this machine out, so it also cannot
/// cancel a sign-in the desktop already started.
#[tokio::test]
async fn a_phone_sign_out_cannot_cancel_a_sign_in_started_on_the_desktop() {
    let (auth_base, auth_calls, auth_handle) = spawn_mock_auth_server(None).await;
    let calls = Arc::new(Mutex::new(Vec::new()));
    let pen = recording_pen(&calls);
    let dir = tempfile::tempdir().unwrap();
    let (desktop, desktop_handle) = desktop_app(pen.clone(), Some(dir.path()), &auth_base).await;
    let (phone, phone_handle) =
        serve_router(crate::account_http::phone_account_router_with_client(
            pen,
            Some(dir.path().to_path_buf()),
            AccountHttpEnv::for_test(false, false, auth_base.clone()),
            None,
        ))
        .await;
    let state = start_direct(&desktop).await;
    let logout = test_http()
        .post(format!("{phone}/api/account/logout"))
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(logout.status(), reqwest::StatusCode::FORBIDDEN);
    let blocked: Value = logout.json().await.unwrap();
    assert_eq!(blocked["error"], "REMOTE_SELF_LOCKOUT_BLOCKED");
    let callback = test_http()
        .get(format!(
            "{desktop}/api/account/oauth/callback?state={state}&handoff=GOAT-HANDOFF-1"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(callback.status(), reqwest::StatusCode::OK);
    assert!(
        !auth_calls.lock().unwrap().is_empty(),
        "the desktop sign-in is still redeemed"
    );
    assert_eq!(completions(&calls), 1);
    desktop_handle.abort();
    phone_handle.abort();
    auth_handle.abort();
}

#[tokio::test]
async fn a_sign_out_while_the_handoff_is_redeemed_does_not_sign_back_in() {
    let (auth_base, entered, release, auth_handle) = spawn_gated_auth_server().await;
    let calls = Arc::new(Mutex::new(Vec::new()));
    let (desktop, desktop_handle) = desktop_app(recording_pen(&calls), None, &auth_base).await;
    let state = start_direct(&desktop).await;
    let url = format!("{desktop}/api/account/oauth/callback?state={state}&handoff=GOAT-HANDOFF-2");
    let callback = tokio::spawn(async move { test_http().get(url).send().await.unwrap() });
    tokio::time::timeout(std::time::Duration::from_secs(10), entered.notified())
        .await
        .expect("the handoff reaches the auth service");
    let logout = test_http()
        .post(format!("{desktop}/api/account/logout"))
        .bearer_auth("secret-ui-token")
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert_eq!(logout.status(), reqwest::StatusCode::OK);
    release.send(()).unwrap();
    let callback = tokio::time::timeout(std::time::Duration::from_secs(10), callback)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(callback.status(), reqwest::StatusCode::CONFLICT);
    assert_eq!(
        completions(&calls),
        0,
        "Pen is not asked to finish the sign-in"
    );
    desktop_handle.abort();
    auth_handle.abort();
}

/// Pen reports an account deletion in progress.
struct DeletingPen(Arc<RecordingPenClient>);

#[async_trait]
impl PenAccountClient for DeletingPen {
    async fn call(
        &self,
        request: Value,
        timeout: std::time::Duration,
    ) -> Result<Value, PenAccountError> {
        if request.get("op").and_then(Value::as_str) == Some("account.status") {
            self.0.calls.lock().unwrap().push(request);
            return Ok(json!({ "deleting": true }));
        }
        self.0.call(request, timeout).await
    }
}

#[tokio::test]
async fn the_callback_refuses_while_the_account_is_being_deleted() {
    let (auth_base, auth_calls, auth_handle) = spawn_mock_auth_server(None).await;
    let calls = Arc::new(Mutex::new(Vec::new()));
    let recording = recording_pen(&calls);
    // The sign-in starts, then Pen starts deleting the account before the callback arrives.
    let deleting = Arc::new(Mutex::new(false));
    struct Switch(Arc<RecordingPenClient>, Arc<Mutex<bool>>);
    #[async_trait]
    impl PenAccountClient for Switch {
        async fn call(
            &self,
            request: Value,
            timeout: std::time::Duration,
        ) -> Result<Value, PenAccountError> {
            if *self.1.lock().unwrap() {
                return DeletingPen(self.0.clone()).call(request, timeout).await;
            }
            self.0.call(request, timeout).await
        }
    }
    let (desktop, desktop_handle) = desktop_app(
        Arc::new(Switch(recording, deleting.clone())),
        None,
        &auth_base,
    )
    .await;
    let state = start_direct(&desktop).await;
    *deleting.lock().unwrap() = true;
    let callback = test_http()
        .get(format!(
            "{desktop}/api/account/oauth/callback?state={state}&handoff=GOAT-HANDOFF-3"
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(callback.status(), reqwest::StatusCode::CONFLICT);
    assert!(auth_calls.lock().unwrap().is_empty(), "nothing redeemed");
    assert_eq!(completions(&calls), 0);
    desktop_handle.abort();
    auth_handle.abort();
}

/// Holds Pen's account.login.complete until released; signals when it arrives.
struct GatedPen {
    inner: Arc<RecordingPenClient>,
    entered: Arc<Notify>,
    gate: tokio::sync::Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
}

#[async_trait]
impl PenAccountClient for GatedPen {
    async fn call(
        &self,
        request: Value,
        timeout: std::time::Duration,
    ) -> Result<Value, PenAccountError> {
        if request.get("op").and_then(Value::as_str) == Some("account.login.complete") {
            self.entered.notify_one();
            if let Some(gate) = self.gate.lock().await.take() {
                let _ = gate.await;
            }
        }
        self.inner.call(request, timeout).await
    }
}

// Sign-out, unbind and deletion take the data dir's account lock: Pen's completion of a callback
// sign-in holds it too, so a sign-out cannot land between the sign-out check and the Pen call.
#[tokio::test]
async fn the_callback_completes_at_pen_under_the_account_lock() {
    let (auth_base, _auth_calls, auth_handle) = spawn_mock_auth_server(None).await;
    let calls = Arc::new(Mutex::new(Vec::new()));
    let (release, gate) = tokio::sync::oneshot::channel();
    let entered = Arc::new(Notify::new());
    let pen = Arc::new(GatedPen {
        inner: recording_pen(&calls),
        entered: entered.clone(),
        gate: tokio::sync::Mutex::new(Some(gate)),
    });
    let dir = tempfile::tempdir().unwrap();
    let (desktop, desktop_handle) = desktop_app(pen, Some(dir.path()), &auth_base).await;
    let mut changed =
        crate::account_http::SharedAccountCaches::for_data_dir(Some(dir.path())).watch();
    let state = start_direct(&desktop).await;
    let callback = tokio::spawn(
        test_http()
            .get(format!(
                "{desktop}/api/account/oauth/callback?state={state}&handoff=GOAT-HANDOFF-4"
            ))
            .send(),
    );
    tokio::time::timeout(std::time::Duration::from_secs(10), entered.notified())
        .await
        .expect("Pen is asked to finish the sign-in");
    let lock = crate::account_http::manage::mutation_lock_for_data_dir(Some(dir.path()));
    assert!(
        lock.try_lock().is_err(),
        "a sign-out has to wait for Pen to finish this sign-in"
    );
    assert!(!changed.has_changed().unwrap());
    assert!(
        !callback.is_finished(),
        "no browser success before Pen responds"
    );
    release.send(()).unwrap();
    let callback = callback.await.unwrap().unwrap();
    assert!(changed.has_changed().unwrap());
    assert_eq!(*changed.borrow_and_update(), 0);
    assert_eq!(callback.status(), reqwest::StatusCode::OK);
    assert!(!callback.text().await.unwrap().contains("://open"));
    let _released = tokio::time::timeout(std::time::Duration::from_secs(10), lock.lock())
        .await
        .expect("the lock is released once Pen answered");
    drop(_released);
    let logout = test_http()
        .post(format!("{desktop}/api/account/logout"))
        .bearer_auth("secret-ui-token")
        .json(&json!({}))
        .send()
        .await
        .unwrap();
    assert!(logout.status().is_success());
    assert_eq!(*changed.borrow_and_update(), 1);
    desktop_handle.abort();
    auth_handle.abort();
}

/// Pen does not answer account.status.
struct NoStatusPen(Arc<RecordingPenClient>);

#[async_trait]
impl PenAccountClient for NoStatusPen {
    async fn call(
        &self,
        request: Value,
        timeout: std::time::Duration,
    ) -> Result<Value, PenAccountError> {
        if request.get("op").and_then(Value::as_str) == Some("account.status") {
            return Err(PenAccountError::Unavailable("pen is restarting".into()));
        }
        self.0.call(request, timeout).await
    }
}

#[tokio::test]
async fn the_callback_redeems_nothing_when_the_account_state_is_unknown() {
    let (auth_base, auth_calls, auth_handle) = spawn_mock_auth_server(None).await;
    let calls = Arc::new(Mutex::new(Vec::new()));
    let flaky = Arc::new(Mutex::new(false));
    struct Switch(Arc<RecordingPenClient>, Arc<Mutex<bool>>);
    #[async_trait]
    impl PenAccountClient for Switch {
        async fn call(
            &self,
            request: Value,
            timeout: std::time::Duration,
        ) -> Result<Value, PenAccountError> {
            if *self.1.lock().unwrap() {
                return NoStatusPen(self.0.clone()).call(request, timeout).await;
            }
            self.0.call(request, timeout).await
        }
    }
    let (desktop, desktop_handle) = desktop_app(
        Arc::new(Switch(recording_pen(&calls), flaky.clone())),
        None,
        &auth_base,
    )
    .await;
    let state = start_direct(&desktop).await;
    *flaky.lock().unwrap() = true;
    let url = format!("{desktop}/api/account/oauth/callback?state={state}&handoff=GOAT-HANDOFF-5");
    let callback = test_http().get(&url).send().await.unwrap();
    assert_eq!(callback.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
    assert!(auth_calls.lock().unwrap().is_empty(), "nothing redeemed");
    // Pen is back: reloading the tab finishes the sign-in with the same state.
    *flaky.lock().unwrap() = false;
    let retried = test_http().get(&url).send().await.unwrap();
    assert_eq!(retried.status(), reqwest::StatusCode::OK);
    desktop_handle.abort();
    auth_handle.abort();
}

struct RefusingPen(Arc<RecordingPenClient>);

#[async_trait]
impl PenAccountClient for RefusingPen {
    async fn call(
        &self,
        request: Value,
        timeout: std::time::Duration,
    ) -> Result<Value, PenAccountError> {
        match request["op"].as_str() {
            Some("account.login.complete") => {
                Err(PenAccountError::Refused("private-detail".into()))
            }
            Some("account.status") => Ok(json!({"signedIn":true,"accountId":"previous"})),
            _ => self.0.call(request, timeout).await,
        }
    }
}

#[tokio::test]
async fn refused_pen_completion_never_claims_success_or_returns_the_previous_account() {
    let (auth, _, server) = spawn_mock_auth_server(None).await;
    let pen = Arc::new(RefusingPen(recording_pen(&Arc::default())));
    let (base, handle) = desktop_app(pen, None, &auth).await;
    for manual in [false, true] {
        let nonce = start_direct(&base).await;
        let response = if manual {
            test_http()
                .post(format!("{base}/api/account/login/handoff"))
                .bearer_auth("secret-ui-token")
                .json(&json!({"handoffCode":"manual-test"}))
                .send()
                .await
                .unwrap()
        } else {
            test_http()
                .get(format!(
                    "{base}/api/account/oauth/callback?state={nonce}&handoff=browser-test"
                ))
                .send()
                .await
                .unwrap()
        };
        assert!(!response.status().is_success());
        let body = response.text().await.unwrap();
        for forbidden in ["Signed in", "private-detail", "previous", "://open"] {
            assert!(!body.contains(forbidden));
        }
    }
    handle.abort();
    server.abort();
}

#[test]
fn desktop_return_origin_is_exact_and_never_a_callback_parameter() {
    for scheme in ["goat2", "goat2-dev", "goat2-nightly", "goat2-preview"] {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("origin", format!("{scheme}://app").parse().unwrap());
        assert_eq!(super::super::desktop_origin(&headers), Some(scheme));
        headers.insert("origin", format!("{scheme}://app.example").parse().unwrap());
        assert_eq!(super::super::desktop_origin(&headers), None);
    }
}

struct JoiningPen(Arc<RecordingPenClient>, &'static str);
#[async_trait]
impl PenAccountClient for JoiningPen {
    async fn call(
        &self,
        request: Value,
        timeout: std::time::Duration,
    ) -> Result<Value, PenAccountError> {
        if request["op"] == "account.login.complete" {
            return Ok(
                json!({"account":{"signedIn":true,"accountId":"old-account"},"meshJoin":{"state":self.1}}),
            );
        }
        self.0.call(request, timeout).await
    }
}

#[tokio::test]
async fn waiting_and_terminal_join_states_never_claim_a_previous_identity() {
    let (auth, _, server) = spawn_mock_auth_server(None).await;
    for mode in [
        "waiting_for_online_member",
        "pending_approval",
        "joining",
        "refused",
        "expired",
        "conflict_non_solo",
    ] {
        let pen = Arc::new(JoiningPen(recording_pen(&Arc::default()), mode));
        let (base, handle) = desktop_app(pen, None, &auth).await;
        let nonce = start_direct(&base).await;
        let response = test_http()
            .get(format!(
                "{base}/api/account/oauth/callback?state={nonce}&handoff=browser-test&scheme=goat2"
            ))
            .send()
            .await
            .unwrap();
        let waiting = matches!(
            mode,
            "waiting_for_online_member" | "pending_approval" | "joining"
        );
        assert_eq!(response.status().is_success(), waiting, "{mode}");
        let body = response.text().await.unwrap();
        assert_eq!(body.contains("Browser sign-in complete"), waiting);
        assert!(
            !body.contains("Signed in")
                && !body.contains("://open")
                && !body.contains("old-account")
        );
        handle.abort();
    }
    server.abort();
}

#[tokio::test]
async fn logout_during_login_start_cannot_repopulate_the_handoff_store() {
    struct SlowStart(
        Arc<RecordingPenClient>,
        Notify,
        Notify,
        &'static str,
        std::sync::atomic::AtomicBool,
    );
    #[async_trait]
    impl PenAccountClient for SlowStart {
        async fn call(
            &self,
            req: Value,
            timeout: std::time::Duration,
        ) -> Result<Value, PenAccountError> {
            if req["op"] == self.3 && !self.4.swap(true, std::sync::atomic::Ordering::SeqCst) {
                self.1.notify_one();
                self.2.notified().await;
            }
            self.0.call(req, timeout).await
        }
    }
    for op in ["account.status", "account.login"] {
        let pen = Arc::new(SlowStart(
            recording_pen(&Arc::default()),
            Notify::new(),
            Notify::new(),
            op,
            false.into(),
        ));
        let (auth, calls, server) = spawn_mock_auth_server(None).await;
        let (base, host) = desktop_app(pen.clone(), None, &auth).await;
        let client = test_http();
        let start = tokio::spawn(
            client
                .post(format!("{base}/api/account/login"))
                .bearer_auth("secret-ui-token")
                .json(&json!({"provider":"google","localCallbackOrigin":base}))
                .send(),
        );
        tokio::time::timeout(std::time::Duration::from_secs(10), pen.1.notified())
            .await
            .unwrap();
        let logout = client
            .post(format!("{base}/api/account/logout"))
            .bearer_auth("secret-ui-token")
            .json(&json!({}))
            .send()
            .await
            .unwrap();
        assert!(logout.status().is_success());
        pen.2.notify_one();
        assert_eq!(
            start.await.unwrap().unwrap().status(),
            reqwest::StatusCode::CONFLICT
        );
        let paste = client
            .post(format!("{base}/api/account/login/handoff"))
            .bearer_auth("secret-ui-token")
            .json(&json!({"handoffCode":"stale-code"}))
            .send()
            .await
            .unwrap();
        assert_eq!(paste.status(), reqwest::StatusCode::BAD_REQUEST);
        assert!(calls.lock().unwrap().is_empty());
        host.abort();
        server.abort();
    }
}
