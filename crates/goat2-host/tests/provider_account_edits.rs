//! One account edit at a time (docs/design/devlog/2026-12-23-multi-account-mcp-cli-remote.md): the machine that
//! owns the accounts applies patch_provider_accounts to its present settings, from its own window and from
//! another machine over Pen 2.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use goat2_contracts::{ClientFrame, CommandError, CommandValue, HostSettings};
use goat2_host::api::WsHost;
use goat2_host::core::Host;
use goat2_host::ws::phone::{PhoneFramePolicy, phone_frame_policy};
use goat2_host::ws::router;
use serde_json::{Value, json};

mod remote_settings_support;
use remote_settings_support::*;

fn edit_frame(key: &str, driver: &str, edit: Value) -> ClientFrame {
    serde_json::from_value(json!({
        "type": "patch_provider_accounts", "reqId": key, "clientRequestId": key,
        "driver": driver, "edit": edit,
    }))
    .unwrap()
}

async fn edit(
    host: &Host,
    key: &str,
    driver: &str,
    edit: Value,
) -> Result<CommandValue, CommandError> {
    host.command(edit_frame(key, driver, edit)).await
}

/// The answer without the marker a replay carries.
fn accounts(value: &CommandValue) -> Value {
    serde_json::to_value(value.provider_accounts.as_ref().expect("providerAccounts")).unwrap()
}

fn settings(host: &Host) -> HostSettings {
    host.settings_store().get()
}

fn paused(host: &Host) -> Vec<String> {
    let mut ids = settings(host)
        .paused_accounts
        .get("codex")
        .cloned()
        .unwrap_or_default();
    ids.sort();
    ids
}

fn default_of(host: &Host) -> Option<String> {
    settings(host).driver_default_accounts.get("codex").cloned()
}

async fn add(host: &Host, id: &str, enabled: bool) {
    let frame = json!({
        "type": "set_provider_instance", "reqId": id, "clientRequestId": format!("add-{id}-{enabled}"),
        "instanceId": id, "driver": "codex", "enabled": enabled,
    });
    host.command(serde_json::from_value(frame).unwrap())
        .await
        .unwrap();
}

/// A host with the accounts codex, codex_a and codex_b.
async fn three_accounts() -> TestHost {
    let host = open_test_host("device-a", "Mac A").await;
    add(&host.host, "codex_a", true).await;
    add(&host.host, "codex_b", true).await;
    host
}

fn add_only(key: &str, id: &str, name: &str) -> ClientFrame {
    serde_json::from_value(json!({
        "type": "set_provider_instance", "reqId": key, "clientRequestId": key, "instanceId": id,
        "driver": "codex", "enabled": true, "displayName": name, "createOnly": true,
    }))
    .unwrap()
}

#[tokio::test]
async fn of_two_adds_with_the_same_id_one_is_made_and_the_other_is_told() {
    let t = open_test_host("device-a", "Mac A").await;
    let host = &t.host;
    let (work, home) = tokio::join!(
        host.command(add_only("k-work", "codex-2", "Work")),
        host.command(add_only("k-home", "codex-2", "Home")),
    );
    let (refused, name, key) = match (work, home) {
        (Ok(_), Err(refused)) => (refused, "Work", "k-work"),
        (Err(refused), Ok(_)) => (refused, "Home", "k-home"),
        both => panic!("exactly one is made: {both:?}"),
    };
    assert_eq!(refused.reason, "instance_exists");
    let kept = || host.provider_registry().instance("codex-2").unwrap();
    assert_eq!(kept().display_name.as_deref(), Some(name));

    // The one whose answer was lost asks again and hears that it is its own.
    host.command(add_only(key, "codex-2", name)).await.unwrap();
    // Letter case makes no other id, and a frame without createOnly still changes the instance.
    let other_case = host.command(add_only("k-case", "CODEX-2", "Case")).await;
    assert_eq!(other_case.unwrap_err().reason, "instance_exists");
    assert_eq!(kept().display_name.as_deref(), Some(name));
    add(host, "codex-2", true).await;
    assert_eq!(kept().display_name, None);
}

