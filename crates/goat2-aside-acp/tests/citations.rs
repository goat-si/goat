//! End-to-end tests for streaming Aside citation XML tag stripping and safe URL resolution
//! across Remote Control WebSocket drafts, committed fallback messages, and CLI stdout.

#[allow(dead_code)]
#[path = "support/remote.rs"]
mod remote;
mod support;

use std::path::Path;

use remote::{Remote, config, open_session, prompt};
use serde_json::{Value, json};
use support::TestClient;

fn client_of(remote: &Remote, dir: &Path) -> TestClient {
    let url = Some(remote.url.clone());
    TestClient::start(config(dir, "nonexistent-aside-cli".into(), url))
}

async fn collect_agent_text(client: &mut TestClient, request: u64) -> String {
    let mut text = String::new();
    loop {
        let msg = client.read_msg().await;
        if msg["id"] == json!(request) {
            return text;
        }
        let update = &msg["params"]["update"];
        if update["sessionUpdate"] == "agent_message_chunk"
            && let Some(chunk) = update.pointer("/content/text").and_then(Value::as_str)
        {
            text.push_str(chunk);
        }
    }
}

#[tokio::test]
async fn remote_stream_unwraps_korean_citation_tags_across_arbitrary_chunk_splits() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut remote = Remote::start().await;
    let mut client = client_of(&remote, dir.path());
    let session = open_session(&mut client).await;
    let req = prompt(&mut client, &session, "case").await;
    let submit = remote.submitted().await;
    remote.ack(&submit);

    let chunks = [
        "이름은 카본인데 <cit",
        "ation refs=\"VKVvM9weAuqsagapmm6N9\">소재는 아라미드이고, AR 필름 2장이 같이 들어 있어</cit",
        "ation>.\n필름 가운데에 선이 보여도 바로 떼지 마. <citation",
        " refs=\"z59M_JCArcmBhJuGgJBsV\">시간이",
        " 지나면 보통 옅어진다</citation>고 삼성이 안내하고 있어.",
    ];
    for chunk in chunks {
        remote.draft(chunk);
    }
    remote.turn_end("completed");

    let text = collect_agent_text(&mut client, req).await;
    assert_eq!(
        text,
        "이름은 카본인데 소재는 아라미드이고, AR 필름 2장이 같이 들어 있어.\n\
         필름 가운데에 선이 보여도 바로 떼지 마. 시간이 지나면 보통 옅어진다고 삼성이 안내하고 있어."
    );
    client.shutdown().await;
    remote.server.abort();
}

#[tokio::test]
async fn remote_committed_fallback_and_tool_result_url_resolution() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut remote = Remote::start().await;
    let mut client = client_of(&remote, dir.path());
    let session = open_session(&mut client).await;
    let req = prompt(&mut client, &session, "samsung").await;
    let submit = remote.submitted().await;
    remote.ack(&submit);

    // Emit a toolResult carrying a verified https URL for one ref ID and an unsafe URL for another.
    remote.frame(json!({
        "t": "event",
        "event": {
            "kind": "message",
            "message": {
                "role": "toolResult",
                "toolCallId": "tc_search_1",
                "content": [{
                    "text": "{\"results\":[{\"id\":\"z59M_JCArcmBhJuGgJBsV\",\"url\":\"https://www.samsung.com/kr/support/(faq)\"},{\"id\":\"bad_ref\",\"url\":\"javascript:alert(1)\"}]}"
                }],
                "isError": false
            }
        }
    }));

    // Committed assistant message without prior drafts (fallback path).
    remote.frame(json!({
        "t": "event",
        "event": {
            "kind": "message",
            "message": {
                "role": "assistant",
                "content": [{
                    "type": "text",
                    "text": "안내: <citation refs=\"z59M_JCArcmBhJuGgJBsV\">시간이 지나면 보통 옅어진다</citation>고 해. <citation refs=\"bad_ref\">안전</citation>."
                }]
            }
        }
    }));
    remote.turn_end("completed");

    let text = collect_agent_text(&mut client, req).await;
    assert_eq!(
        text,
        "안내: [시간이 지나면 보통 옅어진다](https://www.samsung.com/kr/support/%28faq%29)고 해. 안전."
    );
    client.shutdown().await;
    remote.server.abort();
}

