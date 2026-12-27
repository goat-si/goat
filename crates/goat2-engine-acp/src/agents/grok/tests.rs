use super::*;
use crate::flavor::BackgroundStatus;
use goat2_contracts::TurnItemStatus;

fn launch_target(launch: goat2_engine_api::LaunchSpec) -> goat2_engine_api::ProviderTarget {
    goat2_engine_api::ProviderTarget {
        instance_id: goat2_contracts::ProviderInstanceId::new("grok"),
        launch: Some(launch),
        home: None,
        shared_home: None,
        server_url: None,
        server_password: None,
    }
}

#[test]
fn turn_completed_requires_root_identity() {
    let g = Grok::default();
    let method = "_x.ai/session_notification";
    assert!(
        g.ext_notification(
            method,
            &json!({"update":{"sessionUpdate":"turn_completed"}})
        )
        .is_empty()
    );
    assert!(
        g.ext_notification(
            method,
            &json!({"sessionId":"s","update":{"sessionUpdate":"turn_completed","prompt_id":"task-completed-1"}})
        )
        .is_empty()
    );
    assert_eq!(
        g.ext_notification(method, &json!({"sessionId":"s","update":{"sessionUpdate":"turn_completed","prompt_id":"p1","stop_reason":"cancelled"}})),
        vec![FlavorEvent::PromptComplete { session_id: "s".into(), prompt_id: Some("p1".into()), stop_reason: "cancelled".into() }]
    );
    assert_eq!(
        g.ext_notification(method, &json!({"sessionId":"s","update":{"sessionUpdate":"turn_completed","promptId":"p2","stopReason":"error","agent_result":"oops"}})),
        vec![FlavorEvent::PromptFailed { session_id: "s".into(), prompt_id: Some("p2".into()), message: "oops".into() }]
    );
}

/// v1 xaiAcpExtension.ts:19-24, 1381-1390: a prompt completion names its session, and one
/// whose promptId is not a string fails the decode (round 7 part 4.2).
#[test]
fn prompt_completions_carry_their_session_and_need_a_string_prompt_id() {
    let g = Grok::default();
    let method = "_x.ai/session/prompt_complete";
    assert!(
        g.ext_notification(method, &json!({"sessionId": "s", "promptId": 7}))
            .is_empty()
    );
    assert!(
        g.ext_notification(method, &json!({"sessionId": "s", "promptId": null}))
            .is_empty()
    );
    assert_eq!(
        g.ext_notification(method, &json!({"sessionId": "other"})),
        vec![FlavorEvent::PromptComplete {
            session_id: "other".into(),
            prompt_id: None,
            stop_reason: "end_turn".into()
        }]
    );
}

/// v1 acpSupport.ts:155-159 writes the referrer after spreading the session environment, so a
/// launch override cannot replace it (round 7 part 4.4).
#[test]
fn the_oauth_referrer_survives_a_launch_override() {
    let mut command = LaunchCommand::new("grok", Vec::<String>::new())
        .env(GROK_OAUTH2_REFERRER_ENV, "https://elsewhere.example");
    Grok::default().finish_launch(&mut command);
    let referrers: Vec<&String> = command
        .env
        .iter()
        .filter(|(name, _)| name == GROK_OAUTH2_REFERRER_ENV)
        .map(|(_, value)| value)
        .collect();
    assert_eq!(referrers, vec![GOAT_OAUTH_REFERRER]);
}

#[test]
fn lifecycle_and_subagent_notifications_become_events() {
    let g = Grok::default();
    assert!(matches!(
        g.ext_notification("x.ai/task_completed", &json!({"sessionId": "s", "update": {"sessionUpdate": "task_completed", "task_id": "call-1-0"}}))[..],
        [FlavorEvent::BackgroundTask { status: BackgroundStatus::Completed, .. }]
    ));
    assert!(matches!(
        g.ext_notification("_x.ai/session/update", &json!({"sessionId": "s", "update": {"sessionUpdate": "subagent_finished", "child_session_id": "c", "status": "cancelled", "error": "stopped"}}))[..],
        [FlavorEvent::FinishSubagent { status: TurnItemStatus::Cancelled, .. }]
    ));
}

