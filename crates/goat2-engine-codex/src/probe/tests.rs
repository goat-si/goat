use super::*;

#[test]
fn skills_list_prefers_exact_cwd_and_flattens_when_absent() {
    let value = json!({"data": [
        {"cwd":"/one", "skills":[{"name":"first", "path":"/one/SKILL.md", "enabled":true}]},
        {"cwd":"/two", "skills":[{"name":"second", "path":"/two/SKILL.md", "enabled":true, "interface":{"displayName":"Second", "shortDescription":"Short"}}]}
    ]});
    let exact = parse_skills_list(&value, "/two").unwrap();
    assert_eq!(exact.len(), 1);
    assert_eq!(exact[0].name, "second");
    assert_eq!(exact[0].display_name.as_deref(), Some("Second"));
    assert_eq!(exact[0].short_description.as_deref(), Some("Short"));
    assert_eq!(parse_skills_list(&value, "/other").unwrap().len(), 2);
    assert!(
        parse_skills_list(&json!({"data": []}), "/other")
            .unwrap()
            .is_empty()
    );
    assert!(parse_skills_list(&json!({"data": "invalid"}), "/two").is_err());
}

#[test]
fn private_home_skill_paths_use_distinct_stable_scoped_uris() {
    let layout = HomeLayout::AuthOverlay {
        shared: "/shared".into(),
        effective: "/private".into(),
    };
    let redactor = Redactor::for_layout(Some(&layout));
    let value = json!({"data":[{"cwd":"/work","skills":[
        {"name":"first","path":"/private/skills/first/SKILL.md","enabled":true},
        {"name":"second","path":"/private/plugins/p/second/SKILL.md","enabled":true},
        {"name":"shared","path":"/shared/skills/shared/SKILL.md","enabled":true}
    ]}]});
    let mut skills = parse_skills_list(&value, "/work").unwrap();
    sanitize_skill_paths(&mut skills, &redactor).unwrap();
    assert_eq!(skills[0].path, "codex://skill/first");
    assert_eq!(skills[0].scope.as_deref(), Some("user"));
    assert_eq!(skills[1].path, "codex://skill/second");
    assert_eq!(skills[1].scope.as_deref(), Some("plugin"));
    assert_eq!(skills[2].path, "/shared/skills/shared/SKILL.md");
    assert!(!serde_json::to_string(&skills).unwrap().contains("/private"));
}

#[test]
fn a_skill_codex_never_picks_by_itself_stays_callable_by_the_person() {
    let skill = |extra: Value| {
        let mut skill = json!({"name":"a","path":"/a/SKILL.md","enabled":true});
        skill
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let value = json!({"data":[{"cwd":"/w","skills":[skill]}]});
        parse_skills_list(&value, "/w").unwrap().remove(0)
    };
    for extra in [
        json!({"allowImplicitInvocation": false}),
        json!({"allow_implicit_invocation": false}),
        json!({"policy": {"allowImplicitInvocation": false}}),
        json!({"policy": {"allow_implicit_invocation": false}}),
    ] {
        let parsed = skill(extra.clone());
        assert_eq!(parsed.user_invocation_only, Some(true), "{extra}");
        assert_ne!(parsed.user_invocable, Some(false), "{extra}");
    }
    for extra in [json!({}), json!({"allowImplicitInvocation": true})] {
        assert_eq!(skill(extra).user_invocation_only, None);
    }
}

#[test]
fn a_private_home_never_shows_in_a_plugin_name() {
    let layout = HomeLayout::AuthOverlay {
        shared: "/shared".into(),
        effective: "/private".into(),
    };
    let redactor = Redactor::for_layout(Some(&layout));
    let value = json!({"data":[{"cwd":"/w","skills":[
        {"name":"a","path":"/a/SKILL.md","enabled":true,"pluginId":"/private/x@market"}
    ]}]});
    let mut skills = parse_skills_list(&value, "/w").unwrap();
    assert!(skills[0].plugin_name.is_some());
    sanitize_skill_paths(&mut skills, &redactor).unwrap();
    assert!(!serde_json::to_string(&skills).unwrap().contains("/private"));
}

#[test]
fn codex_advertises_only_implemented_commands() {
    let normal = codex_commands(false);
    assert_eq!(
        serde_json::to_value(&normal).unwrap(),
        json!([
            {"name":"compact","description":"Summarize the conversation and reduce context usage"},
            {"name":"goal","description":"Set a goal Codex keeps working toward until it is done","input":{"hint":"Objective, or pause, resume, clear"}}
        ])
    );
    assert_eq!(
        normal.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        ["compact", "goal"]
    );
    assert_eq!(
        codex_commands(true)
            .iter()
            .map(|c| c.name.as_str())
            .collect::<Vec<_>>(),
        ["compact", "goal"]
    );
}

