//! What the answer about one session says of its conversation.

use goat2_contracts::{CloudAgentDiffStats, CloudAgentTimelineEntry};

use super::*;
use crate::drivers::Said;

impl Lab {
    async fn told(&self, request: serde_json::Value) -> (CloudAgentSessionState, Vec<String>) {
        match self.run(request).await.unwrap() {
            CloudAgentResult::Session { session, timeline } => {
                (*session, shown(&timeline.expect("a conversation")))
            }
            other => panic!("not a session: {other:?}"),
        }
    }
    fn says(&self, lifecycle: Lifecycle, said: Vec<Said>) {
        self.driver.will(Ok(SessionUpdate {
            lifecycle: Some(lifecycle),
            said,
            ..named()
        }));
    }
}

fn shown(entries: &[CloudAgentTimelineEntry]) -> Vec<String> {
    let line = |entry: &CloudAgentTimelineEntry| {
        let count = entry.count.map(|count| count.to_string());
        let what = (entry.text.clone()).or(entry.url.clone()).or(count);
        format!("{} {}", entry.kind.as_str(), what.unwrap_or_default())
    };
    entries.iter().map(line).collect()
}

fn agent(text: &str) -> Said {
    Said::Agent(text.into())
}

fn look(id: &str, refresh: bool) -> serde_json::Value {
    json!({ "kind": "session", "id": id, "refresh": refresh })
}

#[tokio::test(start_paused = true)]
async fn a_conversation_is_told_in_order_and_outlives_the_host() {
    let lab = lab();
    let mut start = spawn();
    start["input"]["model"] = json!("swe-2");
    start["input"]["effort"] = json!("high");
    lab.says(Lifecycle::Running, vec![]);
    let (started, told) = lab.told(start).await;
    let id = started.id.clone();
    assert_eq!(told, ["user_message Fix it"]);
    assert_eq!(
        (started.model.as_deref(), started.effort.as_deref()),
        (Some("swe-2"), Some("high"))
    );
    assert_eq!(started.last_prompt_at.as_ref(), Some(&started.created_at));
    assert_eq!(started.completed_at, None);

    let steps = vec![agent("Looking."), Said::Steps(2)];
    lab.says(Lifecycle::Running, steps);
    lab.told(look(&id, true)).await;
    lab.driver.will(Ok(SessionUpdate {
        lifecycle: Some(Lifecycle::PrReady),
        said: vec![agent("Done.")],
        pull_request_url: Some("https://github.com/acme/app/pull/7".into()),
        diff_stats: Some(CloudAgentDiffStats {
            files_changed: 2,
            lines_added: 10,
            lines_removed: 3,
        }),
        ..named()
    }));
    let (done, told) = lab.told(look(&id, true)).await;
    let expected = [
        "user_message Fix it",
        "agent_message Looking.",
        "tool_summary 2",
        "agent_message Done.",
        "pull_request https://github.com/acme/app/pull/7",
    ];
    assert_eq!(told, expected);
    assert!(done.completed_at.is_some());
    assert_eq!(done.diff_stats.map(|diff| diff.lines_added), Some(10));
    // The same answer once more adds nothing.
    assert_eq!(lab.told(look(&id, true)).await.1, expected);

    lab.says(Lifecycle::Running, vec![]);
    let send = json!({ "kind": "send", "text": "And the tests" });
    let (sent, told) = lab.told(control(&id, send)).await;
    assert_eq!(told.last().unwrap(), "user_message And the tests");
    assert_eq!(sent.completed_at, None);
    assert!(sent.last_prompt_at >= done.last_prompt_at);

    // The list stays small, and another host process reads the same.
    let listed = serde_json::to_string(&lab.sessions().await).unwrap();
    assert!(!listed.contains("Fix it") && !lab.file().contains("Fix it"));
    let again = Lab {
        runtime: CloudRuntimeDispatch::with_drivers(
            lab.dir.path().into(),
            vec![lab.driver.clone() as Arc<dyn CloudAgentDriver>],
        ),
        ..lab
    };
    assert_eq!(again.told(look(&id, false)).await.1, told);
}