#[tokio::test]
async fn each_edit_changes_only_the_entry_it_names() {
    let t = three_accounts().await;
    let host = &t.host;
    host.settings_store()
        .update(|s| {
            s.driver_default_accounts
                .insert("claudeAgent".into(), "claude_work".into());
            s.paused_accounts
                .insert("claudeAgent".into(), vec!["claude_old".into()]);
        })
        .unwrap();

    let set = json!({"kind": "set_default", "instanceId": "codex_a"});
    let answer = edit(host, "k-default", "codex", set).await.unwrap();
    assert_eq!(
        accounts(&answer),
        json!({"driver": "codex", "defaultInstanceId": "codex_a", "order": [], "paused": []})
    );
    let pause = json!({"kind": "set_paused", "instanceId": "codex_b", "paused": true});
    edit(host, "k-pause", "codex", pause).await.unwrap();
    let order = json!({"kind": "set_order", "instanceIds": ["codex_b", "codex"]});
    edit(host, "k-order", "codex", order).await.unwrap();
    let name =
        json!({"kind": "set_display_name", "instanceId": "codex_a", "displayName": "  Work  "});
    let answer = edit(host, "k-name", "codex", name).await.unwrap();
    assert_eq!(
        accounts(&answer),
        json!({"driver": "codex", "defaultInstanceId": "codex_a", "order": ["codex_b", "codex"],
            "paused": ["codex_b"], "displayName": "Work"})
    );

    let named = host.provider_registry().instance("codex_a").unwrap();
    assert_eq!(named.display_name.as_deref(), Some("Work"));
    assert!(named.enabled);
    let now = settings(host);
    assert_eq!(now.driver_default_accounts["claudeAgent"], "claude_work");
    assert_eq!(now.paused_accounts["claudeAgent"], ["claude_old"]);
    assert_eq!(now.provider_account_order["codex"], ["codex_b", "codex"]);

    // The way back leaves no empty entries behind.
    for (key, change) in [
        (
            "b-default",
            json!({"kind": "set_default", "instanceId": "codex"}),
        ),
        (
            "b-pause",
            json!({"kind": "set_paused", "instanceId": "codex_b", "paused": false}),
        ),
        ("b-order", json!({"kind": "set_order", "instanceIds": []})),
        (
            "b-name",
            json!({"kind": "set_display_name", "instanceId": "codex_a", "displayName": ""}),
        ),
    ] {
        edit(host, key, "codex", change).await.unwrap();
    }
    let now = settings(host);
    assert!(!now.driver_default_accounts.contains_key("codex"));
    assert!(!now.paused_accounts.contains_key("codex"));
    assert!(!now.provider_account_order.contains_key("codex"));
    let named = host.provider_registry().instance("codex_a").unwrap();
    assert_eq!(named.display_name, None);
    host.shutdown().await;
}

#[tokio::test]
async fn an_account_of_another_driver_and_an_account_that_cannot_be_the_default_are_refused() {
    let t = three_accounts().await;
    let host = &t.host;
    add(host, "codex_off", false).await;
    let pause = json!({"kind": "set_paused", "instanceId": "codex_b", "paused": true});
    edit(host, "pause", "codex", pause).await.unwrap();
    let before = settings(host);

    for (n, (driver, change, reason)) in [
        ("claudeAgent", json!({"kind": "set_default", "instanceId": "codex_a"}), "invalid_request"),
        ("claudeAgent", json!({"kind": "set_paused", "instanceId": "codex_a", "paused": true}), "invalid_request"),
        ("claudeAgent", json!({"kind": "set_order", "instanceIds": ["codex_a"]}), "invalid_request"),
        ("claudeAgent", json!({"kind": "set_display_name", "instanceId": "codex_a", "displayName": "x"}), "invalid_request"),
        ("codex", json!({"kind": "set_default", "instanceId": "codex_gone"}), "provider_not_found"),
        ("codex", json!({"kind": "set_order", "instanceIds": ["codex_a", "codex_gone"]}), "provider_not_found"),
        ("codex", json!({"kind": "set_order", "instanceIds": ["codex_a", "codex_a"]}), "invalid_request"),
        ("codex", json!({"kind": "set_default", "instanceId": "codex_b"}), "account_paused"),
        ("codex", json!({"kind": "set_default", "instanceId": "codex_off"}), "account_disabled"),
        ("codex", json!({"kind": "set_display_name", "instanceId": "codex_a", "displayName": "a\nb"}), "invalid_request"),
        ("codex", json!({"kind": "set_display_name", "instanceId": "codex_a", "displayName": "x".repeat(129)}), "invalid_request"),
    ]
    .into_iter()
    .enumerate()
    {
        let refused = edit(host, &format!("no-{n}"), driver, change.clone())
            .await
            .expect_err(&change.to_string());
        assert_eq!(refused.reason, reason, "{change}: {refused:?}");
    }
    assert_eq!(settings(host), before, "a refused edit writes nothing");
    let account = host.provider_registry().instance("codex_a").unwrap();
    assert_eq!(account.display_name, None);
    host.shutdown().await;
}

