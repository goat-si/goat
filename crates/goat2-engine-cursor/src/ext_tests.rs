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
        (json!({"plan-approval":[]}), "cancelled"),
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

/// Text typed into the review is what to change: it never accepts the plan.
#[test]
fn typed_text_rejects_the_plan_with_that_reason() {
    for (input, expected) in [
        (
            json!("Split step 2"),
            json!({"outcome":"rejected","reason":"Split step 2"}),
        ),
        (
            json!(["Reject", " Split step 2 "]),
            json!({"outcome":"rejected","reason":"Split step 2"}),
        ),
        (json!(["accept", "reject"]), json!({"outcome":"rejected"})),
        (json!(["Accept"]), json!({"outcome":"accepted"})),
    ] {
        let answers = json!({ "plan-approval": input });
        assert_eq!(plan_outcome(answers.as_object())["outcome"], expected);
    }
}

#[test]
fn a_plan_with_nothing_but_a_name_keeps_the_fallback() {
    assert_eq!(plan_markdown(&json!({"name":"Ship", "plan":" "})), None);
    assert_eq!(
        plan_markdown(&json!({"plan":"# Do", "overview":"Short"})).as_deref(),
        Some("# Do")
    );
}

#[test]
fn a_permission_question_answers_with_an_offered_option_only() {
    let request = json!({"options":[
        {"optionId":"a","name":"b"},{"optionId":"b","name":"Bee"},
        {"optionId":SKIP_OPTION,"name":"Skip"}],"toolCall":{"title":"Pick"}});
    let answered = |answers: Option<Value>| {
        let Some(ExtRequest::AskUser { answer, .. }) = permission_question(&request) else {
            panic!("a question")
        };
        answer(answers.as_ref().and_then(Value::as_object))["outcome"].clone()
    };
    let picked = |id: &str| json!({"outcome":"selected","optionId":id});
    assert_eq!(
        answered(Some(json!({"permission-question":"b"}))),
        picked("b")
    );
    assert_eq!(
        answered(Some(json!({"permission-question":["Bee"]}))),
        picked("b")
    );
    assert_eq!(answered(Some(json!({}))), picked(SKIP_OPTION));
    let cancelled = json!({"outcome":"cancelled"});
    assert_eq!(
        answered(Some(json!({"permission-question":"c"}))),
        cancelled
    );
    assert_eq!(answered(None), cancelled);
    // Without a choice there is nothing to ask, and a real permission is none of this.
    let only_skip = json!({"options":[{"optionId":SKIP_OPTION}]});
    assert!(matches!(
        permission_question(&only_skip),
        Some(ExtRequest::Respond(_))
    ));
    let permission = json!({"options":[{"optionId":"allow-once","kind":"allow_once"}]});
    assert!(permission_question(&permission).is_none());
}

/// An image call ends with its file's path, once, and other calls are not touched.
#[test]
fn an_image_call_completes_with_the_path_that_follows_it() {
    let (images, todos) = (Images::default(), Todos::default());
    let frame = |call: &str, status: &str, tool: &str| {
        let mut params = json!({"sessionId":"s","update":{"sessionUpdate":"tool_call",
            "toolCallId":call,"status":status,"rawInput":{"_toolName":tool}}});
        todos.observe(&params);
        images.hold(&mut params);
        params["update"]["status"].clone()
    };
    assert_eq!(frame("i", "completed", "generateImage"), "in_progress");
    assert_eq!(frame("o", "completed", "task"), "completed");
    assert_eq!(frame("f", "failed", "generateImage"), "failed");
    let events = |call: &str| {
        let params = json!({"toolCallId":call,"filePath":"/w/a.png"});
        match images.request(&params, &todos) {
            ExtRequest::RespondWithEvents { events, .. } => events,
            _ => panic!("answered with events"),
        }
    };
    assert_eq!(
        events("i"),
        [FlavorEvent::SessionUpdate(
            json!({"sessionId":"s","update":{"sessionUpdate":"tool_call_update","toolCallId":"i",
                "status":"completed","rawOutput":{"filePath":"/w/a.png"}}})
        )]
    );
    assert!(events("i").is_empty());
    assert!(events("o").is_empty());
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
        &Todos::default(),
    );
    assert_eq!(
        events,
        vec![FlavorEvent::SessionUpdate(
            json!({"sessionId":"s", "update":{"sessionUpdate":"plan", "entries":[{"content":"one","status":"completed","priority":"medium"},{"content":"two","status":"in_progress","priority":"high"}]}})
        )]
    );
    assert!(
        notification(
            "cursor/update_todos",
            &json!({"todos":false}),
            &Todos::default()
        )
        .is_empty()
    );
}

