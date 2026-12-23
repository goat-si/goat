use std::sync::Mutex;

use async_trait::async_trait;

use super::*;

type Answer = Result<Value, SlackTransportError>;
type Answers = Vec<(&'static str, fn() -> Answer)>;
type Case<T, E> = (fn() -> Answer, Result<T, E>);

/// A Slack connection that answers each method the same way and keeps what it was asked.
struct Slack {
    answers: Answers,
    asked: Mutex<Vec<(String, Value)>>,
}

#[async_trait]
impl SlackToolIo for Slack {
    async fn request(&self, method: &str, params: Value, _: Duration) -> Answer {
        self.asked.lock().unwrap().push((method.into(), params));
        let answer = self.answers.iter().find(|(known, _)| *known == method);
        answer.map_or_else(|| panic!("unexpected {method}"), |(_, answer)| answer())
    }
}

fn slack(answers: Answers) -> Slack {
    Slack {
        answers,
        asked: Mutex::default(),
    }
}

fn watch(io: &Slack) -> SlackWatch<'_> {
    SlackWatch {
        io,
        connection_id: "team-a",
        lease_seq: 4,
    }
}

fn refused(code: &str) -> Answer {
    Err(SlackTransportError::Slack {
        slack_error: code.into(),
        message: "no".into(),
    })
}

fn info(change: Value) -> Answer {
    let mut channel = json!({
        "id": "C0ENG", "name": "eng", "isPrivate": false, "isIm": false, "isMpim": false,
        "isMember": true, "isArchived": false
    });
    for (key, value) in change.as_object().unwrap() {
        channel[key] = value.clone();
    }
    Ok(channel)
}

#[tokio::test]
async fn slack_find_says_what_a_channel_is_or_why_not() {
    let eng = |public| {
        Ok(WatchChannel {
            id: "C0ENG".into(),
            name: "eng".into(),
            public,
        })
    };
    let cases: Vec<Case<WatchChannel, WatchError>> = vec![
        (|| info(json!({})), eng(true)),
        (|| info(json!({ "isPrivate": true })), eng(false)),
        // Not saying whether it is private is not the same as public.
        (|| info(json!({ "isPrivate": null })), eng(false)),
        (|| info(json!({ "isIm": true })), Err(WatchError::Direct)),
        (|| info(json!({ "isMpim": true })), Err(WatchError::Direct)),
        (
            || info(json!({ "isArchived": true })),
            Err(WatchError::Archived),
        ),
        (
            || info(json!({ "isMember": false })),
            Err(WatchError::NotMember { public: true }),
        ),
        (
            || info(json!({ "id": "C0OTHER" })),
            Err(WatchError::NotFound),
        ),
        (|| refused("channel_not_found"), Err(WatchError::NotFound)),
        (
            || refused("missing_scope"),
            Err(WatchError::Unreadable(SLACK_SCOPES)),
        ),
        (|| refused("fatal_error"), Err(WatchError::Unavailable)),
    ];
    for (n, (answer, expected)) in cases.into_iter().enumerate() {
        let io = slack(vec![("slack/channel_info", answer)]);
        assert_eq!(watch(&io).find("C0ENG").await, expected, "case {n}");
        let asked = io.asked.lock().unwrap();
        assert_eq!(asked[0].1["connectionId"], "team-a");
        assert_eq!(asked[0].1["leaseSeq"], 4);
    }
    // Refused before Slack is asked anything.
    let io = slack(vec![]);
    assert_eq!(watch(&io).find("D0ANN").await, Err(WatchError::Direct));
    assert_eq!(watch(&io).find("#eng").await, Err(WatchError::NotFound));
}

