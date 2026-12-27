mod support;
use goat2_engine_codex::{
    approvals::*,
    contract::{
        ProviderRequestKind as K, RequestId, RequestOutcome as O, RuntimeMode as M, ThreadId,
        TurnItemBody,
    },
    protocol::server::{
        CommandApprovalParams, CommandDecision, FileChangeDecision, UserInputQuestion,
    },
};
use serde_json::{Value, json};
use support::schema::SchemaBook;
fn params(v: Value) -> CommandApprovalParams {
    let mut x = json!({"threadId":"t","turnId":"u","itemId":"i"});
    x.as_object_mut()
        .unwrap()
        .extend(v.as_object().unwrap().clone());
    serde_json::from_value(x).unwrap()
}
#[test]
fn prompts_and_allowance() {
    let p = params(json!({"command":"ls","cwd":"/tmp"}));
    assert_eq!(command_prompt(&p).as_deref(), Some("ls\ncwd /tmp"));
    assert!(full_access_accepts_command(M::FullAccess, &p));
    assert!(!full_access_accepts_command(M::Auto, &p));
    assert!(!full_access_accepts_command(
        M::FullAccess,
        &params(json!({"networkApprovalContext":{}}))
    ));
    assert!(!full_access_accepts_command(
        M::FullAccess,
        &params(json!({"proposedNetworkPolicyAmendments":[{}]}))
    ));
    assert_eq!(
        file_change_prompt(
            &[
                ("z".into(), json!({"type":"update","move_path":"b"})),
                ("a".into(), json!({"type":"add"}))
            ],
            Some(" /x ")
        )
        .unwrap(),
        "add a\nupdate z -> b\nwrite /x"
    );
    let p = json!({"fileSystem":{"read":["/a"],"entries":[{"access":"write","path":{"type":"special","value":{"kind":"root"}}}]},"network":{"enabled":true}});
    assert_eq!(
        permissions_prompt(&p).unwrap(),
        "read /a\nwrite / (entire filesystem)\nnetwork"
    );
    assert_eq!(request_kind_from_permissions(&p), K::FileChange);
    let mut a = SessionAllowance::default();
    a.kinds_for(M::Auto).insert(K::Command);
    assert!(a.kinds_for(M::Auto).contains(&K::Command));
    assert!(a.kinds_for(M::FullAccess).is_empty());
    assert!(records_session_allowance(O::AcceptAlways));
}
#[test]
fn decisions_and_schemas() {
    let mut b = SchemaBook::load();
    for o in [
        O::Accept,
        O::AcceptForSession,
        O::AcceptAlways,
        O::Decline,
        O::Cancel,
    ] {
        let c = command_decision(o.clone()).unwrap();
        let f = file_change_decision(o.clone()).unwrap();
        if o == O::AcceptAlways {
            assert_eq!(c, CommandDecision::AcceptForSession);
            assert_eq!(f, FileChangeDecision::AcceptForSession)
        }
        b.validate(
            "CommandExecutionRequestApprovalResponse",
            &json!({"decision":c}),
        )
        .unwrap();
        b.validate("FileChangeRequestApprovalResponse", &json!({"decision":f}))
            .unwrap();
        let p = permissions_response(o.clone(), &json!({"network":{"enabled":true}})).unwrap();
        assert_eq!(
            p["scope"],
            if matches!(o, O::AcceptForSession | O::AcceptAlways) {
                "session"
            } else {
                "turn"
            }
        );
        if matches!(o, O::Decline | O::Cancel) {
            assert_eq!(p["permissions"], json!({}))
        } else {
            assert_eq!(p["permissions"], json!({"network":{"enabled":true}}))
        }
        b.validate("PermissionsRequestApprovalResponse", &p)
            .unwrap();
    }
    assert!(command_decision(O::Answered).is_err());
}
#[test]
fn questions_round_trip() {
    let t = ThreadId::new("t");
    let r = RequestId::new("r");
    let ctx = WaitingCtx {
        thread_id: &t,
        turn_id: "turn",
        native_item_id: "native",
        request_id: &r,
        ordinal: 1,
        now_ms: 0,
    };
    let q: UserInputQuestion = serde_json::from_value(
        json!({"id":"","header":"","question":"","options":[{"label":"","description":""}]}),
    )
    .unwrap();
    let (item, ids) = user_input_item(&ctx, &[q], false);
    if let TurnItemBody::UserInputRequest {
        questions,
        restart_message_eligible,
        ..
    } = &item.body
    {
        assert_eq!(questions[0].header, "Question");
        assert_eq!(questions[0].options[0].label, "Option 1");
        assert_eq!(*restart_message_eligible, None);
    } else {
        panic!()
    }
    assert_eq!(summary(&item), "Choose an answer.");
    let mut textual: UserInputQuestion =
        serde_json::from_value(json!({"id":"q","header":"Question","question":"Which release?"}))
            .unwrap();
    let (textual_item, _) = user_input_item(&ctx, &[textual.clone()], false);
    assert!(matches!(
        textual_item.body,
        TurnItemBody::UserInputRequest {
            restart_message_eligible: Some(true),
            ..
        }
    ));
    textual.question = " ".into();
    let (empty_item, _) = user_input_item(&ctx, &[textual], false);
    let (native_item, _) = user_input_item(
        &ctx,
        &[serde_json::from_value(
            json!({"id":"q","header":"Question","question":"Native question?"}),
        )
        .unwrap()],
        true,
    );
    for item in [empty_item, native_item] {
        assert!(matches!(
            item.body,
            TurnItemBody::UserInputRequest {
                restart_message_eligible: None,
                ..
            }
        ));
    }
    let answers = json!({"question-1":["yes",42]});
    let result = user_input_answers(answers.as_object().unwrap(), &ids);
    assert_eq!(result, json!({"answers":{"":{"answers":["yes","42"]}}}));
    SchemaBook::load()
        .validate("ToolRequestUserInputResponse", &result)
        .unwrap();
    let a = approval_item(
        &ctx,
        K::Command,
        Some("abc".into()),
        Some(" reason "),
        None,
        None,
    );
    assert_eq!(summary(&a), "abc");
    assert_eq!(a.id.as_str(), "approval:r");
}
#[test]
fn elicitation_cases() {
    let browser = json!({"mode":"form","serverName":"browser","requestedSchema":{"type":"object","properties":{"approval":{"type":"string","enum":["once","always"]}},"required":["approval"]}});
    let safari = json!({"mode":"form","serverName":"Safari","requestedSchema":{"type":"object","properties":{"approval":{"type":"string","oneOf":[{"const":"once","title":"Allow once"},{"const":"session","title":"Allow for this session"},{"const":"always","title":"Always allow Safari"}]}},"required":["approval"]}});
    let empty = json!({"mode":"form","requestedSchema":{"type":"object","properties":{}}});
    assert_eq!(
        elicitation::auto_approve(&browser)["content"]["approval"],
        "once"
    );
    assert_eq!(
        elicitation::auto_approve(&safari)["content"]["approval"],
        "once"
    );
    assert_eq!(elicitation::auto_approve(&empty)["content"], json!({}));
    assert_eq!(
        elicitation::auto_approve(&json!({"mode":"form","requestedSchema":{}}))["action"],
        "cancel"
    );
    assert_eq!(
        elicitation::response(&json!({"mode":"url"}), O::Accept).unwrap()["action"],
        "decline"
    );
    assert_eq!(elicitation::response(&json!({"mode":"form","requestedSchema":{"properties":{"x":{"type":"string"}},"required":["x"]}}),O::Accept).unwrap()["action"],"decline");
    let (name, opts) = elicitation::describe(&safari);
    assert_eq!(name, "Safari");
    assert_eq!(opts.len(), 5);
    let mut b = SchemaBook::load();
    for raw in [&browser, &safari, &empty] {
        b.validate(
            "McpServerElicitationRequestResponse",
            &elicitation::auto_approve(raw),
        )
        .unwrap();
        for o in [
            O::Accept,
            O::AcceptForSession,
            O::AcceptAlways,
            O::Decline,
            O::Cancel,
        ] {
            let v = elicitation::response(raw, o.clone()).unwrap();
            if raw == &safari && o == O::AcceptForSession {
                assert_eq!(v["_meta"]["persist"], "session")
            }
            if raw == &safari && o == O::AcceptAlways {
                assert_eq!(v["_meta"]["persist"], "always")
            }
            b.validate("McpServerElicitationRequestResponse", &v)
                .unwrap();
        }
    }
}