#[test]
fn time_round_trips() {
    assert_eq!(format_rfc3339_ms(0), "1970-01-01T00:00:00.000Z");
    assert_eq!(
        format_rfc3339_ms(1_795_872_371_052),
        "2026-11-28T13:26:11.052Z"
    );
    assert_eq!(
        parse_rfc3339_ms("2026-11-28T13:26:11.052Z"),
        Some(1_795_872_371_052)
    );
    assert_eq!(
        parse_rfc3339_ms("2026-11-28T22:26:11.052+09:00"),
        Some(1_795_872_371_052)
    );
    assert_eq!(
        parse_rfc3339_ms("2026-11-28T13:26:11.052123Z"),
        Some(1_795_872_371_052)
    );
    assert_eq!(parse_rfc3339_ms("not a time"), None);
}

#[test]
fn versions() {
    assert_eq!(
        version_from_user_agent("codex_cli_rs/0.167.0 (Mac OS 26.1.0; arm64) vscode/1.0"),
        Some("0.167.0".into())
    );
    assert_eq!(
        version_from_cli_output("codex-cli 0.179.0\n"),
        Some("0.179.0".into())
    );
    assert_eq!(
        version_from_cli_output("codex-cli 0.167.0\n"),
        Some("0.167.0".into())
    );
    assert_eq!(
        version_from_cli_output("codex-cli 0.160.0-alpha.1"),
        Some("0.160.0-alpha.1".into())
    );
    assert_eq!(
        version_from_cli_output("codex v0.168.0-rc.1+build-7"),
        Some("0.168.0-rc.1+build-7".into())
    );
    assert_eq!(
        version_from_cli_output("  CODEX-CLI   0.179.0-beta.2+meta.1 \r\n"),
        Some("0.179.0-beta.2+meta.1".into())
    );
    // Strict Codex identity: reject bare versions, other tools, trailing tokens, and multi-line banners.
    for bad in [
        "no version here",
        "0.1.4161006",
        "other-tool v1.2.3",
        "node v24.1.0",
        "codex v0.168.0-rc.1+build-7 extra",
        "codex-cli 0.179.0\nextra line",
        "other-tool v1.0.0\ncodex-cli 0.179.0",
        "codex-cli 0.179.0\r\nwarning: update available",
        "codex-cli 1.2.3-",
        "codex-cli 1.2.3+",
        "codex-cli 1.2.3-a_b",
        "codex-cli 1.2.3+x+y",
        "codex-cli 1.2.3-a+",
        "codex-cli 1.2",
        "1.2.3-",
        "1.2",
        "",
        "   ",
    ] {
        assert_eq!(version_from_cli_output(bad), None, "{bad}");
    }
}

#[test]
fn names_and_endpoints() {
    assert_eq!(format_model_name("gpt-6.1-terra"), "GPT-6.1-Terra");
    assert_eq!(format_model_name("o3-mini"), "o3-Mini");
    assert_eq!(custom_endpoint(&json!({})), None);
    assert_eq!(
        custom_endpoint(&json!({"openai_base_url": "https://api.openai.com/v1"})),
        None
    );
    assert_eq!(
        custom_endpoint(&json!({"openai_base_url": "http://127.0.0.1:8080/v1"})),
        Some("http://127.0.0.1:8080".into())
    );
    assert_eq!(
        custom_endpoint(
            &json!({"model_provider": "azure", "model_providers": {"azure": {"base_url": "https://x.example.com/openai"}}})
        ),
        Some("https://x.example.com".into())
    );
}
#[test]
fn account_answers_follow_the_pinned_schema() {
    let ok = |v: Value| decodes_as::<AccountResponseShape>(&v).is_ok();
    // Accepted: no account, each variant, a ChatGPT email that is null, defaulted and
    // nullable fields absent, complete workspace routing, unknown fields.
    for good in [
        json!({"account": null, "requiresOpenaiAuth": true}),
        json!({"requiresOpenaiAuth": false}),
        json!({"account": {"type": "apiKey"}, "requiresOpenaiAuth": true}),
        json!({"account": {"type": "chatgpt", "email": null, "planType": "pro"}, "requiresOpenaiAuth": true}),
        json!({"account": {"type": "chatgpt", "email": "a@b.c", "planType": "unknown", "workspaceName": "W"}, "requiresOpenaiAuth": true, "future": 1}),
        json!({"account": {"type": "amazonBedrock"}, "requiresOpenaiAuth": false}),
        json!({"account": {"type": "gcp"}, "requiresOpenaiAuth": false}),
        json!({"account": {"type": "apiKey"}, "requiresOpenaiAuth": true, "workspaceRouting": {"accountRoutingOverride": "us_cr", "backendOrigin": "https://x", "chatgptAccountId": "id"}}),
        // v1's leniency where the value is unused (owner decision): any plan, workspace
        // fields unchecked.
        json!({"account": {"type": "chatgpt", "email": null, "planType": "galaxy", "workspaceName": 7}, "requiresOpenaiAuth": true}),
        json!({"account": null, "requiresOpenaiAuth": true, "workspaceRouting": {"backendOrigin": "x"}}),
    ] {
        assert!(ok(good.clone()), "{good}");
    }
    for bad in [
        json!({"account": {"type": "apiKey"}}),
        json!({"account": {}, "requiresOpenaiAuth": true}),
        json!({"account": {"type": "chatgpt", "planType": "pro"}, "requiresOpenaiAuth": true}),
        json!({"account": {"type": "chatgpt", "email": "a@b.c"}, "requiresOpenaiAuth": true}),
        json!({"account": {"type": "chatgpt", "email": 3, "planType": "pro"}, "requiresOpenaiAuth": true}),
        json!({"account": {"type": "amazonBedrock", "usesCodexManagedCredentials": null}, "requiresOpenaiAuth": true}),
        json!({"account": "apiKey", "requiresOpenaiAuth": true}),
        json!({"account": {"type": "chatgpt", "email": null, "planType": 3}, "requiresOpenaiAuth": true}),
        json!({"account": ["apiKey"], "requiresOpenaiAuth": true}),
        json!({"account": ["chatgpt", null, "pro"], "requiresOpenaiAuth": true}),
        json!([null, true]),
    ] {
        assert!(!ok(bad.clone()), "{bad}");
    }
    // v1 omits an empty ChatGPT email (CodexProviderAccount.ts:145-153).
    let email = |e: Value| {
        let a: AccountResponse = serde_json::from_value(
            json!({"account": {"type": "chatgpt", "email": e, "planType": "pro"}, "requiresOpenaiAuth": true}),
        )
        .unwrap();
        account_status(&a, None, LoginHint::Home(None), false)
            .1
            .email
    };
    assert_eq!(email(json!("")), None);
    assert_eq!(email(json!("a@b.c")).as_deref(), Some("a@b.c"));
}

