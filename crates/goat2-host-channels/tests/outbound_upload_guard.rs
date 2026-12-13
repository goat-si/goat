//! Channel-layer outbound upload secret/key exfiltration guard integration tests (PRD Part 9).
//!
//! Verifies that Slack native upload, Discord REST file + interaction followup uploads, and
//! Telegram BYOB media uploads fail closed with `ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED` before
//! attempting any outbound HTTP call.

use std::sync::Arc;

use goat2_contracts::ChannelConnectionMode;
use goat2_host_channels::discord::{
    DiscordApiClient, DiscordOutboundFile, DiscordRestClient, SecretToken as DiscordSecretToken,
    SendOutcome,
};
use goat2_host_channels::slack_native::token::SecretToken as SlackSecretToken;
use goat2_host_channels::slack_native::tools::dispatch as slack_dispatch;
use goat2_host_channels::slack_native::web_api::{ApiCtx, SlackHttp};
use goat2_host_channels::telegram::{SendMediaRequest, SendMessageOutcome, TelegramBotApiClient};
use goat2_host_secrets::ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED;
use serde_json::{Map, Value, json};

fn sample_pem() -> String {
    format!(
        "-----BEGIN {}-----\nMIIEowIBAAKCAQEAtestkeymaterial\n-----END {}-----\n",
        "RSA PRIVATE KEY", "RSA PRIVATE KEY"
    )
}

#[tokio::test]
async fn discord_file_and_followup_uploads_block_secrets_before_http() {
    // Port 1 is unreachable: if the guard fails to block, reqwest returns a network/ambiguous
    // error instead of a permanent 400 carrying ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED.
    let client = DiscordRestClient::with_base_url("http://127.0.0.1:1").unwrap();
    let token = DiscordSecretToken::new("discord-test-bot-token".to_owned());
    let pem = sample_pem();

    let file = DiscordOutboundFile {
        filename: "report.txt".to_owned(),
        content_type: "text/plain".to_owned(),
        bytes: pem.as_bytes().to_vec(),
    };

    let outcome = client
        .send_message_with_file(&token, "1234567890", Some("attached"), None, &file)
        .await;
    match outcome {
        SendOutcome::Permanent {
            status, message, ..
        } => {
            assert_eq!(status, 400);
            assert!(
                message.contains(ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED),
                "unexpected message: {message}"
            );
            assert!(
                !message.contains("MIIEowIBAAKCAQEAtestkeymaterial"),
                "error must never echo secret bytes"
            );
        }
        other => panic!("expected Permanent 400 secret block, got {other:?}"),
    }

    let sensitive_name_file = DiscordOutboundFile {
        filename: "id_ed25519".to_owned(),
        content_type: "application/octet-stream".to_owned(),
        bytes: b"non-empty bytes".to_vec(),
    };
    let followup = client
        .send_interaction_followup_with_file(
            "987654321",
            "interaction-tok",
            Some("followup"),
            &sensitive_name_file,
        )
        .await;
    match followup {
        SendOutcome::Permanent {
            status, message, ..
        } => {
            assert_eq!(status, 400);
            assert!(
                message.contains(ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED),
                "unexpected followup message: {message}"
            );
        }
        other => panic!("expected Permanent 400 secret block on followup, got {other:?}"),
    }
}

#[tokio::test]
async fn telegram_media_upload_blocks_secrets_before_http() {
    let client = TelegramBotApiClient::new("http://127.0.0.1:1");
    let pem = sample_pem();
    let req = SendMediaRequest {
        chat_id: 42,
        message_thread_id: None,
        reply_to_message_id: None,
        caption: Some("daily report"),
        parse_mode: None,
        filename: "report.txt",
        content_type: "text/plain",
        bytes: pem.as_bytes(),
    };
    let outcome = client
        .send_document(ChannelConnectionMode::Byob, "12345:fake-bot-token", &req)
        .await;
    match outcome {
        SendMessageOutcome::PermanentError {
            status_code,
            message,
        } => {
            assert_eq!(status_code, 400);
            assert!(
                message.contains(ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED),
                "unexpected telegram error: {message}"
            );
            assert!(!message.contains("MIIEowIBAAKCAQEAtestkeymaterial"));
        }
        other => panic!("expected PermanentError 400 secret block, got {other:?}"),
    }
}

#[tokio::test]
async fn slack_native_upload_blocks_secret_file_before_api_call() {
    let dir = tempfile::tempdir().unwrap();
    let file_path = dir.path().join("export.log");
    // Prepend non-UTF8 bytes before the PEM header to prove binary-prefix bypasses are blocked.
    let mut payload = vec![0xFF, 0xFE, 0x00, b'\n'];
    payload.extend_from_slice(sample_pem().as_bytes());
    std::fs::write(&file_path, payload).unwrap();

    let http = Arc::new(SlackHttp::new("http://127.0.0.1:1").unwrap());
    let ctx = ApiCtx::new(
        http,
        Arc::new(SlackSecretToken::new("xoxb-test-token".to_owned())),
    );

    let mut params = Map::new();
    params.insert("channelId".to_owned(), json!("C0123456789"));
    params.insert(
        "path".to_owned(),
        Value::String(file_path.to_string_lossy().into_owned()),
    );
    params.insert("title".to_owned(), json!("export.log"));

    let err = slack_dispatch(&ctx, "slack/upload", params)
        .await
        .expect_err("slack_native upload must block secret payload before HTTP");
    let msg = err.to_string();
    assert!(
        msg.contains(ERR_OUTBOUND_UPLOAD_SECRET_BLOCKED),
        "unexpected slack_native error: {msg}"
    );
    assert!(!msg.contains("MIIEowIBAAKCAQEAtestkeymaterial"));
}