#[tokio::test]
async fn a_replayed_edit_answers_the_same_and_changes_nothing_again() {
    let mut t = three_accounts().await;
    let pause = json!({"kind": "set_paused", "instanceId": "codex_a", "paused": true});
    let first = edit(&t.host, "once", "codex", pause.clone()).await.unwrap();
    let resume = json!({"kind": "set_paused", "instanceId": "codex_a", "paused": false});
    edit(&t.host, "later", "codex", resume.clone())
        .await
        .unwrap();

    let again = edit(&t.host, "once", "codex", pause.clone()).await.unwrap();
    assert_eq!(accounts(&again), accounts(&first));
    assert_eq!(again.deduped, Some(true));
    assert!(paused(&t.host).is_empty(), "the replay undid a later edit");

    // The key names one edit, in this run of the host and after a restart.
    let other = edit(&t.host, "once", "codex", resume.clone()).await;
    assert_eq!(other.unwrap_err().reason, "idempotency_conflict");
    t = t.restart("device-a", "Mac A").await;
    let again = edit(&t.host, "once", "codex", pause).await.unwrap();
    assert_eq!(accounts(&again), accounts(&first));
    assert!(paused(&t.host).is_empty(), "the replay undid a later edit");
    let other = edit(&t.host, "once", "codex", resume).await;
    assert_eq!(other.unwrap_err().reason, "idempotency_conflict");

    // A refusal is an answer too: it stays after its cause is gone.
    let change = json!({"kind": "set_default", "instanceId": "codex_late"});
    let refused = edit(&t.host, "late", "codex", change.clone())
        .await
        .unwrap_err();
    add(&t.host, "codex_late", true).await;
    t = t.restart("device-a", "Mac A").await;
    let again = edit(&t.host, "late", "codex", change).await.unwrap_err();
    assert_eq!(
        (again.reason, again.message),
        (refused.reason, refused.message)
    );
    t.host.shutdown().await;
}

#[tokio::test]
async fn two_edits_of_different_accounts_at_once_both_stay() {
    let mesh = Mesh::new().await;
    let owner = &mesh.b.host;
    for id in ["codex_a", "codex_b"] {
        add(owner, id, true).await;
    }
    let mut ws = mesh.connect().await;
    // Both wait for the command lock, so neither has read the settings before the other could write them.
    let held = owner.command_lock_for_test().lock("test").await;
    let far = json!({"kind": "set_paused", "instanceId": "codex_a", "paused": true});
    send_json(&mut ws, remote_edit("far", far)).await;
    let own = {
        let owner = owner.clone();
        tokio::spawn(async move {
            let change = json!({"kind": "set_paused", "instanceId": "codex_b", "paused": true});
            edit(&owner, "own", "codex", change).await
        })
    };
    // Neither answers while the lock is held. An edit that does not take it answers well within this time.
    let early = tokio::time::timeout(Duration::from_millis(700), result(&mut ws, "far")).await;
    assert!(early.is_err(), "an edit ran without the command lock");
    assert!(paused(owner).is_empty());
    drop(held);
    let far = result(&mut ws, "far").await;
    assert_eq!(far["ok"], true, "{far}");
    own.await.unwrap().unwrap();
    assert_eq!(paused(owner), ["codex_a", "codex_b"]);
    assert!(paused(&mesh.a.host).is_empty(), "only the owner changes");
    mesh.close().await;
}