#[test]
fn codex_account_status_sets_can_logout_for_authenticated_stored_sessions() {
    let parse = |v: Value| serde_json::from_value::<AccountResponse>(v).unwrap();
    let chatgpt = parse(
        json!({"account": {"type": "chatgpt", "email": "a@b.c", "planType": "pro"}, "requiresOpenaiAuth": true}),
    );
    assert_eq!(
        account_status(&chatgpt, None, LoginHint::Home(None), false)
            .1
            .can_logout,
        Some(true)
    );
    let api_key = parse(json!({"account": {"type": "apiKey"}, "requiresOpenaiAuth": true}));
    assert_eq!(
        account_status(&api_key, None, LoginHint::Home(None), false)
            .1
            .can_logout,
        Some(true)
    );
    assert_eq!(
        account_status(&api_key, None, LoginHint::Home(None), true)
            .1
            .can_logout,
        Some(false)
    );
    let bedrock = parse(
        json!({"account": {"type": "amazonBedrock", "usesCodexManagedCredentials": true}, "requiresOpenaiAuth": true}),
    );
    assert_eq!(
        account_status(&bedrock, None, LoginHint::Home(None), false)
            .1
            .can_logout,
        Some(false)
    );
    let gcp = parse(json!({"account": {"type": "gcp"}, "requiresOpenaiAuth": true}));
    assert_eq!(
        account_status(&gcp, None, LoginHint::Home(None), false)
            .1
            .can_logout,
        Some(false)
    );
    let external =
        parse(json!({"account": {"type": "customExternal"}, "requiresOpenaiAuth": true}));
    assert_eq!(
        account_status(&external, None, LoginHint::Home(None), false)
            .1
            .can_logout,
        Some(false)
    );
    let signed_out = parse(json!({"account": null, "requiresOpenaiAuth": true}));
    assert_eq!(
        account_status(&signed_out, None, LoginHint::Home(None), false)
            .1
            .can_logout,
        Some(false)
    );
}

/// Final review r3: v1 decodes `daybreak` and `features.api_key_cyber_access_programs` together
/// (CodexProvider.ts:97-107,603-617); a mistyped one drops both.
#[test]
fn cyber_access_config_is_decoded_as_one_as_v1() {
    let model = model_from_codex(
        &json!({"id": "m", "model": "m", "displayName": "m", "description": "",
        "hidden": false, "isDefault": true, "defaultReasoningEffort": "medium",
        "supportedReasoningEfforts": [{"reasoningEffort": "medium", "description": ""}],
        "availableAccessPrograms": {"cyber": ["standard", "daybreakBlue"]}}),
    )
    .unwrap();
    let account = |kind: &str| -> AccountResponse {
        serde_json::from_value(json!({"account": {"type": kind, "email": null, "planType": "pro"}, "requiresOpenaiAuth": true})).unwrap()
    };
    let cyber = |account: &AccountResponse, config: Value| {
        configured_cyber_access(vec![model.clone()], account, Some(&config))
            .into_iter()
            .next()
            .and_then(|m| m.capabilities?.option_descriptors)
            .and_then(|d| {
                d.into_iter().find_map(|d| match d {
                    ProviderOptionDescriptor::Select {
                        id, current_value, ..
                    } if id == "cyberAccessProgram" => Some(current_value),
                    _ => None,
                })
            })
    };
    // Daybreak off with the config read keeps the model's own default (v1).
    let standard = || Some(Some("standard".to_string()));
    let chatgpt = account("chatgpt");
    assert_eq!(
        cyber(&chatgpt, json!({"daybreak": true})),
        Some(Some("daybreakBlue".to_string()))
    );
    // A mistyped feature flag next to it: v1's decode fails, daybreak counts as off.
    assert_eq!(
        cyber(
            &chatgpt,
            json!({"daybreak": true, "features": {"api_key_cyber_access_programs": "no"}})
        ),
        standard()
    );
    assert_eq!(cyber(&chatgpt, json!({"daybreak": "yes"})), standard());
    assert_eq!(
        cyber(&chatgpt, json!({"daybreak": null, "features": null})),
        standard()
    );
    // An API key with the programs turned off hides the option; a mistyped flag does not.
    let api_key = account("apiKey");
    assert_eq!(
        cyber(
            &api_key,
            json!({"features": {"api_key_cyber_access_programs": false}})
        ),
        None
    );
    assert_eq!(
        cyber(
            &api_key,
            json!({"features": {"api_key_cyber_access_programs": 0}})
        ),
        standard()
    );
    assert_eq!(cyber(&api_key, json!({"features": []})), standard());
    // Final review r4: a positional features array is not the features object.
    assert_eq!(cyber(&api_key, json!({"features": [false]})), standard());
    assert_eq!(
        cyber(&chatgpt, json!({"daybreak": true, "features": [false]})),
        standard()
    );
    assert_eq!(cyber(&chatgpt, json!([true, null])), standard());
}

