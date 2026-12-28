//! A question agy asks right after an approval of the same step, with the ids it reuses.

use super::test_support::{active_turn, test_responder, test_shared};
use super::*;

type Replies = futures::channel::mpsc::UnboundedReceiver<String>;

fn session(
    mode: goat2_contracts::RuntimeMode,
) -> (AcpSession, mpsc::UnboundedReceiver<EngineEvent>) {
    let (mut shared, events) = test_shared();
    Arc::get_mut(&mut shared).unwrap().flavor =
        Arc::new(crate::agents::antigravity::Antigravity::default());
    shared.policy.lock().unwrap().runtime_mode = mode;
    shared.state.lock().unwrap().turn = Some(active_turn(1, "go"));
    (AcpSession { shared }, events)
}

async fn ask(session: &AcpSession, method: &str, params: Value) -> Replies {
    let (responder, replies) = test_responder(method, params.clone()).await;
    session.shared.on_request(method, params, responder);
    replies
}

async fn reply(replies: &mut Replies) -> Value {
    let line = tokio::time::timeout(Duration::from_secs(5), futures::StreamExt::next(replies))
        .await
        .expect("an answer")
        .expect("a line");
    serde_json::from_str::<Value>(&line).unwrap()["result"].clone()
}

/// The next opened request: its key, kind and item id.
fn opened(events: &mut mpsc::UnboundedReceiver<EngineEvent>) -> (String, RequestKind, ItemId) {
    std::iter::from_fn(|| events.try_recv().ok())
        .find_map(|event| match event {
            EngineEvent::RequestOpened {
                key, kind, item, ..
            } => Some((key, kind, item.expect("item").id.clone())),
            _ => None,
        })
        .expect("a request is opened")
}

fn answer(outcome: RequestOutcome, answers: Value) -> RequestAnswer {
    RequestAnswer {
        outcome,
        text: None,
        answers: answers.as_object().cloned(),
    }
}

fn approval() -> Value {
    json!({
        "sessionId": "sess-1",
        "toolCall": {"toolCallId": "step-7", "title": "Run make", "kind": "execute",
            "rawInput": {"CommandLine": "make"}},
        "options": [
            {"optionId": "yes", "name": "Allow", "kind": "allow_once"},
            {"optionId": "no", "name": "Reject", "kind": "reject_once"}
        ]
    })
}

fn form(title: &str) -> Value {
    json!({
        "sessionId": "sess-1", "mode": "form", "elicitationId": "step-7", "message": "1 question",
        "requestedSchema": {"type": "object", "required": ["q"],
            "properties": {"q": {"type": "string", "title": title, "enum": ["a", "b"]}}}
    })
}

fn interaction(title: &str, options: Value) -> Value {
    json!({
        "sessionId": "sess-1",
        "toolCall": {"toolCallId": "interaction_7", "title": title},
        "options": options
    })
}

/// The id of a question is its item in the timeline, so a reused one would replace the question
/// before it.
#[tokio::test]
async fn questions_after_an_approval_of_the_same_step_each_get_their_own_request() {
    let (session, mut events) = session(goat2_contracts::RuntimeMode::ApprovalRequired);
    let mut replies = ask(&session, "session/request_permission", approval()).await;
    let (key, kind, approval_item) = opened(&mut events);
    assert_eq!(kind, RequestKind::Approval);
    session
        .answer_request(&key, answer(RequestOutcome::Accept, Value::Null))
        .await
        .unwrap();
    assert_eq!(reply(&mut replies).await["outcome"]["optionId"], "yes");

    let choices = json!([{"optionId": "a", "name": "a"}, {"optionId": "b", "name": "b"}]);
    let mut keys = vec![key];
    let mut items = vec![approval_item];
    for (method, params, answers, want) in [
        ("elicitation/create", form("First?"), json!({"q": "a"}), "a"),
        (
            "elicitation/create",
            form("Second?"),
            json!({"q": "b"}),
            "b",
        ),
        (
            "session/request_permission",
            interaction("Third?", choices.clone()),
            json!({"interaction_7": "a"}),
            "a",
        ),
        (
            "session/request_permission",
            interaction("Fourth?", choices),
            json!({"interaction_7": "b"}),
            "b",
        ),
    ] {
        let mut replies = ask(&session, method, params).await;
        let (key, kind, item) = opened(&mut events);
        assert_eq!(kind, RequestKind::Question);
        assert!(!keys.contains(&key), "{key} is used twice");
        assert!(!items.contains(&item), "{item:?} is used twice");
        session
            .answer_request(&key, answer(RequestOutcome::Answered, answers))
            .await
            .unwrap();
        let got = reply(&mut replies).await;
        let chosen = got
            .pointer("/content/q")
            .or_else(|| got.pointer("/outcome/optionId"));
        assert_eq!(chosen, Some(&json!(want)), "{got}");
        keys.push(key);
        items.push(item);
    }
    assert!(session.shared.state.lock().unwrap().pending.is_empty());
}

