//! The `slack.*` and `discord.*` tools (catalog/slack.json, catalog/discord.json): an unconnected
//! host lists, describes and serves none of them; a connected host lists every Slack tool but
//! search (who may run a workspace tool is the host's call-time check), and search appears and
//! runs only with its opt-in and user token, refused fail-closed otherwise, also when called by name.
use super::*;
use goat2_contracts::{DISCORD_TOOL_PATHS, DiscordToolGate, SlackToolGate, SlackToolTier};

const CONNECTED: [&str; 10] = [
    "goat_slack_reply",
    "goat_slack_thread_read",
    "goat_slack_react",
    "goat_slack_upload",
    "goat_slack_channels_list",
    "goat_slack_send",
    "goat_slack_join",
    "goat_slack_members_list",
    "goat_slack_user_lookup",
    "goat_slack_history",
];

fn slack_names(list: &Value) -> Vec<String> {
    list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .filter(|n| n.starts_with("goat_slack_"))
        .map(str::to_owned)
        .collect()
}

fn gate(connected: bool, members: bool, history: bool, search: bool) -> SlackToolGate {
    SlackToolGate {
        connected,
        members,
        history,
        search,
    }
}

fn args_for(path: &str) -> Value {
    match path {
        "slack.reply" => json!({"text": "hi"}),
        "slack.react" => json!({"name": "eyes"}),
        "slack.upload" => json!({"path": "/tmp/x"}),
        "slack.history" => json!({"channelId": "C0123456789"}),
        "slack.search" => json!({"query": "q"}),
        _ => json!({}),
    }
}

async fn call_path(url: &str, path: &str) -> Value {
    call(
        url,
        "good",
        "goat_call",
        json!({"path": path, "args": args_for(path)}),
    )
    .await
}

#[tokio::test]
async fn unconnected_host_carries_zero_slack_tool_bytes() {
    let (url, host) = serve().await;
    for token in ["good", "listing-full"] {
        let list = rpc(&url, token, "tools/list", json!({})).await;
        assert!(slack_names(&list).is_empty(), "{token}");
        let text = list["result"].to_string();
        for (path, _) in SlackToolTier::PATHS {
            assert!(!text.contains(path), "{token} lists {path}");
        }
    }
    for args in [
        json!({}),
        json!({"query": "slack reply thread react upload members history search"}),
        json!({"resource": "slack"}),
        json!({"paths": ["slack.reply", "slack.search"]}),
        json!({"path": "slack.reply", "detail": "full"}),
    ] {
        let answer = call(&url, "good", "goat_describe", args.clone()).await;
        let text = answer.to_string();
        // A path the caller asked for comes back only as missing; no catalog text is sent.
        let asked = args.get("path").is_some() || args.get("paths").is_some();
        for (path, _) in SlackToolTier::PATHS {
            let summary = entry(path).unwrap()["summary"].as_str().unwrap();
            assert!(
                !text.contains(summary),
                "describe {args} shows {path}: {text}"
            );
            assert!(
                asked || !text.contains(path),
                "describe {args} names {path}: {text}"
            );
        }
        assert!(!text.contains("goat_slack_"), "describe {args}: {text}");
        assert!(answer["value"]["entry"].is_null(), "{text}");
        let entries = answer["value"]["entries"]
            .as_array()
            .cloned()
            .unwrap_or_default();
        assert!(
            entries
                .iter()
                .all(|e| !e["path"].as_str().unwrap_or("").starts_with("slack.")),
            "{text}"
        );
    }
    for (path, _) in SlackToolTier::PATHS {
        let answer = call_path(&url, path).await;
        assert_eq!(
            answer["error"]["reason"], "slack_not_connected",
            "{path}: {answer}"
        );
    }
    assert!(host.slack_calls.lock().unwrap().is_empty());
}

#[tokio::test]
async fn connected_host_lists_every_slack_tool_but_search_without_its_opt_in() {
    let (url, host) = serve().await;
    *host.slack_gate.lock().unwrap() = gate(true, false, false, false);
    let list = rpc(&url, "listing-full", "tools/list", json!({})).await;
    assert_eq!(slack_names(&list), CONNECTED);
    // The core listing stays the resident pair: Slack tools are found on demand.
    assert!(slack_names(&rpc(&url, "good", "tools/list", json!({})).await).is_empty());
    let found = call(&url, "good", "goat_describe", json!({"resource": "slack"})).await;
    let shown: Vec<&str> = found["value"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["path"].as_str())
        .collect();
    assert_eq!(shown.len(), 10, "{shown:?}");
    assert!(!shown.contains(&"slack.search"));
    for (path, tier) in SlackToolTier::PATHS {
        let answer = call_path(&url, path).await;
        if tier == SlackToolTier::Search {
            assert_eq!(answer["error"]["reason"], "slack_search_opt_in_required");
        } else {
            // Members and history reach the host, which checks the caller and the opt-ins.
            assert_eq!(answer["value"]["ran"], path, "{answer}");
        }
    }
    assert_eq!(host.slack_calls.lock().unwrap().len(), 10);
}

