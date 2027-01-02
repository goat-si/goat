// discipline-allow: test-no-duplicate-sibling-file chrome_tests.rs would pass its 1000-line cap with these cases
// discipline-allow: test-bloat-ratio selecting, clicking, and dual-engine routing need claimed tabs behind the router and real bridge socket
//! Coming back to a claimed Chrome tab: in a later turn, and after its minimized window was restored.

use super::*;
use crate::screen::engines::chrome::external_tab_id_engine;

/// A user's tab 7 behind the router, whether its window is minimized (null is unknown), and everything Chrome was asked.
async fn claimed_user_tab(
    dir: &std::path::Path,
    router: &RoutingTabPort,
    thread: &ThreadId,
    minimized: Arc<Mutex<Value>>,
) -> (
    goat2_contracts::screen_relay::ScreenTabRef,
    Arc<Mutex<Vec<String>>>,
) {
    let (stream, ..) = connect_fake_extension(dir, "chrome", INSTANCE_WORK, "Work", None).await;
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = asked.clone();
    serve_extension(stream, move |op, payload| {
        log.lock().expect("lock").push(op.to_owned());
        let mut tab = extension_tab(7, "https://portal.test/user", false);
        tab["windowMinimized"] = minimized.lock().expect("lock").clone();
        Ok(match op {
            "claim_user_tab" => tab,
            "list_tabs" => json!({ "tabs": [tab] }),
            "Page.getFrameTree" => {
                json!({"frameTree": {"frame": {"id": "MAIN", "url": "https://portal.test/user"}}})
            }
            "Page.createIsolatedWorld" => json!({"executionContextId": 5}),
            "Network.getCookies" => json!({"cookies": []}),
            // A page with no secret in a field and no bot challenge.
            "Runtime.callFunctionOn" => {
                let is_field_scan = payload["scriptId"] == "sensitive_values";
                let found = if is_field_scan {
                    json!({"values": [], "complete": true})
                } else {
                    json!(false)
                };
                json!({"result": {"value": found}})
            }
            _ => json!({}),
        })
    });
    let deadline = Instant::now() + Duration::from_secs(5);
    match router.send(thread, claim("7", None), deadline).await {
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: Some(tab_ref),
            ..
        }) => (tab_ref, asked),
        other => panic!("expected a claimed tab, got {other:?}"),
    }
}