#[test]
fn config_answers_follow_the_pinned_schema() {
    let origins =
        json!({"model": {"name": {"type": "user", "file": "/x/config.toml"}, "version": "v1"}});
    let read = |v: Value| read_config(v);
    assert_eq!(
        read(
            json!({"config": {"model_provider": "azure", "service_tier": null, "approval_policy": 5}, "origins": origins})
        ),
        Some(json!({"model_provider": "azure", "service_tier": null, "approval_policy": 5}))
    );
    assert!(read(json!({"config": {}, "origins": {}, "layers": null})).is_some());
    for bad in [
        json!({"config": {"model_provider": "azure"}}),
        json!({"origins": {}}),
        json!({"config": [null, null], "origins": {}}),
        json!({"config": {}, "origins": []}),
        json!({"config": {"model_provider": 3}, "origins": {}}),
        json!({"config": {"service_tier": true}, "origins": {}}),
        json!({"config": {}, "origins": {"model": {"version": "v1"}}}),
        json!({"config": {}, "origins": {"model": {"name": {}, "version": 1}}}),
        // Final review r4: each origin's source is a pinned ConfigLayerSource object.
        json!({"config": {}, "origins": {"model": {"name": null, "version": "v1"}}}),
        json!({"config": {}, "origins": {"model": {"name": 7, "version": "v1"}}}),
        json!({"config": {}, "origins": {"model": {"name": {"type": "user"}, "version": "v1"}}}),
        json!({"config": {}, "origins": {"model": {"name": {"type": "nope"}, "version": "v1"}}}),
        json!({"config": {}, "origins": {"model": {"name": ["sessionFlags"], "version": "v1"}}}),
        json!({"config": {}, "origins": {"model": [{"type": "sessionFlags"}, "v1"]}}),
        json!({"config": {}, "origins": {"model": {"name": {"type": "project", "dot_codex_folder": "/p"}, "version": "v1"}}}),
        json!({"config": {}, "origins": {"model": {"name": {"type": "mdm", "domain": "d"}, "version": "v1"}}}),
        json!({"config": ["azure", null], "origins": {}}),
    ] {
        assert_eq!(read(bad.clone()), None, "{bad}");
    }
    for source in [
        json!({"type": "packagedDefaults", "file": "/a"}),
        json!({"type": "mdm", "domain": "d", "key": "k"}),
        json!({"type": "system", "file": "/a"}),
        json!({"type": "enterpriseManaged", "id": "i", "name": "n"}),
        json!({"type": "user", "file": "/a", "profile": null}),
        json!({"type": "project", "dotCodexFolder": "/p/.codex"}),
        json!({"type": "sessionFlags"}),
        json!({"type": "legacyManagedConfigTomlFromFile", "file": "/a"}),
        json!({"type": "legacyManagedConfigTomlFromMdm"}),
    ] {
        assert!(
            read(json!({"config": {}, "origins": {"k": {"name": source, "version": "v"}}}))
                .is_some(),
            "{source}"
        );
    }
}

