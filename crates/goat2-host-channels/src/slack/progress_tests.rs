//! The live progress message: none for a short run, one after 8 s, edited in place on a phase
//! change, deleted when the run ends, and deleted at once when the run ends mid-post.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::Notify;

use super::progress::{PROGRESS_AFTER, ProgressPhase, follow_run, set_phase};
use super::tools::SlackToolIo;
use crate::slack_agent::{AgentState, Target};
use crate::slack_transport::SlackTransportError;

#[derive(Default)]
struct FakeIo {
    sent: Mutex<Vec<(String, Value)>>,
    /// Some: a post waits for this before it answers.
    hold_post: Option<Arc<Notify>>,
}

#[async_trait]
impl SlackToolIo for FakeIo {
    async fn request(
        &self,
        method: &str,
        params: Value,
        _: Duration,
    ) -> Result<Value, SlackTransportError> {
        self.sent.lock().unwrap().push((method.to_owned(), params));
        if method == "slack/tool_post"
            && let Some(hold) = &self.hold_post
        {
            hold.notified().await;
        }
        Ok(json!({"ts": "1700000009.000900"}))
    }
}

impl FakeIo {
    fn methods(&self) -> Vec<String> {
        self.sent
            .lock()
            .unwrap()
            .iter()
            .map(|(m, _)| m.clone())
            .collect()
    }
}

fn agent() -> Arc<AgentState> {
    let agent = Arc::new(AgentState::default());
    agent.note_inbound(
        "thread-1",
        Target {
            connection_id: "slack-default".into(),
            team_id: "T0123".into(),
            channel_id: "C0123456789".into(),
            user_id: "U0123".into(),
            message_ts: "1700000000.000100".into(),
            inbound_thread_ts: None,
            is_dm: false,
            conversation_thread_ts: Some("1700000000.000100".into()),
        },
    );
    agent
}

fn lease(_: &str) -> Option<u64> {
    Some(3)
}

#[tokio::test(start_paused = true)]
async fn a_short_run_posts_nothing() {
    let (io, agent) = (Arc::new(FakeIo::default()), agent());
    let (io2, agent2) = (io.clone(), agent.clone());
    let busy = tokio::spawn(async move {
        follow_run(
            io2.as_ref(),
            &agent2,
            "thread-1",
            true,
            PROGRESS_AFTER,
            lease,
        )
        .await
    });
    // discipline-allow: test-fixed-sleep paused tokio clock: virtual time inside the 8 s window, no child, no real wait
    tokio::time::sleep(Duration::from_secs(5)).await;
    follow_run(
        io.as_ref(),
        &agent,
        "thread-1",
        false,
        PROGRESS_AFTER,
        lease,
    )
    .await;
    busy.await.unwrap();
    assert!(io.methods().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_long_run_posts_one_message_edits_it_and_deletes_it_at_the_end() {
    let (io, agent) = (Arc::new(FakeIo::default()), agent());
    // A second busy edge of the same run arms no second timer.
    let runs: Vec<_> = (0..2)
        .map(|_| {
            let (io, agent) = (io.clone(), agent.clone());
            tokio::spawn(async move {
                follow_run(io.as_ref(), &agent, "thread-1", true, PROGRESS_AFTER, lease).await
            })
        })
        .collect();
    for run in runs {
        run.await.unwrap();
    }
    assert_eq!(io.methods(), ["slack/tool_post"]);
    let post = io.sent.lock().unwrap()[0].1.clone();
    assert_eq!(post["threadTs"], "1700000000.000100");
    assert_eq!(post["text"], ProgressPhase::Working.text());
    assert_eq!(post["leaseSeq"], 3);
    set_phase(
        io.as_ref(),
        &agent,
        "thread-1",
        ProgressPhase::WaitingForYou,
        lease,
    )
    .await;
    set_phase(
        io.as_ref(),
        &agent,
        "thread-1",
        ProgressPhase::WaitingForYou,
        lease,
    )
    .await;
    set_phase(
        io.as_ref(),
        &agent,
        "thread-1",
        ProgressPhase::Working,
        lease,
    )
    .await;
    follow_run(
        io.as_ref(),
        &agent,
        "thread-1",
        false,
        PROGRESS_AFTER,
        lease,
    )
    .await;
    follow_run(
        io.as_ref(),
        &agent,
        "thread-1",
        false,
        PROGRESS_AFTER,
        lease,
    )
    .await;
    assert_eq!(
        io.methods(),
        [
            "slack/tool_post",
            "slack/update_message",
            "slack/update_message",
            "slack/delete_message"
        ]
    );
    let sent = io.sent.lock().unwrap().clone();
    assert_eq!(sent[1].1["text"], ProgressPhase::WaitingForYou.text());
    assert_eq!(sent[3].1["ts"], "1700000009.000900");
}

#[tokio::test(start_paused = true)]
async fn a_run_that_ends_while_the_post_is_in_flight_deletes_it_at_once() {
    let hold = Arc::new(Notify::new());
    let io = Arc::new(FakeIo {
        hold_post: Some(hold.clone()),
        ..FakeIo::default()
    });
    let agent = agent();
    let (io2, agent2) = (io.clone(), agent.clone());
    let busy = tokio::spawn(async move {
        follow_run(
            io2.as_ref(),
            &agent2,
            "thread-1",
            true,
            PROGRESS_AFTER,
            lease,
        )
        .await
    });
    // Bounded: the paused clock reaches the 8 s timer within 100 virtual steps.
    for _ in 0..100 {
        if !io.methods().is_empty() {
            break;
        }
        // discipline-allow: test-fixed-sleep paused tokio clock: virtual steps until the post starts, no child, no real wait
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert_eq!(io.methods(), ["slack/tool_post"]);
    follow_run(
        io.as_ref(),
        &agent,
        "thread-1",
        false,
        PROGRESS_AFTER,
        lease,
    )
    .await;
    hold.notify_one();
    busy.await.unwrap();
    assert_eq!(io.methods(), ["slack/tool_post", "slack/delete_message"]);
}

#[tokio::test(start_paused = true)]
async fn no_lease_or_no_conversation_posts_nothing() {
    let io = Arc::new(FakeIo::default());
    let agent = agent();
    follow_run(
        io.as_ref(),
        &agent,
        "thread-1",
        true,
        PROGRESS_AFTER,
        |_| None,
    )
    .await;
    follow_run(
        io.as_ref(),
        &agent,
        "thread-1",
        false,
        PROGRESS_AFTER,
        |_| None,
    )
    .await;
    follow_run(
        io.as_ref(),
        &agent,
        "other-thread",
        true,
        PROGRESS_AFTER,
        lease,
    )
    .await;
    assert!(io.methods().is_empty());
}

#[test]
fn a_late_post_of_an_ended_run_is_never_taken_for_the_next_run() {
    use super::progress::{AfterPost, PostedProgress, ProgressBook};
    let mut book = ProgressBook::default();
    let first = book.busy("t").unwrap();
    assert_eq!(book.due("t", first), Some(ProgressPhase::Working));
    assert_eq!(book.idle("t"), None); // the first post is still in flight
    let second = book.busy("t").unwrap();
    assert_ne!(first, second);
    let late = PostedProgress {
        channel_id: "C1".into(),
        ts: "1.1".into(),
        shown: ProgressPhase::Working,
    };
    assert_eq!(
        book.posted("t", first, late.clone()),
        AfterPost::Delete(late)
    );
    assert_eq!(book.due("t", second), Some(ProgressPhase::Working));
}
