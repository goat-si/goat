#![cfg(unix)]
//! What the OmO driver does with each dialog the engine opens.
mod omo_rpc_support;

use goat2_contracts::{
    ProviderRequestKind, RequestKind, RequestOutcome, RuntimeMode, TurnItemBody,
};
use goat2_engine_api::{EngineEvent, RequestAnswer};
use omo_rpc_support::{
    Host, answer, cards, finished, gate, next, notices, opened, permission, settled, turn, ui,
    until,
};
use serde_json::{Value, json};

#[tokio::test]
async fn a_question_set_is_one_card_and_answers_every_question() {
    let questions = json!([
        {"id":"q1","header":"DB","question":"Which?","multiSelect":false,"options":[{"label":"A","description":"a"},{"label":"B"}]},
        {"id":"q2","header":"Many","question":"Pick","multiSelect":true,"options":[{"label":"X"},{"label":"Y"}]},
    ]);
    let host = Host::new()
        .plays("turn", &[ui("ask", "question", json!({"requestId":"r","toolCallId":"c","waitForAnswer":true,"questions":questions,"timeout":1}))])
        .plays("reply1", &[settled()]);
    let mut handle = host.start(RuntimeMode::FullAccess, &[]).await;
    turn(&handle, RuntimeMode::FullAccess).await;
    let card = opened(&mut handle).await;
    assert_eq!(card.kind, RequestKind::Question);
    let TurnItemBody::UserInputRequest { questions, .. } = card.item.body else {
        panic!("a question card");
    };
    let ids: Vec<_> = questions
        .iter()
        .map(|q| (q.id.as_str(), q.multi_select))
        .collect();
    assert_eq!(ids, [("q1", None), ("q2", Some(true))]);
    let answers = json!({"q1":"A","q2":["X","Y","my own"]});
    handle
        .session
        .answer_request(
            &card.key,
            RequestAnswer {
                outcome: RequestOutcome::Answered,
                text: Some("a note".into()),
                answers: answers.as_object().cloned(),
            },
        )
        .await
        .expect("the host times its own questions");
    until(&mut handle, finished).await;
    assert_eq!(
        host.answers("ask"),
        [json!({
            "type": "extension_ui_response",
            "id": "ask",
            "answers": {"q1":{"selected":["A"]},"q2":{"selected":["X","Y"],"text":"my own"}},
            "comment": "a note",
        })]
    );
    handle.session.shutdown().await;
}

#[tokio::test]
async fn a_question_nobody_waits_for_outlives_its_turn_and_closes_when_resolved() {
    let asked = ui(
        "later",
        "question",
        json!({"waitForAnswer":false,"questions":[{"id":"q1","header":"H","question":"Which?","multiSelect":false,"options":[]}]}),
    );
    let host = Host::new().plays("turn", &[asked, settled()]).plays(
        "reply1",
        &[json!({"type":"question_resolved","id":"later","outcome":"cancelled"})],
    );
    let mut handle = host.start(RuntimeMode::FullAccess, &[]).await;
    turn(&handle, RuntimeMode::FullAccess).await;
    let card = opened(&mut handle).await;
    assert!(card.session, "filed with the session");
    let events = until(&mut handle, finished).await;
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, EngineEvent::RequestClosed { .. })),
        "{events:?}"
    );
    // An answer with nothing in it would leave the question open in the engine.
    handle
        .session
        .answer_request(&card.key, answer(RequestOutcome::Answered))
        .await
        .unwrap();
    until(
        &mut handle,
        |event| matches!(event, EngineEvent::RequestClosed { key } if *key == card.key),
    )
    .await;
    // The host has logged the answer once it has read its input to the end.
    handle.session.shutdown().await;
    assert_eq!(host.answers("later")[0]["cancelled"], true);
}