#[tokio::test]
async fn remote_stream_flushes_unclosed_citation_and_preserves_code_blocks() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut remote = Remote::start().await;
    let mut client = client_of(&remote, dir.path());
    let session = open_session(&mut client).await;
    let req = prompt(&mut client, &session, "code").await;
    let submit = remote.submitted().await;
    remote.ack(&submit);

    remote.draft("```xml\n<citation refs=\"a\">keep</citation>\n```\n");
    remote.draft("inline `<citation refs=\"b\">keep2</citation>` and <citation refs=\"c\">unwrap</citation> ");
    remote.draft("tail <citation refs=\"unclosed");
    remote.turn_end("completed");

    let text = collect_agent_text(&mut client, req).await;
    assert_eq!(
        text,
        "```xml\n<citation refs=\"a\">keep</citation>\n```\n\
         inline `<citation refs=\"b\">keep2</citation>` and unwrap tail <citation refs=\"unclosed"
    );
    client.shutdown().await;
    remote.server.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn cli_stdout_streaming_strips_citation_tags_and_keeps_code() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().expect("tempdir");
    let fake_cli = dir.path().join("fake-aside");
    std::fs::write(
        &fake_cli,
        r#"#!/bin/sh
case "$1" in
  exec)
    echo "created new session: ses_cli_cite" >&2
    printf '이름은 카본인데 <cit'
    printf 'ation refs="VKVvM9weAuqsagapmm6N9">소재는 아라미드이고</cit'
    printf 'ation>. `<citation refs="x">code</citation>`'
    exit 0
    ;;
esac
exit 0
"#,
    )
    .expect("write fake cli");
    let mut perms = std::fs::metadata(&fake_cli).expect("meta").permissions();
    perms.set_mode(0o755);
    std::fs::set_permissions(&fake_cli, perms).expect("chmod");

    let mut client = TestClient::start(config(dir.path(), fake_cli, None));
    let session = open_session(&mut client).await;
    let req = prompt(&mut client, &session, "go").await;
    let text = collect_agent_text(&mut client, req).await;
    assert_eq!(
        text,
        "이름은 카본인데 소재는 아라미드이고. `<citation refs=\"x\">code</citation>`"
    );
    client.shutdown().await;
}

#[tokio::test]
async fn steered_turn_ending_without_second_turn_end_flushes_buffered_citation_and_backtick() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut remote = Remote::start().await;
    remote.now("running");
    let mut client = client_of(&remote, dir.path());
    let session = open_session(&mut client).await;
    let first = prompt(&mut client, &session, "go").await;
    let submit = remote.submitted().await;
    remote.ack(&submit);

    // Send a steer during the turn.
    let second = prompt(&mut client, &session, "steer").await;
    let steer = remote.submitted().await;
    remote.ack(&steer);
    remote.turn_end("completed");

    // Stream answer text ending with an inline code backtick (held in pending_run) and an unclosed
    // citation prefix, then go idle WITHOUT sending a second turnEnd.
    remote.draft("Run `ls` and <citation refs=\"a\">ok</citation> <cit");
    remote.now("idle");

    let mut text = String::new();
    let mut remaining = 2usize;
    while remaining > 0 {
        let msg = client.read_msg().await;
        if msg["id"] == json!(first) || msg["id"] == json!(second) {
            remaining -= 1;
            continue;
        }
        let update = &msg["params"]["update"];
        if update["sessionUpdate"] == "agent_message_chunk"
            && let Some(chunk) = update.pointer("/content/text").and_then(Value::as_str)
        {
            text.push_str(chunk);
        }
    }
    assert_eq!(text, "Run `ls` and ok <cit");
    client.shutdown().await;
    remote.server.abort();
}

#[tokio::test]
async fn remote_stream_normalizes_pua_quote_and_zero_width_tags_while_keeping_code() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut remote = Remote::start().await;
    let mut client = client_of(&remote, dir.path());
    let session = open_session(&mut client).await;
    let req = prompt(&mut client, &session, "pua-quote-zw").await;
    let submit = remote.submitted().await;
    remote.ack(&submit);

    let chunks = [
        "Result<\u{200B}qu",
        "\u{200D}ote>quoted</\u{FEFF}quote>\u{E200}ci",
        "te\u{E202}turn0search0\u{E201}. ",
        "`<\u{200B}quote>in_code</quote>\u{E200}cite\u{E202}keep\u{E201}`",
    ];
    for chunk in chunks {
        remote.draft(chunk);
    }
    remote.turn_end("completed");

    let text = collect_agent_text(&mut client, req).await;
    assert_eq!(
        text,
        "Resultquoted. `<\u{200B}quote>in_code</quote>\u{E200}cite\u{E202}keep\u{E201}`"
    );
    client.shutdown().await;
    remote.server.abort();
}
