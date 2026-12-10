use super::*;
use serde_json::json;

#[test]
fn asks_with_option_ids_and_supports_cancel() {
    let params = json!({"id":"req","questions":[{"id":"q","prompt":"Choose", "allowMultiple":true,"options":[{"id":"a", "label":"Alpha"},{"id":"b", "label":"Beta"}]}]});
    let ExtRequest::AskUser {
        questions, answer, ..
    } = request("cursor/ask_question", &params)
    else {
        panic!("not a question")
    };
    assert_eq!(questions[0].multi_select, Some(true));
    assert_eq!(questions[0].options[0].value.as_deref(), Some("a"));
    let answers = json!({"q":["Alpha", "b"]});
    assert_eq!(
        answer(answers.as_object()),
        json!({"outcome":{"outcome":"answered","answers":{"q":["a","b"]}}})
    );
    let ExtRequest::AskUser { answer, .. } = request("cursor/ask_question", &params) else {
        panic!("not a question")
    };
    assert_eq!(answer(None), json!({"outcome":{"outcome":"cancelled"}}));
}

#[test]
fn plan_and_unknown_requests_are_answered() {
    for params in [json!({"plan":"# Plan"}), json!({})] {
        let ExtRequest::CapturePlan { response, .. } = request("cursor/create_plan", &params)
        else {
            panic!("not a plan")
        };
        assert_eq!(response, json!({"outcome":{"outcome":"accepted"}}));
    }
    assert!(
        matches!(request("cursor/generate_image", &json!({})), ExtRequest::Respond(value) if value == json!({}))
    );
    assert!(matches!(
        request("other", &json!({})),
        ExtRequest::Unhandled
    ));
}

#[test]
fn todos_become_acp_plan() {
    let events = notification(
        "cursor/update_todos",
        &json!({"sessionId":"s", "todos":[{"text":"one", "status":"done"}, {"content":"two", "status":"inProgress", "priority":"high"}]}),
    );
    assert_eq!(
        events,
        vec![FlavorEvent::SessionUpdate(
            json!({"sessionId":"s", "update":{"sessionUpdate":"plan", "entries":[{"content":"one","status":"completed","priority":"medium"},{"content":"two","status":"in_progress","priority":"high"}]}})
        )]
    );
    assert!(notification("cursor/update_todos", &json!({"todos":false})).is_empty());
}
