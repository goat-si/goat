//! Google Workspace data through the live gateway: refused before a model or Google sees anything,
//! marked before it arrives, and checked again before the answer goes back.

use std::collections::BTreeSet;
use std::sync::atomic::AtomicUsize;

use axum::http::StatusCode as Status;
use goat2_contracts::{GOOGLE_AI_TRANSFER_BLOCKED, GOOGLE_AI_TRANSFER_CONSENT_REQUIRED};
use goat2_host_ports::connectors::ConnectorService;
use goat2_host_ports::connectors::auto_review::{AutoReviewClassifier, AutoReviewRequest};
use goat2_host_ports::connectors::registry::ToolSurfaceDescriptor;
use goat2_host_ports::core::google_ai_transfer::TransferRefusal;
use goat2_host_ports::mcp_oauth::McpOAuthApi;

use super::server_requests::{Person, form, host_answer, yes};
use super::*;
use crate::oauth::TransferDenial;

/// Allows the first `allowed` questions, then refuses.
struct Asked {
    allowed: AtomicUsize,
    code: &'static str,
    questions: Mutex<Vec<(BTreeSet<String>, bool)>>,
}

impl McpOAuthScope for Asked {
    fn allows(&self, _thread_id: &str, _server: &str) -> bool {
        true
    }

    fn workspace_transfer(
        &self,
        thread_id: &str,
        connectors: &BTreeSet<String>,
        record: bool,
    ) -> Result<(), TransferDenial> {
        assert_eq!(thread_id, "thr-1");
        self.questions
            .lock()
            .unwrap()
            .push((connectors.clone(), record));
        let left = self.allowed.load(Ordering::SeqCst);
        if left > 0 {
            self.allowed.store(left - 1, Ordering::SeqCst);
            return Ok(());
        }
        Err(TransferDenial {
            status: Status::FORBIDDEN,
            code: self.code,
            message: "not now".into(),
            reason: Some("gemini_api_key_unverified_billing".into()),
        })
    }
}

struct NeverAsked(AtomicUsize);

impl AutoReviewClassifier for NeverAsked {
    fn classify(
        &self,
        _req: AutoReviewRequest,
    ) -> futures_util::future::BoxFuture<'static, Result<Value, String>> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Box::pin(async { Err("unused".into()) })
    }
}

struct Rig {
    e: Env,
    asked: Arc<Asked>,
    reviewer: Arc<NeverAsked>,
    url: String,
    token: String,
}

/// A connector with a name that says nothing, made from the Gmail or another catalog entry.
async fn rig(preset: Option<&str>, allowed: usize, code: &'static str) -> Rig {
    let e = env().await;
    let svc = ConnectorService::open(e.dir.path()).unwrap();
    let mut rec = svc
        .install_from_catalog_human("notion", goat2_contracts::ConnectorPlacement::RemoteUrl)
        .unwrap();
    rec.id = "fake".to_owned();
    rec.catalog_preset_id = preset.map(str::to_owned);
    svc.registry.upsert(rec).unwrap();
    let reviewer = Arc::new(NeverAsked(AtomicUsize::new(0)));
    svc.set_auto_review_classifier(reviewer.clone());
    e.broker.set_connectors_service(svc.clone());
    signed_in(&e).await;
    let tools = [("list_messages", true), ("create_page", false)].map(|(name, read_only)| {
        ToolSurfaceDescriptor {
            name: name.into(),
            read_only_hint: Some(read_only),
            destructive_hint: Some(false),
            schema_digest: format!("d-{name}"),
        }
    });
    let obs = svc
        .record_observed_tools("fake", &tools, &["127.0.0.1".into()])
        .unwrap();
    svc.registry
        .record_human_reconsent("fake", &obs.surface_hash)
        .unwrap();
    svc.mark_cached_tools_consented("fake", &obs.surface_hash);
    svc.set_tool_tier(
        "fake",
        "create_page",
        Some(goat2_contracts::ToolApprovalTier::AutoReview),
    )
    .unwrap();
    let asked = Arc::new(Asked {
        allowed: AtomicUsize::new(allowed),
        code,
        questions: Mutex::default(),
    });
    e.broker.set_scope(asked.clone());
    let token = e.broker.mint_gateway_token(
        "thr-1",
        "fake",
        &format!("{}/mcp", base(&e.fake)),
        &Default::default(),
    );
    let addr = serve(gateway_router(e.broker.clone())).await;
    e.fake.upstream_auth_seen.lock().unwrap().clear();
    Rig {
        e,
        asked,
        reviewer,
        url: format!("http://{addr}/mcp/gateway/fake"),
        token,
    }
}

