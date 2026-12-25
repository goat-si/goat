use super::*;
use crate::cli::args::{self, CliCommand};
use crate::cli::output::format_outcome;
use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

fn command(argv: &[&str]) -> PrCommand {
    match args::parse(argv.iter().copied()).unwrap().command {
        CliCommand::Pr(command) => command,
        other => panic!("{other:?}"),
    }
}

/// Runs a command against a host that gives this answer. Returns the outcome and the frame it got.
async fn run(command: &PrCommand, value: Value) -> (CliOutcome, Value) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let host = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(stream).await.unwrap();
        loop {
            let Some(Ok(message)) = socket.next().await else {
                panic!("no command")
            };
            let Message::Text(text) = message else {
                continue;
            };
            let frame: Value = serde_json::from_str(&text).unwrap();
            if !frame["type"].as_str().unwrap().starts_with("pull_request_") {
                continue;
            }
            // The host's own closed decoder accepts it.
            serde_json::from_value::<ClientFrame>(frame.clone()).unwrap();
            let answer = json!({"type": "command_result", "reqId": frame["reqId"], "ok": true, "value": value});
            socket
                .send(Message::Text(answer.to_string().into()))
                .await
                .unwrap();
            return frame;
        }
    });
    let url = format!("ws://{address}/ws");
    let mut client = HostClient::connect_ws_url(&url, "test-token")
        .await
        .unwrap();
    let outcome = execute_with_client(&mut client, command, "/repo").await;
    (outcome, host.await.unwrap())
}

fn shown(outcome: &CliOutcome, command: &PrCommand, json: bool) -> String {
    let output = format_outcome(outcome, Some(&CliCommand::Pr(command.clone())), json);
    assert_eq!(output.exit_code, 0, "{output:?}");
    output.stdout
}

#[test]
fn references_and_options_are_parsed() {
    for reference in [
        "acme/web#7",
        "https://github.com/acme/web/pull/7",
        "https://github.com/acme/web/pull/7/files?w=1",
        "https://github.com/acme/web/pull/7#issuecomment-1",
    ] {
        let PrCommand::Files {
            pull_request,
            cursor,
            patches,
        } = command(&["pr", "files", reference])
        else {
            panic!()
        };
        assert_eq!(
            (
                pull_request.host.as_str(),
                pull_request.repository.as_str(),
                pull_request.number.get()
            ),
            ("github.com", "acme/web", 7)
        );
        assert!(cursor.is_none() && patches.is_empty());
    }
    let PrCommand::Files { pull_request, .. } = command(&[
        "pr",
        "files",
        "https://git.example:8443/group/sub/app/-/merge_requests/3",
    ]) else {
        panic!()
    };
    assert_eq!(
        (pull_request.host.as_str(), pull_request.repository.as_str()),
        ("git.example:8443", "group/sub/app")
    );
    for bad in [
        &["pr"][..],
        &["pr", "files"],
        &["pr", "open", "acme/web#7"],
        &["pr", "files", "acme/web"],
        &["pr", "files", "acme/web#0"],
        &["pr", "files", "../web#7"],
        &["pr", "files", "http://github.com/acme/web/pull/7"],
        &["pr", "files", "https://u:p@github.com/acme/web/pull/7"],
        &["pr", "files", "acme/web#7", "--patch", "a"],
        &["pr", "files", "acme/web#7", "--id", "3"],
        &["pr", "files", "acme/web#7", "--cursor"],
        &["pr", "artifacts", "acme/web#7", "--entry", "a"],
        &["pr", "artifacts", "acme/web#7", "--id", "0"],
    ] {
        assert!(args::parse(bad.iter().copied()).is_err(), "{bad:?}");
    }
}

