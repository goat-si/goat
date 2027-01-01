use goat2_contracts::goat_app::GoatAppCaller::{Bot, ExternalAcp, LocalAgent, Person};
use goat2_contracts::{RunId, ThreadKind};

use super::super::manage::tests::*;
use super::super::page::tests::{asked, opens};
use super::*;

#[test]
fn an_agent_counts_as_whoever_started_its_thread() {
    let card = |id: &str, patch: Value| -> ThreadCard {
        let mut card = json!({
            "id": id, "kind": "worker", "title": id, "projectId": null, "botId": null, "parent": null,
            "engine": {
                "providerInstanceId": "codex", "runtimeMode": "full-access", "cwd": "/repo",
                "modelSelection": { "instanceId": "codex", "model": "m" }
            },
            "status": "idle", "needsYou": null, "latestAnswerExcerpt": "", "followUpMode": "steer",
            "engineRef": null, "archivedAt": null, "createdAt": "2026-12-01T00:00:00Z",
            "updatedAt": "2026-12-01T00:00:00Z", "latestRunCompletedAt": null,
            "children": { "running": 0, "total": 0 }, "epoch": "e", "appliedSeq": 1, "cardSeq": 1
        });
        for (key, field) in patch.as_object().unwrap() {
            card[key] = field.clone();
        }
        serde_json::from_value(card).unwrap()
    };
    let below = |parent: &str| json!({"parent": {"threadId": parent, "byItemId": "item"}});
    let fork =
        |of: &str| json!({"kind": "user", "forkedFrom": {"threadId": of, "seq": 1, "runId": null}});
    let client = json!({"key": "oc_1", "label": "outside", "kind": "other", "transport": "mcp"});
    let launch = |by: &str, machine: Value| {
        json!({"kind": "user", "launchedBy": {
            "kind": "launch", "threadId": by, "environmentId": machine,
            "environmentLabel": null, "threadTitle": null
        }})
    };
    let cards = [
        card("person", json!({"kind": "user"})),
        card("child", below("person")),
        card("launched", launch("child", Value::Null)),
        card("outside", json!({"kind": "user", "originClient": client})),
        card("grandchild", below("outside")),
        card("fork", fork("outside")),
        card("orphan", below("deleted")),
        card("elsewhere", launch("person", json!("another-machine"))),
        card("bot", json!({"kind": "bot"})),
        card("work", launch("bot", Value::Null)),
        card("own fork", fork("person")),
    ];
    let who = |id: &str| {
        let caller = Caller {
            thread_id: ThreadId::new(id),
            run_id: RunId::new("run"),
            process_generation: 1,
            kind: ThreadKind::Worker,
        };
        let find = |id: &ThreadId| cards.iter().find(|card| card.id == *id).cloned();
        caller_of(&caller, find, |card| card.kind == ThreadKind::Bot)
    };
    for (expected, threads) in [
        (
            LocalAgent,
            ["person", "child", "launched", "own fork"].as_slice(),
        ),
        (Bot, &["bot", "work"]),
        (
            ExternalAcp,
            &[
                "outside",
                "grandchild",
                "fork",
                "orphan",
                "elsewhere",
                "unknown",
            ],
        ),
    ] {
        for thread in threads {
            assert_eq!(who(thread), expected, "{thread}");
        }
    }
}

/// The owner's bots reach an app like the owner's agents. An outside client sees and reaches it only after a person
/// says so, whatever the manifest wishes, and until then it looks as if it were not installed.
#[tokio::test]
async fn an_app_is_there_only_for_the_callers_a_person_let_in() {
    let r = rig(&[(SHA_1, web_app(), "")]);
    r.install().await;
    const TOOL: &str = "app.goat_canvas.read_layers";
    for (who, open) in [
        (Person, true),
        (LocalAgent, true),
        (Bot, true),
        (ExternalAcp, false),
    ] {
        let seen = r.seen(who, "").await;
        assert_eq!(seen.as_array().unwrap().len(), usize::from(open), "{who:?}");
        let expected = if open {
            "app_not_open"
        } else {
            "app_not_available"
        };
        assert_eq!(r.call(who, TOOL).await, Err(expected.into()), "{who:?}");
    }
    let bots_off = json!({"appId": "goat-canvas", "permissions": {"bots": false}});
    r.rpc("set_permissions", bots_off).await.unwrap();
    let missing = (r.hub).dispatch(user(Bot), None, "app.nowhere.read_layers", json!({}));
    let closed = r.hub.dispatch(user(Bot), None, TOOL, json!({}));
    assert_eq!(missing.await.unwrap_err(), closed.await.unwrap_err());

    for (grant, who, other) in [
        ("externalAcp", ExternalAcp, Bot),
        ("bots", Bot, ExternalAcp),
    ] {
        let set = |on| json!({"appId": "goat-canvas", "permissions": {grant: on}});
        r.rpc("set_permissions", set(true)).await.unwrap();
        assert_eq!(r.call(who, TOOL).await, Err("app_not_open".into()));
        assert_eq!(r.seen(other, "canvas").await, json!([]), "{grant}");
        // The owner takes the app away while GOAT opens the page for this very call.
        let mut window = r.hub.window_events();
        let revoke = async {
            let asked = asked(&mut window).await;
            r.rpc("set_permissions", set(false)).await.unwrap();
            opens(&r, &asked).await
        };
        let (called, page) = tokio::join!(r.call(who, TOOL), revoke);
        assert_eq!(called, Err("app_not_available".into()), "{grant}");
        let close = json!({"appId": "goat-canvas", "frameGeneration": page["frameGeneration"]});
        r.rpc("close", close).await.unwrap();
        r.rpc("set_permissions", set(false)).await.unwrap();
    }
    let network = json!({"appId": "goat-canvas", "permissions": {"network": true}});
    assert_eq!(
        r.rpc("set_permissions", network).await,
        Err("invalid_app".into())
    );

    // The list stays short; one named tool brings its arguments.
    let listed = r.seen(LocalAgent, "design canvas").await;
    assert_eq!(listed[0]["slots"], json!(["tab"]));
    assert_eq!(listed[0]["tools"][0]["path"], TOOL);
    assert!(listed[0]["tools"][0].get("inputSchema").is_none());
    let named = r.seen(LocalAgent, TOOL).await;
    assert!(named[0]["tools"][0]["inputSchema"]["properties"]["frame"].is_object());
    assert_eq!(r.seen(LocalAgent, "spreadsheet").await, json!([]));
}