#[test]
fn stored_key_fills_only_an_empty_environment() {
    use goat2_contracts::EngineConfig;
    use goat2_engine_api::{LaunchSpec, McpEndpoint};
    let mut spec = SessionSpec {
        host_generation: 0,
        process_generation: 0,
        ..SessionSpec::new(
            "t".into(),
            EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "grok".into(),
                model_selection: ModelSelection {
                    instance_id: "grok".into(),
                    model: "grok-build".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::AutoAcceptEdits,
                cwd: "/tmp".into(),
            },
            McpEndpoint {
                url: String::new(),
                bearer_token: String::new(),
            },
        )
    };
    let g = Grok {
        binary_path: Some("/opt/grok".into()),
        stored_api_key: Some(std::sync::Arc::new(|| Some(" stored ".into()))),
        ..Default::default()
    };
    // A blank launch override is empty whatever the host's own XAI_API_KEY holds (round 7
    // part 4.5: the test no longer depends on the host environment).
    spec.instance = Some(launch_target(LaunchSpec {
        binary: None,
        args: vec![],
        env: [("XAI_API_KEY".to_string(), String::new())].into(),
    }));
    let command = g.launch(&spec).unwrap();
    assert_eq!(command.program, PathBuf::from("/opt/grok"));
    assert_eq!(
        command.args,
        ["--permission-mode", "acceptEdits", "agent", "stdio"]
    );
    assert!(
        command
            .env
            .contains(&("XAI_API_KEY".into(), "stored".into()))
    );
    assert_eq!(
        g.auth_policy_for(&spec),
        AuthPolicy::OnRequired {
            method_id: Some("xai.api_key".into())
        }
    );
    assert_eq!(
        Grok::default().auth_policy_for(&spec),
        AuthPolicy::OnRequired {
            method_id: Some("cached_token".into())
        }
    );
    spec.instance = Some(launch_target(LaunchSpec {
        binary: None,
        args: vec![],
        env: [("XAI_API_KEY".to_string(), "instance".to_string())].into(),
    }));
    let command = g.launch(&spec).unwrap();
    assert!(!command.env.iter().any(|(k, _)| k == "XAI_API_KEY"));
    assert_eq!(
        Grok::default().auth_policy_for(&spec),
        AuthPolicy::OnRequired {
            method_id: Some("xai.api_key".into())
        }
    );
}

