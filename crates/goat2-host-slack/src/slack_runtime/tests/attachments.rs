use crate::core::{Host, HostOptions};
use crate::stall::StallRecorder;
use async_trait::async_trait;
use goat2_contracts::ThreadId;
use std::sync::Arc;
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn slack_inbound_enforces_auth_before_download_and_preserves_text_on_attachment_failure() {
    use std::sync::Mutex;
    use std::time::Duration;

    use goat2_contracts::{
        LogEvent, SlackAuthMode, SlackChannelOp, SlackChannelScope, SlackCredentialsInput,
    };
    use goat2_host_channels::slack_transport::{
        SlackBridgeEvent, SlackTransport, SlackTransportError,
    };
    use serde_json::{Value, json};
    use tokio::sync::mpsc;

    use crate::slack_runtime::{
        DEFAULT_CONNECTION_ID, TransportFactory, handle_command, install, runtime,
    };

    struct StubTransport {
        calls: Mutex<Vec<(String, Value)>>,
    }

    #[async_trait]
    impl SlackTransport for StubTransport {
        async fn request(
            &self,
            method: &str,
            params: Value,
            _timeout: Duration,
        ) -> Result<Value, SlackTransportError> {
            self.calls.lock().unwrap().push((method.to_owned(), params));
            Ok(match method {
                "slack/auth_test" => {
                    json!({ "teamId": "T0123", "botUserId": "U0BOT", "teamName": "Acme" })
                }
                "slack/start" => json!({ "state": "connected" }),
                "slack/post" => json!({ "outcome": "delivered", "ts": "1700000500.000100" }),
                _ => json!({}),
            })
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
    let engine = Arc::new(crate::engine::fake::FakeEngine::new(Default::default()));
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into())
            .with_slack_runtime(Arc::new(crate::SlackDispatch)),
        Arc::new(store),
        engine,
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();

    let transport = Arc::new(StubTransport {
        calls: Mutex::default(),
    });
    let events_tx: Arc<Mutex<Option<mpsc::UnboundedSender<SlackBridgeEvent>>>> = Arc::default();
    let factory: TransportFactory = {
        let transport = transport.clone();
        let events_tx = events_tx.clone();
        Arc::new(move |tx| {
            *events_tx.lock().unwrap() = Some(tx);
            Ok(transport.clone() as Arc<dyn SlackTransport>)
        })
    };
    install(&host, Some(factory)).expect("slack runtime opens");

    let app_token = concat!("xap", "p-1-A0TEST-1234567890-abcdefabcdef0123456789");
    let bot_token = concat!("xox", "b-1234567890-1234567890123-SecretBotTokenValue");
    handle_command(
        &host,
        SlackChannelOp::Configure {
            tool_opt_ins: None,
            connection_id: None,
            enabled: true,
            auth_mode: SlackAuthMode::Linked,
            unlinked_runtime_mode_ceiling: goat2_contracts::RuntimeMode::ApprovalRequired,
            channel_scope: SlackChannelScope::All,
            allowed_channel_ids: Vec::new(),
            bot_bindings: Vec::new(),
            credentials: Some(SlackCredentialsInput {
                user_token: None,
                clear_user_token: false,
                app_token: Some(app_token.into()),
                bot_token: Some(bot_token.into()),
                signing_secret: None,
                clear_credentials: false,
            }),
        },
    )
    .await
    .expect("configure slack");

    let rt = runtime(&host).unwrap();
    let lease_seq = rt
        .running_lease(DEFAULT_CONNECTION_ID)
        .expect("lease active");

    // 1. Auth-before-download: unlinked user with attachment is denied, no thread created.
    let unlinked_env = json!({
        "connectionId": DEFAULT_CONNECTION_ID,
        "leaseSeq": lease_seq,
        "envelopeId": "env-unlinked-1",
        "isDirectMessage": false,
        "surface": "mention",
        "text": "check this",
        "replyAddress": { "channelId": "C0123456789", "teamId": "T0123", "threadTs": "1700.1" },
        "dedup": {
            "eventId": "EvUNLINKED1",
            "messageTs": "1700.1",
            "channelId": "C0123456789",
            "userId": "UUNLINKED",
            "teamId": "T0123",
        },
        "attachments": [{
            "id": "F-UNLINKED",
            "filename": "secret.png",
            "mimeType": "image/png",
            "sizeBytes": 128,
            "downloadUrl": "https://files.slack.com/files-pri/T0123-F1/secret.png"
        }]
    });
    events_tx
        .lock()
        .unwrap()
        .clone()
        .unwrap()
        .send(SlackBridgeEvent::Inbound {
            connection_id: DEFAULT_CONNECTION_ID.into(),
            handoff_id: "h-unlinked".into(),
            envelope: unlinked_env,
        })
        .unwrap();

    for _ in 0..200 {
        let acked = transport.calls.lock().unwrap().iter().any(|(m, p)| {
            m == "slack/inbound_result" && p["handoffId"] == "h-unlinked" && p["ok"] == true
        });
        if acked {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await; // discipline-allow: test-fixed-sleep moved verbatim from goat2-host-core/src/channels/attachments.rs; bounded poll interval
    }
    assert!(
        rt.conversations()
            .list(DEFAULT_CONNECTION_ID)
            .unwrap()
            .is_empty(),
        "unlinked sender must not create a conversation thread or download attachments"
    );

    // 2. Link user ULINKED via DM link code, then send message with a disallowed attachment URL.
    let code = handle_command(
        &host,
        SlackChannelOp::IssueLinkCode {
            connection_id: DEFAULT_CONNECTION_ID.into(),
        },
    )
    .await
    .unwrap()
    .slack_channel
    .unwrap()
    .link_code
    .unwrap()
    .code;
    let link_env = json!({
        "connectionId": DEFAULT_CONNECTION_ID,
        "leaseSeq": lease_seq,
        "envelopeId": "env-link",
        "isDirectMessage": true,
        "surface": "dm",
        "text": format!("link {code}"),
        "replyAddress": { "channelId": "D0123", "teamId": "T0123" },
        "dedup": {
            "eventId": "EvLINK",
            "messageTs": "1700.2",
            "channelId": "D0123",
            "userId": "ULINKED",
            "teamId": "T0123",
        }
    });
    events_tx
        .lock()
        .unwrap()
        .clone()
        .unwrap()
        .send(SlackBridgeEvent::Inbound {
            connection_id: DEFAULT_CONNECTION_ID.into(),
            handoff_id: "h-link".into(),
            envelope: link_env,
        })
        .unwrap();
    for _ in 0..200 {
        if rt
            .manager()
            .is_linked_user(DEFAULT_CONNECTION_ID, "T0123", "ULINKED")
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await; // discipline-allow: test-fixed-sleep moved verbatim from goat2-host-core/src/channels/attachments.rs; bounded poll interval
    }
    assert!(
        rt.manager()
            .is_linked_user(DEFAULT_CONNECTION_ID, "T0123", "ULINKED")
    );

    let attached_env = json!({
        "connectionId": DEFAULT_CONNECTION_ID,
        "leaseSeq": lease_seq,
        "envelopeId": "env-att-1",
        "isDirectMessage": false,
        "surface": "mention",
        "text": "please review this file",
        "replyAddress": { "channelId": "C0123456789", "teamId": "T0123", "threadTs": "1700.3" },
        "dedup": {
            "eventId": "EvATT1",
            "messageTs": "1700.3",
            "channelId": "C0123456789",
            "userId": "ULINKED",
            "teamId": "T0123",
        },
        "attachments": [{
            "id": "F-BAD",
            "filename": "evil.png",
            "mimeType": "image/png",
            "sizeBytes": 128,
            "downloadUrl": "https://evil.example.com/evil.png"
        }],
        "rejectedAttachments": [{
            "id": "F-EXE",
            "filename": "dropper.exe",
            "reason": "blocked_type",
            "detail": "Blocked attachment type (.exe)"
        }]
    });
    events_tx
        .lock()
        .unwrap()
        .clone()
        .unwrap()
        .send(SlackBridgeEvent::Inbound {
            connection_id: DEFAULT_CONNECTION_ID.into(),
            handoff_id: "h-att".into(),
            envelope: attached_env,
        })
        .unwrap();

    // ACK happens immediately without waiting on slow CDN downloads.
    let mut acked = false;
    for _ in 0..200 {
        if transport.calls.lock().unwrap().iter().any(|(m, p)| {
            m == "slack/inbound_result" && p["handoffId"] == "h-att" && p["ok"] == true
        }) {
            acked = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await; // discipline-allow: test-fixed-sleep moved verbatim from goat2-host-core/src/channels/attachments.rs; bounded poll interval
    }
    assert!(acked, "Slack inbound with attachments must ACK promptly");

    // Async task finishes and delivers text + failure notices (text never dropped).
    let mut delivered_text = None;
    for _ in 0..300 {
        let convs = rt.conversations().list(DEFAULT_CONNECTION_ID).unwrap();
        if let Some(conv) = convs.first() {
            let tid = ThreadId::new(conv.thread_id.clone());
            if let Ok(lines) = host.store().read_after(&tid, 0)
                && let Some(text) = lines.iter().find_map(|l| match &l.event {
                    LogEvent::InputAccepted(i) => Some(i.text.clone()),
                    _ => None,
                })
            {
                delivered_text = Some(text);
                break;
            }
        }
        tokio::time::sleep(Duration::from_millis(10)).await; // discipline-allow: test-fixed-sleep moved verbatim from goat2-host-core/src/channels/attachments.rs; bounded poll interval
    }
    let delivered_text = delivered_text.expect("inbound message delivered to thread");
    assert!(delivered_text.contains("please review this file"));
    assert!(delivered_text.contains("Attachment unavailable: evil.png"));
    assert!(delivered_text.contains("Attachment unavailable: dropper.exe"));

    host.shutdown().await;
}