/// An option GOAT cannot send back is left out. The question stays the person's in every mode.
#[tokio::test]
async fn a_question_with_unusable_options_is_never_answered_as_an_approval() {
    use goat2_contracts::RuntimeMode;
    for mode in [RuntimeMode::FullAccess, RuntimeMode::ApprovalRequired] {
        let (session, mut events) = session(mode);
        let options = json!([
            {"optionId": "a", "name": "Keep it", "kind": "allow_once"},
            {"optionId": "a", "name": "Same id", "kind": "allow_once"},
            {"optionId": " ", "name": "No id", "kind": "reject_once"},
            {"optionId": "b", "name": "Drop it", "kind": "reject_once"}
        ]);
        let params = interaction("Which one?", options);
        let mut replies = ask(&session, "session/request_permission", params).await;
        let (key, kind, _) = opened(&mut events);
        assert_eq!(kind, RequestKind::Question);
        let answers = json!({"interaction_7": "b"});
        session
            .answer_request(&key, answer(RequestOutcome::Answered, answers))
            .await
            .unwrap();
        assert_eq!(reply(&mut replies).await["outcome"]["optionId"], "b");

        // Nothing to choose from: the agent hears so at once instead of waiting.
        let params = interaction("Which one?", json!([]));
        let mut replies = ask(&session, "session/request_permission", params).await;
        assert_eq!(reply(&mut replies).await["outcome"]["outcome"], "cancelled");
        assert!(session.shared.state.lock().unwrap().pending.is_empty());
    }
}

/// The numbered key of a repeated id can be the very id the agent uses next.
#[tokio::test]
async fn a_numbered_key_never_meets_an_id_of_the_agent() {
    let (session, mut events) = session(goat2_contracts::RuntimeMode::FullAccess);
    let mut keys = HashSet::new();
    let mut open = Vec::new();
    // Different questions: the same one asked again while it is open is one request.
    for (id, title) in [
        ("interaction_7", "Which?"),
        ("interaction_7", "Which other?"),
        ("interaction_7:1", "Which?"),
        ("interaction_7:2", "Which?"),
    ] {
        let mut params = interaction(title, json!([{"optionId": "a", "name": "a"}]));
        params["toolCall"]["toolCallId"] = json!(id);
        open.push(ask(&session, "session/request_permission", params).await);
        let (key, ..) = opened(&mut events);
        assert!(keys.insert(key.clone()), "{key} is used twice");
    }
    assert_eq!(session.shared.state.lock().unwrap().pending.len(), 4);

    // A form without an id is numbered too: here with the number that the form before it has as its id.
    let next_number = session.shared.state.lock().unwrap().request_counter + 2;
    for id in [Some(next_number.to_string()), None] {
        let mut params = form("Which?");
        params["elicitationId"] = json!(id);
        open.push(ask(&session, "elicitation/create", params).await);
        let (key, ..) = opened(&mut events);
        assert!(keys.insert(key.clone()), "{key} is used twice");
    }
    assert_eq!(session.shared.state.lock().unwrap().pending.len(), 6);
}
