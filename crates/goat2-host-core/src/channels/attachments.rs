//! Layer 5 [`AttachmentStageSink`] streaming validated channel files into the thread blob store.
use std::path::PathBuf;

use async_trait::async_trait;
use goat2_contracts::{ChatAttachment, ThreadId};
use tokio::io::AsyncReadExt;

pub use goat2_host_channels::attachments::*;
pub use goat2_host_channels::slack_attachments_extract::{
    format_attachment_failure_notices, upload_request_for_staged,
};

use crate::assets::uploads::{CreateError as CE, UPLOAD_ROUTE_PREFIX as UPFX, UploadError as UE};
use crate::core::Host;

type AttErr = ChannelAttachmentError;

/// Layer 5 [`AttachmentStageSink`] for `<thread_dir>/blobs/`.
pub struct HostAttachmentStageSink {
    host: Host,
    thread_id: ThreadId,
    idempotency_scope: String,
}

impl HostAttachmentStageSink {
    pub fn new(host: Host, thread_id: ThreadId, scope: impl Into<String>) -> Self {
        Self {
            host,
            thread_id,
            idempotency_scope: scope.into(),
        }
    }
}

pub fn staging_dir_for_host(host: &Host) -> PathBuf {
    host.options().data_dir.join("channel-attachment-staging")
}

fn sink_err(msg: impl Into<String>) -> AttErr {
    AttErr::Sink(msg.into())
}

fn upload_err(err: UE) -> AttErr {
    sink_err(match err {
        UE::Busy => "upload pipeline busy",
        UE::Conflict => "attachment idempotency conflict",
        UE::NotFound => "upload target not found",
        UE::WrongSize => "staged file size changed while ingesting",
        UE::TooLarge => "attachment exceeds upload cap",
        UE::Storage => "failed to store attachment blob",
    })
}

