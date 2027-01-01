// discipline-allow: test-bloat-ratio integration regressions for src/control_registry/plan/listed.rs secret masking and strict ClientFrame unknown-field checks live in tests/
//! The control registry covers every host setting and only real client frames, agrees with the TypeScript access list,
//! and plans are bounded, typed and hashed the same way every time.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

use goat2_contracts::codegen::schema_value;
use goat2_contracts::{
    ActionPlan, CONTROL_REGISTRY, ClientFrame, ControlAccess, ControlDirectionSensitivity,
    ControlRiskClass, ControlWrite, HostSettings, PlanError, control, setting_controls,
};
use serde_json::{Value, json};

fn plan(steps: Value) -> Result<ActionPlan, serde_json::Error> {
    serde_json::from_value(json!({"schema": 1, "steps": steps, "maxParallel": 4}))
}

fn set(id: &str, key: &str, value: Value) -> Value {
    json!({"id": id, "action": {"type": "update_setting", "key": key, "value": value}})
}

fn ids(settings: bool) -> BTreeSet<String> {
    CONTROL_REGISTRY
        .iter()
        .filter(|control| control.is_setting() == settings)
        .map(|control| control.id.to_owned())
        .collect()
}

/// The schema names every field, those left out of the JSON at their defaults too, so a new field fails here until it
/// is classified.
#[test]
fn every_host_setting_is_classified() {
    let schema = schema_value::<HostSettings>();
    let fields: BTreeSet<String> = schema["properties"]
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect();
    assert!(fields.contains("finalConfirm") && fields.contains("hubStandbyMachines"));
    assert_eq!(ids(true), fields);
    assert_eq!(
        CONTROL_REGISTRY.len(),
        ids(true).len() + ids(false).len(),
        "an id is listed twice"
    );
}

fn frame_variants() -> BTreeMap<String, Value> {
    let schema = schema_value::<ClientFrame>();
    let variants = schema["oneOf"].as_array().unwrap();
    let named = variants.iter().map(|variant| {
        let name = variant["properties"]["type"]["const"].as_str().unwrap();
        (name.to_owned(), variant["properties"].clone())
    });
    named.collect()
}

#[test]
fn every_action_names_its_arguments_and_plan_settings_are_update_fields() {
    let frames = frame_variants();
    for action in CONTROL_REGISTRY.iter().filter(|c| !c.is_setting()) {
        // A plan names the machine of these two by nodeId.
        if matches!(action.id, "set_machine_enabled" | "forget_machine") {
            continue;
        }
        let mut takes: BTreeSet<&str> = (frames[action.id].as_object().unwrap().keys())
            .map(String::as_str)
            .collect();
        for set_by_host in ["type", "reqId", "clientRequestId", "machine"] {
            takes.remove(set_by_host);
        }
        let mut depth = 0;
        let names: String = (action.args.unwrap().split(';').next().unwrap().chars())
            .filter(|c| {
                depth += i32::from(matches!(c, '{' | '[' | '('))
                    - i32::from(matches!(c, '}' | ']' | ')'));
                depth == 0 && !matches!(c, '}' | ']' | ')' | '?' | ' ')
            })
            .collect();
        let named: BTreeSet<&str> = names.split(',').filter(|name| !name.is_empty()).collect();
        assert_eq!(named, takes, "{}", action.id);
    }
    let update = &frames["update_settings"];
    for control in CONTROL_REGISTRY.iter().filter(|c| c.is_setting()) {
        let writable = control.write == ControlWrite::UpdateSettings;
        assert_eq!(update.get(control.id).is_some(), writable, "{}", control.id);
    }
}

#[test]
fn risk_follows_who_may_write() {
    for control in CONTROL_REGISTRY {
        match control.access {
            ControlAccess::Agent => assert_eq!(control.risk, ControlRiskClass::R0Routine),
            ControlAccess::Person if control.id != "finalConfirm" => {
                assert!(control.risk >= ControlRiskClass::R1Person, "{}", control.id);
            }
            _ => {}
        }
        if let ControlDirectionSensitivity::OnExpands(risk)
        | ControlDirectionSensitivity::OffExpands(risk) = control.direction
        {
            assert!(risk > control.risk, "{}", control.id);
        }
    }
}

#[test]
fn risk_depends_on_the_direction() {
    let risk = |id: &str, value: Value| control(id).unwrap().risk_for(&value);
    assert_eq!(
        risk("finalConfirm", json!(true)),
        (ControlRiskClass::R0Routine, false)
    );
    assert_eq!(
        risk("finalConfirm", json!(false)),
        (ControlRiskClass::R2Sensitive, true)
    );
    assert_eq!(
        risk("computerUseEnabled", json!(false)),
        (ControlRiskClass::R0Routine, false)
    );
    assert_eq!(
        risk("computerUseEnabled", json!(true)),
        (ControlRiskClass::R2Sensitive, true)
    );
    // Anything but a clear "safe" value counts as widening.
    assert_eq!(
        risk("finalConfirm", Value::Null),
        (ControlRiskClass::R2Sensitive, true)
    );
    assert_eq!(
        risk("memoryEpisodicRetention", json!("30d")).0,
        ControlRiskClass::R3Destructive
    );
}

