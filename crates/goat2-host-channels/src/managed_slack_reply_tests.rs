//! What the one-click flush sends to Slack, read from a local Web API: rich text, its fallback, and what the outbox
//! records when a reply goes wrong half way.

use std::collections::VecDeque;

use axum::http::StatusCode;
use axum::response::IntoResponse;
use axum::{Json, Router};
use goat2_contracts::{SlackOutboxEntry, SlackOutboxStatus};
use serde_json::json;

use super::super::unified_outbox::flush_managed_slack;
use super::*;

const CHANNEL: &str = "C000ALPHA";
const ROOT: &str = "1700000100.000100";
/// The reply of the owner's report: every construct that showed raw.
const REPLY: &str = "**완료**했습니다. <@U0PERSON001>님, 배포는**내일**입니다.\n\n- 첫째\n- [PR](https://x.test/1)\n- [빌드 스레드](goat-thread://v1/thr_1)\n\n```rust\nlet a = \"**b**\";\n```";

type Answers = Arc<Mutex<VecDeque<(u16, Value, Option<&'static str>)>>>;
type OnPost = Arc<Mutex<Option<Box<dyn FnOnce() + Send>>>>;

/// Records every chat.postMessage body and gives the queued answers, then plain success.
struct Slack {
    base: String,
    bodies: Arc<Mutex<Vec<Value>>>,
    answers: Answers,
    /// Runs while the first post is being answered.
    on_post: OnPost,
}

impl Slack {
    async fn start() -> Self {
        let (bodies, answers, on_post) = (
            Arc::<Mutex<Vec<Value>>>::default(),
            Answers::default(),
            OnPost::default(),
        );
        let (seen, queue, hook) = (bodies.clone(), answers.clone(), on_post.clone());
        let handler = move |body: String| {
            let (seen, queue, hook) = (seen.clone(), queue.clone(), hook.clone());
            async move {
                seen.lock()
                    .unwrap()
                    .push(serde_json::from_str(&body).unwrap());
                if let Some(run) = hook.lock().unwrap().take() {
                    run();
                }
                let (status, answer, wait) = queue.lock().unwrap().pop_front().unwrap_or((
                    200,
                    json!({"ok": true, "ts": "1700000900.000001"}),
                    None,
                ));
                let mut response =
                    (StatusCode::from_u16(status).unwrap(), Json(answer)).into_response();
                if let Some(wait) = wait {
                    response
                        .headers_mut()
                        .insert("retry-after", wait.parse().unwrap());
                }
                response
            }
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().route("/chat.postMessage", axum::routing::post(handler));
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self {
            base,
            bodies,
            answers,
            on_post,
        }
    }

    fn answer(&self, status: u16, body: Value) {
        self.answers.lock().unwrap().push_back((status, body, None));
    }

    fn refuse(&self, error: &str) {
        self.answer(200, json!({"ok": false, "error": error}));
    }

    fn take(&self) -> Vec<Value> {
        std::mem::take(&mut *self.bodies.lock().unwrap())
    }
}

struct Host {
    _dir: tempfile::TempDir,
    mgr: UnifiedBotChannelsManager,
    slack: Slack,
}

impl Host {
    async fn new() -> Self {
        let (dir, slack) = (tempfile::tempdir().unwrap(), Slack::start().await);
        let mgr = manager(dir.path()).with_slack_api_base(slack.base.clone());
        Self {
            _dir: dir,
            mgr,
            slack,
        }
    }

    fn deps(&self) -> &RuntimeDeps {
        &self.mgr.supervisor().deps
    }

    fn queue(&self, key: &str, text: &str, reply_broadcast: bool) {
        let deps = self.deps();
        let lease = ensure_slack_lease(deps, A).unwrap();
        let address = ReplyAddress {
            channel_id: CHANNEL.into(),
            thread_ts: Some(ROOT.into()),
            team_id: Some(TEAM_A.into()),
            reply_broadcast,
        };
        deps.slack
            .enqueue_reply(A, &deps.holder_id, lease, key, address, text, now_ms())
            .unwrap();
    }

    async fn flush(&self) -> Vec<Value> {
        let sink: Arc<dyn UnifiedChannelInboundSink> = Arc::new(UnexpectedInbound);
        flush_managed_slack(self.deps(), &sink).await;
        self.slack.take()
    }

    fn rows(&self) -> Vec<SlackOutboxEntry> {
        self.deps().slack.outbox().list_by_connection(A).unwrap()
    }

    fn row(&self) -> SlackOutboxEntry {
        let mut rows = self.rows();
        assert_eq!(rows.len(), 1, "{rows:?}");
        rows.remove(0)
    }
}

#[tokio::test]
async fn a_reply_goes_out_as_a_markdown_block_with_its_thread() {
    let host = Host::new().await;
    host.queue("reply", REPLY, true);
    let sent = host.flush().await;
    assert_eq!(sent.len(), 1);
    let block = "**완료**했습니다. <@U0PERSON001>님, 배포는**내일**입니다.\n\n- 첫째\n- [PR](https://x.test/1)\n- 빌드 스레드\n\n```rust\nlet a = \"**b**\";\n```";
    assert_eq!(
        sent[0]["blocks"],
        json!([{"type": "markdown", "text": block}]),
        "{}",
        sent[0]
    );
    // What notifications and clients without blocks show.
    let text = sent[0]["text"].as_str().unwrap();
    assert!(
        text.starts_with("*완료*했습니다. <@U0PERSON001>님"),
        "{text}"
    );
    assert_eq!(sent[0]["channel"], CHANNEL);
    assert_eq!(sent[0]["thread_ts"], ROOT);
    assert_eq!(sent[0]["reply_broadcast"], true);
    assert_eq!(sent[0]["unfurl_links"], false);
    assert_eq!(sent[0]["unfurl_media"], false);
    let row = host.row();
    assert_eq!(row.status, SlackOutboxStatus::Delivered);
    assert_eq!(row.slack_message_ts.as_deref(), Some("1700000900.000001"));
}

#[tokio::test]
async fn a_refused_block_falls_back_to_classic_text_with_live_mentions() {
    let host = Host::new().await;
    host.slack.refuse("invalid_blocks");
    host.queue("reply", REPLY, false);
    let sent = host.flush().await;
    assert_eq!(sent.len(), 2);
    assert!(sent[1].get("blocks").is_none());
    assert!(sent[1].get("reply_broadcast").is_none());
    assert_eq!(
        sent[1]["text"],
        "*완료*했습니다. <@U0PERSON001>님, 배포는*내일*입니다.\n\n- 첫째\n- <https://x.test/1|PR>\n- 빌드 스레드\n\n```\nlet a = \"**b**\";\n```"
    );
    assert_eq!(sent[1]["thread_ts"], ROOT);
    assert_eq!(host.row().status, SlackOutboxStatus::Delivered);
}

#[tokio::test]
async fn a_reply_pings_nobody_but_the_people_it_names() {
    let host = Host::new().await;
    host.slack.refuse("invalid_blocks");
    host.queue(
        "reply",
        "<!channel> <!here> <!everyone> @here <@U0PERSON001>",
        false,
    );
    for body in host.flush().await {
        let body = body.to_string();
        for ping in ["!channel", "!here", "!everyone", "@here"] {
            assert!(!body.contains(ping), "{ping} in {body}");
        }
        assert!(body.contains("<@U0PERSON001>"), "{body}");
    }
}

/// Fits one row, and needs two messages once `&` is escaped.
fn two_chunks() -> String {
    "& ".repeat(1_000)
}

#[tokio::test]
async fn a_partly_delivered_reply_is_never_sent_again() {
    let host = Host::new().await;
    host.queue("reply", &two_chunks(), false);
    host.slack.refuse("invalid_blocks");
    host.slack
        .answer(200, json!({"ok": true, "ts": "1700000900.000002"}));
    host.slack.answer(500, json!({}));
    assert_eq!(host.flush().await.len(), 3);
    let row = host.row();
    assert_eq!(row.status, SlackOutboxStatus::Ambiguous);
    let error = row.last_error.unwrap();
    assert!(error.starts_with("only 1 of the message chunks"), "{error}");
    assert!(host.flush().await.is_empty());
}

#[tokio::test]
async fn a_lease_lost_before_the_fallback_keeps_the_reply_for_later() {
    let host = Host::new().await;
    host.queue("reply", REPLY, false);
    host.slack.refuse("invalid_blocks");
    let deps = host.deps().clone();
    *host.slack.on_post.lock().unwrap() = Some(Box::new(move || {
        let lease = ensure_slack_lease(&deps, A).unwrap();
        let _ = deps
            .slack
            .leases()
            .release(A, &deps.holder_id, lease, now_ms());
    }));
    assert_eq!(host.flush().await.len(), 1, "no fallback without the lease");
    assert_eq!(host.row().status, SlackOutboxStatus::Pending);
}

#[tokio::test]
async fn failures_keep_their_outcome() {
    for (status, answer, wait, outcome) in [
        (429, json!({}), Some("7"), SlackOutboxStatus::Pending),
        (503, json!({}), None, SlackOutboxStatus::Ambiguous),
        (
            200,
            json!({"ok": false, "error": "channel_not_found"}),
            None,
            SlackOutboxStatus::Failed,
        ),
    ] {
        let host = Host::new().await;
        let answers = [(status, answer, wait)];
        host.slack.answers.lock().unwrap().extend(answers);
        host.queue("reply", "hi", false);
        assert_eq!(host.flush().await.len(), 1);
        let row = host.row();
        assert_eq!(row.status, outcome, "{row:?}");
        if wait.is_some() {
            assert_eq!(row.next_attempt_at_ms - row.updated_at_ms, 7_000);
        }
        assert!(host.flush().await.is_empty(), "not due, or never again");
    }
}

#[tokio::test]
async fn a_blank_reply_is_dropped_without_a_request() {
    let host = Host::new().await;
    host.queue("reply", " \n", false);
    assert!(host.flush().await.is_empty());
    assert_eq!(host.row().status, SlackOutboxStatus::Failed);
}

#[tokio::test]
async fn an_over_long_reply_keeps_its_code_block_in_every_message() {
    let host = Host::new().await;
    let code: Vec<String> = (0..400).map(|i| format!("let v{i} = {i};")).collect();
    let text = format!("**시작**\n\n```rust\n{}\n```\n\n**끝**", code.join("\n"));
    host.queue("reply", &text, false);
    let sent = host.flush().await;
    assert!(sent.len() >= 2, "{}", sent.len());
    let mut lines = Vec::new();
    for body in &sent {
        let block = body["blocks"][0]["text"].as_str().unwrap();
        assert!(block.encode_utf16().count() <= 3_500);
        assert_eq!(block.matches("```").count() % 2, 0, "{block}");
        assert!(!block.contains("```rust\n```"), "an empty code block");
        lines.extend(
            block
                .lines()
                .filter(|l| l.starts_with("let "))
                .map(str::to_owned),
        );
    }
    assert_eq!(lines, code);
    let rows = host.rows();
    assert!(
        rows.iter()
            .all(|row| row.status == SlackOutboxStatus::Delivered)
    );
}