/// The last answer decides which rows show, whatever showed when its call began. An answer of a version that is gone
/// decides nothing.
#[tokio::test]
async fn the_last_answer_decides_the_rows_of_an_app() {
    let r = rig(&[]);
    r.bridge().await;
    let app = || r.hub.store.get("bridge").unwrap();
    let answer = |id: &str| json!({"_meta": {ROWS: [{"id": id, "title": id}]}});
    r.hub.keep_rows(&app(), answer("first")).await;
    let began = app();
    for id in ["second", "first"] {
        r.hub.keep_rows(&began, answer(id)).await;
        assert_eq!(app().sidebar_items().unwrap()[0].id, id);
    }
    let mut newer = bridge_app();
    newer["version"] = json!("2");
    let path = folder(&r.dir.path().join("app"), &newer, "");
    let update = r.rpc("install_local", json!({"path": path}));
    update.await.unwrap();
    r.hub.keep_rows(&began, answer("late")).await;
    assert_eq!(app().sidebar_items(), None);
}

#[tokio::test(start_paused = true)]
async fn an_open_frame_that_never_answers_is_a_timeout() {
    let r = rig(&[(SHA_1, web_app(), "")]);
    let app = r.install().await;
    let shell = json!({"kind": "desktop", "origin": "goat2://app"});
    let open = json!({"appId": "goat-canvas", "shell": shell, "threadId": "thr_1"});
    let frame = r.rpc("open", open).await.unwrap();
    assert_eq!((&frame["tools"], &frame["app"]), (&json!(true), &app));
    let poll = json!({"frameGeneration": frame["frameGeneration"]}).to_string();
    let render = r.hub.parts.render.as_ref().unwrap();
    let handle = frame["bridgeHandle"].as_str();
    render.events(handle, poll.as_bytes()).await.unwrap();
    let called = r.call(LocalAgent, "app.goat_canvas.read_layers").await;
    assert_eq!(called, Err("app_tool_timeout".into()));
}

/// The program of an app starts only after a person allowed that exact bundle, and ends with every change.
#[tokio::test]
async fn a_program_runs_only_the_code_a_person_agreed_to() {
    let mut wider = program_app();
    wider["runtime"]["sidecar"]["args"] = json!(["server.js", "--all"]);
    let r = rig(&[(SHA_1, program_app(), "v1"), (SHA_2, wider, "v2")]);
    let app = r.install().await;
    assert_eq!(app["notGranted"], json!(["sidecar"]));
    const SUM: &str = "app.sheets.sum";
    let needs_consent = Err("sidecar_consent_required".into());
    assert_eq!(r.call(LocalAgent, SUM).await, needs_consent);

    let consent =
        |bundle: &Value| json!({"appId": "sheets", "sidecarConsent": true, "bundleId": bundle});
    let blind = r.rpc("set_permissions", consent(&json!("other"))).await;
    assert_eq!(blind, Err("invalid_app".into()));
    assert!(r.programs().iter().all(|p| !p.starts_with("open")));
    r.rpc("set_permissions", consent(&app["bundleId"]))
        .await
        .unwrap();
    assert_eq!(r.call(LocalAgent, SUM).await, Ok(json!(["sum", "v1"])));

    let update = json!({"appId": "sheets", "commitSha": SHA_2});
    let updated = r.rpc("update_sha", update).await.unwrap();
    assert_eq!(updated["app"]["sidecarConsentAccepted"], false);
    assert!(r.programs().ends_with(&["stop sheets".into()]));
    assert_eq!(r.call(LocalAgent, SUM).await, needs_consent);

    let removal = r.rpc("uninstall", json!({"appId": "sheets"})).await;
    let revision = removal.unwrap()["revision"].clone();
    assert!(revision.as_u64() > updated["app"]["revision"].as_u64());
    let left = r.rpc("list", json!({})).await.unwrap();
    assert_eq!(
        left,
        json!({"apps": [], "revision": revision, "threads": true})
    );
    assert_eq!(
        r.call(LocalAgent, SUM).await,
        Err("app_not_available".into())
    );
}