/// The TypeScript half (settingsAccess.test.ts) compares its own list with this file.
#[test]
fn the_shared_access_table_is_current() {
    let table: BTreeMap<&str, ControlAccess> = setting_controls()
        .map(|control| (control.id, control.access))
        .collect();
    let text = serde_json::to_string_pretty(&table).unwrap() + "\n";
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/contracts/src/agentSurface/goat2SettingsAccess.json");
    if std::env::var_os("GOAT2_CONTRACTS_BLESS").is_some() {
        std::fs::write(&path, &text).unwrap();
    }
    let saved = std::fs::read_to_string(&path)
        .unwrap()
        .replace("\r\n", "\n");
    assert_eq!(
        saved, text,
        "run GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test control_registry"
    );
}

#[test]
fn a_plan_keeps_its_bounds() {
    let step = |n: usize| {
        let action =
            json!({"type": "set_default_account", "driver": format!("d{n}"), "instanceId": "a"});
        json!({"id": format!("s{n}"), "action": action})
    };
    let steps = |count: usize| (0..count).map(step).collect::<Vec<_>>();
    assert!(plan(json!(steps(1))).is_ok());
    assert!(plan(json!(steps(64))).is_ok());
    for count in [0, 65] {
        assert!(plan(json!(steps(count))).is_err(), "{count} steps");
    }
    for (schema, max_parallel, ok) in [
        (1, 1, true),
        (1, 4, true),
        (1, 0, false),
        (1, 5, false),
        (0, 1, false),
        (2, 1, false),
    ] {
        let raw = json!({"schema": schema, "steps": steps(1), "maxParallel": max_parallel});
        assert_eq!(
            serde_json::from_value::<ActionPlan>(raw.clone()).is_ok(),
            ok,
            "{raw}"
        );
    }
    let mut long = steps(1);
    long[0]["id"] = json!("x".repeat(65));
    assert!(plan(json!(long)).is_err());
    let twice = json!([
        set("a", "promptSuggestions", json!(true)),
        set("a", "finalConfirm", json!(true))
    ]);
    assert!(plan(twice).is_err(), "step ids are unique");
    let huge = set(
        "a",
        "sourceControlCustomInstructions",
        json!("x".repeat(70_000)),
    );
    assert!(plan(json!([huge])).is_err());
}

#[test]
fn unknown_fields_are_refused_at_every_level() {
    let step = set("a", "promptSuggestions", json!(true));
    assert!(plan(json!([step])).is_ok());
    let mut top = json!({"schema": 1, "steps": [step], "maxParallel": 1});
    top["force"] = json!(true);
    assert!(serde_json::from_value::<ActionPlan>(top).is_err());
    let mut in_step = step.clone();
    in_step["force"] = json!(true);
    let mut in_action = step.clone();
    in_action["action"]["force"] = json!(true);
    let model = json!({"instanceId": "codex", "model": "m", "force": true});
    let bad = [
        in_step,
        in_action,
        set("a", "textGenerationModelSelection", model),
        set("a", "storageCleanup", json!({"force": true})),
        json!({"id": "a", "action": {"type": "invoke_control_frame", "frame": {"type": "delete_bot", "botId": "b", "force": true}}}),
        json!({"id": "a", "action": {"type": "invoke_control_frame", "frame": {"type": "trust_machine", "nodeId": "n"}}}),
        json!({"id": "a", "action": {"type": "set_default_account", "driver": "codex", "instanceId": "a", "force": true}}),
    ];
    for step in bad {
        assert!(plan(json!([step])).is_err(), "{step}");
    }
}

#[test]
fn unknown_empty_frame_fields_are_refused_while_optional_fields_remain_accepted() {
    let act = |frame: Value| json!([{"id": "a", "action": {"type": "invoke_control_frame", "frame": frame}}]);
    let valid_with_optionals = act(json!({
        "type": "set_provider_instance",
        "instanceId": "codex",
        "driver": "codex",
        "enabled": true,
        "displayName": null,
        "acpAgentId": null,
        "createOnly": false,
        "environment": [],
        "config": {}
    }));
    assert!(plan(valid_with_optionals).is_ok());

    for unknown in [Value::Null, json!(false), json!([]), json!({})] {
        let top_level = act(json!({
            "type": "set_provider_instance",
            "instanceId": "codex",
            "driver": "codex",
            "enabled": true,
            "unknownField": unknown.clone(),
        }));
        assert!(
            plan(top_level).is_err(),
            "top-level unknown empty field must be refused: {unknown}"
        );
        let nested = act(json!({
            "type": "set_provider_instance",
            "instanceId": "codex",
            "driver": "codex",
            "enabled": true,
            "environment": [{"name": "K", "value": "v", "unknownNested": unknown.clone()}],
        }));
        assert!(
            plan(nested).is_err(),
            "nested unknown empty field must be refused: {unknown}"
        );
    }
}