#[test]
fn urls_follow_whatwg_origins() {
    // Every expected value below was checked against Node's `new URL` (v1's parser).
    let o = |text: &str| parse_url(text).map(|u| origin(&u));
    assert_eq!(
        o("HTTPS://API.Example.com:443/v1/").as_deref(),
        Some("https://api.example.com")
    );
    assert_eq!(
        o("http://127.0.0.1:80").as_deref(),
        Some("http://127.0.0.1")
    );
    assert_eq!(
        o("http://[::1]:8080/x").as_deref(),
        Some("http://[::1]:8080")
    );
    for invalid in [
        "http://host:99999",
        "http://:80",
        "not a url",
        "http://[::1]x",
        "http://[::::]/",
        "http://[1:2:3]/",
        "http://1.2.3.256/",
        "http://1.2.3.4.5/",
        "http://a%2fb/",
        "http://a%zz/",
    ] {
        assert_eq!(o(invalid), None, "{invalid}");
    }
    assert_eq!(parse_url("https://u:p@h/").unwrap().username(), "u");
    // Percent-encoded and dotted OpenAI hosts are still OpenAI.
    assert_eq!(
        o("https://%61pi.openai.com/v1").as_deref(),
        Some("https://api.openai.com")
    );
    assert!(!routes_away_from_openai(Some(
        "https://%61pi.openai.com/v1"
    )));
    assert!(!routes_away_from_openai(Some("https://API.OPENAI.COM./v1")));
    assert_eq!(
        o("http://[0:0:0:0:0:0:0:1]:443/").as_deref(),
        Some("http://[::1]:443")
    );
    assert_eq!(hostname(&parse_url("http://[::1]/").unwrap()), "[::1]");
    // IPv4 number forms.
    assert_eq!(o("http://0x7f.1/").as_deref(), Some("http://127.0.0.1"));
    assert_eq!(
        o("http://017700000001/").as_deref(),
        Some("http://127.0.0.1")
    );
    assert_eq!(
        o("http://2130706433:8080/").as_deref(),
        Some("http://127.0.0.1:8080")
    );
    // UTS46/IDNA: an internationalized host is punycode and away from OpenAI; fullwidth and
    // other mapped spellings of an OpenAI host are OpenAI.
    assert_eq!(
        o("https://bücher.example/v1").as_deref(),
        Some("https://xn--bcher-kva.example")
    );
    assert!(routes_away_from_openai(Some("https://bücher.example/v1")));
    assert_eq!(
        o("https://ａpi.openai.com/v1").as_deref(),
        Some("https://api.openai.com")
    );
    assert!(!routes_away_from_openai(Some("https://ａpi.openai.com/v1")));
    assert!(!routes_away_from_openai(Some(
        "https://ＡＰＩ．ＯＰＥＮＡＩ．ＣＯＭ/v1"
    )));
    assert!(!routes_away_from_openai(Some("https://chatgpt。com/x")));
    assert_eq!(
        o("https://xn--bcher-kva.example/").as_deref(),
        Some("https://xn--bcher-kva.example")
    );
    assert_eq!(
        codex_endpoint(None, Some("https://bücher.example/v1")).as_deref(),
        Some("https://xn--bcher-kva.example")
    );
    // Effective base URL is `url.toString()` without trailing slashes, as v1.
    assert_eq!(
        read_effective_base_url(
            &json!({"openai_base_url": "https://bücher.example/v1/"}),
            None
        )
        .as_deref(),
        Some("https://xn--bcher-kva.example/v1")
    );
    assert_eq!(
        read_effective_base_url(&json!({"openai_base_url": "https://h/v1?"}), None).as_deref(),
        Some("https://h/v1?")
    );
    assert_eq!(
        read_effective_base_url(&json!({"openai_base_url": "https://u@h/v1"}), None),
        None
    );
    assert_eq!(
        read_effective_base_url(&json!({"openai_base_url": "https://h/v1#x"}), None),
        None
    );
}

#[test]
fn effective_base_url_follows_v1() {
    assert_eq!(
        read_effective_base_url(&json!({}), None).as_deref(),
        Some("https://api.openai.com/v1")
    );
    assert_eq!(
        read_effective_base_url(
            &json!({"openai_base_url": "http://127.0.0.1:9999/v1/"}),
            None
        )
        .as_deref(),
        Some("http://127.0.0.1:9999/v1")
    );
    // An OPENAI_BASE_URL the config does not match makes the route unobservable.
    assert_eq!(
        read_effective_base_url(&json!({}), Some("http://x/v1")),
        None
    );
    assert_eq!(
        read_effective_base_url(&json!({"model_provider": "azure", "model_providers": {"azure": {"base_url": "https://a.example.com/o"}}}), None).as_deref(),
        Some("https://a.example.com/o")
    );
    assert_eq!(
        read_effective_base_url(&json!({"openai_base_url": "https://h/v1?k=1"}), None),
        None
    );
    assert!(!routes_away_from_openai(Some("https://api.openai.com/v1")));
    assert!(!routes_away_from_openai(Some("https://eu.chatgpt.com/x")));
    assert!(routes_away_from_openai(Some("http://127.0.0.1:9999/v1")));
    assert!(!routes_away_from_openai(None));
    assert_eq!(
        codex_endpoint(None, Some("http://127.0.0.1:9999/v1")).as_deref(),
        Some("http://127.0.0.1:9999")
    );
    assert_eq!(
        codex_endpoint(None, Some("https://api.openai.com/v1")),
        None
    );
}

#[test]
fn timestamps_are_validated() {
    for bad in [
        "2026-02-30T00:00:00Z",
        "2026-11-28T25:00:00Z",
        "2026-11-28T13:26:11Zjunk",
        "2026-11-28T13:26:11+0900",
        "2026-11-28T13:26:11+24:00",
        "2026-11-28T13:26:11.Z",
        "2026-13-01T00:00:00Z",
    ] {
        assert_eq!(parse_rfc3339_ms(bad), None, "{bad}");
    }
    assert!(parse_rfc3339_ms("2024-02-29T00:00:00Z").is_some());
}

