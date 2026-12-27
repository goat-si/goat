//! Tests for discovery and query ranking.

use super::*;
use goat2_contracts::{RunId, ThreadId, ThreadKind};

fn test_caller(kind: ThreadKind) -> api::Caller {
    api::Caller {
        process_generation: 1,
        thread_id: ThreadId::from("thr-test"),
        run_id: RunId::from("run-test"),
        kind,
    }
}

#[test]
fn stop_word_stripping_tracks_ignored_and_falls_back_when_all_stop_words() {
    let (kept, ignored) = parse_query_tokens("send a message to a thread!");
    assert_eq!(kept, vec!["send", "message", "thread"]);
    assert_eq!(ignored, vec!["a", "to"]);

    let (kept_all_stop, ignored_all_stop) = parse_query_tokens("to be or is it");
    assert_eq!(kept_all_stop, vec!["to", "be", "or", "is", "it"]);
    assert!(ignored_all_stop.is_empty());

    let (dotted, _) = parse_query_tokens("screen.run");
    assert_eq!(dotted, vec!["screen", "run"]);
}

#[test]
fn tfidf_ranks_thread_send_first_for_send_a_message_to_a_thread() {
    let caller = test_caller(ThreadKind::Bot);
    let res = describe(
        &json!({"query": "send a message to a thread"}),
        &caller,
        true,
        false,
    );
    let val = serde_json::to_value(res).unwrap();
    assert_eq!(val["status"], "ok");
    assert_eq!(val["value"]["mode"], "all");
    let entries = val["value"]["entries"].as_array().unwrap();
    assert_eq!(entries[0]["path"], "thread.send", "{entries:?}");
    assert_eq!(entries[0]["match"], "all");
    assert_eq!(val["value"]["coverage"]["ignoredWords"], json!(["a", "to"]));
}

#[test]
fn multi_tier_retention_keeps_exact_all_and_partial_in_order() {
    let caller = test_caller(ThreadKind::Bot);
    let res = describe(
        &json!({"query": "thread.send", "limit": 50}),
        &caller,
        true,
        false,
    );
    let val = serde_json::to_value(res).unwrap();
    assert_eq!(val["value"]["mode"], "exact");
    let entries = val["value"]["entries"].as_array().unwrap();
    assert_eq!(entries[0]["path"], "thread.send");
    assert_eq!(entries[0]["match"], "exact");
    assert!(entries.iter().any(|e| e["match"] == "all"));
    assert!(entries.iter().any(|e| e["match"] == "partial"));
    let tiers: Vec<u8> = entries
        .iter()
        .map(|e| match e["match"].as_str().unwrap() {
            "exact" => 0,
            "all" => 1,
            _ => 2,
        })
        .collect();
    assert!(
        tiers.windows(2).all(|w| w[0] <= w[1]),
        "non-monotonic tiers: {tiers:?}"
    );
    for entry in entries {
        assert!(entry["matchedWords"].is_array());
        assert!(entry["unmatchedWords"].is_array());
    }
}

#[test]
fn levenshtein_nearest_suggests_typos_and_hides_screen_when_incapable() {
    let all = Switches::all_for_tests();
    let send_near = nearest("thred.send", true, false, &all);
    assert_eq!(send_near.first().copied(), Some("thread.send"));
    let launch_near = nearest("thread.launc", true, false, &all);
    assert_eq!(launch_near.first().copied(), Some("thread.launch"));
    let screen_ok = nearest("screen.ru", true, false, &all);
    assert_eq!(screen_ok.first().copied(), Some("screen.run"));
    let screen_hidden = nearest("screen.ru", false, false, &all);
    assert!(!screen_hidden.contains(&"screen.run"));
}