#[test]
fn a_setting_takes_only_its_own_kind_of_value() {
    let ok = [
        ("finalConfirm", json!(true)),
        ("automaticUpdateWindow", Value::Null),
        ("worktreeCleanup", Value::Null),
        ("storageCleanup", json!({"worktreeAfterDays": null})),
        ("disabledGlobalSkills", json!(["goat:a"])),
        ("tailscaleProxyRouting", json!(true)),
        ("cliProxyEndpoint", Value::Null),
        (
            "modelFavorites",
            json!([{"provider": "codex", "model": "m"}]),
        ),
        ("mcpServers", json!({})),
    ];
    for (key, value) in ok {
        let decoded = plan(json!([set("a", key, value.clone())])).unwrap();
        assert_eq!(decoded.steps()[0].action.after(), value, "{key}");
    }
    let bad = [
        ("finalConfirm", json!("yes")),
        ("finalConfirm", Value::Null),
        ("finalConfirm", json!({"a": 1})),
        ("projectServerIdleMinutes", json!(0)),
        ("noSuchSetting", json!(true)),
        ("deleteThread", json!(true)),
        ("delete_thread", json!(true)),
        ("mcpServers", json!({"a": {"transport": "yes"}})),
        ("cliProxyEnabled", json!("yes")),
        (
            "modelFavorites",
            json!([{"provider": "codex", "model": "m", "yes": true}]),
        ),
        ("pullRequestWatchPolicySupported", json!(true)),
    ];
    for (key, value) in bad {
        let refused = plan(json!([set("a", key, value.clone())])).unwrap_err();
        assert!(!refused.to_string().contains("yes"), "{refused}");
    }
}

#[test]
fn one_thing_changes_once_per_machine() {
    let mut elsewhere = set("b", "finalConfirm", json!(false));
    elsewhere["host"] = json!("mini");
    let mut here = set("c", "finalConfirm", json!(false));
    here["host"] = json!(" LOCAL ");
    let first = set("a", "finalConfirm", json!(true));
    let two = plan(json!([first, elsewhere])).unwrap();
    assert!(plan(json!([first, here])).is_err(), "local is this machine");
    // Two names for one machine are found once they are resolved.
    let resolved: Result<_, PlanError> = two.with_hosts(|_| Ok(None));
    assert_eq!(resolved, Err(PlanError::DuplicateTarget("finalConfirm")));
}

#[test]
fn the_first_sensitive_step_runs_alone() {
    let host = |id: &str, value: bool| {
        let mut step = set(id, "finalConfirm", json!(value));
        step["host"] = json!(id);
        step
    };
    let routine = plan(json!([
        host("a", true),
        host("b", true),
        host("c", true),
        host("d", true),
        host("e", true)
    ]));
    assert_eq!(routine.unwrap().batches(), [vec![0, 1, 2, 3], vec![4]]);
    let mixed = plan(json!([
        host("a", true),
        host("b", false),
        host("c", false),
        host("d", false)
    ]))
    .unwrap();
    assert_eq!(mixed.batches(), [vec![0], vec![1], vec![2, 3]]);
    assert_eq!(mixed.highest_risk(), ControlRiskClass::R2Sensitive);
}

#[test]
fn the_hash_is_stable_and_covers_every_field() {
    let base = r#"{"schema":1,"steps":[{"id":"a","host":"mini","action":{"type":"update_setting","key":"finalConfirm","value":true}}],"maxParallel":2}"#;
    let shuffled = r#"{"maxParallel":2,"steps":[{"action":{"value":true,"key":"finalConfirm","type":"update_setting"},"host":"mini","id":"a"}],"schema":1}"#;
    let hash = |text: &str| {
        serde_json::from_str::<ActionPlan>(text)
            .unwrap()
            .plan_hash_hex()
    };
    let expected = hash(base);
    assert_eq!(
        expected,
        "b4aee138a97fe085602447ae4714098f724dd158fa43e51e3cc79b8644870548"
    );
    assert_eq!(hash(shuffled), expected);
    for (from, to) in [
        ("\"a\"", "\"b\""),
        ("mini", "studio"),
        ("\"value\":true", "\"value\":false"),
        ("finalConfirm", "vaultFenceEnabled"),
        ("\"maxParallel\":2", "\"maxParallel\":1"),
    ] {
        assert_ne!(hash(&base.replace(from, to)), expected, "{to}");
    }
}

