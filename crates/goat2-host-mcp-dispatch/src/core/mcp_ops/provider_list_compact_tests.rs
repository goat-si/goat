use serde_json::{Value, json};

use super::compact;

/// A row as build_mcp_provider_list writes it, with everything the compact form leaves out.
fn row(id: &str, driver: &str, ready: bool, models: Value) -> Value {
    json!({
        "providerInstanceId": id, "driverKind": driver, "displayName": "Work account", "alias": "Work account",
        "enabled": ready, "installed": ready, "status": if ready { "ready" } else { "disabled" },
        "loginState": "signed_in",
        "auth": {"status": "authenticated", "loginState": "signed_in", "label": "Team plan", "planTier": "pro"},
        "models": models, "executionLocation": "local", "followUp": {"supported": true},
        "planMode": {"supported": false, "reason": "interaction mode is not enabled"},
        "capabilityManifest": {
            "loginState": "signed_in", "authSource": "subscription_oauth", "supportsPlanMode": false,
            "supportsMcpTools": true, "supportsSubagents": true, "supportsNativeResume": true,
            "supportsActiveSteering": true, "supportsFork": true, "maxContextWindowTokens": 1048576,
            "supportedRuntimeModes": ["approval-required", "auto-accept-edits", "auto", "full-access"],
        },
        "canRunChildTask": ready, "canRunCrossProviderChildTask": ready,
        "constraints": if ready { json!([]) } else { json!(["Provider instance is disabled."]) },
        "slotNumber": 1, "accountType": "oauth", "isDriverDefault": true, "paused": false,
        "accountHealth": {"status": "ok", "diagnosticReason": "Weekly limit at 40 percent"},
        "usage": {
            "checkedAt": "2026-12-24T07:45:04.191Z",
            "windows": [{"id": "gemini-5h", "kind": "session", "label": "Gemini Bucket", "usedPercent": 40.0, "exhausted": false}],
        },
        "credits": {"hasCredits": true, "unlimited": false, "balance": "12.50"}, "resetCredits": null,
        "version": "1.6.3", "catalogFetchedAt": "2026-12-24T07:45:04.191Z",
    })
}

fn model(id: &str, option: &str, values: &[&str]) -> Value {
    json!({
        "id": id, "label": format!("Label of {id}"),
        "options": [
            {"id": option, "values": values, "default": values.first(), "role": "reasoning"},
            {"id": "contextWindow", "values": ["200k", "1m"]},
        ],
        "capabilities": {"supportsReasoning": true, "inputModalities": {"image": true}},
    })
}

const EFFORT: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];

fn fleet_rows() -> Value {
    let codex: Vec<Value> = ["gpt-6.1-sol", "gpt-6.1-terra", "gpt-6.1-luna", "gpt-6-sol"]
        .iter()
        .map(|id| model(id, "reasoningEffort", &EFFORT))
        .collect();
    let claude: Vec<Value> = ["claude-opus-5-6", "claude-sonnet-5-2", "claude-haiku-5"]
        .iter()
        .map(|id| model(id, "effort", &EFFORT))
        .collect();
    let opencode: Vec<Value> = (0..40)
        .map(|i| json!({"id": format!("cursor-model-{i}")}))
        .collect();
    let gemini: Vec<Value> = ["gemini-4-neon", "gemini-4-flash"]
        .iter()
        .map(|id| model(id, "thought_level", &["low", "high"]))
        .collect();
    json!([
        row("codex", "codex", true, json!(codex)),
        row("claudeAgent", "claudeAgent", true, json!(claude)),
        row("opencode", "opencode", true, json!(opencode)),
        row("antigravity", "antigravity", true, json!(gemini)),
        row("grok", "grok", false, json!([])),
        row("opencode", "opencode", false, json!([])),
        row("pi", "pi", false, json!([])),
        row("muse", "muse", false, json!([])),
    ])
}

fn fleet(hosts: usize) -> Value {
    let machines: Vec<Value> = (0..hosts)
        .map(|i| {
            let mut providers = fleet_rows();
            // Machines differ: a third have no Claude, one runs an older Codex list.
            if i % 3 == 2 {
                providers[1] = row("claudeAgent", "claudeAgent", false, json!([]));
            }
            if i == 4 {
                providers[0]["models"].as_array_mut().unwrap().remove(0);
            }
            json!({
                "machine": {"nodeId": format!("eca5abcc-30ff-421f-a2d7-73f3767f7{i:03}"), "name": format!("cc-{i:02}")},
                "status": "ok", "providers": providers,
            })
        })
        .collect();
    json!({
        "parentThreadId": "thr_a", "inheritedProviderInstanceId": "codex", "inheritedModel": "gpt-6.1-sol",
        "inheritedOptions": [], "runtimeMode": "full-access", "machines": machines,
    })
}

#[test]
fn twenty_hosts_fit_in_three_kilobytes() {
    let full = fleet(20);
    let short = compact(&full, false, false);
    let (before, after) = (full.to_string().len(), short.to_string().len());
    eprintln!("provider.list for 20 hosts: {before} bytes, compact {after} bytes");
    assert!(after <= 3 * 1024, "{after} bytes: {short}");
    assert!(before > 50 * after, "{before} against {after}");
}

