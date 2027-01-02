// discipline-allow: test-bloat-ratio pinned JSON schema and wire contract integration tests
mod support;

use goat2_contracts::{ModelSelection, ProviderInstanceId, ProviderOptionDescriptor};
use goat2_engine_api::service_tier_policy::{
    ERR_SERVICE_TIER_POLICY_DENIED, is_priority_tier_disallowed_model,
    normalize_saved_model_selection, validate_model_selection,
};
use goat2_engine_codex::probe::model_from_codex;
use goat2_engine_codex::protocol::client::{
    GatewayOAuthLoginParams, GatewayOAuthReadParams, GatewayOAuthStatus, GatewayOAuthTarget,
    ThreadOpenResponse, ThreadOptions, ThreadStatusWire, TurnStartResponse,
};
use goat2_engine_codex::protocol::server::{
    CommandDecision, Notification, ParsedRequest, ServerRequest, ThreadItem, parse_notification,
    parse_server_request,
};
use goat2_engine_codex::protocol::{
    Incoming, RpcId, methods, notification_frame, parse_incoming, request_frame,
};
use goat2_engine_codex::runtime;
use serde_json::{Value, json};
use support::schema::SchemaBook;

#[test]
fn classifies_the_four_frame_kinds() {
    assert!(matches!(
        parse_incoming(r#"{"id":1,"result":{"ok":true}}"#).unwrap(),
        Incoming::Response {
            id: RpcId::Int(1),
            ..
        }
    ));
    assert!(matches!(
        parse_incoming(r#"{"id":"a","error":{"code":-1,"message":"no"}}"#).unwrap(),
        Incoming::Error {
            id: RpcId::Str(_),
            ..
        }
    ));
    assert!(matches!(
        parse_incoming(r#"{"method":"turn/started","params":{}}"#).unwrap(),
        Incoming::Notification { .. }
    ));
    assert!(matches!(
        parse_incoming(r#"{"id":0,"method":"item/tool/call","params":{}}"#).unwrap(),
        Incoming::Request {
            id: RpcId::Int(0),
            ..
        }
    ));
    assert!(parse_incoming("{not json").is_err());
    assert!(parse_incoming("[1]").is_err());
}

#[test]
fn frames_carry_no_jsonrpc_member() {
    let request = request_frame(&RpcId::Int(3), "turn/start", json!({"threadId": "t"}));
    let notification = notification_frame("initialized", serde_json::Value::Null);
    assert!(request.get("jsonrpc").is_none());
    assert_eq!(notification, json!({"method": "initialized"}));
}

#[test]
fn unknown_notifications_and_bad_params_are_skippable() {
    assert_eq!(
        parse_notification("thread/compacted", json!({})),
        Notification::Unknown {
            method: "thread/compacted".into()
        }
    );
    // A known method whose params do not decode is Malformed (rate limits need rateLimits).
    assert!(matches!(
        parse_notification("account/rateLimits/updated", json!({})),
        Notification::Malformed { .. }
    ));
    assert!(matches!(
        parse_notification("turn/started", json!({"threadId": 5})),
        Notification::Malformed { .. }
    ));
}

#[test]
fn unknown_item_types_and_extra_fields_decode() {
    let item: ThreadItem = serde_json::from_value(json!({"type": "hologram", "id": "x"})).unwrap();
    assert_eq!(item, ThreadItem::Unknown);
    let item: ThreadItem = serde_json::from_value(json!({
        "type": "agentMessage", "id": "msg_1", "text": "hi", "phase": "final_answer", "brandNew": {"a": 1}
    }))
    .unwrap();
    assert_eq!(item.id(), Some("msg_1"));
    let opened: ThreadOpenResponse = serde_json::from_value(json!({
        "thread": {"id": "t1", "status": {"type": "active", "activeFlags": ["waitingOnApproval"]}, "future": true},
        "model": "m", "somethingNew": [1, 2]
    }))
    .unwrap();
    assert!(opened.thread.status.unwrap().is_active());
    let other: ThreadStatusWire = serde_json::from_value(json!({"type": "hibernating"})).unwrap();
    assert_eq!(other, ThreadStatusWire::Other);
    let turn: TurnStartResponse =
        serde_json::from_value(json!({"turn": {"id": "u1", "status": "inProgress", "items": []}}))
            .unwrap();
    assert_eq!(turn.turn.id, "u1");
}

#[test]
fn server_requests_decode_or_are_unknown() {
    let parsed = parse_server_request(
        "item/commandExecution/requestApproval",
        json!({
            "threadId": "t", "turnId": "u", "itemId": "exec-1", "startedAtMs": 1,
            "command": "touch x",
            "availableDecisions": ["accept", {"acceptWithExecpolicyAmendment": {"execpolicy_amendment": ["touch"]}}, {"futureShape": 1}, "cancel"]
        }),
    );
    let ParsedRequest::Known(request) = parsed else {
        panic!("expected a command approval, got {parsed:?}")
    };
    let ServerRequest::CommandApproval(params) = *request else {
        panic!("expected a command approval")
    };
    let decisions = params.available_decisions.unwrap();
    assert_eq!(decisions[0], CommandDecision::Accept);
    assert_eq!(
        decisions[1],
        CommandDecision::AcceptWithExecpolicyAmendment {
            execpolicy_amendment: vec!["touch".into()]
        }
    );
    assert!(matches!(decisions[2], CommandDecision::Other(_)));
    assert_eq!(
        decisions[1].to_value(),
        json!({"acceptWithExecpolicyAmendment": {"execpolicy_amendment": ["touch"]}})
    );
    assert_eq!(
        parse_server_request("item/tool/call", json!({})),
        ParsedRequest::Unknown
    );
    assert!(matches!(
        parse_server_request("item/fileChange/requestApproval", json!({"threadId": 1})),
        ParsedRequest::Malformed(_)
    ));
}

#[test]
fn codex_catalog_and_wire_pin_default_and_validate_against_schema() {
    let mut book = SchemaBook::load();
    for raw_model in [
        "gpt-6.3-astra",
        "openai/GPT-6.3-Astra",
        "openai.gpt-6.3-astra",
    ] {
        assert!(is_priority_tier_disallowed_model(raw_model));
        let entry = json!({
            "id": raw_model, "model": raw_model, "displayName": "GPT-6.3-Astra",
            "description": "Guarded model", "hidden": false, "isDefault": false,
            "defaultReasoningEffort": "high",
            "supportedReasoningEfforts": [{"reasoningEffort": "high", "description": "High"}],
            "defaultServiceTier": "priority",
            "serviceTiers": [
                {"id": "priority", "name": "Priority", "description": "Fast"},
                {"id": "fast", "name": "Fast", "description": "Fast"},
                {"id": "ultrafast", "name": "Ultrafast", "description": "Ultra"},
                {"id": "flex", "name": "Flex", "description": "Batch"}
            ],
            "additionalSpeedTiers": ["fast", "ultrafast"]
        });
        let caps = model_from_codex(&entry)
            .expect("parsed")
            .capabilities
            .expect("caps");
        assert_eq!(caps.supports_fast_mode, None);
        let tier = caps
            .option_descriptors
            .expect("descs")
            .into_iter()
            .find_map(|d| match d {
                ProviderOptionDescriptor::Select {
                    id,
                    options,
                    current_value,
                    ..
                } if id == "serviceTier" => Some((options, current_value)),
                _ => None,
            })
            .expect("serviceTier descriptor");
        assert_eq!(tier.1.as_deref(), Some("default"));
        assert_eq!(
            tier.0.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            vec!["default", "flex"]
        );
        assert_eq!(tier.0[0].is_default, Some(true));
    }

    let sel = ModelSelection {
        instance_id: ProviderInstanceId::new("codex"),
        model: "openai/GPT-6.3-Astra".into(),
        options: None,
    };
    assert_eq!(runtime::service_tier(&sel).as_deref(), Some("default"));
    let opts = ThreadOptions {
        model: Some(sel.model.clone()),
        service_tier: runtime::service_tier(&sel),
        cwd: "/tmp/goat2".into(),
        ..Default::default()
    };
    for (method, params) in [
        (
            methods::THREAD_START,
            serde_json::to_value(opts.start_params()).unwrap(),
        ),
        (
            methods::THREAD_RESUME,
            serde_json::to_value(opts.resume_params("01a22232-ada4-7c81-9bb6-b71d391de842"))
                .unwrap(),
        ),
        (
            methods::THREAD_FORK,
            serde_json::to_value(opts.fork_params("01a22232-ada4-7c81-9bb6-b71d391de842")).unwrap(),
        ),
    ] {
        assert_eq!(params["serviceTier"], json!("default"));
        let frame = request_frame(&RpcId::Int(1), method, params);
        book.validate("ClientRequest", &frame)
            .unwrap_or_else(|e| panic!("{method}: {e}"));
    }

    let mut legacy = ModelSelection {
        instance_id: ProviderInstanceId::new("codex"),
        model: "gpt-6.3-astra".into(),
        options: Some(vec![
            goat2_contracts::ProviderOptionSelection {
                id: "serviceTier".into(),
                value: goat2_contracts::ProviderOptionSelectionValue::Text("priority".into()),
            },
            goat2_contracts::ProviderOptionSelection {
                id: "fastMode".into(),
                value: goat2_contracts::ProviderOptionSelectionValue::Flag(true),
            },
        ]),
    };
    assert_eq!(
        validate_model_selection(&legacy).unwrap_err().code,
        ERR_SERVICE_TIER_POLICY_DENIED
    );
    assert!(normalize_saved_model_selection(&mut legacy, false));
    assert!(validate_model_selection(&legacy).is_ok());
}

#[test]
fn gateway_oauth_and_auth_recovery_protocol_frames_match_pinned_schema() {
    let mut book = SchemaBook::load();
    let requests = [
        request_frame(
            &RpcId::Int(10),
            methods::ACCOUNT_GATEWAY_OAUTH_READ,
            serde_json::to_value(GatewayOAuthReadParams {
                model_provider: Some("enterprise-gw".into()),
            })
            .unwrap(),
        ),
        request_frame(
            &RpcId::Int(11),
            methods::ACCOUNT_GATEWAY_OAUTH_LOGIN,
            serde_json::to_value(GatewayOAuthLoginParams {
                device_auth: Some(true),
                model_provider: Some("enterprise-gw".into()),
                target: None,
            })
            .unwrap(),
        ),
        request_frame(
            &RpcId::Int(12),
            methods::ACCOUNT_GATEWAY_OAUTH_LOGIN,
            serde_json::to_value(GatewayOAuthLoginParams {
                device_auth: Some(false),
                model_provider: None,
                target: Some(GatewayOAuthTarget::ConfigServer),
            })
            .unwrap(),
        ),
        request_frame(
            &RpcId::Int(13),
            methods::ACCOUNT_GATEWAY_OAUTH_CANCEL,
            Value::Null,
        ),
    ];
    for frame in requests {
        book.validate("ClientRequest", &frame)
            .unwrap_or_else(|e| panic!("{}: {e}", frame["method"]));
    }

    let changed = json!({
        "method": methods::ACCOUNT_GATEWAY_OAUTH_CHANGED,
        "params": { "providerId": "enterprise-gw", "status": "started", "authUrl": "https://auth.example.com/oauth", "loginId": "login-1", "error": null }
    });
    book.validate("ServerNotification", &changed)
        .expect("gatewayOAuth/changed");
    match parse_notification(
        methods::ACCOUNT_GATEWAY_OAUTH_CHANGED,
        changed["params"].clone(),
    ) {
        Notification::GatewayOAuthChanged(n) => {
            assert_eq!(
                (n.provider_id.as_str(), n.status, n.login_id.as_deref()),
                (
                    "enterprise-gw",
                    GatewayOAuthStatus::Started,
                    Some("login-1")
                )
            );
        }
        other => panic!("unexpected: {other:?}"),
    }

    for method in [
        methods::MODEL_PROVIDER_AUTH_RECOVERY_STARTED,
        methods::MODEL_PROVIDER_AUTH_RECOVERY_COMPLETED,
    ] {
        let notif = json!({"method": method, "params": {"threadId": "thr-1", "turnId": "turn-1", "provider": "enterprise-gw", "message": "Refreshing"}});
        book.validate("ServerNotification", &notif)
            .unwrap_or_else(|e| panic!("{method}: {e}"));
        assert_eq!(
            parse_notification(method, notif["params"].clone()).turn_id(),
            Some("turn-1")
        );
    }
    assert!(matches!(
        parse_notification(methods::MODEL_LIST_CHANGED, json!({ "modelProvider": "openai" })),
        Notification::ModelListChanged(n) if n.model_provider.as_deref() == Some("openai")
    ));
}

#[test]
fn terminal_resume_strips_fast_pins_default_and_rejects_priority_for_guarded_model() {
    use goat2_contracts::{EngineConfig, EngineDriver, EngineRef, RuntimeMode};
    use goat2_engine_api::{EngineError, EngineFactory, ProviderTarget};
    use goat2_engine_codex::{CodexEngineFactory, CodexEngineOptions};

    let factory = CodexEngineFactory::new(CodexEngineOptions {
        extra_args: vec!["--fast".into(), "-c".into(), "service_tier=\"fast\"".into()],
        ..CodexEngineOptions::default()
    });
    let target = ProviderTarget {
        instance_id: ProviderInstanceId::new("codex"),
        launch: None,
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    };
    let eref = EngineRef {
        driver: EngineDriver::Codex,
        id: "thr-1".into(),
    };
    let sel = |options| ModelSelection {
        instance_id: ProviderInstanceId::new("codex"),
        model: "gpt-6.3-astra".into(),
        options,
    };
    let mut cfg = EngineConfig {
        provider_instance_id: ProviderInstanceId::new("codex"),
        model_selection: sel(None),
        runtime_mode: RuntimeMode::FullAccess,
        interaction_mode: None,
        cwd: "/tmp".into(),
        additional_workspace_roots: None,
    };
    let launch = factory
        .terminal_resume(&target, &eref, &cfg)
        .expect("allowed");
    let args: Vec<_> = launch
        .args
        .iter()
        .map(|s| s.to_string_lossy().into_owned())
        .collect();
    assert!(!args.iter().any(|a| a == "--fast"), "{args:?}");
    assert!(
        args.windows(2)
            .any(|w| w == ["-c", "service_tier=\"default\""]),
        "{args:?}"
    );
    cfg.model_selection = sel(Some(vec![goat2_contracts::ProviderOptionSelection {
        id: "serviceTier".into(),
        value: goat2_contracts::ProviderOptionSelectionValue::Text("priority".into()),
    }]));
    assert!(matches!(
        factory.terminal_resume(&target, &eref, &cfg),
        Err(EngineError::NotAllowed(_))
    ));
}
