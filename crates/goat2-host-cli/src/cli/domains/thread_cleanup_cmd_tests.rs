use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

use super::*;
use crate::cli::args::{self, CliCommand};

fn item(id: &str, parent: &str, state: State) -> ThreadCleanupItem {
    ThreadCleanupItem {
        thread_id: ThreadId::new(id),
        parent_thread_id: ThreadId::new(parent),
        title: format!("Work {id}"),
        seq: 7,
        state,
        reason: None,
        message: None,
        folder: None,
    }
}

fn result(items: Vec<ThreadCleanupItem>) -> ThreadCleanupResult {
    ThreadCleanupResult {
        thread_id: ThreadId::new("top"),
        items,
        next_cursor: None,
        recoverable: true,
    }
}

fn wanted(yes: bool, include_unsaved: bool) -> ThreadDeleteFinishedArgs {
    ThreadDeleteFinishedArgs {
        thread_id: "top".into(),
        yes,
        include_unsaved,
    }
}

/// A host that gives these answers in order. Returns the frames it was sent.
async fn host(
    answers: Vec<ThreadCleanupResult>,
) -> (HostClient, tokio::task::JoinHandle<Vec<serde_json::Value>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws", listener.local_addr().unwrap());
    let served = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut ws = tokio_tungstenite::accept_async(stream).await.unwrap();
        let mut frames = Vec::new();
        for answer in answers {
            let sent = ws.next().await.unwrap().unwrap().into_text().unwrap();
            let sent: serde_json::Value = serde_json::from_str(&sent).unwrap();
            let reply = json!({
                "type": "command_result", "reqId": sent["reqId"], "ok": true,
                "value": {"threadCleanup": answer},
            });
            frames.push(sent);
            ws.send(Message::text(reply.to_string())).await.unwrap();
        }
        frames
    });
    let client = HostClient::connect_ws_url(&url, "t").await.unwrap();
    (client, served)
}

fn named(frame: &serde_json::Value) -> Vec<&str> {
    let threads = frame["threads"].as_array().unwrap();
    threads
        .iter()
        .map(|t| t["threadId"].as_str().unwrap())
        .collect()
}

#[test]
fn the_command_reads_its_flags() {
    let read = |tail: &[&str]| {
        let words = ["thread", "delete-finished"].iter().chain(tail);
        args::parse(words.copied()).map(|parsed| parsed.command)
    };
    assert_eq!(
        read(&["top"]).unwrap(),
        CliCommand::ThreadDeleteFinished(wanted(false, false))
    );
    assert_eq!(
        read(&["--yes", "top", "--include-unsaved"]).unwrap(),
        CliCommand::ThreadDeleteFinished(wanted(true, true))
    );
    for bad in [&[][..], &["a", "b"], &["a", "--force"], &[" "]] {
        assert!(read(bad).is_err(), "{bad:?}");
    }
}

#[tokio::test]
async fn without_yes_it_reads_every_page_and_deletes_nothing() {
    let mut first = result(vec![item("a", "top", State::Deletable)]);
    first.next_cursor = Some(ThreadId::new("a"));
    let mut unsaved = item("b", "c", State::Unsaved);
    unsaved.reason = Some(Why::Unsaved);
    unsaved.folder = Some(ThreadCleanupFolder {
        path: "/w/b".into(),
        changed_files: 2,
        unpushed_commits: 1,
        ..Default::default()
    });
    let second = result(vec![unsaved, item("c", "top", State::Deletable)]);
    let (mut client, served) = host(vec![first, second]).await;
    let report = run(&mut client, &wanted(false, false)).await.unwrap();
    let frames = served.await.unwrap();
    assert!(
        frames.iter().all(|f| f.get("threads").is_none()),
        "{frames:?}"
    );
    assert_eq!(frames[1]["cursor"], "a");
    assert_eq!(report.would_delete, Some(vec![ThreadId::new("a")]));
    let out = report.output(false);
    assert_eq!(out.exit_code, EXIT_OK);
    assert_eq!(
        out.stdout,
        "delete   a  Work a\n\
         keep     b  Work b  (unsaved work)\n\
         \u{20}        /w/b: 2 changed files, 1 unpushed commit\n\
         keep     c  Work c\n\
         1 of 3 would be deleted. Run again with --yes to delete them. \
         Deleted threads can be restored for 7 days."
    );
}

#[tokio::test]
async fn unsaved_threads_go_in_a_request_of_their_own_and_unreached_ones_are_sent_again() {
    let listed = result(vec![
        item("a", "top", State::Deletable),
        item("b", "top", State::Unsaved),
        item("c", "top", State::Deletable),
        item("d", "top", State::Deletable),
    ]);
    let answers = vec![
        listed,
        result(vec![item("a", "top", State::Deleted)]),
        result(vec![item("b", "top", State::Deleted)]),
        result(vec![
            item("c", "top", State::Deleted),
            item("d", "top", State::NotReached),
        ]),
        result(vec![item("d", "top", State::Failed)]),
    ];
    let (mut client, served) = host(answers).await;
    let report = run(&mut client, &wanted(true, true)).await.unwrap();
    let frames = served.await.unwrap();
    let sent: Vec<_> = frames[1..]
        .iter()
        .map(|f| (named(f), f["includeUnsaved"] == true))
        .collect();
    assert_eq!(
        sent,
        [
            (vec!["a"], false),
            (vec!["b"], true),
            (vec!["c", "d"], false),
            (vec!["d"], false)
        ]
    );
    let out = report.output(true);
    assert_eq!(
        out.exit_code, EXIT_ERROR,
        "a thread that failed is an error"
    );
    let shown: serde_json::Value = serde_json::from_str(&out.stdout).unwrap();
    assert_eq!(shown["items"][3]["state"], "failed");
}

#[tokio::test]
async fn it_gives_up_when_nothing_is_reached() {
    let not_reached = || result(vec![item("a", "top", State::NotReached)]);
    let mut answers = vec![result(vec![item("a", "top", State::Deletable)])];
    answers.extend((0..IDLE_TRIES).map(|_| not_reached()));
    let (mut client, served) = host(answers).await;
    let report = run(&mut client, &wanted(true, false)).await.unwrap();
    assert_eq!(served.await.unwrap().len(), 1 + IDLE_TRIES);
    assert_eq!(report.output(false).exit_code, EXIT_ERROR);
}

#[test]
fn what_cannot_be_restored_is_never_chosen_with_unsaved_work() {
    let mut listed = result(vec![item("a", "top", State::Unsaved)]);
    assert_eq!(choose(&listed, true).len(), 1);
    listed.recoverable = false;
    assert!(choose(&listed, true).is_empty());
}