#[tokio::test]
async fn a_chrome_tab_is_selected_again_in_a_later_turn_and_stays_where_it_is() {
    let tmp = short_temp_dir();
    let broker = ChromeBridgeBroker::start(tmp.path(), "2.0.0").expect("start broker");
    let (router, builtin) = chrome_router(&broker);
    let thread = ThreadId::new("thr-select");
    let (tab_ref, asked) = claimed_user_tab(
        tmp.path(),
        &router,
        &thread,
        Arc::new(Mutex::new(json!(false))),
    )
    .await;
    router.notify_turn_ended(&thread).await;

    let select = async |url: Option<&str>| {
        let request = ScreenTabRequest::SelectTab {
            tab_id: Some(tab_ref.tab_id.clone()),
            url: url.map(|url| ScreenRelayUrl::new(url).expect("url")),
            mention_id: None,
            identity: None,
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        match router.send(&thread, request, deadline).await {
            TabSend::Answered(ScreenTabOutcome::Ok {
                tab_ref: Some(found),
                value: Some(value),
                ..
            }) => {
                assert_eq!(value.as_value()["url"], "https://portal.test/user");
                Ok(found)
            }
            TabSend::Answered(ScreenTabOutcome::Refused { reason, .. }) => Err(reason),
            other => panic!("unexpected {other:?}"),
        }
    };
    assert_eq!(select(None).await, Ok(tab_ref.clone()));
    // A tab that moved on is still the thread's tab: the next call reaches it.
    assert_eq!(
        select(Some("https://elsewhere.test/")).await,
        Err(ScreenTabRefusalReason::StaleTabMention)
    );
    assert_eq!(select(None).await, Ok(tab_ref.clone()));

    let asked = asked.lock().expect("lock").clone();
    for moves in ["open_tab", "Page.bringToFront", "Target.activateTarget"] {
        assert!(!asked.iter().any(|op| op == moves), "{moves}: {asked:?}");
    }
    assert_eq!(asked.iter().filter(|op| *op == "claim_user_tab").count(), 1);
    assert_eq!(builtin.call_count(), 0);
    broker.shutdown().await;
}

/// The extension may never say that a window came back, so the host looks once before it refuses.
#[tokio::test]
async fn a_tab_takes_clicks_again_once_its_minimized_window_is_restored() {
    let tmp = short_temp_dir();
    let broker = ChromeBridgeBroker::start(tmp.path(), "2.0.0").expect("start broker");
    let (router, _) = chrome_router(&broker);
    let thread = ThreadId::new("thr-restore");
    let minimized = Arc::new(Mutex::new(json!(true)));
    let (tab_ref, asked) = claimed_user_tab(tmp.path(), &router, &thread, minimized.clone()).await;
    let count = |op: &str| {
        let asked = asked.lock().expect("lock");
        asked.iter().filter(|seen| *seen == op).count()
    };
    let click = async || {
        let request = ScreenTabRequest::Click {
            tab_ref: tab_ref.clone(),
            target: serde_json::from_value(json!({"kind": "point", "point": {"x": 10, "y": 10}}))
                .expect("target"),
            button: None,
            count: None,
            modifiers: None,
            timeout_ms: None,
            hold_ms: None,
            checked: None,
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        match router.send(&thread, request, deadline).await {
            TabSend::Answered(ScreenTabOutcome::Ok { .. }) => "ok".to_owned(),
            TabSend::Answered(ScreenTabOutcome::Refused { reason, .. }) => {
                reason.as_str().to_owned()
            }
            other => panic!("unexpected {other:?}"),
        }
    };
    assert_eq!(click().await, "unpainted_tab");
    assert_eq!(count("list_tabs"), 1, "one look at the window");
    assert_eq!(count("Input.dispatchMouseEvent"), 0);

    *minimized.lock().expect("lock") = Value::Null;
    assert_eq!(click().await, "unpainted_tab", "unknown is not restored");

    *minimized.lock().expect("lock") = json!(false);
    assert_eq!(click().await, "ok");
    assert!(count("Input.dispatchMouseEvent") > 0);
    let looks = count("list_tabs");
    assert_eq!(click().await, "ok");
    assert_eq!(count("list_tabs"), looks, "a visible tab needs no look");
    broker.shutdown().await;
}

#[tokio::test]
async fn simultaneous_chrome_and_aside_profiles_emit_distinct_engine_identities_and_route_aside_claims()
 {
    let tmp = short_temp_dir();
    let broker = ChromeBridgeBroker::start(tmp.path(), "2.0.0").expect("start broker");
    let (router, _) = chrome_router(&broker);
    let (chrome_stream, _, chrome_key) =
        connect_fake_extension(tmp.path(), "chrome", INSTANCE_WORK, "Work", None).await;
    let (aside_stream, _, aside_key) =
        connect_fake_extension(tmp.path(), "aside", INSTANCE_PERSONAL, "Personal", None).await;
    assert_eq!(
        (chrome_key.as_str(), aside_key.as_str()),
        ("chrome:11111111", "aside:22222222")
    );

    let (chrome_ops, aside_ops) = (
        Arc::new(Mutex::new(Vec::new())),
        Arc::new(Mutex::new(Vec::new())),
    );
    let (c_ops, a_ops) = (chrome_ops.clone(), aside_ops.clone());
    let _c = serve_extension(chrome_stream, move |op, _| {
        c_ops.lock().expect("lock").push(op.to_owned());
        Ok(match op {
            "list_tabs" => {
                json!({ "tabs": [extension_tab(10, "https://chrome-site.test/", false)] })
            }
            "open_tab" => extension_tab(11, "https://chrome-open.test/", true),
            _ => extension_tab(10, "https://chrome-site.test/", false),
        })
    });
    let _a = serve_extension(aside_stream, move |op, _| {
        a_ops.lock().expect("lock").push(op.to_owned());
        Ok(match op {
            "list_tabs" => {
                json!({ "tabs": [extension_tab(20, "https://aside-site.test/", false)] })
            }
            "open_tab" => extension_tab(21, "https://aside-open.test/", true),
            _ => extension_tab(20, "https://aside-site.test/", false),
        })
    });

    let (thread, deadline) = (
        ThreadId::new("thr-dual-engine"),
        Instant::now() + Duration::from_secs(5),
    );
    let ok_val = |sent: TabSend| match sent {
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref,
            value: Some(v),
            ..
        }) => (tab_ref, v.as_value().clone()),
        other => panic!("expected ok, got {other:?}"),
    };
    let (_, chrome_tabs) = ok_val(
        router
            .send(
                &thread,
                ScreenTabRequest::ListEngineTabs {
                    engine: BrowserEngine::Chrome,
                    profile: None,
                },
                deadline,
            )
            .await,
    );
    assert_eq!(
        (
            &chrome_tabs["tabs"][0]["tabId"],
            &chrome_tabs["tabs"][0]["engine"]
        ),
        (&json!("chrome:11111111:10"), &json!("chrome"))
    );
    let (_, aside_tabs) = ok_val(
        router
            .send(
                &thread,
                ScreenTabRequest::ListEngineTabs {
                    engine: BrowserEngine::Aside,
                    profile: None,
                },
                deadline,
            )
            .await,
    );
    assert_eq!(
        (
            &aside_tabs["tabs"][0]["tabId"],
            &aside_tabs["tabs"][0]["engine"]
        ),
        (&json!("aside:22222222:20"), &json!("aside"))
    );

    let (open_ref, open_val) = ok_val(
        router
            .send(
                &thread,
                ScreenTabRequest::OpenInEngine {
                    url: ScreenRelayUrl::new("https://aside-open.test/").expect("url"),
                    engine: BrowserEngine::Aside,
                    profile: None,
                },
                deadline,
            )
            .await,
    );
    let open_ref = open_ref.expect("tab_ref");
    assert_eq!(
        (
            open_ref.tab_id.as_str(),
            open_val["engine"].as_str(),
            router.tab_engine(&thread, open_ref.tab_id.as_str())
        ),
        (
            "aside:22222222:21",
            Some("aside"),
            Some(BrowserEngine::Aside)
        )
    );
    let (_, all_val) = ok_val(
        router
            .send(&thread, ScreenTabRequest::ListTabs {}, deadline)
            .await,
    );
    let held_aside = all_val["tabs"]
        .as_array()
        .expect("tabs")
        .iter()
        .find(|t| t["tabId"] == "aside:22222222:21")
        .expect("held");
    assert_eq!(held_aside["engine"], "aside");

    let (claim_ref, claim_val) = ok_val(
        router
            .send(
                &thread,
                ScreenTabRequest::ClaimExternalTab {
                    engine: external_tab_id_engine("aside:22222222:20").expect("inferred"),
                    tab_id: ScreenRelayTabId::new("aside:22222222:20").expect("id"),
                    profile: None,
                    expected_origin: None,
                    expected_url: None,
                    mention_id: None,
                },
                deadline,
            )
            .await,
    );
    assert_eq!(
        (
            claim_ref.expect("ref").tab_id.as_str(),
            claim_val["engine"].as_str()
        ),
        ("aside:22222222:20", Some("aside"))
    );
    assert!(
        !chrome_ops
            .lock()
            .expect("lock")
            .iter()
            .any(|op| op == "claim_user_tab")
    );
    assert!(
        aside_ops
            .lock()
            .expect("lock")
            .iter()
            .any(|op| op == "claim_user_tab")
    );
    broker.shutdown().await;
}