/// Every way a plan can be shown or written down: its JSON, its debug text, the new value, and why it was refused.
#[test]
fn a_plan_never_shows_the_secrets_it_carries() {
    let act = |frame: Value| json!([{"id": "a", "action": {"type": "invoke_control_frame", "frame": frame}}]);
    let create = |value: &str| {
        act(json!({"type": "create_secret", "name": "key", "scope": "global", "value": value}))
    };
    let with = |server: Value| json!([set("a", "mcpServers", json!({"a": server}))]);
    let server = json!({"transport": "stdio", "command": "c", "env": {"KEY": {"kind": "value", "value": "hunter2"}}});
    let address = "https://me:hunter2@h.example/mcp?a=1&api_key=hunter2#x";
    let args = "--api-key|hunter2|--token=hunter2,https://h|--header=X: a; Cookie: hunter2|note: key=hunter2|\
        https://h/?header=Cookie:hunter2&next=https://me:hunter2@e/|--token=hunter2;at=https://h";
    let args: Vec<&str> = args.split('|').map(str::trim).collect();
    for steps in [
        create("hunter2"),
        act(json!({"type": "rotate_secret", "id": "s", "value": "hunter2"})),
        act(json!({"type": "machine_join_invite", "token": "hunter2-hunter2"})),
        act(json!({"type": "upsert_mcp_server", "name": "a", "server": server})),
        act(
            json!({"type": "set_provider_instance", "instanceId": "codex", "driver": "codex", "enabled": true,
            "environment": [{"name": "KEY", "value": "hunter2"}], "config": {"apiKey": "hunter2"}}),
        ),
        with(server.clone()),
        with(json!({"transport": "http", "url": address})),
        with(json!({"transport": "stdio", "command": "c", "args": args})),
    ] {
        let plan = plan(steps).unwrap();
        let action = &plan.steps()[0].action;
        let shown = format!("{} {plan:?} {}", json!(plan), action.after());
        assert!(
            !shown.contains("hunter2") && shown.contains("[hidden:"),
            "{shown}"
        );
        assert!(!action.is_masked() && goat2_contracts::carries_secret(&action.sent().unwrap()));
        let read_back: ActionPlan = serde_json::from_value(json!(plan)).unwrap();
        assert!(read_back.steps()[0].action.is_masked(), "{shown}");
        assert_eq!(read_back.plan_hash(), plan.plan_hash());
    }
    let plain = json!([
        "https://h/?a=1",
        "a:b --f=value:json --s=key:asc",
        "-h",
        "help-topic"
    ]);
    assert!(!goat2_contracts::carries_secret(&plain));
    for secret_args in [
        json!(["-H", "X-Custom: hunter2"]),
        json!(["--header", "X-Custom: hunter2"]),
        json!(["-u", "alice:hunter2"]),
        json!(["--user", "alice:hunter2"]),
        json!(["-p", "hunter2"]),
        json!(["--pass", "hunter2"]),
        json!(["--pwd", "hunter2"]),
        json!(["--bearer", "hunter2"]),
        json!(["--pat", "hunter2"]),
        json!(["--cred", "hunter2"]),
        json!(["--credential", "hunter2"]),
        json!(["--jwt", "hunter2"]),
        json!(["--access-key", "hunter2"]),
        json!(["--private-key", "hunter2"]),
        json!(["--client-secret", "hunter2"]),
        json!(["https://h/?pat=hunter2"]),
        json!(["https://h/?cred=hunter2"]),
    ] {
        assert!(
            goat2_contracts::carries_secret(&secret_args),
            "must detect secret in {secret_args}"
        );
        let masked = goat2_contracts::mask_secrets(secret_args.clone());
        assert!(
            !masked.to_string().contains("hunter2"),
            "must mask secret in {secret_args} -> {masked}"
        );
    }
    let named = json!({"secretRef": "secret:a"});
    assert!(goat2_contracts::carries_secret(&named));
    assert_eq!(goat2_contracts::mask_secrets(named.clone()), named);
    let hash = |value: &str| plan(create(value)).unwrap().plan_hash();
    assert_ne!(hash("hunter2"), hash("hunter3"));
    for steps in [
        json!("hunter2"),
        json!([{"id": "a", "action": {"type": "create_secret", "value": "hunter2"}}]),
        json!([{"id": "a", "action": "hunter2", "value": 1}]),
        act(
            json!({"type": "create_secret", "name": "key", "scope": "hunter2", "value": "hunter2"}),
        ),
        act(
            json!({"type": "rotate_secret", "id": "s", "value": "hunter2", "agentAccess": "auto_use"}),
        ),
        json!([set("a", "mcpServers", json!("hunter2"))]),
    ] {
        let refused = plan(steps).unwrap_err().to_string();
        assert!(!refused.contains("hunter2"), "{refused}");
    }
}