#[tokio::test(start_paused = true)]
async fn slack_read_check_refuses_only_on_a_definite_answer() {
    let cases: [Case<ReadCheck, WatchError>; 5] = [
        (|| Ok(json!({ "messages": [] })), Ok(ReadCheck::Confirmed)),
        (
            || {
                Err(SlackTransportError::RateLimited {
                    message: "slow down".into(),
                    retry_after_ms: Some(60_000),
                })
            },
            Ok(ReadCheck::Unconfirmed),
        ),
        (
            || Err(SlackTransportError::Timeout(READ_CHECK_TIMEOUT)),
            Ok(ReadCheck::Unconfirmed),
        ),
        (
            || refused("not_in_channel"),
            Err(WatchError::NotMember { public: false }),
        ),
        (
            || refused("missing_scope"),
            Err(WatchError::Unreadable(SLACK_SCOPES)),
        ),
    ];
    for (n, (answer, expected)) in cases.into_iter().enumerate() {
        let io = slack(vec![("slack/channel_history", answer)]);
        assert_eq!(watch(&io).check_read("C0ENG").await, expected, "case {n}");
    }

    /// Holds every read, as the limiter does after a 429.
    struct Held;
    #[async_trait]
    impl SlackToolIo for Held {
        async fn request(&self, _: &str, _: Value, _: Duration) -> Answer {
            std::future::pending().await
        }
    }
    let held = SlackWatch {
        io: &Held,
        connection_id: "team-a",
        lease_seq: 4,
    };
    assert_eq!(held.check_read("C0ENG").await, Ok(ReadCheck::Unconfirmed));
}

#[tokio::test]
async fn slack_joined_channels_are_public_and_inside_the_connections_list() {
    let answer: fn() -> Answer = || {
        Ok(json!({ "channels": [
            { "id": "C0ENG", "name": "eng", "kind": "public", "isMember": true },
            { "id": "C0OPS", "name": "ops", "kind": "public", "isMember": true },
            { "id": "C0OUT", "name": "out", "kind": "public", "isMember": false },
            { "id": "C0OLD", "name": "old", "kind": "public", "isMember": true, "isArchived": true },
            { "id": "G0SEC", "name": "sec", "kind": "private", "isMember": true },
            { "id": "D0ANN", "name": "", "kind": "dm", "isMember": true }
        ] }))
    };
    let io = slack(vec![("slack/channels_list", answer)]);
    let ids = |found: Result<Vec<WatchChannel>, WatchError>| -> Vec<String> {
        found.unwrap().into_iter().map(|c| c.id).collect()
    };
    assert_eq!(
        ids(watch(&io).joined_public(None).await),
        ["C0ENG", "C0OPS"]
    );
    let only = ["C0OPS".to_owned()];
    assert_eq!(ids(watch(&io).joined_public(Some(&only)).await), ["C0OPS"]);
    let asked = io.asked.lock().unwrap();
    assert_eq!(asked[0].1["joinedOnly"], true);
    assert_eq!(asked[0].1["types"], "public_channel");
}

#[tokio::test]
async fn slack_page_tells_a_refusal_a_failure_and_a_limit_apart() {
    let limited = || {
        Err(SlackTransportError::RateLimited {
            message: "slow down".into(),
            retry_after_ms: Some(60_000),
        })
    };
    let cases: [Case<Value, PageMiss>; 5] = [
        (
            || Ok(json!({ "messages": [] })),
            Ok(json!({ "messages": [] })),
        ),
        (|| refused("not_in_channel"), Err(PageMiss::Refused)),
        (|| refused("fatal_error"), Err(PageMiss::Failed)),
        (limited, Err(PageMiss::Later)),
        (
            || Err(SlackTransportError::Timeout(LOOKUP_TIMEOUT)),
            Err(PageMiss::Later),
        ),
    ];
    for (n, (answer, expected)) in cases.into_iter().enumerate() {
        let io = slack(vec![("slack/channel_history", answer)]);
        let slack = watch(&io);
        let page = slack.page(json!({ "channelId": "C0ENG" }), LOOKUP_TIMEOUT);
        assert_eq!(page.await, expected, "case {n}");
    }
}