#[async_trait]
impl AttachmentStageSink for HostAttachmentStageSink {
    async fn stage_file(&self, s: &StagedChannelFile) -> Result<ChatAttachment, AttErr> {
        use tokio::task::spawn_blocking as bg;
        let (up, req) = (
            self.host.inner.files.uploads().clone(),
            upload_request_for_staged(s)?,
        );
        for i in 0..4usize {
            let key = format!("{}:{}:{i}", self.idempotency_scope, s.external_id);
            let (u, tid, r) = (up.clone(), self.thread_id.clone(), req.clone());
            let f = bg(move || {
                let url = u.create(Some(&tid), &key, r)?;
                let st = u.stored_upload(&tid, &url.attachment_id);
                Ok::<_, CE>((url, st, u.now_ms()))
            });
            let (url, stored, now) = match f.await.map_err(|e| sink_err(e.to_string()))? {
                Ok(v) => v,
                Err(CE::ThreadNotFound) => return Err(sink_err("target thread not found")),
                Err(CE::Conflict) => continue,
                Err(CE::Storage) => {
                    return Err(sink_err("failed to allocate attachment upload claim"));
                }
            };
            match stored {
                Some((att, d)) if d == s.sha256_hex => return Ok(att),
                Some(_) => continue,
                None if url.expires_at <= now.saturating_add(30_000) => continue,
                None => {}
            }
            let rel = &url.relative_url;
            let tok = rel.strip_prefix(UPFX).and_then(|t| t.strip_prefix('/'));
            let tok = tok.ok_or_else(|| sink_err("invalid attachment upload route"))?;
            let tok = tok.to_owned();
            let f = tokio::fs::File::open(&s.temp_path);
            let f = f.await.map_err(|e| AttErr::Io(e.to_string()))?;
            let stream = futures_util::stream::unfold(f, |mut r| async move {
                let mut buf = vec![0u8; 256 * 1024];
                match r.read(&mut buf).await {
                    Ok(0) => None,
                    Ok(n) => {
                        buf.truncate(n);
                        Some((Ok::<_, std::io::Error>(axum::body::Bytes::from(buf)), r))
                    }
                    Err(e) => Some((Err(e), r)),
                }
            });
            let body = axum::body::Body::from_stream(stream);
            let put = up.clone().put(tok, Some(s.size_bytes), body);
            let put = put.await.map_err(upload_err)?;
            let (vu, vtid, vid) = (up.clone(), self.thread_id.clone(), put.id.clone());
            let d = bg(move || vu.stored_upload(&vtid, &vid)).await.ok();
            if d.flatten().map(|(_, x)| x).as_deref() != Some(s.sha256_hex.as_str()) {
                return Err(sink_err("stored attachment SHA-256 digest mismatch"));
            }
            return Ok(put);
        }
        Err(sink_err("exhausted attachment staging keys"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    use goat2_contracts::{ChatAttachmentType, ThreadKind};
    use sha2::{Digest, Sha256};

    use crate::core::commands::{NewThread, create_thread, engine_config};
    use crate::core::{Host, HostOptions};
    use crate::stall::StallRecorder;

    #[tokio::test]
    async fn host_attachment_stage_sink_stores_blob_and_replays_idempotently() {
        let dir = tempfile::tempdir().unwrap();
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let engine = Arc::new(crate::engine::fake::FakeEngine::new(Default::default()));
        let host = Host::open(
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            engine,
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();

        let main_bot = host.bot(&goat2_contracts::BotId::new("goat")).unwrap();
        let thread_id = ThreadId::new("thr_channel_att_test");
        create_thread(
            &host,
            Some(thread_id.clone()),
            NewThread {
                kind: ThreadKind::Bot,
                bot_work_kind: None,
                title: "Slack: test".into(),
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                engine: engine_config(
                    &main_bot.default_model_selection,
                    goat2_contracts::RuntimeMode::ApprovalRequired,
                    "/tmp".into(),
                ),
                project_id: None,
            },
        )
        .unwrap();

        let png_bytes: &[u8] = &[
            0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d,
        ];
        let tmp_path = dir.path().join("staged.png");
        std::fs::write(&tmp_path, png_bytes).unwrap();
        let digest = Sha256::digest(png_bytes);
        let sha256_hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();

        let staged = StagedChannelFile {
            channel_kind: "slack".into(),
            external_id: "F999".into(),
            filename: "diagram.png".into(),
            mime_type: "image/png".into(),
            size_bytes: png_bytes.len() as u64,
            sha256_hex,
            temp_path: tmp_path,
        };

        let sink = HostAttachmentStageSink::new(
            host.clone(),
            thread_id.clone(),
            "slack:slack-default:T1:C1:1700.1",
        );
        let first = sink
            .stage_file(&staged)
            .await
            .expect("first stage succeeds");
        assert_eq!(first.kind, ChatAttachmentType::Image);
        assert_eq!(first.name, "diagram.png");
        assert_eq!(first.mime_type, "image/png");
        assert_eq!(first.size_bytes, png_bytes.len() as u64);
        let blob = first.blob.as_ref().expect("blob ref set");
        assert!(blob.path.starts_with("blobs/"));

        // Verify exact bytes landed inside <thread_dir>/blobs/
        let thread_dir = dir.path().join("threads").join(thread_id.as_str());
        let stored_bytes = std::fs::read(thread_dir.join(&blob.path)).unwrap();
        assert_eq!(stored_bytes, png_bytes);

        // Idempotent replay with same scope + external_id + digest returns identical attachment.
        let second = sink.stage_file(&staged).await.expect("replay succeeds");
        assert_eq!(second, first);

        host.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn slack_inbound_enforces_auth_before_download_and_preserves_text_on_attachment_failure()
    {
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

        use crate::channels::slack_runtime::{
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
            HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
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
            tokio::time::sleep(Duration::from_millis(10)).await;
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
            tokio::time::sleep(Duration::from_millis(10)).await;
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
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(acked, "Slack inbound with attachments must ACK promptly");

        // Async task finishes and delivers text + failure notices (text never dropped).
        let mut delivered_text = None;
        for _ in 0..300 {
            let convs = rt.conversations().list(DEFAULT_CONNECTION_ID).unwrap();
            if let Some(conv) = convs.first() {
                let tid = ThreadId::new(conv.thread_id.clone());
                if let Ok(lines) = host.inner.store.read_after(&tid, 0)
                    && let Some(text) = lines.iter().find_map(|l| match &l.event {
                        LogEvent::InputAccepted(i) => Some(i.text.clone()),
                        _ => None,
                    })
                {
                    delivered_text = Some(text);
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let delivered_text = delivered_text.expect("inbound message delivered to thread");
        assert!(delivered_text.contains("please review this file"));
        assert!(delivered_text.contains("Attachment unavailable: evil.png"));
        assert!(delivered_text.contains("Attachment unavailable: dropper.exe"));

        host.shutdown().await;
    }
}