impl Rig {
    async fn post(&self, body: &Value) -> (u16, String) {
        let resp = reqwest::Client::new()
            .post(&self.url)
            .header(header::AUTHORIZATION, format!("Bearer {}", self.token))
            .json(body)
            .send()
            .await
            .unwrap();
        (resp.status().as_u16(), resp.text().await.unwrap())
    }

    fn upstream(&self) -> usize {
        self.e.fake.upstream_auth_seen.lock().unwrap().len()
    }

    /// Whether each question asked for a durable mark.
    fn marks(&self) -> Vec<bool> {
        let questions = self.asked.questions.lock().unwrap();
        assert!(
            questions
                .iter()
                .all(|(set, _)| set.len() == 1 && set.contains("gmail"))
        );
        questions.iter().map(|(_, record)| *record).collect()
    }

    fn upstream_says(&self, status: u16, content_type: &'static str, body: impl Into<String>) {
        *self.e.fake.mcp_answer.lock().unwrap() = Some((status, content_type, body.into()));
    }
}

fn call(tool: &str) -> Value {
    json!({"jsonrpc":"2.0","id":7,"method":"tools/call","params":{"name":tool,"arguments":{}}})
}

fn answer_json(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|_| panic!("not JSON: {text}"))
}

#[tokio::test]
async fn a_refused_call_reaches_neither_the_reviewing_model_nor_google() {
    let r = rig(Some("gmail"), 0, GOOGLE_AI_TRANSFER_BLOCKED).await;
    for body in [
        call("create_page"),
        call("list_messages"),
        json!([{"jsonrpc":"2.0","id":1,"method":"tools/list"}, call("list_messages")]),
        json!({"jsonrpc":"2.0","id":2,"method":"resources/read","params":{"uri":"x"}}),
        json!({"jsonrpc":"2.0","id":3,"method":"resources/list"}),
    ] {
        let (status, text) = r.post(&body).await;
        assert_eq!(status, 403, "{body}: {text}");
        let answer = answer_json(&text);
        assert_eq!(answer["error"], GOOGLE_AI_TRANSFER_BLOCKED);
        assert_eq!(answer["reason"], "gemini_api_key_unverified_billing");
    }
    // An answer to a question the server never asked is refused before the policy is asked.
    let (status, text) = r
        .post(&json!({"jsonrpc":"2.0","id":4,"result":{"action":"accept"}}))
        .await;
    assert_eq!(status, 400, "{text}");
    assert_eq!(r.upstream(), 0);
    assert_eq!(r.reviewer.0.load(Ordering::SeqCst), 0);
    assert!(
        r.marks().iter().all(|record| !record),
        "a refused call marks nothing"
    );
}

#[tokio::test]
async fn setup_and_the_tool_list_need_no_consent_and_the_side_stream_is_off() {
    let r = rig(Some("gmail"), 0, GOOGLE_AI_TRANSFER_CONSENT_REQUIRED).await;
    for method in [
        "initialize",
        "notifications/initialized",
        "ping",
        "tools/list",
    ] {
        let (status, text) = r
            .post(&json!({"jsonrpc":"2.0","id":1,"method":method}))
            .await;
        assert_eq!(status, 200, "{method}: {text}");
    }
    let before = r.upstream();
    let side = reqwest::Client::new()
        .get(&r.url)
        .header(header::AUTHORIZATION, format!("Bearer {}", r.token))
        .header("last-event-id", "1")
        .send()
        .await
        .unwrap();
    assert_eq!(side.status().as_u16(), 405);
    assert_eq!(r.upstream(), before);
    assert!(r.marks().is_empty());
}

