//! Tool methods, file download and upload against the mock Slack.

use serde_json::{Value, json};

use super::mock::{Answer, BOT_TOKEN, Harness, USER_TOKEN};
use crate::slack_transport::SlackTransportError;

fn leased(extra: Value) -> Value {
    let mut params = json!({ "connectionId": "slack-main", "leaseSeq": 1 });
    if let (Some(target), Some(more)) = (params.as_object_mut(), extra.as_object()) {
        target.extend(more.clone());
    }
    params
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reads_lookups_and_search_shape_messages_for_the_agent() {
    let mut h = Harness::new().await;
    h.start(json!({})).await;
    h.mock.answer("conversations.history", Answer::json(json!({ "ok": true, "has_more": true, "messages": [
        { "ts": "1.000002", "user": "U0BOB", "text": "newer", "files": [{ "name": "a.png", "url_private": "https://files.slack.com/x" }] },
        { "ts": "1.000001", "user": "U0ALICE", "text": "older", "reply_count": 2 },
    ]})));
    let history = h
        .ok(
            "slack/channel_history",
            leased(json!({ "channelId": "C0OPEN", "limit": 2 })),
        )
        .await;
    assert_eq!(
        history,
        json!({ "channelId": "C0OPEN", "hasMore": true, "messages": [
            { "ts": "1.000001", "userId": "U0ALICE", "text": "older", "replyCount": 2 },
            { "ts": "1.000002", "userId": "U0BOB", "text": "newer", "files": ["a.png"] },
        ]})
    );
    let call = &h.mock.calls("conversations.history")[0];
    assert_eq!(
        call.body["limit"], "2",
        "GET arguments travel in the query string"
    );

    let thread = h
        .ok(
            "slack/thread_read",
            leased(json!({ "channelId": "C0OPEN", "threadTs": "1.000001" })),
        )
        .await;
    assert_eq!(thread["messages"], json!([]));
    assert_eq!(
        h.mock.calls("conversations.replies")[0].body["ts"],
        "1.000001"
    );
    let too_many = h
        .req(
            "slack/thread_read",
            leased(json!({ "channelId": "C0OPEN", "limit": 500 })),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(too_many, SlackTransportError::Failed { ref message, .. } if message == "limit must be 1 to 200")
    );

    h.mock.answer(
        "conversations.members",
        Answer::json(json!({ "ok": true, "members": ["U0ALICE", "U0GONE"],
        "response_metadata": { "next_cursor": "c2" } })),
    );
    h.mock.answer(
        "users.info",
        Answer::json(
            json!({ "ok": true, "user": { "id": "U0ALICE", "name": "alice",
        "profile": { "real_name": "Alice A", "display_name": "ali" } } }),
        ),
    );
    h.mock.answer(
        "users.info",
        Answer::json(json!({ "ok": false, "error": "user_not_found" })),
    );
    let members = h
        .ok("slack/members", leased(json!({ "channelId": "C0OPEN" })))
        .await;
    assert_eq!(members["nextCursor"], "c2");
    let ids: Vec<&str> = members["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, ["U0ALICE", "U0GONE"]);

    h.mock.answer("search.messages", Answer::json(json!({ "ok": true, "messages": { "total": 7, "matches": [
        { "ts": "1.000009", "user": "U0BOB", "text": "deploy", "channel": { "id": "C0OPEN", "name": "ops" },
          "permalink": "https://acme.slack.com/archives/C0OPEN/p1" }] } })));
    let found = h
        .ok(
            "slack/search",
            leased(json!({ "query": "deploy", "teamId":"T0123", "userToken": USER_TOKEN })),
        )
        .await;
    assert_eq!(found["total"], 7);
    assert_eq!(found["matches"][0]["channelName"], "ops");
    let search = &h.mock.calls("search.messages")[0];
    assert_eq!(
        search.auth.as_deref(),
        Some(format!("Bearer {USER_TOKEN}").as_str())
    );
    let refused = h
        .req(
            "slack/search",
            leased(json!({ "query": "deploy", "userToken": BOT_TOKEN })),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(refused, SlackTransportError::Failed { ref message, .. } if message == "search needs a user token")
    );

    let lookup = h
        .req(
            "slack/user_lookup",
            leased(json!({ "email": "a@x.io", "query": "al" })),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(lookup, SlackTransportError::Failed { ref code, .. } if code == "bad_request")
    );
    h.mock.answer("users.list", Answer::json(json!({ "ok": true, "members": [
        { "id": "U0ALICE", "name": "alice" }, { "id": "U0OLD", "name": "alina", "deleted": true }] })));
    let by_name = h
        .ok("slack/user_lookup", leased(json!({ "query": "ALI" })))
        .await;
    assert_eq!(by_name["users"].as_array().unwrap().len(), 1);

    h.mock.answer(
        "chat.delete",
        Answer::json(json!({ "ok": false, "error": "message_not_found" })),
    );
    let deleted = h
        .ok(
            "slack/delete_message",
            leased(json!({ "channelId": "C0OPEN", "ts": "1.000001" })),
        )
        .await;
    assert_eq!(deleted, json!({ "deleted": false }));
    let posted = h
        .ok(
            "slack/tool_post",
            leased(
                json!({ "channelId": "C0OPEN", "text": "  progress  ", "threadTs": "1.000001" }),
            ),
        )
        .await;
    assert_eq!(
        posted,
        json!({ "channelId": "C0OPEN", "ts": "1700000000.000100" })
    );
    assert_eq!(h.mock.calls("chat.postMessage")[0].body["text"], "progress");
    h.assert_no_secret();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn downloads_follow_checked_redirects_without_carrying_the_token_across_origins() {
    let mut h = Harness::new().await;
    h.start(json!({})).await;
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("report.txt");
    h.mock.answer(
        "file:/files-pri/T1-F1/report.txt",
        Answer {
            status: 302,
            body: Vec::new(),
            headers: vec![(
                "location".into(),
                "https://files-edge.slack-files.com/files-pri/T1-F1/edge.txt".into(),
            )],
        },
    );
    h.mock.answer(
        "file:/files-pri/T1-F1/edge.txt",
        Answer {
            status: 200,
            body: b"hello file".to_vec(),
            headers: vec![("content-type".into(), "text/plain; charset=utf-8".into())],
        },
    );
    let got = h
        .ok(
            "slack/download_file",
            leased(
                json!({ "url": "https://files.slack.com/files-pri/T1-F1/report.txt",
            "destPath": dest.to_str().unwrap() }),
            ),
        )
        .await;
    assert_eq!(got["sizeBytes"], 10);
    assert_eq!(got["contentType"], "text/plain");
    assert_eq!(std::fs::read(&dest).unwrap(), b"hello file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&dest).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let first = &h.mock.calls("file:/files-pri/T1-F1/report.txt")[0];
    assert_eq!(
        first.auth.as_deref(),
        Some(format!("Bearer {BOT_TOKEN}").as_str())
    );
    let second = &h.mock.calls("file:/files-pri/T1-F1/edge.txt")[0];
    assert_eq!(
        second.auth, None,
        "the token never crosses to another origin"
    );

    h.mock.answer(
        "file:/files-pri/T1-F1/login",
        Answer {
            status: 200,
            body: b"<html>".to_vec(),
            headers: vec![("content-type".into(), "text/html".into())],
        },
    );
    let login = h
        .req(
            "slack/download_file",
            leased(
                json!({ "url": "https://files.slack.com/files-pri/T1-F1/login",
            "destPath": dir.path().join("x").to_str().unwrap() }),
            ),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(login, SlackTransportError::Slack { ref slack_error, .. } if slack_error == "login_page")
    );
    let outside = h
        .req(
            "slack/download_file",
            leased(json!({ "url": "https://evil.example.com/f",
            "destPath": dir.path().join("y").to_str().unwrap() })),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(outside, SlackTransportError::Slack { ref slack_error, ref message } if slack_error == "disallowed_url" && message == "refusing to download from https://evil.example.com"),
        "{outside:?}"
    );
    h.mock.answer(
        "file:/files-pri/T1-F1/big",
        Answer {
            status: 200,
            body: vec![b'x'; 64],
            headers: vec![("content-type".into(), "application/octet-stream".into())],
        },
    );
    let big = h
        .req(
            "slack/download_file",
            leased(
                json!({ "url": "https://files.slack.com/files-pri/T1-F1/big",
            "destPath": dir.path().join("z").to_str().unwrap(), "maxBytes": 10 }),
            ),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(big, SlackTransportError::Slack { ref slack_error, .. } if slack_error == "size_exceeded")
    );
    assert!(!dir.path().join("z").exists());
    let relative = h
        .req(
            "slack/download_file",
            leased(json!({ "url": "https://files.slack.com/a", "destPath": "rel/x" })),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(relative, SlackTransportError::Failed { ref message, .. } if message == "destPath must be absolute")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn uploads_use_the_external_upload_flow() {
    let mut h = Harness::new().await;
    h.start(json!({})).await;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("notes.md");
    std::fs::write(&path, b"# notes").unwrap();
    h.mock.answer(
        "files.getUploadURLExternal",
        Answer::json(json!({ "ok": true,
        "upload_url": "https://files.slack.com/upload/v1/abc", "file_id": "F0NOTES" })),
    );
    let uploaded = h
        .ok(
            "slack/upload",
            leased(
                json!({ "channelId": "C0OPEN", "path": path.to_str().unwrap(),
            "comment": "here", "threadTs": "1.000001" }),
            ),
        )
        .await;
    assert_eq!(uploaded, json!({ "fileId": "F0NOTES", "bytes": 7 }));
    let ticket = &h.mock.calls("files.getUploadURLExternal")[0];
    assert_eq!(ticket.body["filename"], "notes.md");
    assert_eq!(ticket.body["length"], "7");
    let upload = &h.mock.calls("upload")[0];
    assert_eq!(upload.body["bytes"], 7);
    assert_eq!(
        upload.auth, None,
        "the upload URL carries its own ticket, never the token"
    );
    let done = &h.mock.calls("files.completeUploadExternal")[0];
    assert_eq!(
        done.body["files"],
        json!([{ "id": "F0NOTES", "title": "notes.md" }])
    );
    assert_eq!(done.body["initial_comment"], "here");

    h.mock.answer(
        "files.getUploadURLExternal",
        Answer::json(json!({ "ok": true,
        "upload_url": "https://evil.example.com/up", "file_id": "F1" })),
    );
    let evil = h
        .req(
            "slack/upload",
            leased(json!({ "channelId": "C0OPEN", "path": path.to_str().unwrap() })),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(evil, SlackTransportError::Slack { ref slack_error, .. } if slack_error == "invalid_upload_ticket")
    );
    let empty = dir.path().join("empty");
    std::fs::write(&empty, b"").unwrap();
    let refused = h
        .req(
            "slack/upload",
            leased(json!({ "channelId": "C0OPEN", "path": empty.to_str().unwrap() })),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(refused, SlackTransportError::Failed { ref code, .. } if code == "bad_request")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn channel_history_paginates_across_31_plus_messages_with_next_cursor() {
    let mut h = Harness::new().await;
    h.start(json!({})).await;

    // Slack returns conversations.history newest-first across pages:
    // Page 1 (newest): messages 35..=21 (15 msgs), has_more: true, next_cursor: "cur-page-2"
    // Page 2 (middle): messages 20..=6  (15 msgs), has_more: true, next_cursor: "cur-page-3"
    // Page 3 (oldest): messages 5..=1   (5 msgs),  has_more: false, next_cursor: ""
    let make_page = |high: usize, low: usize| -> Vec<Value> {
        (low..=high)
            .rev()
            .map(|n| {
                json!({
                    "ts": format!("17000000{n:02}.000100"),
                    "user": "U0ALICE",
                    "text": format!("msg-{n:02}"),
                })
            })
            .collect()
    };

    h.mock.answer(
        "conversations.history",
        Answer::json(json!({
            "ok": true,
            "has_more": true,
            "messages": make_page(35, 21),
            "response_metadata": { "next_cursor": "cur-page-2" }
        })),
    );
    h.mock.answer(
        "conversations.history",
        Answer::json(json!({
            "ok": true,
            "has_more": true,
            "messages": make_page(20, 6),
            "response_metadata": { "next_cursor": "cur-page-3" }
        })),
    );
    h.mock.answer(
        "conversations.history",
        Answer::json(json!({
            "ok": true,
            "has_more": false,
            "messages": make_page(5, 1),
            "response_metadata": { "next_cursor": "" }
        })),
    );

    let mut pages_newest_to_oldest: Vec<Vec<Value>> = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let mut req = json!({
            "channelId": "C0OPEN",
            "limit": 15,
            "oldest": "1700000000.000000",
        });
        if let Some(c) = cursor.as_deref() {
            req["cursor"] = json!(c);
        }
        let page = h.ok("slack/channel_history", leased(req)).await;
        let msgs = page["messages"].as_array().unwrap().clone();
        pages_newest_to_oldest.push(msgs);
        let has_more = page["hasMore"].as_bool().unwrap();
        let next = page
            .get("nextCursor")
            .and_then(Value::as_str)
            .map(str::to_owned);
        if !has_more {
            assert!(
                page.get("nextCursor").is_none(),
                "empty next_cursor must be omitted as nextCursor"
            );
            break;
        }
        assert!(
            next.is_some(),
            "nextCursor must be returned when response_metadata.next_cursor is non-empty"
        );
        cursor = next;
    }

    assert_eq!(pages_newest_to_oldest.len(), 3);
    // Reconstruct oldest-first order by reversing page order (each page is already oldest-first).
    let all_texts: Vec<String> = pages_newest_to_oldest
        .into_iter()
        .rev()
        .flatten()
        .map(|m| m["text"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(all_texts.len(), 35);
    let expected: Vec<String> = (1..=35).map(|n| format!("msg-{n:02}")).collect();
    assert_eq!(all_texts, expected);

    let calls = h.mock.calls("conversations.history");
    assert_eq!(calls.len(), 3);
    assert!(calls[0].body.get("cursor").is_none());
    assert_eq!(calls[1].body["cursor"], "cur-page-2");
    assert_eq!(calls[2].body["cursor"], "cur-page-3");

    // Null cursor is treated as omitted; blank or non-string cursor fails validation.
    h.mock.answer(
        "conversations.history",
        Answer::json(json!({ "ok": true, "has_more": false, "messages": [] })),
    );
    let null_cursor = h
        .ok(
            "slack/channel_history",
            leased(json!({ "channelId": "C0OPEN", "cursor": null })),
        )
        .await;
    assert_eq!(null_cursor["hasMore"], false);
    assert!(null_cursor.get("nextCursor").is_none());

    let empty_cursor = h
        .req(
            "slack/channel_history",
            leased(json!({ "channelId": "C0OPEN", "cursor": "   " })),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(empty_cursor, SlackTransportError::Failed { ref code, .. } if code == "bad_request")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn scope_headers_and_missing_scope_survive_transport() {
    let mut h = Harness::new().await;
    h.start(json!({})).await;
    let initial = h
        .ok("slack/status", json!({"connectionId":"slack-main"}))
        .await;
    assert!(initial.get("grantedScopes").is_none());
    h.mock.answer(
        "conversations.join",
        Answer::json(json!({"ok":false,"error":"missing_scope","needed":"channels:join"}))
            .header("x-oauth-scopes", "chat:write, channels:read"),
    );
    let error = h
        .req("slack/join", leased(json!({"channelId":"C0OPEN"})))
        .await
        .unwrap_err();
    assert!(
        format!("{error:?}")
            .contains("conversations.join failed: missing_scope (needed: channels:join)")
    );
    h.mock.answer("conversations.join", Answer::json(json!({"ok":false,"error":"missing_scope","response_metadata":{"messages":["missing scope: channels:join"]}})));
    let error = h
        .req("slack/join", leased(json!({"channelId":"C0OPEN"})))
        .await
        .unwrap_err();
    assert!(format!("{error:?}").contains("(needed: channels:join)"));
    let status = h
        .ok("slack/status", json!({"connectionId":"slack-main"}))
        .await;
    assert_eq!(
        status["grantedScopes"],
        json!(["chat:write", "channels:read"])
    );
}

/// A given-up room lookup is not retried behind its caller's back.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_room_lookup_ends_with_its_caller() {
    use crate::slack_transport::SlackTransport;
    let mut h = Harness::new().await;
    h.start(json!({})).await;
    h.mock.answer(
        "conversations.info",
        Answer::status(429, json!({})).header("retry-after", "1"),
    );
    let calls = |h: &Harness| h.mock.calls("conversations.info").len();
    let params = leased(json!({"channelId": "C0A"}));
    let wait = std::time::Duration::from_secs(10);
    tokio::select! {
        answer = h.transport.request("slack/channel_info", params.clone(), wait) => {
            panic!("answered during the rate limit: {answer:?}")
        }
        () = async { while calls(&h) == 0 { tokio::task::yield_now().await } } => {}
    }
    h.mock.answer(
        "conversations.info",
        Answer::json(json!({"ok": true, "channel": {"id": "C0A", "name": "general"}})),
    );
    let info = h.ok("slack/channel_info", params).await;
    assert_eq!(info["name"], "general");
    assert_eq!(calls(&h), 2, "the given-up lookup asked again");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn channel_tools_validate_and_page() {
    let mut h = Harness::new().await;
    h.start(json!({})).await;
    h.mock.answer(
        "conversations.open",
        Answer::json(json!({"ok":true,"channel":{"id":"D0A"}})),
    );
    assert_eq!(
        h.ok("slack/open_dm", leased(json!({"userId":"U0A"}))).await["channelId"],
        "D0A"
    );
    h.mock.answer(
        "conversations.info",
        Answer::json(json!({"ok":true,"channel":{"id":"C0A","name":"general","is_member":true}})),
    );
    assert_eq!(
        h.ok("slack/channel_info", leased(json!({"channelId":"C0A"})))
            .await["isMember"],
        true
    );
    h.mock.answer(
        "conversations.members",
        Answer::json(
            json!({"ok":true,"members":["U0A"],"response_metadata":{"next_cursor":"next"}}),
        ),
    );
    let members = h
        .ok(
            "slack/member_ids",
            leased(json!({"channelId":"C0A","maxPages":1})),
        )
        .await;
    assert_eq!(members["memberIds"], json!(["U0A"]));
    assert_eq!(members["truncated"], true);
    // One malformed entry: the list is not proven complete.
    h.mock.answer(
        "conversations.members",
        Answer::json(json!({"ok":true,"members":["U0A", 7, "not an id"]})),
    );
    let members = h
        .ok("slack/member_ids", leased(json!({"channelId":"C0A"})))
        .await;
    assert_eq!(members["memberIds"], json!(["U0A"]));
    assert_eq!(members["truncated"], true);
    h.mock.answer("conversations.list", Answer::json(json!({"ok":true,"channels":[{"id":"C0A","name":"general","is_member":true,"topic":{"value":"Deploys"}}]})));
    let channels = h
        .ok("slack/channels_list", leased(json!({"query":"DEPLOY"})))
        .await;
    assert_eq!(channels["channels"][0]["kind"], "public");
    assert_eq!(channels["truncated"], false);
    // The bot's own channels come from another method, which does not repeat that it is in them.
    h.mock.answer(
        "users.conversations",
        Answer::json(json!({"ok":true,"channels":[{"id":"C0B","name":"ops"}]})),
    );
    let mine = h
        .ok(
            "slack/channels_list",
            leased(json!({"types":"public_channel","joinedOnly":true})),
        )
        .await;
    assert_eq!(mine["channels"][0]["id"], "C0B");
    assert_eq!(mine["channels"][0]["isMember"], true);
    // A direct message whose partner's name cannot be resolved stays in a filtered list, marked.
    h.mock.answer(
        "conversations.list",
        Answer::json(json!({"ok":true,"channels":[{"id":"D0B","is_im":true,"user":"U0GHOST"}]})),
    );
    h.mock
        .answer("users.list", Answer::json(json!({"ok":true,"members":[]})));
    h.mock.answer(
        "users.info",
        Answer::json(json!({"ok":false,"error":"user_not_found"})),
    );
    let channels = h
        .ok("slack/channels_list", leased(json!({"query":"alex"})))
        .await;
    assert_eq!(channels["channels"][0]["id"], "D0B");
    assert_eq!(channels["channels"][0]["userNameUnresolved"], true);
    assert_eq!(channels["partial"], true);
    assert!(
        h.req("slack/channels_list", leased(json!({"types":"bad"})))
            .await
            .is_err()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn member_lookup_bounds_individual_requests_without_dropping_ids() {
    let mut h = Harness::new().await;
    h.start(json!({})).await;
    let ids: Vec<String> = (0..30).map(|i| format!("U{i:03}")).collect();
    h.mock.answer(
        "conversations.members",
        Answer::json(json!({"ok":true,"members":ids})),
    );
    let result = h
        .ok("slack/members", leased(json!({"channelId":"C0A"})))
        .await;
    assert_eq!(result["members"].as_array().unwrap().len(), 30);
    assert_eq!(result["partial"], true);
    assert_eq!(h.mock.calls("users.info").len(), 25);
    assert_eq!(h.mock.calls("users.list").len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn query_filters_bots_and_reuses_member_cache() {
    let mut h = Harness::new().await;
    h.start(json!({})).await;
    h.mock.answer(
        "users.list",
        Answer::json(json!({"ok":true,"members":[
            {"id":"U0A","name":"alice"}, {"id":"U0BOT","name":"alicebot","is_bot":true},
            {"id":"U0OLD","name":"aliceold","deleted":true}
        ]})),
    );
    let result = h
        .ok("slack/user_lookup", leased(json!({"query":"alice"})))
        .await;
    assert_eq!(result["users"].as_array().unwrap().len(), 1);
    h.mock.answer(
        "conversations.members",
        Answer::json(json!({"ok":true,"members":["U0A"]})),
    );
    let result = h
        .ok("slack/members", leased(json!({"channelId":"C0A"})))
        .await;
    assert_eq!(result["members"][0]["name"], "alice");
    assert_eq!(h.mock.calls("users.list").len(), 1);
    assert_eq!(h.mock.calls("users.info").len(), 0);
}

#[tokio::test]
async fn search_refuses_a_token_for_a_different_workspace_before_sending_the_query() {
    let mut h = Harness::new().await;
    h.start(json!({})).await;
    h.mock.answer(
        "auth.test",
        Answer::json(json!({"ok":true,"team_id":"T0OTHER","user_id":"U0USER"})),
    );
    h.mock.answer(
        "search.messages",
        Answer::json(json!({"ok":true,"messages":{"matches":[]}})),
    );
    let result = h
        .req(
            "slack/search",
            leased(json!({
                "teamId":"T0123","query":"private","userToken":USER_TOKEN
            })),
        )
        .await;
    assert!(result.is_err());
    assert!(h.mock.calls("search.messages").is_empty());
}