#[test]
fn availability_and_coverage_reflect_caller_kind_and_screen_gate() {
    let bot = test_caller(ThreadKind::Bot);
    let worker = test_caller(ThreadKind::Worker);

    let bot_res = serde_json::to_value(describe(
        &json!({"query": "report result", "limit": 50}),
        &bot,
        false,
        false,
    ))
    .unwrap();
    let report_entry = bot_res["value"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["path"] == "thread.report_result")
        .expect("thread.report_result present");
    assert_eq!(report_entry["available"]["now"], false);
    assert_eq!(
        report_entry["available"]["reason"],
        "Only worker threads can report results."
    );
    assert_eq!(bot_res["value"]["coverage"]["unavailableToCaller"], 1);

    // An unrelated query ("memory forget") does not match screen.run or code.run -> notServed == 0.
    let unrelated = serde_json::to_value(describe(
        &json!({"query": "memory forget"}),
        &bot,
        false,
        false,
    ))
    .unwrap();
    assert_eq!(unrelated["value"]["coverage"]["notServed"], 0);

    let screen_hidden = serde_json::to_value(describe(
        &json!({"query": "screen cell"}),
        &bot,
        false,
        true,
    ))
    .unwrap();
    assert_eq!(screen_hidden["value"]["coverage"]["notServed"], 1);
    assert!(
        screen_hidden["value"]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|e| e["path"] != "screen.run")
    );

    let worker_res = serde_json::to_value(describe(
        &json!({"path": "thread.report_result"}),
        &worker,
        true,
        false,
    ))
    .unwrap();
    assert_eq!(
        worker_res["value"]["entry"]["available"],
        json!({"now": true})
    );
}

#[test]
fn proposal_availability_tracks_host_switch() {
    let caller = test_caller(ThreadKind::Bot);
    for path in ["bot.propose", "bot.proposals"] {
        for enabled in [false, true] {
            for detail in ["summary", "full"] {
                let result = serde_json::to_value(describe_with_proposals(
                    &json!({"path":path, "detail":detail}),
                    &caller,
                    true,
                    false,
                    &Switches {
                        slack: Default::default(),
                        discord: Default::default(),
                        telegram: Default::default(),
                        media: Default::default(),
                        proposals: enabled,
                        artifacts: true,
                        screen_tools: true,
                    },
                ))
                .unwrap();
                assert_eq!(result["value"]["entry"]["available"]["now"], enabled);
                if !enabled {
                    assert!(
                        result["value"]["entry"]["available"]["reason"]
                            .as_str()
                            .is_some_and(|s| !s.is_empty())
                    );
                }
            }
        }
    }
    let result = serde_json::to_value(describe_with_proposals(
        &json!({"query":"bot proposals", "limit":50}),
        &caller,
        true,
        false,
        &Switches {
            slack: Default::default(),
            discord: Default::default(),
            telegram: Default::default(),
            media: Default::default(),
            proposals: false,
            artifacts: true,
            screen_tools: true,
        },
    ))
    .unwrap();
    assert!(
        result["value"]["coverage"]["unavailableToCaller"]
            .as_u64()
            .unwrap()
            >= 1
    );
}

#[test]
fn describe_aliases_remote_host_refusal_and_bounds() {
    let caller = test_caller(ThreadKind::Bot);
    // Resource alone and resource+verb and name/tool aliases.
    let by_resource = serde_json::to_value(describe(
        &json!({"resource": "thread"}),
        &caller,
        true,
        false,
    ))
    .unwrap();
    assert_eq!(by_resource["value"]["depth"], "resource");
    assert_eq!(by_resource["value"]["resource"], "thread");

    let by_rv = serde_json::to_value(describe(
        &json!({"resource": "thread", "verb": "send"}),
        &caller,
        true,
        false,
    ))
    .unwrap();
    assert_eq!(by_rv["value"]["depth"], "path");
    assert_eq!(by_rv["value"]["entry"]["path"], "thread.send");

    let by_name = serde_json::to_value(describe(
        &json!({"name": "goat_thread_send", "tool": "thread.send"}),
        &caller,
        true,
        false,
    ))
    .unwrap();
    assert_eq!(by_name["value"]["entry"]["path"], "thread.send");

    // Conflicting aliases, lone verb, limit 0, and oversized query are refused.
    for bad in [
        json!({"path": "thread.send", "name": "thread.list"}),
        json!({"verb": "send"}),
        json!({"query": "thread", "limit": 0}),
        json!({"query": "thread", "limit": 51}),
        json!({"query": "send", "path": "no_such_resource"}),
        json!({"query": "a".repeat(MAX_QUERY_CHARS + 1)}),
    ] {
        let res = serde_json::to_value(describe(&bad, &caller, true, false)).unwrap();
        assert_eq!(res["error"]["reason"], "invalid_params", "{bad}: {res}");
    }

    // Remote describe is not routed yet, so goat_describe takes no host (MCP-D21): one is an
    // unknown argument instead of the local catalog answered as the remote one.
    let remote = serde_json::to_value(describe(
        &json!({"query": "thread", "host": "mac-studio"}),
        &caller,
        true,
        false,
    ))
    .unwrap();
    assert_eq!(remote["error"]["reason"], "invalid_params", "{remote}");
    assert!(
        entry("surface.describe").unwrap()["inputSchema"]["properties"]
            .get("host")
            .is_none()
    );
}