fn questions(v: Value) -> Vec<UserInputQuestion> {
    serde_json::from_value(v).unwrap()
}

/// #4407: Codex asks an MCP tool approval as a requestUserInput question when its
/// tool_call_mcp_elicitation feature is off. Full access answers it "Allow" (this call only), as it
/// already auto-accepts the elicitation form; every other mode and every other question stays the
/// person's.
#[test]
fn full_access_answers_only_codex_mcp_tool_approval_questions() {
    let mcp = questions(json!([{
        "id": "mcp_tool_call_approval_call-1",
        "header": "Approve app tool call?",
        "question": "Allow the goat MCP server to run tool \"goat_call\"?",
        "isOther": false,
        "options": [
            {"label": "Allow", "description": "Run the tool and continue."},
            {"label": "Allow for this session", "description": "Remember."},
            {"label": "Cancel", "description": "Cancel this tool call."}
        ]
    }]));
    assert_eq!(
        full_access_mcp_tool_approval_answer(M::FullAccess, &mcp),
        Some(json!({"answers": {"mcp_tool_call_approval_call-1": {"answers": ["Allow"]}}}))
    );
    for mode in [
        M::ApprovalRequired,
        M::AutoAcceptEdits,
        M::Auto,
        M::Unknown("later".into()),
    ] {
        assert_eq!(full_access_mcp_tool_approval_answer(mode, &mcp), None);
    }
    // A model's own question that merely offers "Allow" is never answered for the person.
    let other = questions(json!([{
        "id": "q-deploy", "header": "Deploy?", "question": "Deploy now?",
        "options": [{"label": "Allow", "description": "Deploy."}, {"label": "Cancel", "description": "Stop."}]
    }]));
    assert_eq!(
        full_access_mcp_tool_approval_answer(M::FullAccess, &other),
        None
    );
    // A free-text or multi-question request, or one without the accept option, stays the person's.
    let free = questions(json!([{
        "id": "mcp_tool_call_approval_call-2", "header": "h", "question": "q", "isOther": true,
        "options": [{"label": "Allow", "description": "d"}]
    }]));
    assert_eq!(
        full_access_mcp_tool_approval_answer(M::FullAccess, &free),
        None
    );
    let no_accept = questions(json!([{
        "id": "mcp_tool_call_approval_call-3", "header": "h", "question": "q",
        "options": [{"label": "Cancel", "description": "d"}]
    }]));
    assert_eq!(
        full_access_mcp_tool_approval_answer(M::FullAccess, &no_accept),
        None
    );
    let mut two = mcp.clone();
    two.extend(mcp.clone());
    assert_eq!(
        full_access_mcp_tool_approval_answer(M::FullAccess, &two),
        None
    );
}