/// Hosts share a record only when it is the same for each: the machine with an older Codex list has its own.
#[test]
fn records_name_provider_hosts_models_and_effort() {
    let mut full = fleet(6);
    full["machines"][3]["providers"][2]["accountHealth"]["status"] = json!("cooldown");
    let short = compact(&full, false, false);
    assert_eq!(
        short["answeredHosts"],
        json!(["local", "cc-01", "cc-02", "cc-03", "cc-04", "cc-05"])
    );
    let of = |id: &str| -> Vec<&Value> {
        short["providers"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|p| p["providerInstanceId"] == id)
            .collect()
    };
    let codex = of("codex");
    assert_eq!(
        codex[0],
        &json!({
            "providerInstanceId": "codex", "driver": "codex",
            "hosts": ["local", "cc-01", "cc-02", "cc-03", "cc-05"],
            "models": [{
                "ids": ["gpt-6.1-sol", "gpt-6.1-terra", "gpt-6.1-luna", "gpt-6-sol"],
                "options": {"reasoningEffort": EFFORT},
            }],
        })
    );
    assert_eq!(codex[1]["hosts"], json!(["cc-04"]));
    assert_eq!(
        codex[1]["models"][0]["ids"],
        json!(["gpt-6.1-terra", "gpt-6.1-luna", "gpt-6-sol"])
    );
    assert_eq!(
        of("claudeAgent")[0]["hosts"],
        json!(["local", "cc-01", "cc-03", "cc-04"])
    );
    let opencode = of("opencode")[0];
    assert_eq!(
        (&opencode["hosts"], &opencode["moreModels"]),
        (&json!(["*"]), &json!(28))
    );
    assert_eq!(opencode["closedOn"], json!(["cc-03"]));
    assert_eq!(short["notReady"]["claudeAgent"], json!(["cc-02", "cc-05"]));
    assert_eq!(short["notReady"]["grok"], json!(["*"]));
    assert_eq!(short["inheritedModel"], "gpt-6.1-sol");
}

#[test]
fn a_provider_that_cannot_take_work_is_not_ready() {
    for (key, value) in [
        ("enabled", json!(false)),
        ("installed", json!(false)),
        ("status", json!("error")),
        ("loginState", json!("logged_out")),
        ("paused", json!(true)),
        ("canRunChildTask", json!(false)),
    ] {
        let mut full = json!({"providers": [row("codex", "codex", true, json!([{"id": "m"}]))]});
        full["providers"][0][key] = value;
        let short = compact(&full, false, false);
        assert_eq!(short["providers"], json!([]), "{key}");
        assert_eq!(short["notReady"], json!({"codex": ["local"]}), "{key}");
    }
}

/// Only ids and effort values come through: nothing about accounts, plans, credits or limits.
#[test]
fn account_details_stay_out() {
    let text = compact(&fleet(3), false, false).to_string();
    for hidden in [
        "Work account",
        "Team plan",
        "12.50",
        "Weekly limit",
        "Gemini Bucket",
        "gemini-5h",
        "oauth",
        "signed_in",
        "contextWindow",
        "Label of",
    ] {
        assert!(!text.contains(hidden), "{hidden}: {text}");
    }
}

#[test]
fn one_machine_answers_in_the_same_shape() {
    let mut full = json!({"providers": fleet_rows(), "inheritedProviderInstanceId": null});
    let short = compact(&full, false, false);
    assert_eq!(short["answeredHosts"], json!(["local"]));
    assert_eq!(short["providers"][0]["hosts"], json!(["local"]));
    assert_eq!(short["notReady"]["grok"], json!(["local"]));
    assert!(short.get("inheritedProviderInstanceId").is_none());

    full["machine"] = json!({"nodeId": "node-b", "name": "Mac B"});
    assert_eq!(
        compact(&full, false, false)["providers"][0]["hosts"],
        json!(["node-b"])
    );
}

/// A name another machine shares, a masked one and "local" would not find the machine: its id is shown.
#[test]
fn hosts_are_named_so_that_a_call_reaches_them() {
    let names = [
        "mine",
        "Studio",
        "studio",
        "",
        "m\u{2022}\u{2022}\u{2022}@example.com",
        "local",
        "mini",
    ];
    let machines: Vec<Value> = names
        .iter()
        .enumerate()
        .map(|(i, name)| json!({"machine": {"nodeId": format!("n{i}"), "name": name}, "status": "ok", "providers": []}))
        .collect();
    let short = compact(&json!({"machines": machines}), false, false);
    assert_eq!(
        short["answeredHosts"],
        json!(["local", "n1", "n2", "n3", "n4", "n5", "mini"])
    );
}

#[test]
fn failed_hosts_searches_and_workers() {
    let mut full = fleet(3);
    full["machines"][1] = json!({"machine": {"nodeId": "n1", "name": "cc-01"}, "status": "error", "reason": "timeout", "message": "cc-01 did not answer"});
    // A search leaves providers without a match with no models, and a worker's rows refuse every provider.
    for machine in [0, 2] {
        for provider in full["machines"][machine]["providers"]
            .as_array_mut()
            .unwrap()
        {
            provider["canRunChildTask"] = json!(false);
            if provider["providerInstanceId"] != "codex" {
                provider["models"] = json!([]);
            }
        }
    }
    let short = compact(&full, true, true);
    assert_eq!(
        short["errors"],
        json!([{"host": "cc-01", "reason": "timeout"}])
    );
    assert_eq!(short["answeredHosts"], json!(["local", "cc-02"]));
    let ids: Vec<_> = short["providers"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["providerInstanceId"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["codex"]);
    assert_eq!(short["providers"][0]["hosts"], json!(["*"]));
}