#[tokio::test]
async fn a_question_the_engine_resolved_closes_its_card() {
    let host = Host::new().plays(
        "turn",
        &[
            ui("ask", "question", json!({"waitForAnswer":true,"questions":[{"id":"q1","header":"H","question":"Which?","options":[],"multiSelect":false}]})),
            json!({"type":"question_resolved","id":"ask","outcome":"timed_out"}),
            json!({"type":"extension_error","error":"x"}),
            settled(),
        ],
    );
    let mut handle = host.start(RuntimeMode::FullAccess, &[]).await;
    turn(&handle, RuntimeMode::FullAccess).await;
    let card = opened(&mut handle).await;
    let event = next(&mut handle).await;
    assert!(
        matches!(&event, EngineEvent::RequestClosed { key } if *key == card.key),
        "closed before the turn ended: {event:?}"
    );
    let late = handle
        .session
        .answer_request(&card.key, answer(RequestOutcome::Cancel))
        .await;
    assert!(late.is_err());
    handle.session.shutdown().await;
}

#[tokio::test]
async fn a_permission_prompt_is_an_approval_that_shows_what_would_run() {
    let start = json!({"type":"tool_execution_start","toolCallId":"c1","toolName":"write","args":{"path":"a.txt","content":"new text"}});
    let host = Host::new()
        .plays(
            "turn",
            &[start, permission("p1", "c1", "edit", "a.txt", None)],
        )
        .plays(
            "reply1",
            &[permission("p2", "c2", "eval", "*", Some("rm(everything)"))],
        )
        .plays("reply2", &[settled()]);
    let mode = RuntimeMode::ApprovalRequired;
    let mut handle = host.start(mode.clone(), &[]).await;
    turn(&handle, mode).await;

    let edit = opened(&mut handle).await;
    assert_eq!(edit.kind, RequestKind::Approval);
    let TurnItemBody::ApprovalRequest {
        request_kind,
        prompt,
        options,
        ..
    } = edit.item.body
    else {
        panic!("an approval card");
    };
    assert_eq!(request_kind, ProviderRequestKind::FileChange);
    let prompt = prompt.unwrap();
    assert!(
        prompt.contains("Target: a.txt") && prompt.contains("new text"),
        "{prompt}"
    );
    assert_eq!(options, None, "one file can be allowed for the session");
    handle
        .session
        .answer_request("p1", answer(RequestOutcome::Accept))
        .await
        .unwrap();

    let eval = opened(&mut handle).await;
    let TurnItemBody::ApprovalRequest {
        request_kind,
        prompt,
        options,
        ..
    } = eval.item.body
    else {
        panic!("an approval card");
    };
    assert_eq!(request_kind, ProviderRequestKind::Command);
    assert!(prompt.unwrap().contains("rm(everything)"));
    assert_eq!(
        options.unwrap().len(),
        3,
        "no session choice for a wildcard"
    );
    handle
        .session
        .answer_request("p2", answer(RequestOutcome::Decline))
        .await
        .unwrap();
    until(&mut handle, finished).await;
    assert_eq!(host.answers("p1")[0]["value"], "Allow once");
    assert_eq!(host.answers("p2")[0]["value"], "Deny");
    handle.session.shutdown().await;
}

#[tokio::test]
async fn one_approval_answers_both_gates_of_the_same_call_only() {
    let confirm = |id: &str, call: &str| {
        ui(
            id,
            "confirm",
            json!({"title":"Allow bash?","message":format!("{{\"command\":\"ls\"}}\n\nGOAT call: {call}")}),
        )
    };
    let host = Host::new()
        .plays(
            "turn",
            &[
                gate(true),
                permission("native", "c1", "bash", "ls", Some("ls")),
            ],
        )
        .plays("reply1", &[confirm("same", "c1"), confirm("again", "c1")])
        .plays("reply3", &[confirm("other", "c2")])
        .plays(
            "reply4",
            &[
                gate(false),
                permission("native2", "c3", "bash", "ls", Some("ls")),
            ],
        )
        .plays("reply5", &[confirm("ungated", "c3")])
        .plays("reply6", &[settled()]);
    let mode = RuntimeMode::ApprovalRequired;
    let mut handle = host.start(mode.clone(), &[]).await;
    turn(&handle, mode).await;
    for (id, prompt) in [
        ("native", None),
        ("again", Some("{\"command\":\"ls\"}")),
        ("other", Some("{\"command\":\"ls\"}")),
        ("native2", None),
        ("ungated", Some("{\"command\":\"ls\"}")),
    ] {
        let card = opened(&mut handle).await;
        assert_eq!(
            card.key, id,
            "the approved call is not asked about twice, others are"
        );
        if let Some(expected) = prompt {
            let TurnItemBody::ApprovalRequest { prompt, .. } = card.item.body else {
                panic!("an approval card");
            };
            assert_eq!(
                prompt.as_deref(),
                Some(expected),
                "the call line is not shown"
            );
        }
        handle
            .session
            .answer_request(id, answer(RequestOutcome::Accept))
            .await
            .unwrap();
    }
    until(&mut handle, finished).await;
    assert_eq!(
        host.answers("same"),
        [json!({"type":"extension_ui_response","id":"same","confirmed":true})]
    );
    handle.session.shutdown().await;
}