/// The state GOAT writes about a session is not the agent's.
#[tokio::test(start_paused = true)]
async fn only_the_agents_own_words_are_its_messages() {
    let lab = lab();
    let id = lab.started(Lifecycle::Running).await;
    lab.driver.will(Ok(SessionUpdate {
        lifecycle: Some(Lifecycle::Unknown("not_reported".into())),
        message: Some("GOAT no longer follows this session.".into()),
        ..named()
    }));
    let (state, told) = lab.told(look(&id, true)).await;
    assert_eq!(told, ["user_message Fix it"]);
    // Where it is now is not known, so neither is its end.
    assert_eq!(state.completed_at, None);
    let id = lab.started(Lifecycle::Running).await;
    lab.driver.will(Ok(SessionUpdate {
        lifecycle: Some(Lifecycle::Failed),
        message: Some("The turn failed.".into()),
        ..named()
    }));
    let told = lab.told(look(&id, true)).await.1;
    assert_eq!(told, ["user_message Fix it", "error The turn failed."]);
    assert_eq!(lab.told(look(&id, true)).await.1, told);
}

#[tokio::test(start_paused = true)]
async fn no_secret_and_no_refused_message_is_kept() {
    let lab = lab();
    let mut start = spawn();
    start["input"]["prompt"] = json!(format!("Use {STORED}"));
    lab.says(
        Lifecycle::Running,
        vec![agent(&format!("Read {READ_BY_DRIVER}"))],
    );
    let (state, told) = lab.told(start).await;
    let file = lab
        .dir
        .path()
        .join(format!("cloud/timelines/{}.json", state.id));
    let kept = std::fs::read_to_string(&file).unwrap();
    for text in [&kept, &told.join(" ")] {
        assert!(
            !text.contains(STORED) && !text.contains(READ_BY_DRIVER),
            "{text}"
        );
    }
    assert!(told[0].starts_with("user_message Use ") && told[1].starts_with("agent_message Read "));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    // What was not sent, or may not have been, is no message of the conversation.
    let send = || control(&state.id, json!({ "kind": "send", "text": "More" }));
    for error in [
        DriverError::Refused("no".into()),
        DriverError::Unconfirmed("lost".into()),
    ] {
        lab.driver.will(Err(error));
        lab.run(send()).await.unwrap_err();
        assert_eq!(lab.told(look(&state.id, false)).await.1, told);
    }
    // A start the provider refused leaves nothing. One without an answer keeps what was asked.
    lab.driver.will(Err(DriverError::Refused("no".into())));
    lab.run(spawn()).await.unwrap_err();
    let folder = lab.dir.path().join("cloud/timelines");
    assert_eq!(std::fs::read_dir(folder).unwrap().count(), 1);
    lab.driver
        .will(Err(DriverError::Unconfirmed("lost".into())));
    lab.run(spawn()).await.unwrap_err();
    let unknown = lab.sessions().await.remove(0);
    assert_eq!(unknown.lifecycle, Lifecycle::Unconfirmed);
    assert_eq!(
        lab.told(look(&unknown.id, false)).await.1,
        ["user_message Fix it"]
    );
}

/// Opening a session reads this machine. Asking the provider never wakes a sleeping one.
#[tokio::test(start_paused = true)]
async fn looking_at_a_sleeping_session_wakes_nothing() {
    let lab = lab();
    let id = lab.started(Lifecycle::Sleeping).await;
    assert_eq!(lab.told(look(&id, false)).await.1, ["user_message Fix it"]);
    assert_eq!(lab.driver.calls(), []);
    lab.driver.will(Err(DriverError::WouldWake));
    let (state, told) = lab.told(look(&id, true)).await;
    assert_eq!((state.lifecycle, told.len()), (Lifecycle::Sleeping, 1));
    let quiet = CloudWakePolicy::ReadOnlyCached;
    assert_eq!(lab.driver.calls(), [("read", "one".into(), quiet)]);
}

#[tokio::test(start_paused = true)]
async fn a_session_goes_on_without_a_conversation_that_can_be_read() {
    let lab = lab();
    let id = lab.started(Lifecycle::Running).await;
    let file = lab.dir.path().join(format!("cloud/timelines/{id}.json"));
    std::fs::write(&file, "{ not json").unwrap();
    lab.says(Lifecycle::Sleeping, vec![agent("Done.")]);
    match lab.run(look(&id, true)).await.unwrap() {
        CloudAgentResult::Session { session, timeline } => {
            assert_eq!((session.lifecycle, timeline), (Lifecycle::Sleeping, None));
        }
        other => panic!("not a session: {other:?}"),
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "{ not json");
}