/// "Always allow" stands for the rule Codex proposes, and only for one that allows.
#[test]
fn proposed_rules_are_offered_and_answered_as_always_allow() {
    let exec = json!({"acceptWithExecpolicyAmendment": {"execpolicy_amendment": ["npm", "test"]}});
    let net = |host: &str, action: &str| json!({"applyNetworkPolicyAmendment": {"network_policy_amendment": {"host": host, "action": action}}});
    let request = |decisions: Value, more: Value| {
        let mut raw = json!({"threadId": "t", "turnId": "u", "itemId": "i", "command": "npm test",
            "availableDecisions": decisions});
        raw.as_object_mut()
            .unwrap()
            .extend(more.as_object().unwrap().clone());
        params(raw)
    };
    let mut book = SchemaBook::load();
    let network = json!({"networkApprovalContext": {"host": "example.test", "protocol": "https"}});
    for (p, wanted, label) in [
        (
            request(json!(["accept", exec, "cancel"]), json!({})),
            exec.clone(),
            "npm test",
        ),
        (
            request(
                json!([
                    "accept",
                    net("evil.test", "deny"),
                    net("example.test", "allow"),
                    "cancel"
                ]),
                network.clone(),
            ),
            net("example.test", "allow"),
            "example.test",
        ),
    ] {
        let options = command_options(&p).unwrap();
        let always: Vec<_> = options
            .iter()
            .filter(|o| o.decision == goat2_contracts::ApprovalDecision::AcceptAlways)
            .collect();
        assert_eq!(always.len(), 1, "{options:?}");
        assert!(always[0].label.contains(label), "{always:?}");
        let decision = command_decision_for(
            O::AcceptAlways,
            command_allows_session_allowance(&p),
            p.available_decisions.as_deref(),
        )
        .unwrap();
        assert_eq!(decision.to_value(), wanted);
        book.validate(
            "CommandExecutionRequestApprovalResponse",
            &json!({"decision": decision}),
        )
        .unwrap();
    }
    // A rule that only denies is no "always allow".
    let denies = request(
        json!(["accept", net("evil.test", "deny"), "cancel"]),
        network,
    );
    assert!(
        command_options(&denies)
            .unwrap()
            .iter()
            .all(|o| o.decision != goat2_contracts::ApprovalDecision::AcceptAlways)
    );
    assert!(
        command_decision_for(
            O::AcceptAlways,
            false,
            denies.available_decisions.as_deref()
        )
        .is_err()
    );
}

#[test]
fn a_question_says_whether_it_takes_an_own_answer() {
    let t = ThreadId::new("t");
    let r = RequestId::new("r");
    let ctx = WaitingCtx {
        thread_id: &t,
        turn_id: "turn",
        native_item_id: "native",
        request_id: &r,
        ordinal: 1,
        now_ms: 0,
    };
    let options = json!([{"label": "Yes", "description": "Go"}]);
    let asked = questions(json!([
        {"id": "a", "header": "h", "question": "q", "isOther": true, "options": options},
        {"id": "b", "header": "h", "question": "q", "options": options, "isSecret": true},
        {"id": "c", "header": "h", "question": "q", "options": null}
    ]));
    assert_eq!(
        asked.iter().map(|q| q.is_secret).collect::<Vec<_>>(),
        [false, true, false]
    );
    let (item, _) = user_input_item(&ctx, &asked, false);
    let TurnItemBody::UserInputRequest { questions, .. } = &item.body else {
        panic!("{item:?}")
    };
    assert_eq!(
        questions
            .iter()
            .map(|q| q.allow_custom_answer)
            .collect::<Vec<_>>(),
        // Without choices the text field is the only way to answer.
        [Some(true), Some(false), Some(true)]
    );
}
