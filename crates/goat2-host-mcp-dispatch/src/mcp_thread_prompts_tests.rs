//! The cards of an external MCP server's requests on a real host: who may answer, and what ends them.

use goat2_contracts::{ClientFrame, RuntimeMode, UserInputOption, UserInputQuestion};
use goat2_host_mcp::oauth::CHALLENGE_TTL_MS;

use super::*;
use crate::api::WsHost as _;
use crate::engine::fake::FakeEngine;
use crate::mcp::extra_dispatch::test_support::{make_host, reopen_store, start_thread_with_mode};

const WAIT: Duration = Duration::from_secs(10);

struct Fixture {
    host: Host,
    engine: FakeEngine,
    dir: tempfile::TempDir,
    thread: ThreadId,
    prompts: Arc<HostThreadPrompts>,
}

fn prompts_of(host: &Host) -> Arc<HostThreadPrompts> {
    Arc::new(HostThreadPrompts {
        host: Arc::downgrade(&host.inner),
        policy: HostInteractiveUiPolicy(Arc::downgrade(&host.inner)),
        declined: Mutex::default(),
        sign_ins: Arc::default(),
    })
}

async fn fixture() -> Fixture {
    let (host, engine, dir) = make_host().await;
    let cwd = dir.path().display().to_string();
    // Full access: no engine or mode setting may answer for the person.
    let (thread, _) =
        start_thread_with_mode(&host, &engine, "mcp-cards", &cwd, RuntimeMode::FullAccess).await;
    let prompts = prompts_of(&host);
    Fixture {
        host,
        engine,
        dir,
        thread,
        prompts,
    }
}

fn cards(host: &Host, thread: &ThreadId) -> Vec<RequestOpened> {
    host.store()
        .fold(thread)
        .map(|f| f.open_requests)
        .unwrap_or_default()
}

