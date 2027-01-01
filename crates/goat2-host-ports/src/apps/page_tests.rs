use goat2_contracts::goat_app::GoatAppCaller::LocalAgent;
use tokio::sync::broadcast::Receiver;

use super::super::manage::tests::*;
use super::*;
use crate::mcp::goat_apps::ManageArgs;

/// The next request for a page that `window` hears.
pub(in crate::apps) async fn asked(window: &mut Receiver<GoatAppWindowEvent>) -> Value {
    loop {
        let event = json!(window.recv().await.unwrap());
        if event["type"] == "goat_apps.page" {
            return event;
        }
    }
}

/// Takes the request for a page as a window does, and opens the page. However many windows hear it, one does this.
pub(in crate::apps) async fn opens(r: &Rig, asked: &Value) -> Value {
    let take = json!({"request": asked["request"]});
    for taken in [true, false] {
        let answer = r.rpc("answer_page", take.clone()).await.unwrap();
        assert_eq!(answer["taken"], taken);
    }
    let shell = json!({"kind": "desktop", "origin": "goat2://app"});
    let open = json!({"appId": asked["appId"], "shell": shell, "threadId": asked["threadId"]});
    let page = r.rpc("open", open).await.unwrap();
    let waits = json!({"pages": [{
        "bridgeHandle": page["bridgeHandle"], "frameGeneration": page["frameGeneration"], "since": 0
    }]});
    let _ = timeout(Duration::from_millis(100), r.rpc("events", waits)).await;
    page
}

/// An agent opens, sees and closes the app in its own thread only, and one of several windows does it.
#[tokio::test]
async fn an_agent_has_the_page_of_its_own_thread() {
    let mut app = web_app();
    app["secrets"] = json!([{"slot": "key", "target": "webhook_hmac"}]);
    app["webhooks"] = json!([{"id": "in", "secretSlot": "key"}]);
    let r = rig(&[(SHA_1, app, "")]);
    r.install().await;
    let ask = |action: &str| {
        let args = json!({"appId": "goat-canvas", "slot": "tab"});
        let call = ManageArgs {
            action: action.into(),
            args,
            client_request_id: "key".into(),
        };
        r.hub.manage(call, None, Some("thr_1"))
    };
    // Without a window there is nowhere to open it.
    assert_eq!(ask("open").await.unwrap_err().reason, "app_not_open");
    let (mut window, _other) = (r.hub.window_events(), r.hub.window_events());
    let window_opens = async {
        let asked = asked(&mut window).await;
        opens(&r, &asked).await;
        json!([asked["threadId"], asked["open"], asked["show"]])
    };
    let (open, heard) = tokio::join!(ask("open"), window_opens);
    let answer =
        json!({"appId": "goat-canvas", "threadId": "thr_1", "askedWindows": 2, "isOpenNow": true});
    assert_eq!(
        (open.unwrap(), heard),
        (answer, json!(["thr_1", true, true]))
    );
    for (thread, is_open) in [(Some("thr_1"), true), (Some("thr_2"), false), (None, false)] {
        let query = json!({"query": "canvas"});
        let apps = (r.hub).dispatch(user(LocalAgent), thread, "goat_apps.discover", query);
        let (apps, _) = apps.await.unwrap();
        assert_eq!(apps["apps"][0]["open"], is_open, "{thread:?}");
    }
    let shell = json!({"kind": "desktop", "origin": "goat2://app"});
    let archived = json!({"appId": "goat-canvas", "shell": shell, "threadId": "archived"});
    assert_eq!(r.rpc("open", archived).await, Err("thread_gone".into()));
    // A page with words of the person that are not stored stays, and the agent hears why.
    let keep = async {
        let asked = asked(&mut window).await;
        let keep = json!({"request": asked["request"], "refused": "unsaved_input"});
        r.rpc("answer_page", keep).await.unwrap();
    };
    let (closed, ()) = tokio::join!(ask("close"), keep);
    assert_eq!(closed.unwrap_err().reason, "app_has_unsaved_input");
    // The owner binds the first secret after an agent was let in: the open page does not get that call.
    r.secret("KEY", &[], KEY);
    let key = json!({"appId": "goat-canvas", "slot": "key", "vaultKeyRef": "KEY"});
    r.rpc("bind_secret", key).await.unwrap();
    let read = "app.goat_canvas.read_layers";
    let late = r.hub.dispatch(LATE, Some("thr_1"), read, json!({}));
    assert_eq!(late.await.unwrap_err().reason, "app_changed");
}