#[tokio::test]
async fn a_sign_out_that_moves_the_default_during_an_edit_is_kept() {
    let t = three_accounts().await;
    let host = &t.host;
    let _list = host.watch_providers();
    host.provider_registry().refresh(host, None).await.unwrap();
    let set = json!({"kind": "set_default", "instanceId": "codex_a"});
    edit(host, "default", "codex", set).await.unwrap();

    // The edit is admitted and waits; the sign-out moves the default meanwhile.
    let held = host.command_lock_for_test().lock("test").await;
    let waiting = {
        let host = host.clone();
        tokio::spawn(async move {
            let change = json!({"kind": "set_order", "instanceIds": ["codex_b", "codex_a"]});
            edit(&host, "order", "codex", change).await
        })
    };
    for _ in 0..50 {
        tokio::task::yield_now().await;
    }
    let moved = host
        .provider_registry()
        .promote_next_open_default_after_logout("codex", "codex_a")
        .expect("another account takes the default over");
    assert_ne!(moved, "codex_a");
    drop(held);
    let answer = waiting.await.unwrap().unwrap();
    assert_eq!(default_of(host).as_deref(), Some(moved.as_str()));
    assert_eq!(accounts(&answer)["defaultInstanceId"], moved.as_str());

    // And while edits are being written: the default moves without the command lock, as a sign-out moves it.
    // Each move first looks whether the one before it still stands.
    let stop = Arc::new(AtomicBool::new(false));
    let mover = {
        let (store, stop) = (host.settings_store().clone(), stop.clone());
        std::thread::spawn(move || {
            let (mut last, mut undone, mut n) = (moved, 0, 0);
            while !stop.load(Ordering::SeqCst) {
                n += 1;
                let next = format!("codex_{n}");
                store
                    .update(|s| {
                        let now = s
                            .driver_default_accounts
                            .insert("codex".into(), next.clone());
                        undone += usize::from(now.as_deref() != Some(last.as_str()));
                    })
                    .unwrap();
                last = next;
            }
            (last, undone, n)
        })
    };
    for n in 0..60 {
        let on = n % 2 == 0;
        let change = json!({"kind": "set_paused", "instanceId": "codex", "paused": on});
        edit(host, &format!("p-{n}"), "codex", change)
            .await
            .unwrap();
        assert_eq!(paused(host).is_empty(), !on, "a default move undid a pause");
    }
    stop.store(true, Ordering::SeqCst);
    let (last, undone, moves) = mover.join().unwrap();
    assert_eq!(undone, 0, "edits put an older default back ({moves} moves)");
    assert_eq!(default_of(host), Some(last));
    host.shutdown().await;
}

fn remote_edit(key: &str, edit: Value) -> Value {
    json!({
        "type": "patch_provider_accounts", "reqId": key, "clientRequestId": key,
        "driver": "codex", "edit": edit, "machine": remote_machine(),
    })
}

async fn result(ws: &mut UiSocket, key: &str) -> Value {
    read_until(ws, |v| v["type"] == "command_result" && v["reqId"] == key).await
}

#[tokio::test]
async fn an_edit_for_another_machine_changes_only_that_machine() {
    let mesh = Mesh::new().await;
    let (home, owner) = (&mesh.a.host, &mesh.b.host);
    for host in [home, owner] {
        add(host, "codex_a", true).await;
    }
    let before = settings(home);
    let mut ws = mesh.connect().await;
    let set = json!({"kind": "set_default", "instanceId": "codex_a"});
    send_json(&mut ws, remote_edit("d", set.clone())).await;
    let first = result(&mut ws, "d").await;
    assert_eq!(first["ok"], true, "{first}");
    let accounts = first["value"]["providerAccounts"].clone();
    assert_eq!(
        accounts,
        json!({"driver": "codex", "defaultInstanceId": "codex_a", "order": [], "paused": []})
    );
    let name = json!({"kind": "set_display_name", "instanceId": "codex_a", "displayName": "Work"});
    send_json(&mut ws, remote_edit("n", name)).await;
    let named = result(&mut ws, "n").await;
    assert_eq!(
        named["value"]["providerAccounts"]["displayName"], "Work",
        "{named}"
    );

    // A lost answer is asked for again with the same key: the owner answers from its receipt.
    let back = json!({"kind": "set_default", "instanceId": "codex"});
    send_json(&mut ws, remote_edit("back", back.clone())).await;
    assert_eq!(result(&mut ws, "back").await["ok"], true);
    send_json(&mut ws, remote_edit("d", set)).await;
    let again = result(&mut ws, "d").await;
    assert_eq!(again["value"]["providerAccounts"], accounts, "{again}");
    assert_eq!(default_of(owner), None, "the replay ran again");
    send_json(&mut ws, remote_edit("d", back)).await;
    let other = result(&mut ws, "d").await;
    assert_eq!(other["error"]["reason"], "idempotency_conflict", "{other}");
    // The key is taken on the owner for its own commands as well.
    let pause = json!({"kind": "set_paused", "instanceId": "codex_a", "paused": true});
    let own = edit(owner, "d", "codex", pause).await.unwrap_err();
    assert_eq!(own.reason, "idempotency_conflict");

    send_json(
        &mut ws,
        remote_edit(
            "gone",
            json!({"kind": "set_default", "instanceId": "codex_gone"}),
        ),
    )
    .await;
    let gone = result(&mut ws, "gone").await;
    assert_eq!(gone["error"]["reason"], "provider_not_found", "{gone}");

    assert_eq!(settings(home), before);
    let account = |host: &Host| host.provider_registry().instance("codex_a").unwrap();
    assert_eq!(account(home).display_name, None);
    assert_eq!(account(owner).display_name.as_deref(), Some("Work"));

    // A worker machine may not change account settings here.
    mesh.access
        .set_member_role("node-a", goat2_host::ws::peer::PeerRole::Worker);
    let pause = json!({"kind": "set_paused", "instanceId": "codex_a", "paused": true});
    send_json(&mut ws, remote_edit("worker", pause)).await;
    let worker = result(&mut ws, "worker").await;
    assert_eq!(worker["ok"], false, "{worker}");
    assert!(paused(owner).is_empty());
    mesh.close().await;
}