#[test]
fn model_names_never_split_a_character() {
    assert_eq!(format_model_name("éé-x"), "éé-X");
    assert_eq!(format_model_name("Gé"), "Gé");
    assert_eq!(format_model_name("GPT"), "GPT");
}

#[cfg(unix)]
#[tokio::test]
async fn cli_version_caps_stdout_at_64kib() {
    use std::os::unix::fs::PermissionsExt;

    let dir = std::env::temp_dir().join(format!("goat2-codex-ver-cap-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let late_script = dir.join("late-version");
    std::fs::write(
        &late_script,
        r#"#!/usr/bin/env python3
import signal, sys
signal.signal(signal.SIGPIPE, signal.SIG_IGN)
try:
    sys.stdout.write(("x" * (96 * 1024)) + "\ncodex-cli 0.167.0\n")
    sys.stdout.flush()
except BrokenPipeError:
    pass
"#,
    )
    .unwrap();
    std::fs::set_permissions(&late_script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let early_script = dir.join("early-version");
    std::fs::write(
        &early_script,
        r#"#!/usr/bin/env python3
import signal, sys
signal.signal(signal.SIGPIPE, signal.SIG_IGN)
try:
    sys.stdout.write("codex-cli 0.167.0" + (" " * (96 * 1024)) + "\n")
    sys.stdout.flush()
except BrokenPipeError:
    pass
"#,
    )
    .unwrap();
    std::fs::set_permissions(&early_script, std::fs::Permissions::from_mode(0o755)).unwrap();

    let opts = CodexEngineOptions::default();
    let late = cli_version(&opts, &late_script, &dir, None).await;
    let early = cli_version(&opts, &early_script, &dir, None).await;
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(
        late,
        Ok(None),
        "version past 64 KiB cap must not be read into memory"
    );
    assert_eq!(early, Ok(Some("0.167.0".to_string())));
}

#[test]
fn session_usage_route_keeps_the_sign_ins_limits_only_on_openai() {
    let route = |config: Value, env: Option<&str>| {
        session_usage_route(json!({"config": config, "origins": {}}), env)
    };
    let routed = |s: &str| Some(UsageRoute::Routed(s.to_owned()));
    assert_eq!(route(json!({}), None), Some(UsageRoute::Native));
    assert_eq!(
        route(
            json!({"openai_base_url": "https://chatgpt.com/backend-api/codex"}),
            None
        ),
        Some(UsageRoute::Native)
    );
    // OpenCodex on the owner's Mac; credentials and the path never reach the name.
    assert_eq!(
        route(
            json!({"openai_base_url": "http://127.0.0.1:10100/v1"}),
            None
        ),
        routed("http://127.0.0.1:10100")
    );
    assert_eq!(
        route(
            json!({"model_provider": "gw", "model_providers": {"gw": {"base_url": "https://gw.example/v1"}}}),
            None
        ),
        routed("https://gw.example")
    );
    assert_eq!(
        route(json!({"model_provider": "gw"}), None),
        routed("a custom model provider")
    );
    // The env applies only where the config leaves the built-in provider on its default.
    assert_eq!(
        route(json!({}), Some("http://u:p@127.0.0.1:10100/v1?k=v")),
        routed("http://127.0.0.1:10100")
    );
    assert_eq!(
        route(
            json!({"openai_base_url": "https://api.openai.com/v1"}),
            Some("http://127.0.0.1:10100/v1")
        ),
        Some(UsageRoute::Native)
    );
    assert_eq!(
        route(json!({}), Some("https://api.openai.com/v1")),
        Some(UsageRoute::Native)
    );
    // Like routes_to_native_openai: plain HTTP or another OpenAI host is not Codex's service.
    assert_eq!(
        route(json!({}), Some("http://api.openai.com/v1")),
        routed("http://api.openai.com")
    );
    assert_eq!(
        route(json!({}), Some("https://proxy.openai.com/v1")),
        routed("https://proxy.openai.com")
    );
    assert_eq!(route(json!({}), Some(" ")), Some(UsageRoute::Native));
    // Unreadable answers decide nothing.
    assert_eq!(session_usage_route(json!({"config": {}}), None), None);
    assert_eq!(session_usage_route(json!([]), None), None);
}

#[test]
fn gcp_account_and_science_plan_labels_are_mapped() {
    let (_state, auth, _err) = account::account_status(
        &AccountResponse {
            account: Some(json!({"type": "gcp"})),
            requires_openai_auth: false,
        },
        None,
        LoginHint::Instance,
        false,
    );
    assert_eq!(
        auth.source,
        Some(goat2_contracts::ProviderAuthSource::CloudIam)
    );
    assert_eq!(auth.label.as_deref(), Some("Google Cloud Vertex AI"));
    assert_eq!(
        account::plan_label(Some("sci")),
        Some("ChatGPT Science Subscription")
    );
    assert_eq!(
        account::plan_label(Some("sci_plus")),
        Some("ChatGPT Science Plus Subscription")
    );
    for plan in ["hc_consumption", "law", "finserv"] {
        assert_eq!(
            account::plan_label(Some(plan)),
            Some("ChatGPT Enterprise Subscription"),
            "0.179.0 enterprise plan {plan} should map to enterprise label"
        );
    }
    assert_eq!(account::plan_label(Some("future_unknown_plan")), None);
}

#[test]
fn codex_0_179_0_account_user_id_and_model_daybreak_availability_decode_cleanly() {
    let account_resp = json!({
        "account": {
            "type": "chatgpt",
            "email": "user@example.com",
            "planType": "finserv",
            "workspaceName": "Enterprise Workspace"
        },
        "requiresOpenaiAuth": true,
        "userId": "user_0179_abc"
    });
    assert!(wire::decodes_as::<wire::AccountResponseShape>(&account_resp).is_ok());
    let parsed_account: AccountResponse = serde_json::from_value(account_resp).unwrap();
    let (_state, auth, _err) =
        account::account_status(&parsed_account, None, LoginHint::Instance, false);
    assert_eq!(auth.plan_tier.as_deref(), Some("finserv"));
    assert_eq!(
        auth.label.as_deref(),
        Some("ChatGPT Enterprise Subscription")
    );

    let model_raw = json!({
        "id": "gpt-6-daybreak",
        "model": "gpt-6-daybreak",
        "displayName": "gpt-6-daybreak",
        "description": "Model with 0.179.0 daybreakAvailability",
        "hidden": false,
        "isDefault": false,
        "defaultReasoningEffort": "medium",
        "supportedReasoningEfforts": [
            {"reasoningEffort": "medium", "description": "Medium"}
        ],
        "availableAccessPrograms": {
            "cyber": ["standard", "daybreakBlue"],
            "daybreakAvailability": "enrollmentRequired"
        }
    });
    assert!(wire::decodes_as::<models::ModelShape>(&model_raw).is_ok());
    let model = models::model_from_codex(&model_raw).expect("mapped model");
    let cyber = model
        .capabilities
        .as_ref()
        .and_then(|c| c.option_descriptors.as_deref())
        .unwrap_or_default()
        .iter()
        .find(|d| matches!(d, ProviderOptionDescriptor::Select { id, .. } if id == "cyberAccessProgram"));
    assert!(cyber.is_some(), "cyberAccessProgram descriptor preserved");
}

#[test]
fn persistent_reasoning_effort_label_and_model_capabilities_are_preserved() {
    assert_eq!(
        models::label_for(&models::REASONING_LABELS, "persistent"),
        "Persistent",
        "REASONING_LABELS must map persistent -> Persistent"
    );

    // Mixed model: ordinary efforts keep their select descriptor + labels, and "persistent"
    // produces the opt-in persistenceMode boolean descriptor with supports_reasoning = true.
    let mixed_raw = json!({
        "id": "gpt-6-persistent",
        "model": "gpt-6-persistent",
        "displayName": "gpt-6-persistent",
        "description": "Mixed reasoning model",
        "hidden": false,
        "isDefault": false,
        "defaultReasoningEffort": "medium",
        "supportedReasoningEfforts": [
            {"reasoningEffort": "low", "description": ""},
            {"reasoningEffort": "medium", "description": ""},
            {"reasoningEffort": "persistent", "description": ""}
        ]
    });
    assert!(decodes_as::<models::ModelShape>(&mixed_raw).is_ok());
    let mixed = model_from_codex(&mixed_raw).expect("mixed model parses");
    let mixed_caps = mixed.capabilities.expect("capabilities");
    assert_eq!(mixed_caps.supports_reasoning, Some(true));
    let descriptors = mixed_caps.option_descriptors.expect("descriptors");
    assert!(descriptors.iter().any(|d| matches!(
        d,
        ProviderOptionDescriptor::Boolean { id, .. }
            if id == goat2_contracts::PERSISTENCE_MODE_OPTION
    )));
    let reasoning = descriptors.iter().find_map(|d| match d {
        ProviderOptionDescriptor::Select { id, options, .. } if id == "reasoningEffort" => {
            Some(options)
        }
        _ => None,
    });
    let reasoning_ids: Vec<&str> = reasoning
        .expect("reasoningEffort select")
        .iter()
        .map(|o| o.id.as_str())
        .collect();
    assert_eq!(reasoning_ids, vec!["low", "medium"]);

    // Persistent-only model: must decode, expose persistenceMode, and preserve supports_reasoning = Some(true).
    let persistent_only_raw = json!({
        "id": "gpt-6-persist-only",
        "model": "gpt-6-persist-only",
        "displayName": "gpt-6-persist-only",
        "description": "Persistent-only model",
        "hidden": false,
        "isDefault": false,
        "defaultReasoningEffort": "persistent",
        "supportedReasoningEfforts": [
            {"reasoningEffort": "persistent", "description": ""}
        ]
    });
    assert!(decodes_as::<models::ModelShape>(&persistent_only_raw).is_ok());
    let persistent_only =
        model_from_codex(&persistent_only_raw).expect("persistent-only model parses");
    let caps = persistent_only.capabilities.expect("capabilities");
    assert_eq!(
        caps.supports_reasoning,
        Some(true),
        "persistent-only model must still report supports_reasoning = Some(true)"
    );
    assert!(
        caps.option_descriptors
            .unwrap_or_default()
            .iter()
            .any(|d| matches!(
                d,
                ProviderOptionDescriptor::Boolean { id, .. }
                    if id == goat2_contracts::PERSISTENCE_MODE_OPTION
            ))
    );
}

#[test]
fn codex_0_180_0_priority_and_additional_speed_tiers_enable_fast_mode_and_bound_limits() {
    let base = |extra: Value| {
        let mut raw = json!({
            "id": "gpt-6.2-sol",
            "model": "gpt-6.2-sol",
            "displayName": "gpt-6.2-sol",
            "description": "Fast-capable model",
            "hidden": false,
            "isDefault": false,
            "defaultReasoningEffort": "medium",
            "supportedReasoningEfforts": [
                {"reasoningEffort": "medium", "description": ""}
            ]
        });
        raw.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        assert!(decodes_as::<models::ModelShape>(&raw).is_ok());
        model_from_codex(&raw).unwrap().capabilities.unwrap()
    };

    // Live codex 0.180.0 pairs serviceTiers:[{id:"priority"}] with additionalSpeedTiers:["fast"].
    let priority_and_fast = base(json!({
        "additionalSpeedTiers": ["fast"],
        "serviceTiers": [{"id": "priority", "name": "Fast", "description": "2x speed"}]
    }));
    assert_eq!(priority_and_fast.supports_fast_mode, Some(true));

    // serviceTiers:[{id:"priority"}] alone also advertises fast mode (case-insensitive).
    let priority_only = base(json!({
        "serviceTiers": [{"id": "Priority", "name": "Fast", "description": "Priority tier"}]
    }));
    assert_eq!(priority_only.supports_fast_mode, Some(true));

    // additionalSpeedTiers:["fast"|"ultrafast"] works even when serviceTiers only lists non-fast tiers.
    let flex_plus_speed = base(json!({
        "additionalSpeedTiers": ["fast"],
        "serviceTiers": [{"id": "flex", "name": "Flex", "description": "Lower cost"}]
    }));
    assert_eq!(flex_plus_speed.supports_fast_mode, Some(true));

    let ultrafast_speed = base(json!({
        "additionalSpeedTiers": ["Ultrafast"],
        "serviceTiers": [{"id": "flex", "name": "Flex", "description": "Lower cost"}]
    }));
    assert_eq!(ultrafast_speed.supports_fast_mode, Some(true));

    // Non-fast serviceTiers / additionalSpeedTiers do not falsely set supports_fast_mode.
    let non_fast = base(json!({
        "additionalSpeedTiers": ["standard"],
        "serviceTiers": [{"id": "flex", "name": "Flex", "description": "Lower cost"}]
    }));
    assert_eq!(non_fast.supports_fast_mode, None);

    // Non-positive or out-of-safe-int-range context/output limits are ignored instead of emitted.
    let zero_ctx = base(json!({ "contextWindow": 0, "maxOutputTokens": 0 }));
    assert_eq!(zero_ctx.context_window_tokens, None);
    assert_eq!(zero_ctx.max_output_tokens, None);

    let unsafe_ctx = base(json!({
        "contextWindow": goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER + 1,
        "maxOutputTokens": goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER + 1
    }));
    assert_eq!(unsafe_ctx.context_window_tokens, None);
    assert_eq!(unsafe_ctx.max_output_tokens, None);

    let fallback_key = base(json!({
        "contextWindow": null,
        "contextWindowTokens": 272_000,
        "maxOutputTokens": goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER
    }));
    assert_eq!(fallback_key.context_window_tokens, Some(272_000));
    assert_eq!(
        fallback_key.max_output_tokens,
        Some(goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER)
    );
}

#[test]
fn cache_model_limits_handles_duplicates_and_non_files_gracefully() {
    let dir = std::env::temp_dir().join(format!("goat2-cache-limits-unit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // Directory path (non-file) and missing path return empty maps without error.
    assert!(models::cache_model_limits(&dir).is_empty());
    assert!(models::cache_model_limits(&dir.join("missing.json")).is_empty());

    // Duplicate slugs keep valid fields across entries, with later valid values winning.
    let cache = dir.join("models_cache.json");
    std::fs::write(
        &cache,
        json!({
            "models": [
                {"slug": "dup", "context_window": 400_000, "auto_compact_token_limit": 360_000},
                {"slug": "dup", "context_window": null, "auto_compact_token_limit": 380_000}
            ]
        })
        .to_string(),
    )
    .unwrap();
    let limits = models::cache_model_limits(&cache);
    let dup = limits.get("dup").expect("dup entry");
    assert_eq!(dup.context_window, Some(400_000));
    assert_eq!(dup.auto_compact_token_limit, Some(380_000));
    assert_eq!(dup.effective_context_window(), Some(400_000));
    let _ = std::fs::remove_dir_all(&dir);
}
