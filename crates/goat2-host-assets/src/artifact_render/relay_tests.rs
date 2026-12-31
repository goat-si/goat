use std::time::Duration;

use super::apps_tests::fixture;
use super::*;

#[tokio::test]
async fn a_tool_call_goes_to_the_newest_open_frame_and_only_an_answer_ends_it_well() {
    let f = fixture();
    let call = |patience| {
        let args = json!({"page": 1});
        f.svc
            .call_app_tool("canvas", "read", args, Duration::from_millis(patience))
    };
    let older = f.open();
    let newest = f.open();
    // An open frame whose shell never waits cannot be reached.
    assert_eq!(call(50).await, Err(RelayError::NotOpen));
    let since = f.events(&older, None).await.unwrap()["seq"].as_u64();
    f.events(&newest, None).await.unwrap();

    let shell = async {
        let news = f.events(&newest, since).await.unwrap();
        let asked = news["events"][0].clone();
        assert_eq!(asked["type"], "app_tool_call");
        assert_eq!(
            (&asked["tool"], &asked["args"]),
            (&json!("read"), &json!({"page": 1}))
        );
        let id = asked["callId"].as_str().unwrap().to_owned();
        assert!(
            !f.svc
                .answer_app_tool("guess", ToolAnswer::Done(Value::Null))
        );
        assert!(
            f.svc
                .answer_app_tool(&id, ToolAnswer::Done(json!(["layer"])))
        );
        assert!(!f.svc.answer_app_tool(&id, ToolAnswer::Done(Value::Null)));
    };
    let (answer, ()) = tokio::join!(call(5_000), shell);
    assert_eq!(answer, Ok(json!(["layer"])));

    assert_eq!(call(50).await, Err(RelayError::Timeout));
    // The call that nobody waits for any more is not handed out later.
    assert_eq!(f.events(&newest, None).await.unwrap()["events"], json!([]));

    let closing = async {
        tokio::task::yield_now().await;
        (f.svc).close_app_frame("canvas", newest.render.frame_generation);
    };
    let (answer, ()) = tokio::join!(call(5_000), closing);
    assert_eq!(answer, Err(RelayError::NotOpen));
}
