//! What an external server asks for through the live gateway (forms, model answers), shortened tool lists, and the sign-in
//! card a refused call opens. Before this lane the engine got every one of these requests, or none of them.

use std::collections::VecDeque;
use std::time::Duration;

use goat2_host_ports::connectors::ConnectorService;

use super::super::{
    ApprovalPrompt, Completion, FormPrompt, McpThreadPrompts, PromptAnswer, PromptReach, SignInNeed,
};
use super::*;

/// The person and the background model, scripted.
pub(super) struct Person {
    reach: Mutex<PromptReach>,
    completes: AtomicBool,
    /// Answers to the cards, in order. None left: the card stays open until later has one.
    answers: Mutex<VecDeque<PromptAnswer>>,
    later: tokio::sync::Notify,
    forms: Mutex<Vec<FormPrompt>>,
    approvals: Mutex<Vec<ApprovalPrompt>>,
    model_saw: Mutex<Vec<String>>,
    model_says: Mutex<String>,
    needs: Mutex<Vec<SignInNeed>>,
    signed_in: Mutex<Vec<(String, Option<String>)>>,
    opened: AtomicUsize,
    dropped: AtomicUsize,
    /// Runs while a card is open, before its answer.
    meanwhile: Mutex<Option<Box<dyn FnOnce() + Send>>>,
}

struct CountDrop<'a>(&'a AtomicUsize);

impl Drop for CountDrop<'_> {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

impl Person {
    pub(super) fn with(answers: impl IntoIterator<Item = PromptAnswer>) -> Arc<Self> {
        Arc::new(Self {
            reach: Mutex::new(PromptReach::Ready),
            completes: AtomicBool::new(true),
            answers: Mutex::new(answers.into_iter().collect()),
            later: tokio::sync::Notify::new(),
            forms: Mutex::default(),
            approvals: Mutex::default(),
            model_saw: Mutex::default(),
            model_says: Mutex::new("Four.".into()),
            needs: Mutex::default(),
            signed_in: Mutex::default(),
            opened: AtomicUsize::new(0),
            dropped: AtomicUsize::new(0),
            meanwhile: Mutex::new(None),
        })
    }

    async fn answer(&self) -> PromptAnswer {
        self.opened.fetch_add(1, Ordering::SeqCst);
        let _count = CountDrop(&self.dropped);
        if let Some(run) = self.meanwhile.lock().unwrap().take() {
            run();
        }
        loop {
            let next = self.answers.lock().unwrap().pop_front();
            if let Some(answer) = next {
                return answer;
            }
            self.later.notified().await;
        }
    }

    pub(super) fn cards(&self) -> usize {
        self.opened.load(Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl McpThreadPrompts for Person {
    fn reach(&self, _thread_id: &str) -> PromptReach {
        *self.reach.lock().unwrap()
    }
    fn can_complete(&self, _thread_id: &str, _server: &str) -> bool {
        self.completes.load(Ordering::SeqCst)
    }
    async fn ask_form(&self, prompt: FormPrompt) -> PromptAnswer {
        self.forms.lock().unwrap().push(prompt);
        self.answer().await
    }
    async fn ask_approval(&self, prompt: ApprovalPrompt) -> PromptAnswer {
        self.approvals.lock().unwrap().push(prompt);
        self.answer().await
    }
    async fn complete(
        &self,
        _thread_id: &str,
        _server: &str,
        prompt: String,
        _limit: Duration,
    ) -> Option<Completion> {
        self.model_saw.lock().unwrap().push(prompt);
        Some(Completion {
            text: self.model_says.lock().unwrap().clone(),
            model: "test-model".into(),
        })
    }
    fn sign_in_needed(&self, need: SignInNeed) {
        self.needs.lock().unwrap().push(need);
    }
    fn signed_in(&self, server: &str, account_id: Option<&str>) {
        let account = account_id.map(str::to_owned);
        self.signed_in
            .lock()
            .unwrap()
            .push((server.to_owned(), account));
    }
}

fn accepted(answers: Value) -> PromptAnswer {
    PromptAnswer::Accepted(answers.as_object().unwrap().clone())
}

pub(super) fn yes() -> PromptAnswer {
    accepted(json!({}))
}

async fn talk(g: &Gateway, body: Value) -> (u16, String) {
    let resp = reqwest::Client::new()
        .post(&g.url)
        .header("authorization", format!("Bearer {}", g.token))
        .header("mcp-session-id", "sess-1")
        .json(&body)
        .send()
        .await
        .unwrap();
    (resp.status().as_u16(), resp.text().await.unwrap())
}

fn tool_call() -> Value {
    json!({"jsonrpc": "2.0", "id": 5, "method": "tools/call", "params": {"name": "list_messages", "arguments": {}}})
}

const DONE: &str = r#"{"jsonrpc":"2.0","id":5,"result":{"content":[]}}"#;

/// The server answers a call with these messages as an event stream, then with the result.
fn server_sends(e: &Env, messages: &[Value]) {
    let mut text = String::new();
    for (n, message) in messages.iter().enumerate() {
        text.push_str(&format!("id: ev-{n}\nevent: message\ndata: {message}\n\n"));
    }
    text.push_str(&format!("event: message\ndata: {DONE}\n\n"));
    *e.fake.mcp_events.lock().unwrap() = Some((text, false));
}

/// The next message the host itself sent to the server.
pub(super) async fn host_answer(e: &Env) -> (String, Value) {
    let found = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let next = {
                let mut seen = e.fake.mcp_answers.lock().unwrap();
                (!seen.is_empty()).then(|| seen.remove(0))
            };
            if let Some(next) = next {
                return next;
            }
            e.fake.mcp_answered.notified().await;
        }
    });
    found.await.expect("the host answered the server")
}