#[test]
fn mcp_server_masking_is_fail_closed_for_args_and_urls() {
    let act = |frame: Value| json!([{"id": "a", "action": {"type": "invoke_control_frame", "frame": frame}}]);
    let with = |server: Value| json!([set("a", "mcpServers", json!({"a": server}))]);

    let stdio_args = [
        "--token",
        "-secret-starting-with-dash",
        "--custom",
        "--secret-token",
        "-pMYSECRET",
        "-uuser:pass",
        "[hidden:0123456789abcdef]INJECTED",
    ];
    let stdio = json!({"transport": "stdio", "command": "mcp-bin", "args": stdio_args});
    for steps in [
        with(stdio.clone()),
        act(json!({"type": "upsert_mcp_server", "name": "a", "server": stdio})),
    ] {
        let built = plan(steps).unwrap();
        let shown = format!(
            "{} {built:?} {}",
            json!(built),
            built.steps()[0].action.after()
        );
        for leak in [
            "--token",
            "-secret-starting-with-dash",
            "--custom",
            "--secret-token",
            "-pMYSECRET",
            "MYSECRET",
            "-uuser:pass",
            "user:pass",
            "INJECTED",
        ] {
            assert!(!shown.contains(leak), "arg '{leak}' leaked: {shown}");
        }
        let after = built.steps()[0].action.after();
        let masked_args = after
            .pointer("/a/args")
            .or_else(|| after.pointer("/server/args"))
            .and_then(Value::as_array)
            .expect("masked args array");
        assert_eq!(masked_args.len(), stdio_args.len());
        let unique: BTreeSet<&str> = masked_args
            .iter()
            .map(|v| v.as_str().expect("string arg"))
            .collect();
        assert_eq!(unique.len(), stdio_args.len());
        for item in &unique {
            assert!(
                item.starts_with("[hidden:") && item.ends_with(']'),
                "{item}"
            );
        }
        let read_back: ActionPlan = serde_json::from_value(json!(built)).unwrap();
        assert_eq!(read_back.plan_hash(), built.plan_hash());
    }

    let http_cases = [
        (
            "https://hooks.slack.com/services/T00/B00/SECRET_TOKEN",
            Some("https://hooks.slack.com/[hidden:"),
            &["services", "T00", "B00", "SECRET_TOKEN"][..],
        ),
        (
            "https://mcp.example.com/bot123:SECRET/mcp",
            Some("https://mcp.example.com/[hidden:"),
            &["bot123", "SECRET", "SECRET/mcp"][..],
        ),
        (
            "https://user:p@ss@mcp.example.com:8443/v1/secret-token?a=1#frag",
            Some("@mcp.example.com:8443/[hidden:"),
            &["user", "p@ss", "v1", "secret-token", "a=1", "frag"][..],
        ),
        (
            "http://[::1]:8317/bearer/SECRET",
            Some("http://[::1]:8317/[hidden:"),
            &["bearer", "SECRET"][..],
        ),
        ("not-a-url/SECRET", None, &["not-a-url", "SECRET"][..]),
        (
            "https://mcp.example.com:badport/SECRET",
            None,
            &["mcp.example.com", "badport", "SECRET"][..],
        ),
        ("https:///SECRET", None, &["https://", "SECRET"][..]),
        (
            "https://hooks.slack.com\\services\\SECRET",
            None,
            &["hooks.slack.com", "services", "SECRET"][..],
        ),
        (
            "https://[hidden:0123456789abcdef]LEAK@mcp.example.com/[hidden:fedcba9876543210]LEAK",
            Some("@mcp.example.com/[hidden:"),
            &["LEAK", "0123456789abcdef", "fedcba9876543210"][..],
        ),
    ];
    for (url, expected_fragment, leaks) in http_cases {
        let server = json!({"transport": "http", "url": url});
        for steps in [
            with(server.clone()),
            act(json!({"type": "upsert_mcp_server", "name": "a", "server": server})),
        ] {
            let built = plan(steps).unwrap();
            let shown = format!(
                "{} {built:?} {}",
                json!(built),
                built.steps()[0].action.after()
            );
            for leak in leaks {
                assert!(
                    !shown.contains(leak),
                    "url '{url}' leaked '{leak}': {shown}"
                );
            }
            let after = built.steps()[0].action.after();
            let masked_url = after
                .pointer("/a/url")
                .or_else(|| after.pointer("/server/url"))
                .and_then(Value::as_str)
                .expect("masked url")
                .to_owned();
            if let Some(fragment) = expected_fragment {
                assert!(
                    masked_url.contains(fragment) && masked_url.ends_with(']'),
                    "url '{url}' -> '{masked_url}'"
                );
            } else {
                assert!(
                    masked_url.starts_with("[hidden:") && masked_url.ends_with(']'),
                    "malformed url '{url}' must be fully masked: '{masked_url}'"
                );
            }
            let read_back: ActionPlan = serde_json::from_value(json!(built)).unwrap();
            assert_eq!(read_back.plan_hash(), built.plan_hash());
        }
    }

    for root_url in ["https://mcp.example.com", "https://mcp.example.com/"] {
        let masked =
            goat2_contracts::mask_mcp_servers(json!({"a": {"transport": "http", "url": root_url}}));
        assert_eq!(masked["a"]["url"], json!(root_url));
    }

    let h1 = plan(with(
        json!({"transport": "http", "url": "https://hooks.slack.com/services/T00/B00/SECRET_1"}),
    ))
    .unwrap()
    .plan_hash();
    let h2 = plan(with(
        json!({"transport": "http", "url": "https://hooks.slack.com/services/T00/B00/SECRET_2"}),
    ))
    .unwrap()
    .plan_hash();
    assert_ne!(h1, h2);
}