#[test]
fn tier1_describe_full_fits_under_antigravity_8kib_cap_for_all_entries() {
    let caller = test_caller(ThreadKind::Bot);
    let mut worst: (usize, String) = (0, String::new());
    let mut over_cap = Vec::new();
    for e in registry() {
        let path = e["path"].as_str().expect("path");
        let res = describe(
            &json!({"path": path, "detail": "full"}),
            &caller,
            true,
            true,
        );
        let wire = serde_json::to_string(&res).expect("serialize");
        if wire.len() > worst.0 {
            worst = (wire.len(), path.to_owned());
        }
        if wire.len() > 7_500 {
            over_cap.push((path.to_owned(), wire.len()));
        }
        // R1-L2: the opt-in outputSchema must fit too (project.* was truncated at 8 KiB).
        let with_output = serde_json::to_string(&describe(
            &json!({"path": path, "detail": "full", "includeOutputSchema": true}),
            &caller,
            true,
            true,
        ))
        .expect("serialize");
        if with_output.len() > 7_500 {
            over_cap.push((format!("{path} +outputSchema"), with_output.len()));
        }
        if path == "thread.launch" {
            // Room for the next argument: at 7,494 B one more word broke the cap.
            assert!(
                wire.len() <= 7_350,
                "thread.launch detail:full left under 150 B below the cap: {} B",
                wire.len()
            );
        }
        if path == "screen.run" {
            assert!(
                wire.len() <= 5_500,
                "screen.run default detail:full exceeded 5,500 B budget: {} B",
                wire.len()
            );
        }
    }
    assert!(
        over_cap.is_empty(),
        "goat_describe detail:full exceeded 7,500 B Antigravity safety ratchet (worst {} = {} B): {:?}",
        worst.1,
        worst.0,
        over_cap
    );
}

/// Wire text an Antigravity caller reads for a describe answer after the outbound cap.
fn antigravity_wire(result: SurfaceResult) -> (String, Value) {
    let cap = super::super::ANTIGRAVITY_MCP_RESULT_MAX_BYTES;
    let out = super::super::tool_result_with_cap(fit_described_paths_to_cap(result, cap), cap)
        .expect("tool result");
    let content = serde_json::to_value(&out.content).expect("content");
    let text = content[0]["text"].as_str().expect("text").to_owned();
    let value = serde_json::from_str(&text).expect("json");
    (text, value)
}