/// A peer that has every settings capability but this one reads one request and drops, so an edit that was sent
/// would answer unknown_outcome.
#[tokio::test]
async fn an_older_machine_is_refused_before_anything_is_sent() {
    use goat2_host::ws::peer::{MESH_CAP_REMOTE_DISPATCH, MESH_CAP_UI_REMOTE_SETTINGS};
    let a = open_test_host("device-a", "Mac A").await;
    add(&a.host, "codex_a", true).await;
    a.host.set_peer_dialer(Arc::new(CapsDialer(vec![
        MESH_CAP_REMOTE_DISPATCH,
        MESH_CAP_UI_REMOTE_SETTINGS,
    ])));
    let before = settings(&a.host);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws?token=ui-token", listener.local_addr().unwrap());
    let app = router(Arc::new(a.host.clone()));
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut ws = tokio_tungstenite::connect_async(&url).await.unwrap().0;
    let pause = json!({"kind": "set_paused", "instanceId": "codex_a", "paused": true});
    send_json(&mut ws, remote_edit("old", pause)).await;
    let refused = result(&mut ws, "old").await;
    assert_eq!(refused["error"]["reason"], "remote_outdated", "{refused}");
    let message = refused["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("Mac B") && message.contains("accounts"),
        "{message}"
    );
    assert_eq!(settings(&a.host), before);
    a.host.shutdown().await;
    server.abort();
}

#[tokio::test]
async fn the_host_says_that_it_takes_account_edits_and_phones_may_not_send_them() {
    let mesh = Mesh::new().await;
    let mut ws = mesh.connect().await;
    send_json(
        &mut ws,
        json!({"type": "subscribe_host_status", "subId": "hs"}),
    )
    .await;
    let status = read_until(&mut ws, |v| v["type"] == "host_status").await;
    assert_eq!(status["multiAccountSettings"], true, "{status}");
    let advertised = goat2_host_peer::peer::MESH_CAPABILITIES;
    assert!(advertised.contains(&"multi_account_settings/1"));

    let pause = json!({"kind": "set_paused", "instanceId": "codex", "paused": true});
    let own = edit_frame("p", "codex", pause.clone());
    assert_eq!(phone_frame_policy(&own), PhoneFramePolicy::LocalUiOnly);
    let far: ClientFrame = serde_json::from_value(remote_edit("p", pause)).unwrap();
    assert_eq!(phone_frame_policy(&far), PhoneFramePolicy::LocalUiOnly);
    // A frame for another machine that was not forwarded never runs here.
    let unrouted = mesh.a.host.command(far).await.unwrap_err();
    assert_eq!(unrouted.reason, "invalid_request");
    assert!(paused(&mesh.a.host).is_empty());
    mesh.close().await;
}