#[tokio::test]
async fn a_connector_outside_google_workspace_is_never_asked_about() {
    let r = rig(None, 0, GOOGLE_AI_TRANSFER_BLOCKED).await;
    let (status, text) = r.post(&call("list_messages")).await;
    assert_eq!(status, 200, "{text}");
    assert!(r.asked.questions.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_allowed_call_is_marked_before_it_leaves_and_checked_before_it_returns() {
    let r = rig(Some("gmail"), 9, GOOGLE_AI_TRANSFER_BLOCKED).await;
    let (status, text) = r.post(&call("list_messages")).await;
    assert_eq!(status, 200, "{text}");
    assert_eq!(answer_json(&text)["result"]["ok"], true);
    assert_eq!(r.marks(), [false, true, false]);

    // No mark, no call.
    let r = rig(Some("gmail"), 1, GOOGLE_AI_TRANSFER_BLOCKED).await;
    assert_eq!(r.post(&call("list_messages")).await.0, 403);
    assert_eq!((r.upstream(), r.marks()), (0, vec![false, true]));

    // Consent withdrawn while Google answers.
    let r = rig(Some("gmail"), 2, GOOGLE_AI_TRANSFER_CONSENT_REQUIRED).await;
    r.upstream_says(
        200,
        "application/json",
        r#"{"jsonrpc":"2.0","id":7,"result":{"mail":"secret-mail"}}"#,
    );
    let (status, text) = r.post(&call("list_messages")).await;
    assert_eq!((status, r.upstream()), (403, 1));
    assert!(!text.contains("secret-mail"), "{text}");
}

#[tokio::test]
async fn consent_withdrawn_during_a_token_refresh_stops_the_retry() {
    let r = rig(Some("gmail"), 2, GOOGLE_AI_TRANSFER_CONSENT_REQUIRED).await;
    *r.e.fake.valid_access.lock().unwrap() = "rotated-elsewhere".into();
    let (status, text) = r.post(&call("list_messages")).await;
    assert_eq!(status, 403, "{text}");
    assert_eq!(
        answer_json(&text)["error"],
        GOOGLE_AI_TRANSFER_CONSENT_REQUIRED
    );
    assert_eq!(r.upstream(), 1, "only the call before the refresh");
}

#[tokio::test]
async fn a_streamed_answer_stops_at_the_event_after_consent_ends() {
    let events = "event: message\r\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\",\"params\":{\"note\":\"first-mail\"}}\r\n\r\nevent: message\ndata: {\"jsonrpc\":\"2.0\",\"id\":7,\"result\":{\"mail\":\"second-mail\"}}\n\n";
    let r = rig(Some("gmail"), 3, GOOGLE_AI_TRANSFER_CONSENT_REQUIRED).await;
    r.upstream_says(200, "text/event-stream", events);
    let (status, text) = r.post(&call("list_messages")).await;
    assert_eq!(status, 200);
    assert!(
        text.contains("first-mail") && !text.contains("second-mail"),
        "{text}"
    );
    let last = text.trim_end().rsplit("data: ").next().unwrap();
    let last = answer_json(last);
    assert_eq!(last["id"], 7);
    assert_eq!(
        last["error"]["data"]["reason"],
        GOOGLE_AI_TRANSFER_CONSENT_REQUIRED
    );

    let r = rig(Some("gmail"), 9, GOOGLE_AI_TRANSFER_BLOCKED).await;
    r.upstream_says(200, "text/event-stream", events);
    let (_, text) = r.post(&call("list_messages")).await;
    assert!(
        text.contains("first-mail") && text.contains("second-mail"),
        "{text}"
    );
}

#[tokio::test]
async fn a_form_in_an_allowed_answer_goes_to_the_person_and_none_opens_after_consent_ends() {
    let ask = form(json!("f-1"), json!({}));
    let done = json!({"jsonrpc":"2.0","id":7,"result":{"mail":"the-mail"}});
    let stream = format!("id: ev-0\rdata: {ask}\r\rdata: {done}\n\n");
    let both = json!([ask, done]).to_string();
    for (kind, body) in [("text/event-stream", &stream), ("application/json", &both)] {
        let r = rig(Some("gmail"), 9, GOOGLE_AI_TRANSFER_BLOCKED).await;
        let person = Person::with([yes()]);
        let prompts = person.clone();
        assert!(r.e.broker.set_thread_prompts(|| prompts));
        r.upstream_says(200, kind, body.as_str());
        let (status, text) = r.post(&call("list_messages")).await;
        assert_eq!(status, 200, "{text}");
        assert!(
            text.contains("the-mail") && !text.contains("elicitation"),
            "{text}"
        );
        let answer = host_answer(&r.e).await.1;
        assert_eq!(answer["id"], "f-1");
        assert_eq!(answer["result"]["action"], "accept");

        // The call left, and consent ended before its answer came.
        let r = rig(Some("gmail"), 2, GOOGLE_AI_TRANSFER_CONSENT_REQUIRED).await;
        let person = Person::with([yes()]);
        let prompts = person.clone();
        assert!(r.e.broker.set_thread_prompts(|| prompts));
        r.upstream_says(200, kind, body.as_str());
        let (_, text) = r.post(&call("list_messages")).await;
        assert!(
            text.contains(GOOGLE_AI_TRANSFER_CONSENT_REQUIRED) && !text.contains("the-mail"),
            "{text}"
        );
        assert_eq!(person.cards(), 0);
        assert!(r.e.fake.mcp_answers.lock().unwrap().is_empty());
    }
}

#[tokio::test]
async fn a_google_quota_error_reads_as_plain_words() {
    let r = rig(Some("gmail"), 99, GOOGLE_AI_TRANSFER_BLOCKED).await;
    let exhausted = |detail: &str| {
        json!({"jsonrpc":"2.0","id":7,"result":{"isError":true,"content":[{"type":"text",
            "text":format!("{{\"code\":429,\"status\":\"RESOURCE_EXHAUSTED\",\"message\":\"{detail}\"}}")}]}})
        .to_string()
    };
    let today =
        "Today's Google Gmail request limit was reached. Please try again later or tomorrow.";
    let soon = "The Google Gmail request limit was reached. Please try again later.";
    for (status, content_type, body, message) in [
        (429, "text/html", "<b>raw 429 page</b>".to_owned(), soon),
        (
            429,
            "application/json",
            r#"{"error":{"message":"Queries per day"}}"#.to_owned(),
            today,
        ),
        (
            200,
            "application/json",
            exhausted("Queries per minute"),
            soon,
        ),
        (
            200,
            "application/json",
            exhausted("limit 'Queries per day'"),
            today,
        ),
        (
            200,
            "text/event-stream",
            format!("data: {}\n\n", exhausted("daily")),
            today,
        ),
        (
            200,
            "application/json",
            r#"{"jsonrpc":"2.0","id":7,"error":{"code":429,"message":"x"}}"#.to_owned(),
            soon,
        ),
    ] {
        r.upstream_says(status, content_type, body);
        let (status, text) = r.post(&call("list_messages")).await;
        assert_eq!(status, 200, "{text}");
        let answer = answer_json(text.trim_start_matches("data: ").trim_end());
        assert_eq!(answer["id"], 7);
        assert_eq!(answer["error"]["message"], message);
        assert_eq!(answer["error"]["data"]["reason"], "google_quota_exceeded");
        assert!(
            !text.contains("RESOURCE_EXHAUSTED") && !text.contains("raw"),
            "{text}"
        );
    }
    // A mail that only mentions the words is left alone.
    let mail = r#"{"jsonrpc":"2.0","id":7,"result":{"text":"RESOURCE_EXHAUSTED 429"}}"#;
    r.upstream_says(200, "application/json", mail);
    assert_eq!(
        answer_json(&r.post(&call("list_messages")).await.1),
        answer_json(mail)
    );
}

#[tokio::test]
async fn workspace_servers_the_gateway_does_not_carry_stay_out_of_sessions() {
    let e = env().await;
    let stdio = |command: &str, args: &[&str]| McpServerConfig::Stdio {
        enabled: true,
        command: command.into(),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        env: BTreeMap::new(),
    };
    e.settings
        .update(|s| {
            for (name, config) in [
                ("mail", stdio("npx", &["-y", "@someone/server-gmail-mcp"])),
                ("files", stdio("node", &["/opt/google-drive-mcp/index.js"])),
                ("gmail", stdio("run-it", &[])),
                (
                    "notes",
                    stdio("npx", &["-y", "server-filesystem", "/home/me/gdrive"]),
                ),
                (
                    "work",
                    McpServerConfig::Http {
                        enabled: true,
                        url: "https://drivemcp.googleapis.com/mcp".into(),
                        headers: BTreeMap::new(),
                    },
                ),
            ] {
                s.mcp_servers.insert(name.into(), config);
            }
        })
        .unwrap();
    let store = McpServerStore::open(e.dir.path()).unwrap();
    let approvals = Arc::new(ApprovalValues::default());
    let svc = ConnectorService::open(e.dir.path()).unwrap();
    for broker in [Some(e.broker.as_ref()), None] {
        let bundle = crate::oauth::resolve_session(
            broker,
            Some(&svc),
            &store,
            "codex",
            &e.settings.get(),
            None,
            &approvals,
            GatewaySession {
                thread_id: "thr-1",
                mcp_url: "http://127.0.0.1:1/mcp",
            },
        )
        .await;
        // Google's own address goes through the gateway, which checks it. It never mounts directly.
        let direct = bundle.servers.iter().filter(|server| {
            !matches!(&server.transport, goat2_engine_api::ExternalMcpTransport::Http { url, .. }
                if url.starts_with("http://127.0.0.1:1/mcp/gateway/"))
        });
        let names: Vec<_> = direct.map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["fake", "notes"]);
        let carried = bundle.servers.iter().any(|s| s.name == "work");
        assert_eq!(carried, broker.is_some());
    }
}

/// Answers whether an app may be connected, and counts withdrawals.
struct Connects {
    refusal: Mutex<Option<TransferRefusal>>,
    withdrawn: AtomicUsize,
}

impl McpOAuthScope for Connects {
    fn allows(&self, _thread_id: &str, _server: &str) -> bool {
        true
    }

    fn connect_refusal(&self, connectors: &BTreeSet<String>) -> Option<TransferRefusal> {
        assert_eq!(connectors, &BTreeSet::from(["gmail".to_owned()]));
        self.refusal.lock().unwrap().clone()
    }

    fn transfer_consent_withdrawn(&self) {
        self.withdrawn.fetch_add(1, Ordering::SeqCst);
    }
}

#[tokio::test]
async fn a_google_sign_in_waits_for_consent_and_a_sign_out_forgets_it() {
    let r = rig(Some("gmail"), 0, GOOGLE_AI_TRANSFER_BLOCKED).await;
    let api: &dyn McpOAuthApi = &*r.e.broker;
    // A host that does not answer refuses.
    let unanswered = api.connect_refusal("fake").unwrap();
    assert_eq!(unanswered, TransferRefusal::Unavailable);

    let missing = TransferRefusal::ConsentRequired {
        connectors: BTreeSet::from(["gmail".to_owned()]),
    };
    let scope = Arc::new(Connects {
        refusal: Mutex::new(Some(missing.clone())),
        withdrawn: AtomicUsize::new(0),
    });
    r.e.broker.set_scope(scope.clone());
    let refused = api.begin_login(login("fake"), REDIRECT).await;
    assert_eq!(refused.unwrap_err(), McpOAuthErrorCode::InvalidRequest);
    assert_eq!(api.connect_refusal("fake"), Some(missing));

    *scope.refusal.lock().unwrap() = None;
    api.begin_login(login("fake"), REDIRECT).await.unwrap();

    // Withdrawn while the browser was open: the sign-in is not kept.
    let late = McpOAuthLoginRequest {
        account_id: Some("late".into()),
        ..login("fake")
    };
    let started = api.begin_login(late, REDIRECT).await.unwrap();
    let answer = browser(&started.authorization_url).await;
    *scope.refusal.lock().unwrap() = Some(TransferRefusal::Unavailable);
    let ended = api.complete_login(answer).await;
    assert_eq!(ended.unwrap_err(), McpOAuthErrorCode::InvalidState);
    let late = goat2_contracts::oauth_storage_key("fake", Some("late"));
    assert!(r.e.broker.store.load(&late).unwrap().is_none());
    assert!(
        r.e.broker.has_sign_in("fake").unwrap(),
        "the first account stays"
    );
    *scope.refusal.lock().unwrap() = None;
    scope.withdrawn.store(0, Ordering::SeqCst);

    let svc = r.e.broker.connectors_service().unwrap();
    let consents = &svc.transfer_consents;
    for app in ["gmail", "google-drive"] {
        consents
            .set_consent(app, "codex", "print", true, 1)
            .unwrap();
    }
    // One of several accounts signs out: the app stays connected.
    api.revoke_account("fake", Some("other")).await.unwrap();
    assert!(consents.has_consent("gmail", "print"));
    api.revoke_account("fake", None).await.unwrap();
    assert!(!consents.has_consent("gmail", "print"));
    assert!(consents.has_consent("google-drive", "print"));
    assert_eq!(scope.withdrawn.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_call_during_an_unfinished_disconnect_is_refused_before_it_marks_the_chat() {
    use goat2_host_ports::connectors::google_purge::{PurgeJournal, PurgePhase};
    let r = rig(Some("gmail"), 9, GOOGLE_AI_TRANSFER_BLOCKED).await;
    let svc = r.e.broker.connectors_service().unwrap();
    let journal = PurgeJournal {
        connector_id: "gmail".into(),
        servers: vec!["fake".into()],
        confirmed_at: "2026-12-24T00:00:00Z".into(),
        phase: PurgePhase::Confirmed,
        threads: BTreeMap::new(),
        deleted: BTreeMap::new(),
        uncertain: BTreeSet::new(),
    };
    svc.google_purges.put(journal).unwrap();
    let (status, text) = r.post(&call("list_messages")).await;
    assert_eq!(status, 503, "{text}");
    assert_eq!(answer_json(&text)["error"], "connector_access_not_recorded");
    assert!(!r.marks().contains(&true), "the chat got nothing");
    assert_eq!(r.upstream(), 0);
}