#[test]
fn paths_describe_over_the_antigravity_cap_defers_whole_entries_instead_of_truncating() {
    let caller = test_caller(ThreadKind::Bot);
    let requested = ["project.update", "project.create", "thread.read"];
    let raw = describe(
        &json!({"paths": requested, "detail": "full", "includeOutputSchema": true}),
        &caller,
        true,
        true,
    );
    let raw_bytes = serde_json::to_string(&raw).expect("serialize").len();
    assert!(
        raw_bytes > super::super::ANTIGRAVITY_MCP_RESULT_MAX_BYTES,
        "fixture must exceed the 8 KiB cap: {raw_bytes} B"
    );
    let (text, wire) = antigravity_wire(raw);
    assert!(wire.get("truncated").is_none(), "truncated preview: {text}");
    assert!(text.len() <= super::super::ANTIGRAVITY_MCP_RESULT_MAX_BYTES);
    let value = &wire["value"];
    let kept: Vec<&str> = value["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .map(|e| e["path"].as_str().expect("path"))
        .collect();
    let deferred: Vec<&str> = value["deferred"]
        .as_array()
        .expect("deferred")
        .iter()
        .map(|p| p.as_str().expect("path"))
        .collect();
    assert_eq!(kept.first(), Some(&"project.update"), "{text}");
    assert!(deferred.contains(&"project.create"), "{text}");
    let mut seen: Vec<&str> = requested
        .iter()
        .copied()
        .filter(|p| kept.contains(p) || deferred.contains(p))
        .collect();
    seen.dedup();
    assert_eq!(seen, requested, "every requested path is kept or deferred");
    assert_eq!(kept.len() + deferred.len(), requested.len());
    for entry in value["entries"].as_array().expect("entries") {
        assert!(entry["outputSchema"].is_object(), "kept entries stay whole");
    }
    let next = value["next"].as_str().expect("next hint");
    assert!(next.contains("deferred"), "{next}");
}

#[test]
fn paths_describe_fitting_or_single_oversized_stays_unchanged() {
    let caller = test_caller(ThreadKind::Bot);
    let cap = super::super::ANTIGRAVITY_MCP_RESULT_MAX_BYTES;
    for args in [
        json!({"paths": ["thread.read", "thread.send"], "detail": "full"}),
        json!({"paths": ["screen.run"], "detail": "full", "topic": "all"}),
        json!({"path": "project.update", "detail": "full", "includeOutputSchema": true}),
    ] {
        let raw = describe(&args, &caller, true, true);
        let before = serde_json::to_string(&raw).expect("serialize");
        let after =
            serde_json::to_string(&fit_described_paths_to_cap(raw, cap)).expect("serialize");
        assert_eq!(before, after, "{args}");
    }
}

#[test]
fn tier1_circuit_key_remote_host_paths_advertise_host_in_schema() {
    let missing: Vec<&str> = [
        "thread.launch",
        "thread.read",
        "thread.send",
        "thread.status",
        "thread.list",
        "thread.search",
        "thread.wait",
        "thread.unwatch",
        "thread.interrupt",
        "thread.stop",
        "task.create",
        "task.read",
        "task.cancel",
        "host.status",
        "host.diagnostics",
        "environment.usage",
        "environment.settings_read",
        "environment.settings_update",
        "provider.list",
        "provider.diagnose",
        "provider.addable_list",
        "provider.set_enabled",
        "provider.update",
        "provider.set_default",
        "provider.use",
    ]
    .into_iter()
    .filter(|path| {
        let e = entry(path).unwrap_or_else(|| panic!("missing catalog entry {path}"));
        e["inputSchema"]["properties"].get("host").is_none()
    })
    .collect();
    assert!(
        missing.is_empty(),
        "circuit_key_for_call remote-host paths missing `host` property in catalog inputSchema: {missing:?}"
    );
}

#[test]
fn tier1_describe_output_schema_opt_in_and_screen_topics_work() {
    let caller = test_caller(ThreadKind::Bot);

    // Default detail:"full" omits outputSchema and sets outputSchemaOmitted:true.
    let omitted = serde_json::to_value(describe(
        &json!({"path": "project.update", "detail": "full"}),
        &caller,
        true,
        true,
    ))
    .unwrap();
    assert_eq!(omitted["status"], "ok");
    assert!(omitted["value"]["entry"].get("outputSchema").is_none());
    assert_eq!(omitted["value"]["entry"]["outputSchemaOmitted"], true);

    // Additive opt-in includeOutputSchema:true restores full outputSchema.
    let included = serde_json::to_value(describe(
        &json!({"path": "project.update", "detail": "full", "includeOutputSchema": true}),
        &caller,
        true,
        true,
    ))
    .unwrap();
    assert_eq!(included["status"], "ok");
    assert!(included["value"]["entry"]["outputSchema"].is_object());
    assert!(
        included["value"]["entry"]
            .get("outputSchemaOmitted")
            .is_none()
    );

    // screen.run topic queries return topic-specific guides under 7,500 B (except "all").
    for (topic, needle) in [
        ("core", "interface TargetBase"),
        ("tab", "Tab.fillSecret"),
        ("app", "App.selectText"),
        ("phone", "phone.batch("),
        ("errors", "Done.verdict"),
        ("all", "contract screen-target/36"),
    ] {
        let res = describe(
            &json!({"path": "screen.run", "detail": "full", "topic": topic}),
            &caller,
            true,
            true,
        );
        let wire = serde_json::to_string(&res).unwrap();
        let val = serde_json::to_value(&res).unwrap();
        assert_eq!(val["status"], "ok", "topic={topic}: {val}");
        assert_eq!(val["value"]["entry"]["topic"], topic);
        let guide = val["value"]["entry"]["guide"].as_str().unwrap();
        assert!(guide.contains(needle), "topic={topic} missing `{needle}`");
        if topic != "all" {
            assert!(
                wire.len() <= 7_500,
                "screen.run topic={topic} exceeded 7,500 B cap: {} B",
                wire.len()
            );
        }
    }

    // Unknown topic or topic on non-screen.run path returns invalid_params.
    for bad in [
        json!({"path": "screen.run", "detail": "full", "topic": "bogus"}),
        json!({"path": "thread.send", "detail": "full", "topic": "tab"}),
        json!({"query": "screen", "topic": "tab"}),
    ] {
        let res = serde_json::to_value(describe(&bad, &caller, true, true)).unwrap();
        assert_eq!(res["error"]["reason"], "invalid_params", "{bad}: {res}");
    }
}

#[test]
fn media_tool_gate_hides_unconfigured_tools_and_filters_providers_and_models() {
    use crate::mcp::media_gen::{MediaGateModel, MediaOpGate, MediaToolGate};
    let caller = test_caller(ThreadKind::Bot);

    // 1. Empty gate: media resource and all 3 media.* tools are completely hidden.
    let empty_switches = Switches {
        slack: Default::default(),
        discord: Default::default(),
        telegram: Default::default(),
        media: MediaToolGate::empty(),
        proposals: false,
        artifacts: false,
        screen_tools: true,
    };
    let surface = serde_json::to_value(describe_with_proposals(
        &json!({}),
        &caller,
        true,
        false,
        &empty_switches,
    ))
    .unwrap();
    assert!(
        !surface["value"]["resources"]
            .as_array()
            .unwrap()
            .iter()
            .any(|r| r["resource"] == "media")
    );
    let paths_missing = serde_json::to_value(describe_with_proposals(
        &json!({"paths": ["media.generate_image", "media.generate_video"], "detail": "full"}),
        &caller,
        true,
        false,
        &empty_switches,
    ))
    .unwrap();
    assert!(
        paths_missing["value"]["entries"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        paths_missing["value"]["missing"].as_array().unwrap().len(),
        2
    );
    assert!(
        !nearest("media.generate_imag", true, false, &empty_switches)
            .contains(&"media.generate_image")
    );

    // 2. Image-only BYOS gate: image & edit visible with filtered enum + availableModels; video hidden.
    let codex_model = MediaGateModel {
        provider: "codex_cli".into(),
        model_id: "codex-cli-image".into(),
        display_name: "Codex CLI Image".into(),
        route_kind: Some("byos_cli".into()),
        route_detail: Some("codex CLI".into()),
        supports_transparent_background: true,
        supports_mask: false,
    };
    let image_only = Switches {
        slack: Default::default(),
        discord: Default::default(),
        telegram: Default::default(),
        media: MediaToolGate {
            generate_image: MediaOpGate {
                providers: vec!["codex_cli".into()],
                models: vec![codex_model.clone()],
            },
            edit_image: MediaOpGate {
                providers: vec!["codex_cli".into()],
                models: vec![codex_model],
            },
            generate_video: MediaOpGate::default(),
        },
        proposals: false,
        artifacts: false,
        screen_tools: true,
    };
    let full = serde_json::to_value(describe_with_proposals(
        &json!({"path": "media.generate_image", "detail": "full"}),
        &caller,
        true,
        false,
        &image_only,
    ))
    .unwrap();
    let entry = &full["value"]["entry"];
    assert_eq!(entry["path"], "media.generate_image");
    assert_eq!(
        entry["inputSchema"]["properties"]["provider"]["enum"],
        json!(["auto", "codex_cli"])
    );
    assert_eq!(
        entry["inputSchema"]["properties"]["model"]["enum"],
        json!(["codex-cli-image"])
    );
    assert_eq!(entry["availableModels"].as_array().unwrap().len(), 1);
    assert_eq!(entry["availableModels"][0]["provider"], "codex_cli");
    assert_eq!(entry["availableModels"][0]["modelId"], "codex-cli-image");
    assert_eq!(entry["availableModels"][0]["routeKind"], "byos_cli");

    // Verify `tools/list` schema narrowing (`filter_listed_schema`) restricts provider/model enums
    // AND preserves exact `(provider, modelId)` pairing via `x-availableModels`.
    let paired_gate = MediaToolGate {
        generate_image: MediaOpGate {
            providers: vec!["openai".into(), "grok_cli".into()],
            models: vec![
                MediaGateModel {
                    provider: "openai".into(),
                    model_id: "gpt-image-2.6-sunburst".into(),
                    display_name: "GPT Image 2.6".into(),
                    route_kind: Some("byok".into()),
                    route_detail: Some("OPENAI_API_KEY".into()),
                    supports_transparent_background: true,
                    supports_mask: true,
                },
                MediaGateModel {
                    provider: "grok_cli".into(),
                    model_id: "grok-cli-image".into(),
                    display_name: "Grok CLI Image".into(),
                    route_kind: Some("byos_cli".into()),
                    route_detail: Some("grok CLI".into()),
                    supports_transparent_background: false,
                    supports_mask: false,
                },
            ],
        },
        edit_image: MediaOpGate::default(),
        generate_video: MediaOpGate::default(),
    };
    let mut listed = json!({
        "type": "object",
        "properties": {
            "provider": { "type": "string", "enum": ["auto", "openai", "google", "codex_cli", "grok_cli"] },
            "model": { "type": "string", "description": "Model id." }
        }
    });
    paired_gate.filter_listed_schema("media.generate_image", listed.as_object_mut().unwrap());
    assert_eq!(
        listed["properties"]["provider"]["enum"],
        json!(["auto", "openai", "grok_cli"])
    );
    assert_eq!(
        listed["properties"]["model"]["enum"],
        json!(["gpt-image-2.6-sunburst", "grok-cli-image"])
    );
    assert_eq!(listed["x-availableModels"].as_array().unwrap().len(), 2);
    assert_eq!(listed["x-availableModels"][0]["provider"], "openai");
    assert_eq!(listed["x-availableModels"][1]["provider"], "grok_cli");
    assert!(
        listed["properties"]["model"]["description"]
            .as_str()
            .unwrap()
            .contains("openai:gpt-image-2.6-sunburst, grok_cli:grok-cli-image")
    );

    // Video stays hidden when only image models are configured.
    let video_missing = serde_json::to_value(describe_with_proposals(
        &json!({"paths": ["media.generate_video"], "detail": "full"}),
        &caller,
        true,
        false,
        &image_only,
    ))
    .unwrap();
    assert!(
        video_missing["value"]["entries"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        video_missing["value"]["missing"].as_array().unwrap().len(),
        1
    );
}

#[test]
fn media_gate_fingerprint_tracks_prefs_secrets_auth_and_ignores_vault_lock() {
    let dir = tempfile::tempdir().unwrap();
    let fp0 = media_gate_fingerprint(dir.path());

    // vault.lock writes during vault reads must NOT churn the fingerprint.
    std::fs::create_dir_all(dir.path().join("secrets")).unwrap();
    std::fs::write(dir.path().join("secrets").join("vault.lock"), "lock").unwrap();
    assert_eq!(
        media_gate_fingerprint(dir.path()),
        fp0,
        "vault.lock must be excluded from media gate fingerprint"
    );

    // Changing provider-prefs.json must invalidate.
    std::fs::create_dir_all(dir.path().join("media-gen")).unwrap();
    std::fs::write(
        dir.path().join("media-gen").join("provider-prefs.json"),
        r#"{"disabled":["openai"]}"#,
    )
    .unwrap();
    let fp1 = media_gate_fingerprint(dir.path());
    assert_ne!(fp1, fp0, "provider-prefs.json change must invalidate");

    // Adding a vault file must invalidate.
    std::fs::write(dir.path().join("secrets").join("index.json"), "{}").unwrap();
    let fp2 = media_gate_fingerprint(dir.path());
    assert_ne!(fp2, fp1, "secrets index change must invalidate");

    // Adding Grok auth slot file under <data_dir>/auth must invalidate.
    std::fs::create_dir_all(dir.path().join("auth").join("slot-1")).unwrap();
    std::fs::write(
        dir.path().join("auth").join("slot-1").join("auth.json"),
        "{}",
    )
    .unwrap();
    let fp3 = media_gate_fingerprint(dir.path());
    assert_ne!(fp3, fp2, "auth slot change must invalidate");

    // Pre-populated cache slot is reused while fingerprint matches and invalidated on change.
    let key = std::fs::canonicalize(dir.path()).unwrap();
    let slot = media_gate_slot(&key);
    *slot.cached.lock().unwrap() = Some(CachedMediaGate {
        fingerprint: fp3.clone(),
        fetched_at: Instant::now(),
        gate: crate::mcp::media_gen::MediaToolGate::all_for_tests(),
    });
    assert!(
        slot.cached
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|c| c.fingerprint == media_gate_fingerprint(&key)
                && c.fetched_at.elapsed() < MEDIA_GATE_CACHE_TTL)
    );
    std::fs::write(
        dir.path().join("media-gen").join("provider-prefs.json"),
        r#"{"disabled":["openai","google"]}"#,
    )
    .unwrap();
    assert!(
        !slot
            .cached
            .lock()
            .unwrap()
            .as_ref()
            .is_some_and(|c| c.fingerprint == media_gate_fingerprint(&key))
    );
    clear_media_gate_cache_for_dir(dir.path());
}
