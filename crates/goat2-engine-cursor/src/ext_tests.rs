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
        json!({"outcome":{"outcome":"answered","answers":[{"questionId":"q","selectedOptionIds":["a","b"]}]}})
    );
    let ExtRequest::AskUser { answer, .. } = request("cursor/ask_question", &params) else {
        panic!("not a question")
    };
    assert_eq!(answer(None), json!({"outcome":{"outcome":"cancelled"}}));
}

/// Cursor's `AskQuestionResult.Answer` (`@cursor/sdk` 1.5.7 proto: `question_id`,
/// `selected_option_ids`, `freeform_text`) is a list entry per question, and typed text the user
/// wrote instead of picking an option travels as `freeformText` rather than being dropped.
#[test]
fn answers_are_a_list_in_question_order_and_keep_free_text() {
    let params = json!({"toolCallId":"t","questions":[
        {"id":"scope","prompt":"Which scope?","options":[{"id":"workspace","label":"Workspace"},{"id":"session","label":"Session"}]},
        {"id":"name","prompt":"Branch name?","options":[]},
        {"id":"skipped","prompt":"Unanswered","options":[{"id":"x","label":"X"}]}
    ]});
    let ExtRequest::AskUser {
        questions, answer, ..
    } = request("cursor/ask_question", &params)
    else {
        panic!("not a question")
    };
    assert_ne!(questions[1].allow_custom_answer, Some(false));
    let answers = json!({"name":"feature/wave4", "scope":["Session", "only this repo"]});
    assert_eq!(
        answer(answers.as_object()),
        json!({"outcome":{"outcome":"answered","answers":[
            {"questionId":"scope","selectedOptionIds":["session"],"freeformText":"only this repo"},
            {"questionId":"name","selectedOptionIds":[],"freeformText":"feature/wave4"}
        ]}})
    );
}

#[test]
fn an_option_id_wins_over_another_options_equal_label() {
    let params = json!({"questions":[{"id":"q","prompt":"Pick","options":[{"id":"a","label":"b"},{"id":"b","label":"Bee"}]}]});
    let ExtRequest::AskUser { answer, .. } = request("cursor/ask_question", &params) else {
        panic!("not a question")
    };
    assert_eq!(
        answer(json!({"q":"b"}).as_object()),
        json!({"outcome":{"outcome":"answered","answers":[{"questionId":"q","selectedOptionIds":["b"]}]}})
    );
}

#[test]
fn plan_requires_explicit_approval_and_cancels_invalid_answers() {
    let params = json!({"id":"plan-1", "plan":"# Plan\nDo the work"});
    let ExtRequest::ReviewPlan {
        native_id,
        summary,
        questions,
        answer,
        ..
    } = request("cursor/create_plan", &params)
    else {
        panic!("plan must wait for user approval");
    };
    assert_eq!(native_id, "plan-1");
    assert!(summary.contains("# Plan"));
    assert!(questions[0].question.contains("# Plan"));
    assert_eq!(
        answer(json!({"plan-approval":"accept"}).as_object()),
        json!({"outcome":{"outcome":"accepted"}})
    );
    for (input, outcome) in [
        (json!({"plan-approval":"reject"}), "rejected"),
        (json!({}), "cancelled"),
        (json!({"plan-approval":"anything"}), "cancelled"),
    ] {
        let ExtRequest::ReviewPlan { answer, .. } = request("cursor/create_plan", &params) else {
            panic!("not a question")
        };
        assert_eq!(
            answer(input.as_object()),
            json!({"outcome":{"outcome":outcome}})
        );
    }
    let ExtRequest::ReviewPlan { answer, .. } = request("cursor/create_plan", &params) else {
        panic!("not a question")
    };
    assert_eq!(answer(None), json!({"outcome":{"outcome":"cancelled"}}));
}

#[test]
fn unknown_requests_are_answered() {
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
