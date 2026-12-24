//! HostSettings.agent_tool_listing reaches MCP `tools/list` through the caller's grant (GOAT 1
//! apps/server/src/mcp/toolListing.ts:59-88 at 98ff572b9c2): `core` lists the core entries,
//! `full` every tool the caller may use, and only core entries load up front.
use super::*;

fn names(list: &Value) -> Vec<String> {
    list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect()
}

#[tokio::test]
async fn core_listing_lists_only_core_and_gated_tools() {
    let (url, _host) = serve().await;
    for token in ["good", "listing-core-eval"] {
        let listed = names(&rpc(&url, token, "tools/list", json!({})).await);
        assert_eq!(
            listed,
            ["goat_describe", "goat_call", "goat_screen_run"],
            "{token}"
        );
    }
}

/// An agent waits for tools/list before its first turn, and `agy` gives up on it after about 5 s. The media gate
/// probes the signed-in media CLIs, so a listing that never shows media.* tools must not ask for it.
#[tokio::test]
async fn only_the_full_listing_resolves_the_media_gate() {
    let (url, host) = serve().await;
    for token in ["good", "listing-core-eval"] {
        let list = rpc(&url, token, "tools/list", json!({})).await;
        assert_eq!(host.media_gate_lookups.load(Ordering::SeqCst), 0, "{token}");
        // goat_call's Common paths name the image tools all the same.
        let call = list["result"]["tools"][1]["description"].as_str().unwrap();
        assert!(call.contains("(media.generate_image "), "{token}: {call}");
        assert!(call.contains("(media.edit_image "), "{token}: {call}");
    }
    rpc(&url, "listing-full", "tools/list", json!({})).await;
    assert_eq!(host.media_gate_lookups.load(Ordering::SeqCst), 1);
}