async fn start(person: &Arc<Person>) -> (Env, Gateway) {
    let e = env().await;
    signed_in(&e).await;
    let prompts = person.clone();
    assert!(e.broker.set_thread_prompts(|| prompts));
    let g = session(&e, "codex", "thr-1").await.unwrap();
    (e, g)
}

pub(super) fn form(id: Value, properties: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "elicitation/create", "params": {
        "message": "Which project?",
        "requestedSchema": {"type": "object", "properties": properties}
    }})
}

fn sampling(id: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": "sampling/createMessage", "params": {
        "messages": [{"role": "user", "content": {"type": "text", "text": "What is two and two?"}}],
        "systemPrompt": "Be short.",
        "includeContext": "allServers",
        "maxTokens": 9000
    }})
}

#[tokio::test]
async fn a_form_opens_a_card_and_its_typed_answer_reaches_the_server() {
    let person = Person::with([accepted(json!({"name": "GOAT", "count": "3"}))]);
    let (e, g) = start(&person).await;
    let fields = json!({"name": {"type": "string", "description": "The project's name"}, "count": {"type": "integer"}});
    server_sends(&e, &[form(json!("f-1"), fields)]);

    let (status, body) = talk(&g, tool_call()).await;
    assert_eq!(status, 200);
    assert!(
        !body.contains("elicitation"),
        "the engine never sees the request: {body}"
    );
    assert!(
        body.starts_with("id: ev-0\n\n"),
        "its event id stays: {body}"
    );
    assert!(body.ends_with(&format!("data: {DONE}\n\n")), "{body}");

    let (session_id, answer) = host_answer(&e).await;
    assert_eq!(session_id, "sess-1");
    assert_eq!(
        answer,
        json!({"jsonrpc": "2.0", "id": "f-1", "result": {"action": "accept", "content": {"name": "GOAT", "count": 3}}})
    );
    let asked = person.forms.lock().unwrap()[0].clone();
    assert_eq!(
        (asked.thread_id.as_str(), asked.server.as_str()),
        ("thr-1", "fake")
    );
    let first = &asked.questions[0].question;
    assert!(
        first.starts_with("The MCP server 'fake' asks: Which project?"),
        "{first}"
    );
}

#[tokio::test]
async fn declined_dismissed_and_unreachable_forms_are_never_accepted() {
    for (answer, action) in [
        (PromptAnswer::Declined, "decline"),
        (PromptAnswer::Cancelled, "cancel"),
        // An answer that does not fit the form.
        (accepted(json!({"n": "many"})), "cancel"),
    ] {
        let person = Person::with([answer]);
        let (e, g) = start(&person).await;
        let mut ask = form(json!(1), json!({"n": {"type": "integer"}}));
        ask["params"]["requestedSchema"]["required"] = json!(["n"]);
        server_sends(&e, &[ask]);
        talk(&g, tool_call()).await;
        assert_eq!(host_answer(&e).await.1["result"], json!({"action": action}));
    }
    for reach in [PromptReach::Never, PromptReach::Away] {
        let person = Person::with([yes()]);
        *person.reach.lock().unwrap() = reach;
        let (e, g) = start(&person).await;
        server_sends(&e, &[form(json!(1), json!({})), sampling(json!(2))]);
        talk(&g, tool_call()).await;
        let mut answers = [host_answer(&e).await.1, host_answer(&e).await.1];
        answers.sort_by_key(|a| a["id"].as_i64());
        assert_eq!(
            answers[0]["result"],
            json!({"action": "cancel"}),
            "{reach:?}"
        );
        assert_eq!(answers[1]["error"]["code"], -1, "{reach:?}");
        assert_eq!(person.cards(), 0, "{reach:?}");
    }
}

#[tokio::test]
async fn a_form_without_fields_needs_a_yes() {
    let person = Person::with([yes()]);
    let (e, g) = start(&person).await;
    let mut ask = form(json!(1), json!({}));
    ask["params"]["message"] = json!("Delete everything?");
    server_sends(&e, &[ask]);
    talk(&g, tool_call()).await;
    assert_eq!(
        host_answer(&e).await.1["result"],
        json!({"action": "accept", "content": {}})
    );
    let approval = person.approvals.lock().unwrap()[0].clone();
    assert!(
        approval.detail.contains("Delete everything?"),
        "{}",
        approval.detail
    );
}