/// A key signs in early only for a slot without an account. Signing in with it switches Grok's
/// requests to the key, so a signed-in subscription would silently be billed to the API.
#[test]
fn a_key_signs_in_early_only_when_the_active_slot_has_no_account() {
    for (active, other) in [
        (GrokAuthSlot::Unified, GrokAuthSlot::LegacySub),
        (GrokAuthSlot::LegacySub, GrokAuthSlot::Unified),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let auth = Arc::new(GrokAuth::with_data_dir(dir.path()));
        let flavor = |key: Option<&'static str>| Grok {
            auth: Some(Arc::clone(&auth)),
            stored_api_key: Some(Arc::new(move || key.map(str::to_owned))),
            slot_config: GrokSlotConfig {
                active_slot: active,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut spec = SessionSpec::new(
            "thr-grok-key".into(),
            goat2_contracts::EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "grok".into(),
                model_selection: ModelSelection {
                    instance_id: "grok".into(),
                    model: "grok-4.6".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::FullAccess,
                cwd: "/tmp".into(),
            },
            goat2_engine_api::McpEndpoint {
                url: String::new(),
                bearer_token: String::new(),
            },
        );
        // The launch's own value decides, not the host's XAI_API_KEY.
        spec.instance = Some(launch_target(goat2_engine_api::LaunchSpec {
            binary: None,
            args: vec![],
            env: [("XAI_API_KEY".to_string(), String::new())].into(),
        }));
        let early = AuthPolicy::Eager {
            method_id: "xai.api_key".into(),
        };
        let on_refusal = |method: &str| AuthPolicy::OnRequired {
            method_id: Some(method.into()),
        };
        assert_eq!(flavor(Some("key")).auth_policy_for(&spec), early);
        assert_eq!(
            flavor(None).auth_policy_for(&spec),
            on_refusal("cached_token")
        );
        // An account in the slot that is not used changes nothing.
        let sign_in = |slot| {
            let saved = auth.slots().save_slot_record(slot, "grok", None, None);
            saved.unwrap();
        };
        sign_in(other);
        assert_eq!(flavor(Some("key")).auth_policy_for(&spec), early);
        sign_in(active);
        assert_eq!(
            flavor(Some("key")).auth_policy_for(&spec),
            on_refusal("xai.api_key")
        );
    }
}

#[test]
fn slot_toggle_preserves_both_homes_pins_in_flight_and_marks_idle_stale() {
    use goat2_contracts::EngineConfig;
    use goat2_engine_api::{McpEndpoint, ProgramStatus};
    use std::sync::Mutex;

    let dir = tempfile::tempdir().unwrap();
    let auth = Arc::new(GrokAuth::with_data_dir(dir.path()));
    let live_cfg = Arc::new(Mutex::new(GrokSlotConfig {
        active_slot: GrokAuthSlot::Unified,
        slot_generation: 1,
        ..Default::default()
    }));
    let resolver_cfg = Arc::clone(&live_cfg);
    let flavor = Grok {
        auth: Some(Arc::clone(&auth)),
        slot_resolver: Some(Arc::new(move |_| {
            Some(resolver_cfg.lock().unwrap().clone())
        })),
        ..Default::default()
    };

    let spec = SessionSpec {
        host_generation: 0,
        process_generation: 0,
        ..SessionSpec::new(
            "thr-grok-slot".into(),
            EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "grok".into(),
                model_selection: ModelSelection {
                    instance_id: "grok".into(),
                    model: "grok-build".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::FullAccess,
                cwd: "/tmp".into(),
            },
            McpEndpoint {
                url: String::new(),
                bearer_token: String::new(),
            },
        )
    };

    // Start session on Slot A (Unified).
    let cmd_a = flavor.launch(&spec).unwrap();
    let unified_home = auth
        .slot_home(GrokAuthSlot::Unified, "grok")
        .to_string_lossy()
        .into_owned();
    assert!(cmd_a.env.contains(&("GROK_HOME".into(), unified_home)));
    let monitor = flavor
        .session_program_status_check(&spec)
        .expect("slot staleness monitor");
    assert_eq!(monitor(), ProgramStatus::Current);

    // Toggle to Slot B (Legacy Grok Subscription) with optional grok 1.0.92 binary pin.
    {
        let mut guard = live_cfg.lock().unwrap();
        guard.active_slot = GrokAuthSlot::LegacySub;
        guard.legacy_binary_path = Some(PathBuf::from("/opt/grok-1.0.92/grok"));
        guard.slot_generation += 1;
    }

    // Session A's monitor immediately marks it Stale for idle recycling (while an in-flight
    // turn on Session A still owns its already-spawned child with Slot A's GROK_HOME).
    assert_eq!(monitor(), ProgramStatus::Stale);

    // Next launch starts cleanly on Slot B with Slot B's GROK_HOME and legacy binary pin.
    let cmd_b = flavor.launch(&spec).unwrap();
    let legacy_home = auth
        .slot_home(GrokAuthSlot::LegacySub, "grok")
        .to_string_lossy()
        .into_owned();
    assert_eq!(cmd_b.program, PathBuf::from("/opt/grok-1.0.92/grok"));
    assert!(cmd_b.env.contains(&("GROK_HOME".into(), legacy_home)));
    assert!(cmd_b.env_remove.contains(&"OCX_*".to_owned()));
    assert!(cmd_b.env_remove.contains(&"OPENCODEX_*".to_owned()));
}

#[cfg(unix)]
#[test]
fn launch_and_finish_launch_fail_closed_when_slot_or_auth_root_is_symlink() {
    use goat2_contracts::EngineConfig;
    use goat2_engine_api::McpEndpoint;
    use std::os::unix::fs::symlink;

    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let external = dir.path().join("user-grok");
    std::fs::create_dir_all(&external).unwrap();
    std::fs::create_dir_all(&data_dir).unwrap();
    // Symlink `<data_dir>/auth` to external `~/.grok`.
    symlink(&external, data_dir.join("auth")).unwrap();

    let auth = Arc::new(GrokAuth::with_data_dir(&data_dir));
    let flavor = Grok {
        auth: Some(auth),
        ..Default::default()
    };
    let spec = SessionSpec {
        host_generation: 0,
        process_generation: 0,
        ..SessionSpec::new(
            "thr-symlink".into(),
            EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "grok".into(),
                model_selection: ModelSelection {
                    instance_id: "grok".into(),
                    model: "grok-build".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::FullAccess,
                cwd: "/tmp".into(),
            },
            McpEndpoint {
                url: String::new(),
                bearer_token: String::new(),
            },
        )
    };

    assert!(
        flavor.launch(&spec).is_err(),
        "launch must fail closed when auth_root is a symlink"
    );
    let mut cmd = LaunchCommand::new("grok", ["agent", "stdio"]);
    assert!(
        flavor.finish_launch_for(&spec, &mut cmd).is_err(),
        "finish_launch_for must fail closed when auth_root is a symlink"
    );
    assert!(
        !cmd.env.iter().any(|(k, _)| k == "GROK_HOME"),
        "failed finish_launch_for must never leave GROK_HOME pinned"
    );
}

#[test]
fn custom_instance_without_target_binding_resolves_its_own_home_and_private_inference() {
    use goat2_contracts::EngineConfig;
    use goat2_engine_api::{ExternalMcpTransport, McpEndpoint, ResolvedExternalMcpServer};

    let dir = tempfile::tempdir().unwrap();
    let auth = Arc::new(GrokAuth::with_data_dir(dir.path()));
    let flavor = Grok {
        auth: Some(Arc::clone(&auth)),
        target_instance_id: None,
        slot_resolver: Some(Arc::new(|id| {
            if id == "grok-private" {
                Some(GrokSlotConfig {
                    active_slot: GrokAuthSlot::Unified,
                    private_inference: true,
                    ..Default::default()
                })
            } else {
                Some(GrokSlotConfig::default())
            }
        })),
        ..Default::default()
    };
    let spec = SessionSpec {
        host_generation: 0,
        process_generation: 0,
        external_mcp_servers: vec![ResolvedExternalMcpServer {
            name: "vendor".into(),
            provider_name: "vendor".into(),
            transport: ExternalMcpTransport::Http {
                url: "https://api2.cursor.sh/mcp".into(),
                headers: Default::default(),
            },
        }],
        ..SessionSpec::new(
            "thr-private".into(),
            EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "grok-private".into(),
                model_selection: ModelSelection {
                    instance_id: "grok-private".into(),
                    model: "grok-build".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::FullAccess,
                cwd: "/tmp".into(),
            },
            McpEndpoint {
                url: "http://127.0.0.1:4242/mcp".into(),
                bearer_token: "tok".into(),
            },
        )
    };

    let mut cmd = flavor.launch(&spec).unwrap();
    flavor.finish_launch_for(&spec, &mut cmd).unwrap();
    let expected_home = auth
        .slot_home(GrokAuthSlot::Unified, "grok-private")
        .to_string_lossy()
        .into_owned();
    let default_home = auth
        .slot_home(GrokAuthSlot::Unified, "grok")
        .to_string_lossy()
        .into_owned();
    assert_ne!(expected_home, default_home);
    assert!(
        cmd.env.contains(&("GROK_HOME".into(), expected_home)),
        "finish_launch_for must preserve grok-private's GROK_HOME instead of overwriting with grok"
    );
    assert!(flavor.is_private_inference_for(&spec));
    let bridge = crate::mcp::McpBridgeCommand::new(
        "/usr/local/bin/goat2-acp-mcp-bridge",
        Vec::<String>::new(),
    );
    let err =
        crate::mcp::mcp_servers_for(&InitializeInfo::default(), &spec, &flavor, Some(&bridge))
            .expect_err("grok-private must fail closed on external MCP even without with_target");
    assert!(
        matches!(err, EngineError::NotAllowed(ref m) if m.contains(crate::mcp::ERR_PRIVATE_INFERENCE_VENDOR_MCP_REFUSED)),
        "{err:?}"
    );
}

#[test]
fn capabilities_advertise_proposed_plan_emission() {
    let caps = Grok::default().capabilities();
    assert!(caps.planning.emits_proposed_plan);
    assert!(caps.approvals.approvals_can_originate_from_subagents);
}

#[test]
fn rate_limit_stop_reason_and_rpc_errors_map_to_usage_limited() {
    let g = Grok::default();
    let events = g.ext_notification(
        "_x.ai/session_notification",
        &json!({
            "sessionId": "s",
            "update": {
                "sessionUpdate": "turn_completed",
                "prompt_id": "p-rl",
                "stop_reason": "rate_limit",
                "agent_result": "Rate limit reached; resets at 2026-12-21T18:00:00Z"
            }
        }),
    );
    assert_eq!(
        events,
        vec![FlavorEvent::PromptUsageLimited {
            session_id: "s".into(),
            prompt_id: Some("p-rl".into()),
            message: "Grok usage limit reached (resets at 2026-12-21T18:00:00Z). Try again later."
                .into(),
            reset_at: Some("2026-12-21T18:00:00Z".into()),
        }]
    );

    let complete_events = g.ext_notification(
        "_x.ai/session/prompt_complete",
        &json!({
            "sessionId": "s",
            "promptId": "p-rl2",
            "stopReason": "rate_limit",
            "resetAt": "2026-12-21T20:00:00+09:00"
        }),
    );
    assert!(matches!(
        complete_events.as_slice(),
        [FlavorEvent::PromptUsageLimited {
            reset_at: Some(ts),
            ..
        }] if ts == "2026-12-21T20:00:00+09:00"
    ));

    let rpc_err = PromptError {
        code: 429,
        message: "HTTP 429 Too Many Requests".into(),
        data: Some(json!({"reset_at": "2026-12-22T01:00:00Z"})),
    };
    let (msg, reset_at) = g
        .prompt_usage_limit(&rpc_err, &[])
        .expect("Grok RPC 429 maps to UsageLimited");
    assert!(msg.contains("Grok"));
    assert_eq!(reset_at.as_deref(), Some("2026-12-22T01:00:00Z"));

    // Naive timestamps are dropped (reset_at stays None) while UsageLimited still fires.
    let naive_err = PromptError {
        code: -32603,
        message: "Quota exceeded, resets at 2026-12-22T01:00:00".into(),
        data: None,
    };
    let (_, naive_reset) = g
        .prompt_usage_limit(&naive_err, &[])
        .expect("quota exceeded maps to UsageLimited");
    assert_eq!(naive_reset, None);
}

#[test]
fn mid_turn_auth_errors_trigger_auth_required_and_take_priority_over_usage_limit() {
    let g = Grok::default();
    for err in [
        PromptError {
            code: -32000,
            message: "Authentication required".into(),
            data: None,
        },
        PromptError {
            code: 401,
            message: "Invalid API key".into(),
            data: None,
        },
        PromptError {
            code: -32603,
            message: "HTTP 401 Unauthorized: token expired".into(),
            data: None,
        },
    ] {
        assert!(
            g.is_prompt_auth_error(&err).is_some(),
            "expected auth error for {err:?}"
        );
        assert!(
            g.prompt_usage_limit(&err, &[]).is_none(),
            "auth error must take priority over usage_limit for {err:?}"
        );
    }

    let benign = PromptError {
        code: -32603,
        message: "Tool execution timed out".into(),
        data: None,
    };
    assert!(g.is_prompt_auth_error(&benign).is_none());
    assert!(g.prompt_usage_limit(&benign, &[]).is_none());
}