/// Part 90 G-02: with every screen surface off, goat_screen_run leaves tools/list and goat_describe
/// shows screen.run nowhere (entries, search, full listing), so the agent pays 0 bytes for it.
#[tokio::test]
async fn screen_tools_leave_listing_and_describe_when_every_screen_surface_is_off() {
    let (url, host) = serve().await;
    // A screen.run entry (other entries' prose and the caller's own query may name it).
    let searched = |v: &Value| v.to_string().contains(r#""path":"screen.run""#);
    let on = call(
        &url,
        "good",
        "goat_describe",
        json!({"query": "screen run cell"}),
    )
    .await;
    assert!(
        searched(&on),
        "screen.run is searchable while a surface is on: {on}"
    );
    host.screen_surfaces_off.store(true, Ordering::SeqCst);
    for token in ["good", "listing-full"] {
        let listed = names(&rpc(&url, token, "tools/list", json!({})).await);
        assert!(
            !listed.iter().any(|n| n == "goat_screen_run"),
            "{token}: {listed:?}"
        );
        assert!(listed.iter().any(|n| n == "goat_describe"), "{token}");
    }
    for args in [
        json!({"query": "screen run cell"}),
        json!({"path": "screen.run"}),
        json!({"resource": "screen"}),
        json!({}),
    ] {
        let described = call(&url, "good", "goat_describe", args.clone()).await;
        assert!(!searched(&described), "{args}: {described}");
    }
}

/// Clients that defer MCP tool schemas behind a search read their own `_meta` key for "load this
/// tool up front"; every eager tool carries each known key and deferred tools carry none.
#[tokio::test]
async fn eager_tools_carry_every_client_always_load_key() {
    let (url, _host) = serve().await;
    for token in ["good", "listing-full"] {
        let list = rpc(&url, token, "tools/list", json!({})).await;
        for tool in list["result"]["tools"].as_array().unwrap() {
            let name = tool["name"].as_str().unwrap();
            let eager = matches!(name, "goat_describe" | "goat_call" | "goat_screen_run");
            for key in ["anthropic/alwaysLoad", "antigravity/alwaysLoad"] {
                if eager {
                    assert_eq!(tool["_meta"][key], true, "{token} {name} {key}: {tool}");
                } else {
                    assert!(tool["_meta"].get(key).is_none(), "{token} {name} {key}");
                }
            }
        }
    }
}

#[tokio::test]
async fn full_listing_lists_every_available_tool_and_keeps_core_resident() {
    let (url, _host) = serve().await;
    let list = rpc(&url, "listing-full", "tools/list", json!({})).await;
    let tools = list["result"]["tools"].as_array().unwrap();
    let listed = names(&list);
    // The core pair first, then every untiered registry entry the caller may use.
    assert_eq!(&listed[..2], ["goat_describe", "goat_call"]);
    for name in [
        "goat_thread_read",
        "goat_thread_send",
        "goat_thread_list",
        "html_render",
    ] {
        assert!(
            listed.iter().any(|n| n == name),
            "{name} missing: {listed:?}"
        );
    }
    // Gated tiers keep their gates: screen for screen-capable grants, goat_run only when exposed.
    assert!(listed.iter().any(|n| n == "goat_screen_run"));
    assert_eq!(listed.iter().filter(|n| *n == "goat_screen_run").count(), 1);
    // Unavailable to this caller: bot proposals and artifacts are off on the fake host. The
    // fake's thread callers are workers, so thread.report_result is theirs to use.
    for name in ["goat_bot_propose", "goat_bot_proposals"] {
        assert!(
            !listed.iter().any(|n| n == name),
            "{name} listed: {listed:?}"
        );
    }
    let artifact_tool = registry()
        .iter()
        .find(|e| super::artifacts::handles(e["path"].as_str().unwrap()))
        .unwrap();
    assert!(!listed.iter().any(|n| *n == artifact_tool["name"]));
    assert!(listed.iter().any(|n| n == "goat_thread_report_result"));
    let expected = registry()
        .iter()
        .filter(|e| e.get("listing").is_none())
        .filter(|e| !matches!(e["path"].as_str(), Some("bot.propose" | "bot.proposals")))
        .filter(|e| !super::artifacts::handles(e["path"].as_str().unwrap()))
        .filter(|e| !super::media_gen::handles(e["path"].as_str().unwrap()))
        .filter(|e| goat2_contracts::SlackToolTier::of_path(e["path"].as_str().unwrap()).is_none())
        .filter(|e| !goat2_contracts::is_discord_tool_path(e["path"].as_str().unwrap()))
        .filter(|e| !goat2_contracts::is_telegram_tool_path(e["path"].as_str().unwrap()))
        .count();
    assert_eq!(listed.len(), 2 + expected + 1, "{listed:?}");
    for tool in tools {
        let name = tool["name"].as_str().unwrap();
        let resident = tool["_meta"]["anthropic/alwaysLoad"] == true;
        let core_or_gated = matches!(name, "goat_describe" | "goat_call" | "goat_screen_run");
        assert_eq!(resident, core_or_gated, "{name}");
    }
}

#[tokio::test]
async fn full_listing_names_tools_the_call_path_already_accepts() {
    let (url, host) = serve().await;
    let listed = names(&rpc(&url, "listing-full", "tools/list", json!({})).await);
    for name in &listed {
        assert!(
            entry(name).is_some(),
            "{name} is listed but does not resolve"
        );
    }
    // A listed non-core tool runs the same route as goat_call with its path.
    let direct = call(&url, "listing-full", "goat_thread_list", json!({})).await;
    let indirect = call(
        &url,
        "listing-full",
        "goat_call",
        json!({"path":"thread.list", "args":{}}),
    )
    .await;
    assert_eq!(direct, indirect);
    assert!(host.routes.lock().unwrap().contains(&"thread.list"));
}

#[test]
fn full_listing_leaves_out_what_the_caller_cannot_use() {
    let report = entry("thread.report_result").unwrap();
    let propose = entry("bot.propose").unwrap();
    let read = entry("thread.read").unwrap();
    let caller = |kind| api::Caller {
        thread_id: ThreadId::from("t"),
        run_id: RunId::from("r"),
        process_generation: 1,
        kind,
    };
    let off = super::describe::Switches {
        slack: Default::default(),
        discord: Default::default(),
        telegram: Default::default(),
        media: Default::default(),
        proposals: false,
        artifacts: false,
        screen_tools: true,
    };
    let all = super::describe::Switches::all_for_tests();
    let user = caller(ThreadKind::User);
    let worker = caller(ThreadKind::Worker);
    assert!(!super::describe::listed_in_full(report, Some(&user), &off));
    assert!(super::describe::listed_in_full(report, Some(&worker), &off));
    assert!(!super::describe::listed_in_full(
        propose,
        Some(&worker),
        &off
    ));
    assert!(super::describe::listed_in_full(
        propose,
        Some(&worker),
        &all
    ));
    // No resolved caller: switches still apply and the worker-only path stays unlisted.
    assert!(super::describe::listed_in_full(read, None, &off));
    assert!(!super::describe::listed_in_full(report, None, &all));
    assert!(!super::describe::listed_in_full(propose, None, &off));
    // Unconfigured media tools stay hidden from full listing; configured ones appear.
    let gen_img = entry("media.generate_image").unwrap();
    assert!(!super::describe::listed_in_full(
        gen_img,
        Some(&worker),
        &off
    ));
    assert!(super::describe::listed_in_full(
        gen_img,
        Some(&worker),
        &all
    ));
}
