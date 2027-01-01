use std::time::Duration;

use tokio::time::timeout;

use super::apps_tests::fixture;
use super::*;

#[tokio::test]
async fn a_tool_call_goes_to_the_frame_of_its_own_thread_and_only_an_answer_ends_it_well() {
    let f = fixture();
    let call = async |patience| {
        let (args, patience) = (json!({"page": 1}), Duration::from_millis(patience));
        let mine = AppPlace::Thread("mine");
        (f.svc.call_app_tool("canvas", mine, "read", args, patience))?.await
    };
    let gone = |handed_out| Err(RelayError::NotOpen { handed_out });
    let mine = f.open_for(Some("mine"));
    // Opened last, so it was the one that got every call while GOAT did not ask whose frame it is.
    let other = f.open_for(Some("other"));
    let wait = |calls: &[&str]| {
        let page = |frame: &AppRender, calls: &[&str]| PageWait {
            bridge_handle: frame.render.bridge_handle.clone().unwrap(),
            frame_generation: frame.render.frame_generation,
            since: 0,
            calls: calls.iter().map(ToString::to_string).collect(),
        };
        let pages = [page(&mine, calls), page(&other, &[])];
        let svc = f.svc.clone();
        timeout(Duration::from_millis(50), async move {
            svc.app_events(&pages).await
        })
    };
    // An open frame whose shell never waits cannot be reached.
    assert_eq!(call(50).await, gone(false));
    assert!(wait(&[]).await.is_err());

    let shell = async {
        let news = json!(wait(&[]).await.unwrap());
        // Both pages wait, and only the one of the thread hears of the call.
        assert_eq!(
            (news.as_array().unwrap().len(), &news[0]["page"]),
            (1, &json!(0))
        );
        let asked = news[0]["events"][0].clone();
        assert_eq!(asked["type"], "app_tool_call");
        assert_eq!(
            (&asked["tool"], &asked["args"]),
            (&json!("read"), &json!({"page": 1}))
        );
        let id = asked["callId"].as_str().unwrap().to_owned();
        // An answer that got lost comes again, and a call that the page names does not.
        assert_eq!(json!(wait(&[]).await.unwrap()), news);
        assert!(wait(&[&id]).await.is_err());
        let done = |id: &str, value| f.svc.answer_app_tool(id, ToolAnswer::Done(value));
        assert!(!done("guess", Value::Null));
        assert!(done(&id, json!(["layer"])));
        assert!(!done(&id, Value::Null));
    };
    let (answer, ()) = tokio::join!(call(5_000), shell);
    assert_eq!(answer, Ok(json!(["layer"])));

    assert_eq!(call(50).await, Err(RelayError::Timeout));
    // The call that nobody waits for any more is not handed out later.
    assert!(wait(&[]).await.is_err());

    // One page that ended holds up none of the others.
    (f.svc).close_app_frame("canvas", other.render.frame_generation);
    let news = json!(wait(&[]).await.unwrap());
    assert_eq!(news, json!([{"page": 1, "code": "forbidden"}]));

    // An archive can be undone for a while. Then the page of the thread ends, and its calls with it.
    let archived = |grace| (f.svc).end_orphaned_apps(|thread| thread != "mine", grace);
    archived(Duration::from_secs(60));
    assert!(f.svc.app_is_open("canvas", AppPlace::Thread("mine")));
    let closing = async {
        tokio::task::yield_now().await;
        archived(Duration::ZERO);
    };
    let (answer, ()) = tokio::join!(call(5_000), closing);
    assert_eq!(answer, gone(false));
}