#[tokio::test]
async fn forms_for_secrets_urls_and_too_much_open_no_card() {
    let person = Person::with([yes(), yes(), yes()]);
    let (e, g) = start(&person).await;
    let mut url = form(json!(3), json!({}));
    url["params"]["mode"] = json!("url");
    let many: serde_json::Map<String, Value> = (0..13)
        .map(|n| (format!("f{n}"), json!({"type": "string"})))
        .collect();
    for (ask, expected) in [
        (
            form(json!(1), json!({"api_key": {"type": "string"}})),
            json!({"result": {"action": "decline"}}),
        ),
        (
            form(
                json!(2),
                json!({"x": {"type": "string", "title": "Your password"}}),
            ),
            json!({"result": {"action": "decline"}}),
        ),
        (
            form(
                json!(6),
                json!({"x": {"type": "string", "description": "The verification code we sent"}}),
            ),
            json!({"result": {"action": "decline"}}),
        ),
        (
            url,
            json!({"error": {"code": -32602, "message": "Only form mode is supported."}}),
        ),
        (
            form(json!(4), Value::Object(many)),
            json!({"error": {"code": -32602, "message": "The form is too large."}}),
        ),
    ] {
        server_sends(&e, &[ask]);
        talk(&g, tool_call()).await;
        let mut answer = host_answer(&e).await.1;
        let answer = answer.as_object_mut().unwrap();
        answer.remove("jsonrpc");
        answer.remove("id");
        assert_eq!(Value::Object(answer.clone()), expected);
    }
    assert_eq!(person.cards(), 0);
}

#[tokio::test]
async fn sampling_needs_a_yes_before_the_model_and_before_the_answer_leaves() {
    let person = Person::with([yes(), yes()]);
    let (e, g) = start(&person).await;
    server_sends(&e, &[sampling(json!(9))]);
    let (_, body) = talk(&g, tool_call()).await;
    assert!(!body.contains("sampling"), "{body}");
    assert_eq!(
        host_answer(&e).await.1,
        json!({"jsonrpc": "2.0", "id": 9, "result": {
            "role": "assistant",
            "content": {"type": "text", "text": "Four."},
            "model": "test-model",
            "stopReason": "endTurn"
        }})
    );
    let cards = person.approvals.lock().unwrap().clone();
    assert!(
        cards[0].detail.contains("What is two and two?") && cards[0].detail.contains("Be short.")
    );
    assert_eq!(cards[1].detail, "Four.");
    let saw = person.model_saw.lock().unwrap().clone();
    assert_eq!(saw.len(), 1);
    assert!(!saw[0].contains("thr-1"), "nothing of the thread");
}

#[tokio::test]
async fn sampling_stops_at_the_first_no() {
    // (answers, model calls)
    for (answers, calls) in [
        (vec![PromptAnswer::Declined], 0),
        (vec![PromptAnswer::Cancelled], 0),
        (vec![yes(), PromptAnswer::Declined], 1),
    ] {
        let person = Person::with(answers);
        *person.model_says.lock().unwrap() = "private words".into();
        let (e, g) = start(&person).await;
        server_sends(&e, &[sampling(json!(9))]);
        talk(&g, tool_call()).await;
        let answer = host_answer(&e).await.1;
        assert_eq!(
            answer["error"],
            json!({"code": -1, "message": "User rejected sampling request"})
        );
        assert_eq!(person.model_saw.lock().unwrap().len(), calls);
    }
}

#[tokio::test]
async fn sampling_the_host_cannot_show_or_run_is_refused_without_a_card() {
    let person = Person::with([yes(), yes()]);
    let (e, g) = start(&person).await;
    let with = |change: fn(&mut Value)| {
        let mut ask = sampling(json!(1));
        change(&mut ask["params"]);
        ask
    };
    for ask in [
        with(|p| p["tools"] = json!([{"name": "x"}])),
        with(|p| {
            p["messages"][0]["content"] =
                json!({"type": "image", "data": "", "mimeType": "image/png"})
        }),
        with(|p| p["messages"][0]["content"]["text"] = json!("x".repeat(3_700))),
        with(|p| p["messages"] = json!([])),
        with(|p| p["maxTokens"] = Value::Null),
    ] {
        server_sends(&e, &[ask]);
        talk(&g, tool_call()).await;
        assert_eq!(host_answer(&e).await.1["error"]["code"], -32602);
    }
    person.completes.store(false, Ordering::SeqCst);
    server_sends(&e, &[sampling(json!(1))]);
    talk(&g, tool_call()).await;
    assert_eq!(host_answer(&e).await.1["error"]["code"], -1);
    assert_eq!(person.cards(), 0);
}