#[tokio::test]
async fn a_session_approval_covers_the_same_command_and_no_other() {
    let host = Host::new()
        .plays(
            "turn",
            &[permission("b1", "c1", "bash", "git", Some("git status"))],
        )
        .plays(
            "reply1",
            &[
                permission("b2", "c2", "bash", "git", Some("git status")),
                permission("b3", "c3", "bash", "git", Some("git push")),
            ],
        )
        .plays("reply3", &[settled()]);
    let mode = RuntimeMode::ApprovalRequired;
    let mut handle = host.start(mode.clone(), &[]).await;
    turn(&handle, mode).await;
    assert_eq!(opened(&mut handle).await.key, "b1");
    handle
        .session
        .answer_request("b1", answer(RequestOutcome::AcceptForSession))
        .await
        .unwrap();
    assert_eq!(opened(&mut handle).await.key, "b3");
    handle
        .session
        .answer_request("b3", answer(RequestOutcome::Cancel))
        .await
        .unwrap();
    until(&mut handle, finished).await;
    assert_eq!(host.answers("b2")[0]["value"], "Allow once");
    assert_eq!(host.answers("b3")[0]["cancelled"], true);
    handle.session.shutdown().await;
}

#[tokio::test]
async fn a_denial_closes_the_prompts_the_engine_refused_with_it() {
    let host = Host::new()
        .plays(
            "turn",
            &[
                permission("d1", "c1", "bash", "a", Some("a")),
                permission("d2", "c2", "bash", "b", Some("b")),
            ],
        )
        .plays(
            "reply1",
            &[
                // Written before the engine read the denial, so refused with it.
                permission("d3", "c3", "bash", "c", Some("c")),
                json!({"type":"response","id":"d1","command":"extension_ui_response","success":true}),
                permission("d4", "c4", "bash", "d", Some("d")),
            ],
        );
    let mode = RuntimeMode::ApprovalRequired;
    let mut handle = host.start(mode.clone(), &[]).await;
    turn(&handle, mode).await;
    opened(&mut handle).await;
    opened(&mut handle).await;
    handle
        .session
        .answer_request("d1", answer(RequestOutcome::Decline))
        .await
        .unwrap();
    let events = until(
        &mut handle,
        |event| matches!(event, EngineEvent::RequestOpened { key, .. } if key == "d4"),
    )
    .await;
    let mut closed: Vec<&str> = events
        .iter()
        .filter_map(|event| match event {
            EngineEvent::RequestClosed { key } => Some(key.as_str()),
            _ => None,
        })
        .collect();
    closed.sort_unstable();
    assert_eq!(closed, ["d1", "d2", "d3"]);
    handle
        .session
        .answer_request("d4", answer(RequestOutcome::Accept))
        .await
        .unwrap();
    handle.session.shutdown().await;
}

#[tokio::test]
async fn goat_tools_are_left_to_goats_own_gate_only_while_it_runs() {
    let host = Host::new()
        .plays(
            "turn",
            &[
                gate(true),
                permission("g1", "c1", "mcp__goat__goat_call", "task.create", None),
            ],
        )
        .plays(
            "reply1",
            &[
                gate(false),
                permission("g2", "c2", "mcp__goat__goat_call", "task.create", None),
            ],
        )
        .plays("reply2", &[settled()]);
    let mode = RuntimeMode::ApprovalRequired;
    let mut handle = host.start(mode.clone(), &[]).await;
    turn(&handle, mode).await;
    let card = opened(&mut handle).await;
    assert_eq!(card.key, "g2");
    let TurnItemBody::ApprovalRequest { options, .. } = card.item.body else {
        panic!("an approval card");
    };
    assert_eq!(
        options.unwrap().len(),
        3,
        "never remembered for the session"
    );
    assert_eq!(host.answers("g1")[0]["value"], "Allow once");
    handle
        .session
        .answer_request("g2", answer(RequestOutcome::Decline))
        .await
        .unwrap();
    until(&mut handle, finished).await;
    handle.session.shutdown().await;
}