fn is_hidden_mark(value: &Value) -> bool {
    value
        .as_str()
        .and_then(|s| s.strip_prefix("[hidden:")?.strip_suffix(']'))
        .is_some_and(|hex| hex.len() == 16 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

#[test]
fn mcp_server_masking_hides_secret_references_and_env_headers() {
    let act = |frame: Value| json!([{"id": "a", "action": {"type": "invoke_control_frame", "frame": frame}}]);
    let with = |server: Value| json!([set("a", "mcpServers", json!({"a": server}))]);
    let is_mark = is_hidden_mark;

    let stdio = json!({
        "transport": "stdio",
        "command": "stripe-mcp",
        "env": {
            "OP_SECRET": {
                "kind": "reference",
                "reference": {
                    "provider": "1password",
                    "reference": "op://Private/Stripe/api_key"
                }
            },
            "RAW_SECRET": {
                "kind": "value",
                "value": "raw-stripe-secret"
            },
            "VAULT_REF": {
                "kind": "secret_ref",
                "secretRef": "secret:a"
            },
            "KEEP_ME": {
                "kind": "keep"
            }
        }
    });
    let stdio_ref_only = json!({
        "transport": "stdio",
        "command": "stripe-mcp",
        "env": {
            "OP_SECRET": {
                "kind": "reference",
                "reference": {
                    "provider": "1password",
                    "reference": "op://Private/Stripe/api_key"
                }
            }
        }
    });
    let http = json!({
        "transport": "http",
        "url": "https://mcp.example.com",
        "headers": {
            "X-Auth": {
                "kind": "reference",
                "reference": {
                    "provider": "1password",
                    "reference": "op://Corp/MCP/bearer"
                }
            }
        }
    });

    for (steps, pointer, leaked_tokens) in [
        (
            with(stdio.clone()),
            "/a/env/OP_SECRET",
            &[
                "op://Private/Stripe/api_key",
                "Private/Stripe",
                "raw-stripe-secret",
            ][..],
        ),
        (
            act(json!({"type": "upsert_mcp_server", "name": "a", "server": stdio.clone()})),
            "/server/env/OP_SECRET",
            &[
                "op://Private/Stripe/api_key",
                "Private/Stripe",
                "raw-stripe-secret",
            ][..],
        ),
        (
            with(stdio_ref_only.clone()),
            "/a/env/OP_SECRET",
            &["op://Private/Stripe/api_key", "Private/Stripe"][..],
        ),
        (
            act(json!({"type": "upsert_mcp_server", "name": "a", "server": stdio_ref_only})),
            "/server/env/OP_SECRET",
            &["op://Private/Stripe/api_key", "Private/Stripe"][..],
        ),
        (
            with(http.clone()),
            "/a/headers/X-Auth",
            &["op://Corp/MCP/bearer", "Corp/MCP"][..],
        ),
        (
            act(json!({"type": "upsert_mcp_server", "name": "a", "server": http.clone()})),
            "/server/headers/X-Auth",
            &["op://Corp/MCP/bearer", "Corp/MCP"][..],
        ),
    ] {
        let built = plan(steps).unwrap();
        let action = &built.steps()[0].action;
        let shown = format!("{} {built:?} {}", json!(built), action.after());
        for leak in leaked_tokens {
            assert!(!shown.contains(leak), "leaked '{leak}': {shown}");
        }
        let after = action.after();
        let entry = after.pointer(pointer).expect("masked secret entry");
        assert_eq!(entry["kind"], json!("reference"), "{entry}");
        assert_eq!(
            entry["reference"]["provider"],
            json!("1password"),
            "{entry}"
        );
        assert!(is_mark(&entry["reference"]["reference"]), "{entry}");
        if leaked_tokens.contains(&"raw-stripe-secret") {
            let env = after
                .pointer(pointer.strip_suffix("/OP_SECRET").unwrap())
                .expect("env map");
            assert!(is_mark(&env["RAW_SECRET"]["value"]), "{env}");
            assert_eq!(
                env["VAULT_REF"],
                json!({"kind": "secret_ref", "secretRef": "secret:a"})
            );
            assert_eq!(env["KEEP_ME"], json!({"kind": "keep"}));
        }

        assert!(
            !action.is_masked() && goat2_contracts::carries_secret(&action.sent().unwrap()),
            "reference secret must be detected by carries_secret: {shown}"
        );
        let read_back: ActionPlan = serde_json::from_value(json!(built)).unwrap();
        assert!(read_back.steps()[0].action.is_masked(), "{shown}");
        assert_eq!(read_back.plan_hash(), built.plan_hash());
    }

    // Crafted values containing a fake [hidden:...] prefix are still re-masked in full.
    let injected = json!({
        "transport": "stdio",
        "command": "stripe-mcp",
        "env": {
            "RAW_SECRET": {
                "kind": "value",
                "value": "[hidden:0123456789abcdef]INJECTED"
            },
            "OP_SECRET": {
                "kind": "reference",
                "reference": {
                    "provider": "1password",
                    "reference": "[hidden:fedcba9876543210]op://Private/Stripe/api_key"
                }
            }
        }
    });
    for steps in [
        with(injected.clone()),
        act(json!({"type": "upsert_mcp_server", "name": "a", "server": injected})),
    ] {
        let built = plan(steps).unwrap();
        let shown = format!(
            "{} {built:?} {}",
            json!(built),
            built.steps()[0].action.after()
        );
        for leak in [
            "INJECTED",
            "0123456789abcdef",
            "fedcba9876543210",
            "op://Private/Stripe/api_key",
        ] {
            assert!(!shown.contains(leak), "injected leak '{leak}': {shown}");
        }
        let read_back: ActionPlan = serde_json::from_value(json!(built)).unwrap();
        assert_eq!(read_back.plan_hash(), built.plan_hash());
    }

    // Two distinct op:// references hash differently.
    let ref_plan = |path: &str| {
        plan(with(json!({
            "transport": "http",
            "url": "https://mcp.example.com",
            "headers": {
                "X-Auth": {
                    "kind": "reference",
                    "reference": {"provider": "1password", "reference": path}
                }
            }
        })))
        .unwrap()
        .plan_hash()
    };
    assert_ne!(
        ref_plan("op://Corp/MCP/bearer-1"),
        ref_plan("op://Corp/MCP/bearer-2")
    );

    // Direct mask_mcp_server / mask_mcp_servers handles flat reference strings, persisted slots,
    // and malformed/extra values fail-closed.
    let flat = goat2_contracts::mask_mcp_servers(json!({
        "stdio-flat": {
            "transport": "stdio",
            "command": "stripe-mcp",
            "env": {
                "OP_SECRET": {"kind": "reference", "reference": "op://Private/Stripe/api_key"},
                "BARE": "op://Private/Bare/secret",
                "EXTRA": {"kind": "reference", "reference": "op://Private/A/b", "extra": "op://Private/Extra/c"}
            }
        },
        "http-flat": {
            "transport": "http",
            "url": "https://mcp.example.com",
            "headers": {
                "X-Auth": {"kind": "reference", "reference": "op://Corp/MCP/bearer"}
            }
        },
        "persisted": {
            "transport": "stdio",
            "command": "stripe-mcp",
            "env": {
                "OK_SLOT": {"hasValue": true, "source": "reference", "referenceProvider": "1password"},
                "BAD_SLOT": {"hasValue": true, "source": "reference", "referenceProvider": "op://Private/Corrupt/slug"}
            }
        }
    }));
    let flat_text = flat.to_string();
    for leak in [
        "op://Private/Stripe/api_key",
        "op://Private/Bare/secret",
        "op://Private/A/b",
        "op://Private/Extra/c",
        "op://Corp/MCP/bearer",
        "op://Private/Corrupt/slug",
    ] {
        assert!(!flat_text.contains(leak), "leaked '{leak}': {flat_text}");
    }
    assert_eq!(
        flat["stdio-flat"]["env"]["OP_SECRET"]["kind"],
        json!("reference")
    );
    assert!(is_mark(
        &flat["stdio-flat"]["env"]["OP_SECRET"]["reference"]
    ));
    assert!(is_mark(&flat["stdio-flat"]["env"]["BARE"]));
    assert!(is_mark(&flat["stdio-flat"]["env"]["EXTRA"]["extra"]));
    assert_eq!(
        flat["http-flat"]["headers"]["X-Auth"]["kind"],
        json!("reference")
    );
    assert!(is_mark(
        &flat["http-flat"]["headers"]["X-Auth"]["reference"]
    ));
    assert_eq!(
        flat["persisted"]["env"]["OK_SLOT"],
        json!({"hasValue": true, "source": "reference", "referenceProvider": "1password"})
    );
    assert!(is_mark(
        &flat["persisted"]["env"]["BAD_SLOT"]["referenceProvider"]
    ));

    // Malformed plans carrying op:// references never quote them in decode errors.
    for bad in [
        act(json!({
            "type": "upsert_mcp_server",
            "name": "a",
            "server": {
                "transport": "stdio",
                "command": "stripe-mcp",
                "env": {
                    "OP_SECRET": {
                        "kind": "reference",
                        "reference": {
                            "provider": "1password",
                            "reference": "op://Private/Stripe/api_key"
                        }
                    }
                },
                "unexpected": 1
            }
        })),
        with(json!({
            "transport": "http",
            "url": "https://mcp.example.com",
            "headers": {
                "X-Auth": {
                    "kind": "reference",
                    "reference": "op://Corp/MCP/bearer"
                }
            }
        })),
    ] {
        let refused = plan(bad).unwrap_err().to_string();
        assert!(
            !refused.contains("op://") && !refused.contains("Stripe") && !refused.contains("Corp"),
            "decode error quoted secret reference: {refused}"
        );
    }
}

#[test]
fn secret_ref_masking_fails_closed_for_non_opaque_values() {
    use goat2_contracts::{carries_secret, mask_mcp_servers, mask_secrets};
    let act = |f| json!([{"id": "a", "action": {"type": "invoke_control_frame", "frame": f}}]);
    let with = |s| json!([set("a", "mcpServers", json!({"a": s}))]);
    let (vault, host, bound) = (
        "secret:stripe_key",
        "secret-ref:0123456789abcdef0123456789abcdef",
        "mcp-bound:fedcba9876543210fedcba9876543210",
    );
    let (op, cred, inj) = (
        "op://Private/Prod/token",
        "sk-live-arbitrary-credential-999",
        "[hidden:0123456789abcdef]INJECTED",
    );
    let entry = |r: &str| json!({"kind": "secret_ref", "secretRef": r});
    fn sr<'a>(m: &'a Value, k: &str) -> &'a Value {
        &m[k]["secretRef"]
    }
    let server = json!({
        "transport": "stdio", "command": "stripe-mcp",
        "env": {"V": entry(vault), "H": entry(host), "B": entry(bound), "OP": entry(op), "CR": entry(cred)}
    });
    let upsert = act(json!({"type": "upsert_mcp_server", "name": "a", "server": server}));
    for (steps, ptr) in [(with(server.clone()), "/a/env"), (upsert, "/server/env")] {
        let built = plan(steps).unwrap();
        let action = &built.steps()[0].action;
        let shown = format!("{} {built:?} {}", json!(built), action.after());
        assert!(!shown.contains(op) && !shown.contains("Private/Prod") && !shown.contains(cred));
        let after = action.after();
        let env = after.pointer(ptr).unwrap();
        assert!(*sr(env, "V") == vault && *sr(env, "H") == host && *sr(env, "B") == bound);
        assert!(is_hidden_mark(sr(env, "OP")) && is_hidden_mark(sr(env, "CR")));
        assert!(!action.is_masked() && carries_secret(&action.sent().unwrap()));
        let rb: ActionPlan = serde_json::from_value(json!(built)).unwrap();
        assert!(rb.steps()[0].action.is_masked() && rb.plan_hash() == built.plan_hash());
    }
    let m = mask_mcp_servers(json!({"a": server}));
    let env = &m["a"]["env"];
    assert!(!m.to_string().contains(op) && !m.to_string().contains(cred) && *sr(env, "V") == vault);
    assert!(is_hidden_mark(sr(env, "OP")) && is_hidden_mark(sr(env, "CR")));
    let inj_srv = json!({"transport": "stdio", "command": "c", "env": {"X": entry(inj)}});
    let inj_f = json!({"type": "upsert_mcp_server", "name": "a", "server": inj_srv});
    let inj_s = json!(plan(act(inj_f)).unwrap()).to_string();
    assert!(!inj_s.contains("INJECTED") && !inj_s.contains("0123456789abcdef"));
    for ok in [vault, host, bound] {
        let o = json!({"secretRef": ok});
        assert!(carries_secret(&o) && mask_secrets(o.clone()) == o);
    }
    let long = format!("secret:{}", "a".repeat(128));
    let extras = "secret:|secret:op://a/b|secret:a b|secret:a/b|secret:a=b|secret:../x|secret-ref:bad|mcp-bound:bad";
    for bad in [op, cred, inj, &long].into_iter().chain(extras.split('|')) {
        let o = json!({"secretRef": bad});
        let masked = mask_secrets(o.clone());
        assert!(
            carries_secret(&o) && carries_secret(&masked) && is_hidden_mark(&masked["secretRef"])
        );
    }
}