#[tokio::test]
async fn files_are_listed_and_a_printed_cursor_reads_their_patches() {
    let list = command(&["pr", "files", "acme/web#7"]);
    let cursor = "goat2-files-v1:eyJwYWdlIjoxLCJiYXNlIjoiNDExMTExMTExMTExMTExMSJ9";
    let (outcome, frame) = run(&list, json!({"pullRequestDiff": {
        "patch": "diff --git a/a b/a\n", "truncated": false, "nextCursor": null, "patchesDeferred": true, "patchesCursor": cursor,
        "files": [
            {"path": "a", "changeType": "change", "additions": 1, "deletions": 2, "patchDeferred": false},
            {"path": "big\u{1b}[31m.json", "changeType": "new", "additions": 90000, "deletions": 0, "patchDeferred": true},
        ],
    }})).await;
    assert_eq!(
        (&frame["patchesDeferred"], &frame["cwd"], frame.get("paths")),
        (&json!(true), &json!("/repo"), None)
    );
    let text = shown(&outcome, &list, false);
    assert!(
        text.contains("+1 -2  a\n")
            && text.contains("+90000 -0  big[31m.json  (large, patch left out)"),
        "{text}"
    );
    // The small patch that came along is shown too.
    assert!(text.contains("diff --git a/a b/a"), "{text}");
    assert!(text.contains(cursor) && !text.contains('\u{1b}'), "{text}");
    let printed: Value = serde_json::from_str(&shown(&outcome, &list, true)).unwrap();
    assert_eq!(printed["patchesCursor"], cursor);

    let read = command(&[
        "pr",
        "files",
        "acme/web#7",
        "--cursor",
        cursor,
        "--patch",
        "big.json",
        "--patch=b c",
    ]);
    let (outcome, frame) = run(&read, json!({"pullRequestDiff": {
        "patch": "diff --git a/big.json b/big.json\n+x\n", "truncated": true, "nextCursor": null,
        "omittedFileStats": [{"path": "b c", "additions": 1, "deletions": 1}],
    }})).await;
    assert_eq!(
        (
            &frame["cursor"],
            &frame["paths"],
            frame.get("patchesDeferred")
        ),
        (&json!(cursor), &json!(["big.json", "b c"]), None)
    );
    let text = shown(&outcome, &read, false);
    assert!(
        text.starts_with("diff --git a/big.json") && text.contains("Not included: b c."),
        "{text}"
    );
}

#[tokio::test]
async fn artifacts_are_listed_and_looked_into() {
    let list = command(&["pr", "artifacts", "acme/web#7"]);
    let artifact = json!({"id": 5, "runId": 12, "name": "logs", "sizeBytes": 512, "expired": false, "createdAt": null, "expiresAt": null});
    let runs = |extra: Value| {
        let mut value = json!({"runs": [], "jobs": [], "truncated": false});
        for (key, extra) in extra.as_object().unwrap() {
            value[key] = extra.clone();
        }
        json!({"pullRequestWorkflowRuns": value})
    };
    let (outcome, frame) = run(&list, runs(json!({"artifacts": [artifact]}))).await;
    assert_eq!(frame["artifacts"], json!({}));
    assert_eq!(shown(&outcome, &list, false), "5  logs (512 bytes)");

    let open = command(&["pr", "artifacts", "acme/web#7", "--id", "5"]);
    let view = json!({"artifact": artifact, "entries": [{"path": "out.txt", "sizeBytes": 9, "isDirectory": false}],
        "entryCount": 1, "truncated": false, "text": null, "detail": null});
    let (outcome, frame) = run(&open, runs(json!({"artifact": view}))).await;
    assert_eq!(frame["artifacts"], json!({"artifactId": 5}));
    assert!(shown(&outcome, &open, false).contains("  out.txt (9 bytes)"));

    let read = command(&[
        "pr",
        "artifacts",
        "acme/web#7",
        "--id",
        "5",
        "--entry",
        "out.txt",
    ]);
    let mut text = view.clone();
    text["text"] =
        json!({"path": "out.txt", "text": "line\n\u{1b}]0;title\u{7}", "truncated": true});
    let (outcome, frame) = run(&read, runs(json!({"artifact": text}))).await;
    assert_eq!(
        frame["artifacts"],
        json!({"artifactId": 5, "entry": "out.txt"})
    );
    assert_eq!(
        shown(&outcome, &read, false),
        "line\n]0;title\n(the file goes on)"
    );
}