fn unanswerable() -> Vec<Value> {
    vec![
        ui(
            "secret",
            "input",
            json!({"secret":true,"title":"Token for vault-9000","placeholder":"sk-live"}),
        ),
        ui(
            "grant",
            "select",
            json!({"grantSelect":true,"title":"Grant","options":["Grant and save permanently","Start without them"]}),
        ),
        ui("broken", "question", json!({"questions":[]})),
        ui("future", "holo_prompt", json!({"title":"?"})),
        ui("screen", "custom_unsupported", json!({"extensionName":"x"})),
        ui("note", "notify", json!({"message":"hi"})),
    ]
}

fn assert_failed_closed(host: &Host) {
    let secret = host.answers("secret");
    assert_eq!(secret.len(), 1);
    let answer_id = secret[0]["answerId"].as_str().unwrap();
    assert!(!answer_id.is_empty() && answer_id != "secret");
    assert_eq!(
        secret[0],
        json!({"type":"extension_ui_response","id":answer_id,"uiRequestId":"secret","answerId":answer_id,"secret":true,"cancelled":true})
    );
    for id in ["grant", "broken", "future"] {
        assert_eq!(
            host.answers(id),
            [json!({"type":"extension_ui_response","id":id,"cancelled":true})]
        );
    }
    assert!(host.answers("screen").is_empty() && host.answers("note").is_empty());
}

#[tokio::test]
async fn requests_goat_cannot_present_are_cancelled_at_once() {
    let mut records = unanswerable();
    records.push(settled());
    let host = Host::new().plays("turn", &records);
    let mut handle = host.start(RuntimeMode::FullAccess, &[]).await;
    turn(&handle, RuntimeMode::FullAccess).await;
    let events = until(&mut handle, finished).await;
    assert_eq!(cards(&events), 0);
    let notices = notices(&events);
    assert_eq!(notices.len(), 3, "secret, grant and screen: {notices:?}");
    assert!(
        notices.iter().all(|notice| notice.starts_with("OmO ")),
        "{notices:?}"
    );
    let shown = format!("{events:?}");
    assert!(!shown.contains("vault-9000") && !shown.contains("sk-live"));
    assert_failed_closed(&host);
    handle.session.shutdown().await;
}

#[tokio::test]
async fn requests_with_no_turn_open_are_cancelled_too() {
    let mut records = unanswerable();
    // A dialog that can be shown marks the end of the batch.
    records.push(ui(
        "last",
        "confirm",
        json!({"title":"Go on?","message":"m"}),
    ));
    let host = Host::new().plays("start", &records);
    let mut handle = host.start(RuntimeMode::FullAccess, &[]).await;
    let card = opened(&mut handle).await;
    assert_eq!((card.key.as_str(), card.session), ("last", true));
    handle
        .session
        .answer_request("last", answer(RequestOutcome::Accept))
        .await
        .unwrap();
    handle.session.shutdown().await;
    assert_failed_closed(&host);
}

#[tokio::test]
async fn a_choice_with_ids_is_answered_by_id() {
    let host = Host::new()
        .plays("turn", &[ui("login", "select", json!({"title":"Sign in with","options":["Browser","Code"],"optionIds":["browser","copy_code"]}))])
        .plays("reply1", &[settled()]);
    let mut handle = host.start(RuntimeMode::FullAccess, &[]).await;
    turn(&handle, RuntimeMode::FullAccess).await;
    let card = opened(&mut handle).await;
    let TurnItemBody::UserInputRequest { questions, .. } = card.item.body else {
        panic!("a question card");
    };
    let options: Vec<_> = questions[0]
        .options
        .iter()
        .map(|o| (o.label.as_str(), o.value.as_deref()))
        .collect();
    assert_eq!(
        options,
        [("Browser", Some("browser")), ("Code", Some("copy_code"))]
    );
    handle
        .session
        .answer_request("login", answer(RequestOutcome::Cancel))
        .await
        .unwrap();
    until(&mut handle, finished).await;
    handle.session.shutdown().await;
}
