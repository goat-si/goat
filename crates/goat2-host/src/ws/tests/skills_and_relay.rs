use super::*;

#[tokio::test]
async fn w4_3_skills_mcp_and_agent_tools_over_ws() {
    let dir = tempfile::tempdir().unwrap();
    let (lane_store, _) = crate::store::LaneAStore::open_unsynced(dir.path()).unwrap();
    let store: Arc<dyn crate::store::ThreadStore> = Arc::new(lane_store);
    let mut opts = crate::core::HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "secret".into(),
        dir.path().to_string_lossy().into_owned(),
    );
    // Isolate from the developer machine's real `$HOME` skills directories.
    opts.skills_home_dir = Some(dir.path().join("fake-home"));
    let host = Arc::new(
        crate::core::Host::open_with_factories(
            opts,
            store,
            std::collections::BTreeMap::new(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap(),
    );
    let listener = super::test_listener();
    let addr = listener.local_addr().unwrap();
    let router = router(host.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let url = format!("ws://{addr}/ws");
    let mut ws = connect(&url).await;
    // A local UI connection to a core Host first receives the computer-use emergency stop state.
    assert_eq!(read(&mut ws).await["type"], "computer_use_state");

    // 1. subscribe_settings reports defaults and externalMcpInjectionEnabled: true.
    write(
        &mut ws,
        json!({"type": "subscribe_settings", "subId": "s1"}),
    )
    .await;
    let initial = read(&mut ws).await;
    assert_eq!(initial["type"], "settings");
    assert_eq!(initial["externalMcpInjectionEnabled"], true);
    assert_eq!(initial["settings"]["agentToolListing"], "core");
    assert_eq!(initial["settings"]["enableAgentThemeWrites"], false);
    assert_eq!(initial["settings"]["disabledBuiltInSkills"], json!([]));
    assert_eq!(initial["settings"]["disabledGlobalSkills"], json!([]));
    assert_eq!(initial["settings"]["mcpServers"], json!({}));

    // 2. update_settings updates AgentTools & disabledGlobalSkills and broadcasts settings.
    write(
        &mut ws,
        json!({
            "type": "update_settings",
            "reqId": "r-upd",
            "clientRequestId": "c-upd",
            "agentToolListing": "core_eval",
            "enableAgentThemeWrites": true,
            "disabledBuiltInSkills": ["goat-docs"],
            "disabledGlobalSkills": ["goat:alpha"]
        }),
    )
    .await;
    let f1 = read(&mut ws).await;
    let f2 = read(&mut ws).await;
    let (cmd_res, settings_frame) = if f1["type"] == "command_result" {
        (f1, f2)
    } else {
        (f2, f1)
    };
    assert_eq!(cmd_res["ok"], true);
    assert_eq!(settings_frame["settings"]["agentToolListing"], "core_eval");
    assert_eq!(settings_frame["settings"]["enableAgentThemeWrites"], true);
    assert_eq!(
        settings_frame["settings"]["disabledBuiltInSkills"],
        json!(["goat-docs"])
    );
    assert_eq!(
        settings_frame["settings"]["disabledGlobalSkills"],
        json!(["goat:alpha"])
    );

    // 3. upsert_mcp_server rejects reserved "goat" (case-insensitive) with structured error.
    for (idx, bad_name) in ["goat", "GOAT"].iter().enumerate() {
        write(
            &mut ws,
            json!({
                "type": "upsert_mcp_server",
                "reqId": format!("r-res-{idx}"),
                "clientRequestId": format!("c-res-{idx}"),
                "name": bad_name,
                "server": {
                    "transport": "stdio",
                    "enabled": true,
                    "command": "npx",
                    "args": [],
                    "env": {}
                }
            }),
        )
        .await;
        let res = read(&mut ws).await;
        assert_eq!(res["type"], "command_result");
        assert_eq!(res["ok"], false);
        assert_eq!(res["error"]["reason"], "invalid_request");
        assert_eq!(
            res["error"]["message"],
            goat2_contracts::RESERVED_MCP_SERVER_NAME_ERROR
        );
    }

    // 4. upsert_mcp_server saves secret ONLY in FileSecretStore, NEVER on wire or settings.json.
    let secret_canary = "Bearer ws-secret-canary-98765";
    write(
        &mut ws,
        json!({
            "type": "upsert_mcp_server",
            "reqId": "r-mcp-1",
            "clientRequestId": "c-mcp-1",
            "name": "linear",
            "server": {
                "transport": "http",
                "enabled": true,
                "url": "https://mcp.linear.app/sse",
                "headers": {
                    "Authorization": { "kind": "value", "value": secret_canary }
                }
            }
        }),
    )
    .await;
    let a = read(&mut ws).await;
    let b = read(&mut ws).await;
    let (mcp_res, mcp_settings) = if a["type"] == "command_result" {
        (a, b)
    } else {
        (b, a)
    };
    assert_eq!(mcp_res["ok"], true);
    assert!(!mcp_res.to_string().contains(secret_canary));
    assert!(!mcp_settings.to_string().contains(secret_canary));
    assert_eq!(
        mcp_settings["settings"]["mcpServers"]["linear"]["headers"]["Authorization"]["hasValue"],
        true
    );
    let on_disk = std::fs::read_to_string(dir.path().join("settings.json")).unwrap();
    assert!(!on_disk.contains(secret_canary));

    // 5. Remove MCP server deletes config and secret file.
    write(
        &mut ws,
        json!({
            "type": "remove_mcp_server",
            "reqId": "r-mcp-del",
            "clientRequestId": "c-mcp-del",
            "name": "linear"
        }),
    )
    .await;
    let a = read(&mut ws).await;
    let b = read(&mut ws).await;
    let (del_res, del_settings) = if a["type"] == "command_result" {
        (a, b)
    } else {
        (b, a)
    };
    assert_eq!(del_res["ok"], true);
    assert_eq!(del_settings["settings"]["mcpServers"], json!({}));

    // 6. Global skills rescan and remove over WS.
    let skill_dir = dir.path().join("skills").join("alpha");
    std::fs::create_dir_all(&skill_dir).unwrap();
    std::fs::write(
        skill_dir.join("SKILL.md"),
        "---\nname: Alpha Skill\ndescription: Does alpha things\n---\nBody",
    )
    .unwrap();

    write(
        &mut ws,
        json!({
            "type": "rescan_global_skills",
            "reqId": "r-sk-1",
            "clientRequestId": "c-sk-1"
        }),
    )
    .await;
    let sk_res = read(&mut ws).await;
    assert_eq!(sk_res["ok"], true);
    assert_eq!(
        sk_res["value"]["globalSkills"]["skills"][0]["name"],
        "goat:alpha"
    );
    assert_eq!(
        sk_res["value"]["globalSkills"]["skills"][0]["enabled"],
        false
    );

    write(
        &mut ws,
        json!({
            "type": "remove_global_skill",
            "reqId": "r-sk-del",
            "clientRequestId": "c-sk-del",
            "name": "goat:alpha"
        }),
    )
    .await;
    let a = read(&mut ws).await;
    let b = read(&mut ws).await;
    let (sk_del_res, _) = if a["type"] == "command_result" {
        (a, b)
    } else {
        (b, a)
    };
    assert_eq!(sk_del_res["ok"], true);
    assert_eq!(sk_del_res["value"]["globalSkills"]["skills"], json!([]));
    assert!(!skill_dir.exists());

    host.shutdown().await;
}

#[tokio::test]
async fn unified_skills_and_zero_prompt_desktop_apps_over_ws() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct FakeDesktopProvider {
        calls: AtomicUsize,
        screen_recording: std::sync::atomic::AtomicBool,
    }
    impl crate::cua::desktop_apps::DesktopAppsProvider for FakeDesktopProvider {
        fn snapshot(
            &self,
            _home_dir: Option<&std::path::Path>,
        ) -> crate::cua::desktop_apps::DesktopAppsSnapshot {
            self.calls.fetch_add(1, Ordering::SeqCst);
            let granted = self.screen_recording.load(Ordering::SeqCst);
            let mut windows_by_pid = std::collections::HashMap::new();
            windows_by_pid.insert(
                202,
                vec![goat2_contracts::DesktopAppWindow {
                    window_id: 77,
                    title: "Design Notes".into(),
                }],
            );
            crate::cua::desktop_apps::DesktopAppsSnapshot {
                running: vec![
                    crate::cua::desktop_apps::RunningAppInfo {
                        name: "GOAT 2 (Dev)".into(),
                        bundle_id: Some("si.goat.goat2.dev".into()),
                        path: Some("/Applications/GOAT 2 (Dev).app".into()),
                        pid: Some(101),
                        frontmost: false,
                    },
                    crate::cua::desktop_apps::RunningAppInfo {
                        name: "Notes".into(),
                        bundle_id: Some("com.apple.Notes".into()),
                        path: Some("/System/Applications/Notes.app".into()),
                        pid: Some(202),
                        frontmost: true,
                    },
                ],
                installed: vec![crate::cua::desktop_apps::InstalledAppInfo {
                    name: "메모".into(),
                    bundle_id: Some("com.apple.Notes".into()),
                    path: "/System/Applications/Notes.app".into(),
                    aliases: vec!["메모".into(), "Notes".into(), "com.apple.Notes".into()],
                    last_used_at: Some("2026-12-01T14:00:00Z".into()),
                    use_count: Some(15),
                }],
                windows_by_pid,
                screen_recording_granted: granted,
                accessibility_granted: granted,
            }
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let ws_dir = dir.path().join("workspace");
    let fake_home = dir.path().join("home");
    for (base, folder, body) in [
        (
            &ws_dir.join(".agents/skills"),
            "ws-skill",
            "---\nname: WS Skill\n---\nWS",
        ),
        (
            &dir.path().join("skills"),
            "host-skill",
            "---\nname: Host Skill\n---\nHOST",
        ),
        (
            &fake_home.join(".gemini/config/skills"),
            "cxc-loop",
            "---\nname: cxc-loop\ndescription: Scoped loop\n---\nCXC",
        ),
        (
            &fake_home.join(".codex/skills"),
            "cxc-loop",
            "---\nname: Codex Loop\n---\nCODEX_CXC",
        ),
        (
            &fake_home.join(".claude/skills"),
            "claude-skill",
            "---\nname: Claude\n---\nC",
        ),
        (
            &fake_home.join(".agents/skills"),
            "agents-skill",
            "---\nname: Agents\n---\nA",
        ),
    ] {
        let d = base.join(folder);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("SKILL.md"), body).unwrap();
    }

    let provider = Arc::new(FakeDesktopProvider {
        calls: AtomicUsize::new(0),
        screen_recording: std::sync::atomic::AtomicBool::new(false),
    });
    let (lane_store, _) = crate::store::LaneAStore::open_unsynced(dir.path()).unwrap();
    let store: Arc<dyn crate::store::ThreadStore> = Arc::new(lane_store);
    let mut opts = crate::core::HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "secret".into(),
        dir.path().to_string_lossy().into_owned(),
    );
    opts.skills_home_dir = Some(fake_home);
    opts.desktop_apps_provider = Some(provider.clone());
    opts.serves_desktop_apps = Some(true);
    let host = Arc::new(
        crate::core::Host::open_with_factories(
            opts,
            store,
            std::collections::BTreeMap::new(),
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap(),
    );
    let listener = super::test_listener();
    let addr = listener.local_addr().unwrap();
    let router = router(host.clone());
    tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
    let url = format!("ws://{addr}/ws");
    let mut ws = connect(&url).await;
    // A local UI connection to a core Host first receives the computer-use emergency stop state.
    assert_eq!(read(&mut ws).await["type"], "computer_use_state");

    // 1. Unified rescan_global_skills returns all roots in exact precedence + built-ins.
    write(
        &mut ws,
        json!({
            "type": "rescan_global_skills",
            "reqId": "r-uni-1",
            "clientRequestId": "c-uni-1",
            "cwd": ws_dir.to_string_lossy(),
            "includeBuiltIn": true
        }),
    )
    .await;
    let sk_res = read(&mut ws).await;
    assert_eq!(sk_res["ok"], true, "{sk_res}");
    let entries = sk_res["value"]["globalSkills"]["skills"]
        .as_array()
        .unwrap();
    let pairs: Vec<(&str, &str, &str)> = entries
        .iter()
        .map(|e| {
            (
                e["name"].as_str().unwrap(),
                e["source"].as_str().unwrap(),
                e["slug"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        pairs,
        vec![
            ("ws-skill", "workspace", "ws-skill"),
            ("goat:host-skill", "goat", "goat:host-skill"),
            ("cxc-loop", "antigravity", "cxc-loop"),
            ("cxc-loop", "codex", "cxc-loop"),
            ("claude-skill", "claude", "claude-skill"),
            ("agents-skill", "agents", "agents-skill"),
            ("goat-discipline", "builtin", "goat-discipline"),
            ("goat-docs", "builtin", "goat-docs"),
        ]
    );

    // 2. list_desktop_apps is a reserved read: identical repeat reruns fresh (sees flipped
    //    permission state), while changed args under the same key conflict.
    write(
        &mut ws,
        json!({
            "type": "list_desktop_apps",
            "reqId": "r-da-1",
            "clientRequestId": "c-da-key"
        }),
    )
    .await;
    let da1 = read(&mut ws).await;
    assert_eq!(da1["ok"], true, "{da1}");
    assert_eq!(da1["value"]["desktopApps"]["windowTitlesAvailable"], false);
    assert_eq!(
        da1["value"]["desktopApps"]["apps"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        da1["value"]["desktopApps"]["apps"][0]["id"],
        "com.apple.Notes"
    );
    assert_eq!(da1["value"]["desktopApps"]["apps"][0]["name"], "메모");
    assert_eq!(da1["value"]["desktopApps"]["apps"][0]["frontmost"], true);
    assert!(
        da1["value"]["desktopApps"]["apps"][0]
            .get("windows")
            .is_none()
    );

    provider.screen_recording.store(true, Ordering::SeqCst);
    write(
        &mut ws,
        json!({
            "type": "list_desktop_apps",
            "reqId": "r-da-2",
            "clientRequestId": "c-da-key"
        }),
    )
    .await;
    let da2 = read(&mut ws).await;
    assert_eq!(da2["ok"], true, "{da2}");
    assert_eq!(da2["value"]["desktopApps"]["windowTitlesAvailable"], true);
    assert_eq!(
        da2["value"]["desktopApps"]["apps"][0]["windows"][0]["title"],
        "Design Notes"
    );
    assert_eq!(provider.calls.load(Ordering::SeqCst), 2);

    // Changing threadId under the same reserved read key must conflict.
    write(
        &mut ws,
        json!({
            "type": "list_desktop_apps",
            "reqId": "r-da-conflict",
            "clientRequestId": "c-da-key",
            "threadId": "thread-1"
        }),
    )
    .await;
    let da_conflict = read(&mut ws).await;
    assert_eq!(da_conflict["ok"], false);
    assert_eq!(da_conflict["error"]["reason"], "idempotency_conflict");

    host.shutdown().await;
}

/// P3-S relay: desktop_screen_attach is answered from the raw frame, credential first and
/// then version (a missing credential is not_authorized, never a parse error), and nothing of
/// the frame is echoed. Replies count only from the attached connection, and a newer attach
/// replaces the older one, whose request in flight ends without an answer.
#[tokio::test]
async fn the_desktop_screen_relay_attaches_with_its_credential_only() {
    use crate::screen::relay::{TabPort, TabSend};
    use goat2_contracts::screen_relay::{ScreenRelayUrl, ScreenTabOutcome, ScreenTabRequest};
    let (_dir, host, url) = setup().await;
    host.screen_relay.set_environment("env".into());
    let credential = host.screen_relay.credential_for_host_json().to_owned();
    let wrong = crate::screen::relay::new_credential();
    let epoch = "0123456789abcdef0123456789abcdef";
    let attach = |req: &str, version: Value, credential: Option<&str>| {
        let mut frame =
            json!({"type":"desktop_screen_attach","reqId":req,"version":version,"epoch":epoch});
        if let Some(c) = credential {
            frame["relayCredential"] = json!(c);
        }
        frame
    };
    async fn answer(ws: &mut Socket, frame: Value) -> Value {
        write(ws, frame).await;
        read_until(ws, |f| f["type"] == "command_result").await
    }
    let mut ws = connect(&url).await;
    for (req, version, sent, reason) in [
        ("a1", json!(2), None, "not_authorized"),
        ("a2", json!(7), Some(wrong.as_str()), "not_authorized"),
        (
            "a3",
            json!(1),
            Some(credential.as_str()),
            "version_unsupported",
        ),
    ] {
        let result = answer(&mut ws, attach(req, version, sent)).await;
        assert_eq!(result["reqId"], req);
        assert_eq!(result["ok"], false);
        assert_eq!(result["error"]["reason"], reason, "{result}");
        assert!(!result.to_string().contains(&credential) && !result.to_string().contains(&wrong));
    }
    assert!(!host.screen_relay.is_attached());
    let result = answer(&mut ws, attach("a4", json!(2), Some(&credential))).await;
    assert_eq!(result["ok"], true, "{result}");
    assert!(!result.to_string().contains(&credential));

    let open = || ScreenTabRequest::Open {
        url: ScreenRelayUrl::new("http://localhost:3000").unwrap(),
    };
    let deadline = || tokio::time::Instant::now() + Duration::from_secs(5);
    let relay = host.screen_relay.clone();
    let sent =
        tokio::spawn(async move { relay.send(&ThreadId::from("t"), open(), deadline()).await });
    let request = read_until(&mut ws, |f| f["type"] == "screen_tab_request").await;
    assert_eq!(request["threadKey"], "env:t", "{request}");
    assert_eq!(request["request"]["op"], "open");
    let reply = json!({"type":"screen_tab_reply","id":request["id"],"outcome":{"kind":"ok"}});

    let mut other = connect(&url).await;
    write(&mut other, reply.clone()).await;
    let refused = read_until(&mut other, |f| f["type"] == "error").await;
    assert_eq!(refused["code"], "not_authorized");
    write(&mut ws, reply).await;
    assert!(matches!(
        sent.await.unwrap(),
        TabSend::Answered(ScreenTabOutcome::Ok { .. })
    ));

    let relay = host.screen_relay.clone();
    let pending =
        tokio::spawn(async move { relay.send(&ThreadId::from("t"), open(), deadline()).await });
    read_until(&mut ws, |f| f["type"] == "screen_tab_request").await;
    let result = answer(&mut other, attach("b1", json!(2), Some(&credential))).await;
    assert_eq!(result["ok"], true, "{result}");
    assert!(matches!(pending.await.unwrap(), TabSend::NoAnswer));
    drop(ws);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(
        host.screen_relay.is_attached(),
        "the replaced connection's close keeps the newer one"
    );
    drop(other);
    let deadline_end = tokio::time::Instant::now() + Duration::from_secs(5);
    while host.screen_relay.is_attached() {
        assert!(
            tokio::time::Instant::now() < deadline_end,
            "the closed attachment detaches"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Review r2 P1 (05a7a2cd): a relay request whose write is still stuck at its deadline (the
/// desktop stopped reading) never completes late: the host drops the connection, and every
/// request ends without an answer or unsent (none answered).
#[tokio::test]
async fn a_relay_write_stuck_past_its_deadline_drops_the_connection() {
    use crate::screen::relay::{TabPort, TabSend};
    use goat2_contracts::screen_relay::{ScreenRelayUrl, ScreenTabRequest};
    let (_dir, host, url) = setup().await;
    host.screen_relay.set_environment("env".into());
    let credential = host.screen_relay.credential_for_host_json().to_owned();
    let mut ws = connect_slow_reader(&url).await;
    write(
        &mut ws,
        json!({"type":"desktop_screen_attach","reqId":"a","version":2,
        "epoch":"0123456789abcdef0123456789abcdef","relayCredential":credential}),
    )
    .await;
    let attached = read_until(&mut ws, |f| f["type"] == "command_result").await;
    assert_eq!(attached["ok"], true, "{attached}");
    // From here the desktop reads nothing. Requests go out in waves until one write is stuck
    // past its deadline and the host drops the connection: a loaded machine may admit only a
    // few frames per wave, and those can all fit in the socket buffers (E2 flake, load 40),
    // so the test keeps adding bytes rather than assume the first burst fills every buffer.
    let long = format!("http://x.test/{}", "a".repeat(7_900));
    let gone_by = tokio::time::Instant::now() + Duration::from_secs(30);
    let mut sends = Vec::new();
    while host.screen_relay.is_attached() {
        assert!(
            tokio::time::Instant::now() < gone_by,
            "the host drops a connection whose relay write outlived its deadline"
        );
        let deadline = tokio::time::Instant::now() + Duration::from_millis(1500);
        sends.extend((0..200).map(|_| {
            let relay = host.screen_relay.clone();
            let url = ScreenRelayUrl::new(long.clone()).unwrap();
            tokio::spawn(async move {
                relay
                    .send(
                        &ThreadId::from("t"),
                        ScreenTabRequest::Open { url },
                        deadline,
                    )
                    .await
            })
        }));
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    // None is answered: unwritten (NotSent), written but unanswered (NoAnswer), or sent after
    // the drop to a host with no desktop attached (Unavailable, nothing sent).
    for send in sends {
        let ended = send.await.unwrap();
        assert!(
            matches!(
                ended,
                TabSend::NoAnswer | TabSend::NotSent | TabSend::Unavailable
            ),
            "{ended:?}"
        );
    }
    drop(ws);
}