#[tokio::test]
async fn slack_read_alias_uses_the_thread_read_gate_and_executor() {
    let (url, host) = serve().await;
    let off = call_path(&url, "slack.read").await;
    assert_eq!(off["error"]["reason"], "slack_not_connected");
    assert!(host.slack_calls.lock().unwrap().is_empty());
    *host.slack_gate.lock().unwrap() = gate(true, false, false, false);
    let on = call_path(&url, "slack.read").await;
    assert_eq!(on["value"]["ran"], "slack.thread_read");
}

#[tokio::test]
async fn search_appears_and_runs_only_with_its_opt_in() {
    let (url, host) = serve().await;
    *host.slack_gate.lock().unwrap() = gate(true, true, true, true);
    let listed = slack_names(&rpc(&url, "listing-full", "tools/list", json!({})).await);
    let mut expected: Vec<&str> = CONNECTED.to_vec();
    expected.push("goat_slack_search");
    assert_eq!(listed, expected);
    let answer = call_path(&url, "slack.search").await;
    assert_eq!(answer["value"]["ran"], "slack.search", "{answer}");
}

#[tokio::test]
async fn slack_upload_blocks_secret_files_and_safety_bypass_args_before_dispatch() {
    let (url, host) = serve().await;
    *host.slack_gate.lock().unwrap() = gate(true, false, false, false);

    let dir = tempfile::tempdir().unwrap();
    let pem_file = dir.path().join("notes.txt");
    let pem = format!(
        "-----BEGIN {}-----\nMIIEowIBAAKCAQEAtest\n-----END {}-----\n",
        "RSA PRIVATE KEY", "RSA PRIVATE KEY"
    );
    std::fs::write(&pem_file, pem).unwrap();

    let blocked_upload = call(
        &url,
        "good",
        "goat_call",
        json!({"path": "slack.upload", "args": {"path": pem_file.to_string_lossy()}}),
    )
    .await;
    assert_eq!(
        blocked_upload["error"]["reason"],
        crate::mcp::outbound_upload_guard::ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED,
        "{blocked_upload}"
    );

    let blocked_bypass = call(
        &url,
        "good",
        "goat_call",
        json!({"path": "slack.reply", "args": {"text": "hi", "bypassSafetyGate": true}}),
    )
    .await;
    assert_eq!(
        blocked_bypass["error"]["reason"],
        crate::mcp::safety_gate::ERR_IMMUTABLE_SAFETY_GATE_DENIED,
        "{blocked_bypass}"
    );

    assert!(
        host.slack_calls.lock().unwrap().is_empty(),
        "blocked calls must never reach downstream Slack dispatch"
    );
}

#[tokio::test]
async fn discord_tools_exist_only_while_discord_is_connected() {
    let (url, host) = serve().await;
    for token in ["good", "listing-full"] {
        let text = rpc(&url, token, "tools/list", json!({})).await.to_string();
        assert!(!text.contains("goat_discord_"), "{token}");
    }
    let described = call(
        &url,
        "good",
        "goat_describe",
        json!({"resource": "discord"}),
    )
    .await;
    assert!(
        !described.to_string().contains("discord.send"),
        "{described}"
    );
    for path in DISCORD_TOOL_PATHS {
        let answer = call(&url, "good", "goat_call", json!({"path": path, "args": {}})).await;
        assert_eq!(answer["error"]["reason"], "discord_not_connected", "{path}");
    }
    assert!(host.discord_calls.lock().unwrap().is_empty());

    *host.discord_gate.lock().unwrap() = DiscordToolGate { connected: true };
    let list = rpc(&url, "listing-full", "tools/list", json!({})).await;
    let names: Vec<&str> = list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|t| t["name"].as_str())
        .filter(|n| n.starts_with("goat_discord_"))
        .collect();
    assert_eq!(names.len(), DISCORD_TOOL_PATHS.len(), "{names:?}");
    for path in DISCORD_TOOL_PATHS {
        let answer = call(&url, "good", "goat_call", json!({"path": path, "args": {}})).await;
        assert_eq!(answer["value"]["ran"], path, "{answer}");
    }
}