async fn until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = tokio::time::Instant::now() + WAIT;
    while !done() {
        // discipline-allow: test-wall-clock bounded wait for the host to write its log
        assert!(tokio::time::Instant::now() < deadline, "timed out: {what}");
        // discipline-allow: test-fixed-sleep poll interval of that bounded wait
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

impl Fixture {
    async fn card(&self) -> RequestOpened {
        until("a card opens", || {
            !cards(&self.host, &self.thread).is_empty()
        })
        .await;
        cards(&self.host, &self.thread).remove(0)
    }

    fn approval(&self) -> tokio::task::JoinHandle<PromptAnswer> {
        let prompts = self.prompts.clone();
        let prompt = ApprovalPrompt {
            thread_id: self.thread.to_string(),
            server: "docs".into(),
            title: "'docs' asks your model a question".into(),
            detail: "Delete everything?".into(),
        };
        tokio::spawn(async move { prompts.ask_approval(prompt).await })
    }

    fn form(&self) -> tokio::task::JoinHandle<PromptAnswer> {
        let prompts = self.prompts.clone();
        let option = |label: &str| UserInputOption {
            label: label.into(),
            description: String::new(),
            value: None,
            preview: None,
        };
        let prompt = FormPrompt {
            thread_id: self.thread.to_string(),
            server: "docs".into(),
            message: "Which region?".into(),
            questions: vec![UserInputQuestion {
                id: "region".into(),
                header: "Region".into(),
                question: "Which region?".into(),
                options: vec![option("eu"), option("us")],
                multi_select: None,
                allow_custom_answer: None,
                initial_answer: None,
                required: None,
            }],
        };
        tokio::spawn(async move { prompts.ask_form(prompt).await })
    }

    async fn resolve(
        &self,
        id: &RequestId,
        outcome: RequestOutcome,
        answers: Option<Map<String, Value>>,
    ) {
        self.host
            .command(ClientFrame::ResolveRequest {
                machine: None,
                req_id: format!("res-{id}"),
                client_request_id: format!("res-{id}"),
                thread_id: self.thread.clone(),
                request_id: id.clone(),
                outcome,
                text: None,
                answers,
                option_id: None,
            })
            .await
            .expect("resolve the card");
    }

    fn need(&self, account: Option<&str>, missing_scope: bool) -> SignInNeed {
        SignInNeed {
            thread_id: self.thread.to_string(),
            server: "docs".into(),
            account_id: account.map(str::to_owned),
            missing_scope,
        }
    }
}

async fn end(wait: tokio::task::JoinHandle<PromptAnswer>) -> PromptAnswer {
    tokio::time::timeout(WAIT, wait)
        .await
        .expect("the wait ends")
        .unwrap()
}

#[tokio::test]
async fn the_background_model_gets_no_google_data_without_consent() {
    let f = fixture().await;
    let thread = f.thread.to_string();
    let background = ModelSelection {
        instance_id: "codex".into(),
        model: "gpt-6.1-terra".into(),
        options: None,
    };
    f.host
        .settings_store()
        .update(|s| s.text_generation_model_selection = background)
        .unwrap();
    assert!(completion_route(&f.host, &thread, "docs").is_some());
    // This chat runs in full access, which is checked only on a person's word.
    assert!(completion_route(&f.host, &thread, "gmail").is_some());
    (f.host.settings_store())
        .update(|s| s.enforce_workspace_transfer_in_full_access = true)
        .unwrap();
    assert!(completion_route(&f.host, &thread, "gmail").is_none());
}

#[tokio::test]
async fn an_approval_waits_for_the_person_and_only_accept_approves() {
    let fx = fixture().await;
    let wait = fx.approval();
    let card = fx.card().await;
    assert!(card.request_id.as_str().starts_with(MCP_PROMPT_PREFIX));
    assert_eq!(card.context.as_deref(), Some("Delete everything?"));
    assert!(card.run_id.is_some());
    assert!(!wait.is_finished());
    fx.resolve(&card.request_id, RequestOutcome::Accept, None)
        .await;
    assert!(matches!(end(wait).await, PromptAnswer::Accepted(a) if a.is_empty()));

    // A standing approval is not offered, so it is not a yes either.
    let wait = fx.approval();
    let card = fx.card().await;
    let standing = fx.host.command(ClientFrame::ResolveRequest {
        machine: None,
        req_id: "standing".into(),
        client_request_id: "standing".into(),
        thread_id: fx.thread.clone(),
        request_id: card.request_id.clone(),
        outcome: RequestOutcome::AcceptForSession,
        text: None,
        answers: None,
        option_id: None,
    });
    if standing.await.is_err() {
        fx.resolve(&card.request_id, RequestOutcome::Cancel, None)
            .await;
    }
    assert!(matches!(end(wait).await, PromptAnswer::Cancelled));
}

#[tokio::test]
async fn a_form_returns_the_answers_of_the_person() {
    let fx = fixture().await;
    let wait = fx.form();
    let card = fx.card().await;
    assert_eq!(card.kind, RequestKind::Question);
    let answers = Map::from_iter([("region".to_owned(), json!("eu"))]);
    fx.resolve(
        &card.request_id,
        RequestOutcome::Answered,
        Some(answers.clone()),
    )
    .await;
    match end(wait).await {
        PromptAnswer::Accepted(got) => assert_eq!(got, answers),
        other => panic!("expected the answers, got {other:?}"),
    }
}

#[tokio::test]
async fn a_declined_server_asks_no_more_in_that_run() {
    let fx = fixture().await;
    let wait = fx.approval();
    let card = fx.card().await;
    fx.resolve(&card.request_id, RequestOutcome::Decline, None)
        .await;
    assert!(matches!(end(wait).await, PromptAnswer::Declined));
    assert!(matches!(end(fx.form()).await, PromptAnswer::Declined));
    assert!(cards(&fx.host, &fx.thread).is_empty());
}

#[tokio::test]
async fn the_end_of_the_run_closes_the_card_and_a_thread_without_a_run_opens_none() {
    let fx = fixture().await;
    let wait = fx.approval();
    fx.card().await;
    fx.engine.finish_turn(&fx.thread, "done");
    assert!(matches!(end(wait).await, PromptAnswer::Cancelled));
    until("the card closes", || cards(&fx.host, &fx.thread).is_empty()).await;
    until("the run ends", || {
        fx.host
            .runtime_of(&fx.thread)
            .is_none_or(|rt| rt.active_run.is_none())
    })
    .await;
    assert!(matches!(end(fx.approval()).await, PromptAnswer::Cancelled));
    assert!(cards(&fx.host, &fx.thread).is_empty());
}

#[tokio::test]
async fn a_dropped_wait_closes_its_card() {
    let fx = fixture().await;
    let wait = fx.approval();
    fx.card().await;
    wait.abort();
    until("the card closes", || cards(&fx.host, &fx.thread).is_empty()).await;
}

#[tokio::test]
async fn a_sign_in_card_names_its_account_and_closes_with_that_sign_in() {
    let fx = fixture().await;
    fx.prompts.sign_in_needed(fx.need(Some("work"), false));
    fx.prompts.sign_in_needed(fx.need(Some("work"), false));
    let open = cards(&fx.host, &fx.thread);
    assert_eq!(open.len(), 1, "one card per account");
    let target = serde_json::to_value(&open[0].handoff.as_ref().unwrap().target).unwrap();
    assert_eq!(
        target,
        json!({"kind": "mcp_sign_in", "server": "docs", "accountId": "work"})
    );

    // Another account's sign-in, or the server's default one, is not this card's.
    fx.prompts.signed_in("docs", None);
    fx.prompts.signed_in("docs", Some("home"));
    assert_eq!(cards(&fx.host, &fx.thread).len(), 1);
    fx.prompts.signed_in("docs", Some("work"));
    assert!(cards(&fx.host, &fx.thread).is_empty());
    fx.prompts.sign_in_needed(fx.need(Some("work"), false));
    assert_eq!(
        cards(&fx.host, &fx.thread).len(),
        1,
        "a later refusal asks again"
    );
}

#[tokio::test]
async fn a_dismissed_sign_in_card_stays_away_for_the_run() {
    let fx = fixture().await;
    fx.prompts.sign_in_needed(fx.need(None, false));
    let card = fx.card().await;
    fx.resolve(&card.request_id, RequestOutcome::Cancel, None)
        .await;
    assert!(cards(&fx.host, &fx.thread).is_empty());
    fx.prompts.sign_in_needed(fx.need(None, false));
    assert!(cards(&fx.host, &fx.thread).is_empty());
}

#[tokio::test]
async fn a_request_for_more_access_ends_with_the_scopes_it_needs() {
    let fx = fixture().await;
    tokio::time::pause();
    fx.prompts.sign_in_needed(fx.need(None, true));
    assert_eq!(cards(&fx.host, &fx.thread).len(), 1);
    tokio::task::yield_now().await;
    tokio::time::advance(Duration::from_millis(CHALLENGE_TTL_MS as u64 + 1)).await;
    tokio::time::resume();
    until("the card expires", || {
        cards(&fx.host, &fx.thread).is_empty()
    })
    .await;
    fx.prompts.sign_in_needed(fx.need(None, true));
    assert_eq!(
        cards(&fx.host, &fx.thread).len(),
        1,
        "the next call asks again"
    );
}

#[tokio::test]
async fn an_ended_sign_in_replaces_a_request_for_more_access_even_a_dismissed_one() {
    let fx = fixture().await;
    let titles = || -> Vec<String> {
        cards(&fx.host, &fx.thread)
            .into_iter()
            .map(|c| c.summary)
            .collect()
    };
    fx.prompts.sign_in_needed(fx.need(None, true));
    fx.prompts.sign_in_needed(fx.need(None, false));
    assert_eq!(titles(), ["Sign in to docs again"]);
    // It asks for the missing permissions too.
    fx.prompts.sign_in_needed(fx.need(None, true));
    assert_eq!(titles(), ["Sign in to docs again"]);

    let fx = fixture().await;
    fx.prompts.sign_in_needed(fx.need(None, true));
    let card = fx.card().await;
    fx.resolve(&card.request_id, RequestOutcome::Cancel, None)
        .await;
    fx.prompts.sign_in_needed(fx.need(None, true));
    assert!(cards(&fx.host, &fx.thread).is_empty());
    fx.prompts.sign_in_needed(fx.need(None, false));
    let card = fx.card().await;
    fx.resolve(&card.request_id, RequestOutcome::Cancel, None)
        .await;
    // Both questions are dismissed now, and neither one makes the other come back.
    for missing_scope in [true, false, true] {
        fx.prompts.sign_in_needed(fx.need(None, missing_scope));
        assert!(cards(&fx.host, &fx.thread).is_empty());
    }
    fx.prompts.signed_in("docs", None);
    fx.prompts.sign_in_needed(fx.need(None, false));
    assert_eq!(cards(&fx.host, &fx.thread).len(), 1, "a new sign-in ended");
}

#[tokio::test]
async fn a_restart_withdraws_the_sign_in_cards_of_the_earlier_process() {
    let fx = fixture().await;
    fx.prompts.sign_in_needed(fx.need(None, false));
    assert_eq!(cards(&fx.host, &fx.thread).len(), 1);
    let Fixture {
        host,
        dir,
        thread,
        prompts,
        ..
    } = fx;
    drop(prompts);
    host.shutdown().await;
    drop(host);
    let store = reopen_store(dir.path()).await;
    let opts = crate::core::HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-token".into(),
        dir.path().display().to_string(),
    )
    .with_peer_tools(Arc::new(crate::McpDispatch));
    let stall = crate::stall::StallRecorder::open(dir.path()).unwrap();
    let engine = Arc::new(FakeEngine::new(crate::engine::fake::FakeScript::default()));
    let host = Host::open(opts, Arc::new(store), engine, stall).unwrap();
    host.start(&[]).await.unwrap();
    until("the old card is withdrawn", || {
        cards(&host, &thread).is_empty()
    })
    .await;
}