fn plan_of(request: ExtRequest) -> Value {
    let ExtRequest::RespondWithEvents { response, events } = request else {
        panic!("not answered with events")
    };
    assert_eq!(response, json!({}));
    match events.as_slice() {
        [FlavorEvent::SessionUpdate(update)] => update["update"]["entries"].clone(),
        other => panic!("{other:?}"),
    }
}

/// cursor-agent 2026.09.18 sends `cursor/update_todos` as a request (`extMethod`) with no sessionId:
/// `{toolCallId, todos: [{id, content, status}], merge}`. A merge lays the changed todos over the
/// last list; a cancelled todo leaves it.
#[test]
fn todo_requests_show_the_list_and_merge_by_id() {
    let todos = Todos::default();
    let first = json!({"toolCallId":"t1", "merge":false, "todos":[
        {"id":"1", "content":"Read code", "status":"in_progress"},
        {"id":"2", "content":"Write tests", "status":"pending"},
        {"id":"3", "content":"Ship", "status":"pending"}]});
    assert_eq!(
        plan_of(update_todos_request(&first, &todos)),
        json!([{"content":"Read code","status":"in_progress","priority":"medium"},
            {"content":"Write tests","status":"pending","priority":"medium"},
            {"content":"Ship","status":"pending","priority":"medium"}])
    );
    let merged = json!({"toolCallId":"t2", "merge":true, "todos":[
        {"id":"1", "content":"Read code", "status":"completed"},
        {"id":"3", "content":"Ship", "status":"cancelled"},
        {"id":"4", "content":"Review", "status":"pending"}]});
    assert_eq!(
        plan_of(update_todos_request(&merged, &todos)),
        json!([{"content":"Read code","status":"completed","priority":"medium"},
            {"content":"Write tests","status":"pending","priority":"medium"},
            {"content":"Review","status":"pending","priority":"medium"}])
    );
    let replaced =
        json!({"merge":false, "todos":[{"id":"9", "content":"Only", "status":"pending"}]});
    assert_eq!(
        plan_of(update_todos_request(&replaced, &todos)),
        json!([{"content":"Only","status":"pending","priority":"medium"}])
    );
}

/// A subagent's todo request names only its tool call: it updates that subagent's list, on the
/// subagent's session, and leaves the root's list alone.
#[test]
fn a_subagents_todos_stay_on_its_session() {
    let todos = Todos::default();
    todos.observe(&json!({"sessionId":"root", "update":{"sessionUpdate":"tool_call", "toolCallId":"root-todo"}}));
    todos.observe(&json!({"sessionId":"agent-1", "update":{"sessionUpdate":"tool_call", "toolCallId":"child-todo"}}));
    let session_of = |request: ExtRequest| {
        let ExtRequest::RespondWithEvents { events, .. } = request else {
            panic!("not answered with events")
        };
        match events.as_slice() {
            [FlavorEvent::SessionUpdate(update)] => (
                update["sessionId"].clone(),
                update["update"]["entries"].as_array().map_or(0, Vec::len),
            ),
            other => panic!("{other:?}"),
        }
    };
    let root = json!({"toolCallId":"root-todo", "merge":false, "todos":[
        {"id":"1", "content":"Root one", "status":"pending"}, {"id":"2", "content":"Root two", "status":"pending"}]});
    assert_eq!(
        session_of(update_todos_request(&root, &todos)),
        (json!("root"), 2)
    );
    let child = json!({"toolCallId":"child-todo", "merge":false, "todos":[{"id":"1", "content":"Child", "status":"pending"}]});
    assert_eq!(
        session_of(update_todos_request(&child, &todos)),
        (json!("agent-1"), 1)
    );
    let merge = json!({"toolCallId":"root-todo", "merge":true, "todos":[{"id":"2", "content":"Root two", "status":"completed"}]});
    assert_eq!(
        session_of(update_todos_request(&merge, &todos)),
        (json!("root"), 2)
    );
}