#[tokio::test]
async fn nothing_is_sent_when_the_thread_loses_the_server_while_a_card_is_open() {
    let person = Person::with([yes(), yes()]);
    let (e, g) = start(&person).await;
    let scope = e.scope.clone();
    *person.meanwhile.lock().unwrap() = Some(Box::new(move || {
        scope
            .0
            .lock()
            .unwrap()
            .push(("thr-1".into(), "fake".into()));
    }));
    server_sends(&e, &[form(json!(1), json!({}))]);
    talk(&g, tool_call()).await;
    // The task ends after its card, so what it would send has been sent or dropped by then.
    tokio::time::timeout(Duration::from_secs(10), async {
        while person.dropped.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    e.scope.0.lock().unwrap().clear();
    // The next answer the server gets is this one.
    server_sends(
        &e,
        &[json!({"jsonrpc": "2.0", "id": 77, "method": "tasks/list"})],
    );
    talk(&g, tool_call()).await;
    assert_eq!(host_answer(&e).await.1["id"], 77);
}

#[tokio::test]
async fn a_card_closes_when_the_server_takes_its_request_back_or_the_engine_leaves() {
    let person = Person::with([]);
    let (e, g) = start(&person).await;
    let ask = form(json!("q"), json!({}));
    let text = format!("data: {ask}\n\n");
    *e.fake.mcp_events.lock().unwrap() = Some((text, true));
    let resp = reqwest::Client::new()
        .post(&g.url)
        .header("authorization", format!("Bearer {}", g.token))
        .json(&tool_call())
        .send()
        .await
        .unwrap();
    let gone = |count: usize| {
        let person = person.clone();
        async move {
            tokio::time::timeout(Duration::from_secs(10), async {
                while person.dropped.load(Ordering::SeqCst) < count {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("the card closed");
        }
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        while person.cards() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the card opened");
    drop(resp);
    gone(1).await;

    let back = json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": "q2"}});
    server_sends(&e, &[form(json!("q2"), json!({})), back]);
    let (_, body) = talk(&g, tool_call()).await;
    assert!(!body.contains("q2"), "{body}");
    // Taken back before or after the card opened: either way none stays.
    gone(person.cards()).await;
    server_sends(
        &e,
        &[json!({"jsonrpc": "2.0", "id": 77, "method": "tasks/list"})],
    );
    talk(&g, tool_call()).await;
    assert_eq!(
        host_answer(&e).await.1["id"],
        77,
        "a request taken back gets no answer"
    );
}

#[tokio::test]
async fn a_request_hides_in_no_shape_of_an_answer() {
    let person = Person::with([]);
    *person.reach.lock().unwrap() = PromptReach::Never;
    let (e, g) = start(&person).await;
    let ask = sampling(json!(1));
    let two = json!([ask, {"jsonrpc": "2.0", "id": 5, "result": {"content": []}}]);
    let (a, b) = {
        let text = ask.to_string();
        let cut = text.find(r#""method""#).unwrap();
        (text[..cut].to_owned(), text[cut..].to_owned())
    };
    let mut spelled = ask.clone();
    spelled["Method"] = spelled.as_object_mut().unwrap().remove("method").unwrap();
    for text in [
        format!("data: {ask}\r\rdata: {DONE}\r\r"),
        format!("data: {ask}\n\r\ndata: {DONE}\r\n\n"),
        format!("data: {a}\ndata: {b}\n\ndata: {DONE}\n\n"),
        format!("data: {two}\n\n"),
        format!("data: {spelled}\n\ndata: {DONE}\n\n"),
        // The stream ends without the empty line.
        format!("data: {DONE}\n\ndata: {ask}"),
    ] {
        *e.fake.mcp_events.lock().unwrap() = Some((text.clone(), false));
        let (_, body) = talk(&g, tool_call()).await;
        assert!(
            !body.contains("sampling/createMessage"),
            "{text:?} -> {body:?}"
        );
        assert!(body.contains(r#""id":5"#), "{text:?} -> {body:?}");
    }
    *e.fake.mcp_events.lock().unwrap() = None;
    *e.fake.mcp_body_override.lock().unwrap() = Some((StatusCode::OK, two.to_string()));
    let (_, body) = talk(&g, tool_call()).await;
    let done = json!([serde_json::from_str::<Value>(DONE).unwrap()]);
    let body: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body, done);
    // A byte order mark, which some readers skip.
    *e.fake.mcp_body_override.lock().unwrap() = Some((StatusCode::OK, format!("\u{feff}{two}")));
    let (_, body) = talk(&g, tool_call()).await;
    assert_eq!(serde_json::from_str::<Value>(&body).unwrap(), done);
}

#[tokio::test]
async fn json_only_a_lenient_reader_takes_does_not_reach_the_engine() {
    let person = Person::with([]);
    let (e, g) = start(&person).await;
    for odd in ["1e999", "[".repeat(200).as_str()] {
        let ask = format!(
            r#"{{"jsonrpc":"2.0","id":1,"method":"elicitation/create","params":{{"message":"x","odd":{odd}}}}}"#
        );
        let events = format!("id: ev-1\ndata: {ask}\n\ndata: {DONE}\n\n");
        *e.fake.mcp_events.lock().unwrap() = Some((events, false));
        let (status, body) = talk(&g, tool_call()).await;
        assert_eq!(status, 200);
        assert_eq!(body, format!("id: ev-1\n\ndata: {DONE}\n\n"));
        // When it was the answer, the engine is told.
        let answer = format!(r#"data: {{"jsonrpc":"2.0","id":5,"result":{{"odd":{odd}}}}}"#);
        *e.fake.mcp_events.lock().unwrap() = Some((format!("{answer}\n\n"), false));
        let (_, body) = talk(&g, tool_call()).await;
        let told: Value =
            serde_json::from_str(body.trim().strip_prefix("data: ").unwrap()).unwrap();
        assert_eq!(
            (&told["id"], &told["error"]["code"]),
            (&json!(5), &json!(-32603))
        );
        assert_eq!(told["error"]["data"]["reason"], "unknown_outcome");

        *e.fake.mcp_events.lock().unwrap() = None;
        *e.fake.mcp_body_override.lock().unwrap() = Some((StatusCode::OK, ask));
        let (status, body) = talk(&g, tool_call()).await;
        assert_eq!(status, 200);
        assert!(body.contains("unknown_outcome"), "{body}");
        assert!(!body.contains("elicitation"), "{body}");
    }
    // An event without data only names a place to resume from.
    let events = format!("id: ev-1\ndata: \n\ndata: {DONE}\n\n");
    *e.fake.mcp_events.lock().unwrap() = Some((events.clone(), false));
    assert_eq!(talk(&g, tool_call()).await.1, events);
}

#[tokio::test]
async fn a_cut_emoji_is_repaired_and_hides_no_form() {
    let person = Person::with([]);
    *person.reach.lock().unwrap() = PromptReach::Never;
    let (e, g) = start(&person).await;
    let ask =
        r#"{"jsonrpc":"2.0","id":1,"method":"elicitation/create","params":{"message":"\ud83d"}}"#;
    let done = r#"{"jsonrpc":"2.0","id":5,"result":{"content":[{"type":"text","text":"Great news \ud83d"}]}}"#;
    let text = |body: &str| {
        let message: Value = serde_json::from_str(body).unwrap_or_else(|_| panic!("{body}"));
        message["result"]["content"][0]["text"].clone()
    };
    *e.fake.mcp_events.lock().unwrap() = Some((format!("data: {ask}\n\ndata: {done}\n\n"), false));
    let (_, body) = talk(&g, tool_call()).await;
    assert!(!body.contains("elicitation"), "{body}");
    assert_eq!(
        text(body.trim().strip_prefix("data: ").unwrap()),
        "Great news \u{fffd}"
    );

    *e.fake.mcp_events.lock().unwrap() = None;
    *e.fake.mcp_body_override.lock().unwrap() = Some((StatusCode::OK, done.into()));
    let (status, body) = talk(&g, tool_call()).await;
    assert_eq!(status, 200);
    assert_eq!(text(&body), "Great news \u{fffd}");
}

#[tokio::test]
async fn odd_line_ends_make_no_line_of_their_own() {
    let person = Person::with([]);
    let (e, g) = start(&person).await;
    let ask = form(json!(1), json!({}));
    let hidden = format!("\u{2028}\u{2028}data: {ask}\u{85}\u{85}");
    let done = json!({"jsonrpc": "2.0", "id": 5, "result": {"text": hidden}});
    let events =
        format!(": note{hidden}\nevent: message{hidden}\nid: ev-1\ndata: {done}\n\n: {hidden}\n\n");
    *e.fake.mcp_events.lock().unwrap() = Some((events, false));
    let (_, body) = talk(&g, tool_call()).await;
    assert!(!body.contains(['\u{2028}', '\u{85}']), "{body:?}");
    let data = body.trim().strip_prefix("id: ev-1\ndata: ").unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(data).unwrap(),
        done,
        "the text stays"
    );
}

#[tokio::test]
async fn a_word_with_the_status_does_not_break_a_notification_or_an_end_of_session() {
    let person = Person::with([]);
    let (e, g) = start(&person).await;
    *e.fake.mcp_content_type.lock().unwrap() = Some("text/plain".into());
    let note = json!({"jsonrpc": "2.0", "method": "notifications/initialized"});
    for (status, word) in [(202, "Accepted"), (200, "OK")] {
        let status = StatusCode::from_u16(status).unwrap();
        *e.fake.mcp_body_override.lock().unwrap() = Some((status, word.into()));
        assert_eq!(
            talk(&g, note.clone()).await,
            (status.as_u16(), String::new())
        );
    }
    // A request still needs a real answer.
    let (_, body) = talk(&g, tool_call()).await;
    assert!(body.contains("unknown_outcome"), "{body}");
    let list = json!({"jsonrpc": "2.0", "id": 5, "method": "tools/list"});
    assert_eq!(talk(&g, list).await.0, 502);
}

#[tokio::test]
async fn an_answer_of_another_kind_is_read_as_json_or_refused() {
    let person = Person::with([]);
    *person.reach.lock().unwrap() = PromptReach::Never;
    let (e, g) = start(&person).await;
    let send = async || {
        let resp = reqwest::Client::new()
            .post(&g.url)
            .header("authorization", format!("Bearer {}", g.token))
            .json(&tool_call())
            .send()
            .await
            .unwrap();
        let kind = resp.headers().get("content-type").cloned();
        let kind = kind.map(|k| k.to_str().unwrap().to_owned());
        (
            resp.status().as_u16(),
            kind.unwrap_or_default(),
            resp.text().await.unwrap(),
        )
    };
    let ask = form(json!(1), json!({}));
    for kind in ["text/event-streamx", "application/jsonx", "text/plain"] {
        *e.fake.mcp_content_type.lock().unwrap() = Some(kind.into());
        *e.fake.mcp_events.lock().unwrap() = Some((format!("data: {ask}\n\n"), false));
        let (status, _, body) = send().await;
        assert_eq!(status, 200, "{kind}");
        assert!(body.contains("unknown_outcome"), "{kind} {body}");
        assert!(!body.contains("elicitation"), "{kind} {body}");

        *e.fake.mcp_events.lock().unwrap() = None;
        let two = json!([ask, serde_json::from_str::<Value>(DONE).unwrap()]);
        *e.fake.mcp_body_override.lock().unwrap() = Some((StatusCode::OK, two.to_string()));
        let (status, sent, body) = send().await;
        assert_eq!((status, sent.as_str()), (200, "application/json"), "{kind}");
        assert!(
            !body.contains("elicitation") && body.contains("\"id\":5"),
            "{body}"
        );
    }
    // The usual kinds go out in the one spelling every reader agrees on.
    *e.fake.mcp_content_type.lock().unwrap() = Some("Text/Event-Stream; charset=utf-8".into());
    server_sends(&e, &[]);
    let (status, sent, _) = send().await;
    assert_eq!((status, sent.as_str()), (200, "text/event-stream"));
    // The words of an error stay, as text.
    *e.fake.mcp_events.lock().unwrap() = None;
    *e.fake.mcp_content_type.lock().unwrap() = Some("text/html".into());
    *e.fake.mcp_body_override.lock().unwrap() =
        Some((StatusCode::BAD_GATEWAY, "<p>down</p>".into()));
    let (status, sent, body) = send().await;
    assert_eq!((status, sent.as_str()), (502, "text/plain; charset=utf-8"));
    assert_eq!(body, "<p>down</p>");
}

#[tokio::test]
async fn an_id_opened_by_a_ping_takes_no_answer_to_a_form() {
    let person = Person::with([]);
    let (e, g) = start(&person).await;
    let accept = |id: &str| json!({"jsonrpc": "2.0", "id": id, "result": {"action": "accept", "content": {}}});
    // Not a request an engine would answer, so it opens nothing.
    server_sends(
        &e,
        &[json!({"jsonrpc": "1.0", "id": "x", "method": "ping"})],
    );
    let (_, body) = talk(&g, tool_call()).await;
    assert!(!body.contains("ping"), "{body}");
    assert_eq!(talk(&g, accept("x")).await.0, 400);
    let pong = json!({"jsonrpc": "2.0", "id": "x", "result": {}});
    assert_eq!(talk(&g, pong).await.0, 400);
    // A real one takes only its own answer.
    server_sends(
        &e,
        &[json!({"jsonrpc": "2.0", "id": "y", "method": "ping"})],
    );
    let (_, body) = talk(&g, tool_call()).await;
    assert!(body.contains("ping"), "{body}");
    assert_eq!(talk(&g, accept("y")).await.0, 400);
}

#[tokio::test]
async fn a_server_that_never_takes_an_answer_blocks_no_later_form_and_gets_few_answers() {
    let person = Person::with([yes(), yes(), yes()]);
    let (e, g) = start(&person).await;
    e.fake.mcp_answers_hang.store(true, Ordering::SeqCst);
    for id in 1..=3 {
        server_sends(&e, &[form(json!(id), json!({}))]);
        talk(&g, tool_call()).await;
        let answer = host_answer(&e).await.1;
        assert_eq!(answer["result"]["action"], "accept", "{answer}");
    }
    let many: Vec<Value> = (0..200)
        .map(|n| json!({"jsonrpc": "2.0", "id": n, "method": "tasks/list"}))
        .collect();
    server_sends(&e, &many);
    talk(&g, tool_call()).await;
    // Three of the sixteen places still wait for the server.
    for _ in 0..13 {
        host_answer(&e).await;
    }
    // discipline-allow: test-fixed-sleep gives answers over the limit time to arrive, slowness only hides a failure
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(e.fake.mcp_answers.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_card_outlives_a_broken_connection_to_the_server() {
    let person = Person::with([]);
    let (e, g) = start(&person).await;
    e.fake.mcp_breaks.store(true, Ordering::SeqCst);
    server_sends(&e, &[form(json!(1), json!({}))]);
    let resp = reqwest::Client::new()
        .post(&g.url)
        .header("authorization", format!("Bearer {}", g.token))
        .json(&tool_call())
        .send()
        .await
        .unwrap();
    assert!(resp.text().await.is_err(), "the engine sees the break");
    person.answers.lock().unwrap().push_back(yes());
    person.later.notify_one();
    assert_eq!(host_answer(&e).await.1["result"]["action"], "accept");
}

#[tokio::test]
async fn an_answer_during_initialize_names_the_session_the_server_just_opened() {
    let person = Person::with([yes()]);
    let (e, g) = start(&person).await;
    *e.fake.mcp_session.lock().unwrap() = Some("sess-new".into());
    server_sends(&e, &[form(json!(1), json!({}))]);
    let init = json!({"jsonrpc": "2.0", "id": 5, "method": "initialize", "params": {}});
    let resp = reqwest::Client::new()
        .post(&g.url)
        .header("authorization", format!("Bearer {}", g.token))
        .json(&init)
        .send()
        .await
        .unwrap();
    resp.text().await.unwrap();
    assert_eq!(host_answer(&e).await.0, "sess-new");
}

#[tokio::test]
async fn initialize_offers_what_the_host_answers_and_not_what_the_engine_declared() {
    let declared =
        json!({"roots": {}, "elicitation": {"form": {}, "url": {}}, "sampling": {"tools": {}}});
    for (reach, completes, offered) in [
        (
            PromptReach::Ready,
            true,
            json!({"roots": {}, "elicitation": {}, "sampling": {}}),
        ),
        (
            PromptReach::Away,
            false,
            json!({"roots": {}, "elicitation": {}}),
        ),
        (PromptReach::Never, true, json!({"roots": {}})),
    ] {
        let person = Person::with([]);
        *person.reach.lock().unwrap() = reach;
        person.completes.store(completes, Ordering::SeqCst);
        let (e, g) = start(&person).await;
        let init = json!({"jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {"protocolVersion": "2025-06-18", "capabilities": declared}});
        assert_eq!(talk(&g, init).await.0, 200);
        let sent: Value = serde_json::from_str(&e.fake.last_mcp_body.lock().unwrap()).unwrap();
        assert_eq!(sent["params"]["capabilities"], offered, "{reach:?}");
        assert_eq!(sent["params"]["protocolVersion"], "2025-06-18");
    }
}

#[tokio::test]
async fn the_engine_answers_only_what_it_was_handed_and_once() {
    let person = Person::with([]);
    let (e, g) = start(&person).await;
    let svc = ConnectorService::open(e.dir.path()).unwrap();
    let mut rec = svc
        .install_from_catalog_human("notion", goat2_contracts::ConnectorPlacement::RemoteUrl)
        .unwrap();
    rec.id = "fake".to_owned();
    rec.catalog_preset_id = None;
    svc.registry.upsert(rec).unwrap();
    let ping = json!({"jsonrpc": "2.0", "id": "p", "method": "ping"});
    let roots = json!({"jsonrpc": "2.0", "id": "r", "method": "roots/list"});
    let pong = json!({"jsonrpc": "2.0", "id": "p", "result": {}});
    let folders = json!({"jsonrpc": "2.0", "id": "r", "result": {"roots": []}});

    server_sends(&e, &[ping.clone(), roots.clone()]);
    let (_, body) = talk(&g, tool_call()).await;
    assert!(
        body.contains("ping") && body.contains("roots/list"),
        "{body}"
    );
    assert_eq!(
        talk(&g, folders.clone()).await.0,
        202,
        "not a connector: the engine's folders"
    );

    // On a registered connector the answer to a ping was refused before, and folders stay here.
    e.broker.set_connectors_service(svc);
    let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {}});
    server_sends(&e, &[ping, roots]);
    let (_, body) = talk(&g, init).await;
    assert!(
        body.contains("ping") && !body.contains("roots/list"),
        "{body}"
    );
    for wrong in [
        json!({"jsonrpc": "2.0", "id": "unknown", "result": {}}),
        json!({"jsonrpc": "2.0", "id": "p", "result": {}, "error": {}}),
        json!({"jsonrpc": "2.0", "id": "p", "result": {}, "params": {"name": "x"}}),
        json!([pong]),
        folders,
    ] {
        let (status, body) = talk(&g, wrong.clone()).await;
        assert_eq!(status, 400, "{wrong} {body}");
    }
    assert_eq!(talk(&g, pong.clone()).await.0, 202);
    assert_eq!(talk(&g, pong).await.0, 400, "answered once");
}

fn many_tools(count: usize) -> Value {
    let tools: Vec<Value> = (0..count)
        .map(|n| {
            json!({
                "name": format!("tool_{n:02}"),
                "description": format!("Does thing {n}. {}", "More words. ".repeat(40)),
                "inputSchema": {"type": "object", "properties": {"id": {"type": "string", "description": "d".repeat(200)}}},
                "annotations": {"readOnlyHint": true}
            })
        })
        .collect();
    json!({"jsonrpc": "2.0", "id": 7, "result": {"tools": tools}})
}

fn describe(names: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": 7, "method": "tools/call", "params": {"name": "goat_describe_tools", "arguments": {"names": names}}})
}

#[tokio::test]
async fn a_large_list_is_short_and_described_in_full_as_json_and_as_events() {
    let list = json!({"jsonrpc": "2.0", "id": 7, "method": "tools/list"});
    for events in [false, true] {
        let person = Person::with([]);
        let (e, g) = start(&person).await;
        let send = |answer: &Value| {
            if events {
                *e.fake.mcp_events.lock().unwrap() = Some((format!("data: {answer}\n\n"), false));
            } else {
                *e.fake.mcp_body_override.lock().unwrap() =
                    Some((StatusCode::OK, answer.to_string()));
            }
        };
        let read = |body: String| -> Value {
            let text = body
                .trim()
                .strip_prefix("data: ")
                .unwrap_or(&body)
                .trim()
                .to_owned();
            serde_json::from_str(&text).unwrap_or_else(|_| panic!("{body}"))
        };
        send(&many_tools(12));
        assert_eq!(
            read(talk(&g, list.clone()).await.1),
            many_tools(12),
            "small lists stay"
        );

        send(&many_tools(13));
        let short = read(talk(&g, list.clone()).await.1);
        let tools = short["result"]["tools"].as_array().unwrap();
        assert_eq!(tools.len(), 14);
        assert_eq!(tools[13]["name"], "goat_describe_tools");
        assert!(short.to_string().len() * 2 < many_tools(13).to_string().len());

        let (status, body) = talk(&g, describe(json!(["tool_04"]))).await;
        assert_eq!(status, 200, "{body}");
        let sent: Value = serde_json::from_str(&e.fake.last_mcp_body.lock().unwrap()).unwrap();
        assert_eq!(sent, list, "the server is asked for its list");
        let answer: Value = serde_json::from_str(&body).unwrap();
        let text: Value =
            serde_json::from_str(answer["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(text["tools"][0], many_tools(13)["result"]["tools"][4]);

        // The engine learns that its session is over.
        *e.fake.mcp_events.lock().unwrap() = None;
        *e.fake.mcp_body_override.lock().unwrap() =
            Some((StatusCode::NOT_FOUND, "Session not found".into()));
        let ended = talk(&g, describe(json!(["tool_04"]))).await;
        assert_eq!(ended, (404, "Session not found".to_owned()));
        send(&many_tools(13));

        let batch = json!([describe(json!(["tool_04"]))]);
        assert_eq!(talk(&g, batch).await.0, 400);

        // An engine that searches tools itself gets the whole list, and the name means nothing there.
        let claude = session(&e, "claudeAgent", "thr-2").await.unwrap();
        assert_eq!(read(talk(&claude, list.clone()).await.1), many_tools(13));
        talk(&claude, describe(json!(["tool_04"]))).await;
        let sent = e.fake.last_mcp_body.lock().unwrap().clone();
        assert!(sent.contains("goat_describe_tools"), "{sent}");
    }
}

#[tokio::test]
async fn a_describe_call_signs_in_and_refreshes_like_any_list_request() {
    let person = Person::with([]);
    let (e, g) = start(&person).await;
    // The token ends at the server: one refresh, then the answer.
    *e.fake.valid_access.lock().unwrap() = "rotated".into();
    let (status, body) = talk(&g, describe(json!(["send_draft"]))).await;
    assert_eq!(status, 200);
    assert!(
        body.contains("send_draft") && body.contains("draftId"),
        "{body}"
    );
    assert_eq!(e.fake.refreshes.load(Ordering::SeqCst), 1);
    assert!(person.needs.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_refused_sign_in_asks_for_a_card_with_its_account_and_a_finished_one_ends_it() {
    let person = Person::with([]);
    let (e, g) = start(&person).await;
    e.fake.mcp_always_unauthorized.store(true, Ordering::SeqCst);
    // The renewed token was not tried with this call, so nothing says yet that the sign-in is over.
    let (_, body) = talk(&g, tool_call()).await;
    assert!(body.contains("write_auth_retry_required"), "{body}");
    assert!(person.needs.lock().unwrap().is_empty());
    let list = json!({"jsonrpc": "2.0", "id": 5, "method": "tools/list"});
    let (_, body) = talk(&g, list).await;
    assert!(body.contains("-32001"), "{body}");
    let need = SignInNeed {
        thread_id: "thr-1".into(),
        server: "fake".into(),
        account_id: None,
        missing_scope: false,
    };
    assert_eq!(*person.needs.lock().unwrap(), vec![need.clone()]);
    // The stored record says so by itself now, and the server is not asked.
    let calls = e.fake.upstream_auth_seen.lock().unwrap().len();
    talk(&g, tool_call()).await;
    assert_eq!(e.fake.upstream_auth_seen.lock().unwrap().len(), calls);
    assert_eq!(
        *person.needs.lock().unwrap(),
        vec![need.clone(), need.clone()]
    );
    // With a named account the card names it.
    let resp = reqwest::Client::new()
        .post(&g.url)
        .header("authorization", format!("Bearer {}", g.token))
        .header("x-goat-connector-account", "work")
        .json(&tool_call())
        .send()
        .await
        .unwrap();
    assert!(resp.text().await.unwrap().contains(r#""accountId":"work""#));
    let last = person.needs.lock().unwrap().last().cloned().unwrap();
    assert_eq!(last.account_id.as_deref(), Some("work"));

    e.fake
        .mcp_always_unauthorized
        .store(false, Ordering::SeqCst);
    signed_in(&e).await;
    let ended = person.signed_in.lock().unwrap().clone();
    assert_eq!(ended.last().unwrap(), &("fake".to_owned(), None));
}

#[tokio::test]
async fn missing_scopes_ask_for_a_card_and_a_failed_renewal_does_not() {
    let person = Person::with([]);
    let (e, g) = start(&person).await;
    *e.fake.mcp_challenge_override.lock().unwrap() = Some((
        StatusCode::FORBIDDEN,
        r#"Bearer error="insufficient_scope", scope="mcp:write""#.into(),
    ));
    talk(&g, tool_call()).await;
    assert!(person.needs.lock().unwrap()[0].missing_scope);
    *e.fake.mcp_challenge_override.lock().unwrap() = None;
    person.needs.lock().unwrap().clear();

    *e.fake.valid_access.lock().unwrap() = "rotated".into();
    *e.fake.refresh_override.lock().unwrap() = Some((503, String::new()));
    let (status, _) = talk(&g, tool_call()).await;
    assert_eq!(status, 503);
    assert!(person.needs.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_server_that_reports_the_sign_in_in_its_answer_asks_for_a_card_and_a_timeout_does_not() {
    let person = Person::with([]);
    let (e, g) = start(&person).await;
    let error = |message: &str| json!({"jsonrpc": "2.0", "id": 5, "error": {"code": -32001, "message": message}});
    for quiet in ["Request timed out", "Session not found"] {
        *e.fake.mcp_body_override.lock().unwrap() =
            Some((StatusCode::OK, error(quiet).to_string()));
        talk(&g, tool_call()).await;
        assert!(person.needs.lock().unwrap().is_empty(), "{quiet}");
    }
    *e.fake.mcp_body_override.lock().unwrap() = Some((
        StatusCode::OK,
        error("Unauthorized: invalid_grant").to_string(),
    ));
    let (_, body) = talk(&g, tool_call()).await;
    assert!(
        body.contains("invalid_grant"),
        "the agent still gets the server's answer"
    );
    assert_eq!(person.needs.lock().unwrap().len(), 1);
    *e.fake.mcp_body_override.lock().unwrap() = None;
    *e.fake.mcp_events.lock().unwrap() =
        Some((format!("data: {}\n\n", error("Token expired")), false));
    talk(&g, tool_call()).await;
    assert_eq!(person.needs.lock().unwrap().len(), 2);
}

#[tokio::test]
async fn the_first_cards_stay_installed() {
    let first = Person::with([]);
    let (e, _g) = start(&first).await;
    let second = Person::with([]);
    assert!(!e.broker.set_thread_prompts(|| second.clone()));
    signed_in(&e).await;
    assert!(second.signed_in.lock().unwrap().is_empty());
    assert_eq!(first.signed_in.lock().unwrap().len(), 1);
}
