//! MCP attachments on a real Host with the fake engine (C5-36 over MCP, P5-M):
//! attachment.prepare_upload / pending_list / discard and thread.send_attachments, through the
//! host's own upload record (assets/uploads.rs) and the person's send_input path.

use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    ClientFrame, EngineConfig, FollowUpMode, InputSource, ItemId, LogEvent, ModelSelection,
    ParentRef, ThreadCreated, ThreadId, ThreadKind,
};
use goat2_host::api::{
    AttachmentDiscardArgs, AttachmentPendingListArgs, AttachmentPrepareUploadArgs, Caller, McpHost,
    SurfaceResult, ThreadSendAttachmentsArgs, WsHost,
};
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;
use serde_json::{Value, json};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n-not-really-a-png";

struct T {
    host: Host,
    fake: FakeEngine,
    base: String,
    _server: tokio::task::JoinHandle<()>,
    _dir: tempfile::TempDir,
}

async fn setup() -> T {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let (store, _) = LaneAStore::open(&path).unwrap();
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let host = Host::open(
        HostOptions::new(path.clone(), 1, "token".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(fake.clone()),
        StallRecorder::open(&path).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let app = goat2_host::assets::upload_router(host.attachment_uploads());
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    T {
        host,
        fake,
        base: format!("http://{addr}"),
        _server: server,
        _dir: dir,
    }
}

impl T {
    /// A thread with a running turn and that run's MCP caller.
    async fn running(&self, key: &str) -> (ThreadId, Caller) {
        let id = self
            .host
            .command(ClientFrame::StartThread {
                machine: None,
                req_id: key.into(),
                client_request_id: key.into(),
                kind: ThreadKind::User,
                title: Some(key.into()),
                bot_id: None,
                parent: None,
                side_chat_of: None,
                model_selection: Some(ModelSelection {
                    instance_id: "codex".into(),
                    model: "test-model".into(),
                    options: None,
                }),
                runtime_mode: None,
                cwd: Some("/tmp".into()),
                text: Some("go".into()),
                mode: None,
                workspace_strategy: None,
                project_id: None,
                attachments: None,
            })
            .await
            .unwrap()
            .thread_id
            .unwrap();
        let caller = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let token = self.fake.calls().into_iter().find_map(|call| match call {
                    FakeCall::Start {
                        thread_id,
                        mcp_token,
                        ..
                    } if thread_id == id => Some(mcp_token),
                    _ => None,
                });
                if let Some(grant) = token.as_deref().and_then(|t| self.host.grant(t))
                    && let Ok(caller) = self.host.caller(&grant).await
                {
                    break caller;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        (id, caller)
    }

    async fn prepare(&self, caller: &Caller, key: &str, size: usize) -> SurfaceResult {
        let args = AttachmentPrepareUploadArgs {
            upload: serde_json::from_value(
                json!({"type":"image","name":"shot.png","mimeType":"image/png","sizeBytes":size}),
            )
            .unwrap(),
            client_request_id: key.into(),
        };
        if let Err(error) = self
            .host
            .authorize_attachment_prepare_upload(caller, &args)
            .await
        {
            return error.into();
        }
        self.host.attachment_prepare_upload(caller, args).await
    }

    async fn pending(&self, caller: &Caller) -> Vec<Value> {
        let listed = ok(self
            .host
            .attachment_pending_list(caller, AttachmentPendingListArgs {})
            .await);
        listed["uploads"].as_array().unwrap().clone()
    }

    async fn discard(&self, caller: &Caller, id: &str) -> SurfaceResult {
        self.host
            .attachment_discard(
                caller,
                AttachmentDiscardArgs {
                    attachment_id: id.into(),
                },
            )
            .await
    }

    async fn send(
        &self,
        caller: &Caller,
        target: Option<&ThreadId>,
        id: &str,
        key: &str,
    ) -> SurfaceResult {
        let args: ThreadSendAttachmentsArgs = serde_json::from_value(json!({
            "threadId": target,
            "message": "see attached",
            "attachments": [{"type":"image","id":id,"name":"shot.png","mimeType":"image/png","sizeBytes":PNG.len()}],
            "clientRequestId": key,
        }))
        .unwrap();
        if let Err(error) = self
            .host
            .authorize_thread_send_attachments(caller, &args)
            .await
        {
            return error.into();
        }
        self.host.thread_send_attachments(caller, args).await
    }

    async fn put(&self, url: &str, body: &[u8]) -> u16 {
        reqwest::Client::new()
            .put(format!("{}{url}", self.base))
            .body(body.to_vec())
            .send()
            .await
            .unwrap()
            .status()
            .as_u16()
    }

    fn inputs(&self, thread: &ThreadId) -> Vec<goat2_contracts::InputAccepted> {
        self.host
            .store()
            .read_after(thread, 0)
            .unwrap()
            .into_iter()
            .filter_map(|l| match l.event {
                LogEvent::InputAccepted(i) => Some(i),
                _ => None,
            })
            .collect()
    }
}

fn ok(result: SurfaceResult) -> Value {
    match result {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("expected success: {other:?}"),
    }
}

fn reason(result: SurfaceResult) -> String {
    match result {
        SurfaceResult::Error { error } => error.reason,
        other => panic!("expected an error: {other:?}"),
    }
}

/// prepare -> PUT -> pending_list shows it uploaded (no URL) -> send_attachments delivers an input
/// with the host's attachment to the engine; another thread can neither see nor discard it; a
/// retry of the prepare replays, other arguments conflict; a sent upload is never discarded.
#[tokio::test]
async fn an_upload_prepared_over_mcp_reaches_the_engine() {
    let t = setup().await;
    let (thread, caller) = t.running("a").await;
    let (_, stranger) = t.running("b").await;
    let up = ok(t.prepare(&caller, "k1", PNG.len()).await);
    let id = up["attachmentId"].as_str().unwrap().to_string();
    let url = up["relativeUrl"].as_str().unwrap().to_string();
    assert!(url.starts_with("/api/attachments/upload/"), "{up}");
    assert_eq!(ok(t.prepare(&caller, "k1", PNG.len()).await), up);
    assert_eq!(
        reason(t.prepare(&caller, "k1", PNG.len() + 1).await),
        "idempotency_mismatch"
    );
    let listed = t.pending(&caller).await;
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["uploaded"], false);
    assert_eq!(t.put(&url, PNG).await, 200);
    let listed = t.pending(&caller).await;
    assert_eq!(
        listed,
        vec![json!({
            "attachmentId": id,
            "type": "image",
            "name": "shot.png",
            "mimeType": "image/png",
            "sizeBytes": PNG.len(),
            "expiresAt": up["expiresAt"],
            "uploaded": true,
        })]
    );
    // Another thread's caller sees nothing and cannot discard it.
    assert!(t.pending(&stranger).await.is_empty());
    assert_eq!(
        reason(t.discard(&stranger, &id).await),
        "attachment_not_found"
    );
    let before = t.inputs(&thread).len();
    let sent = ok(t.send(&caller, None, &id, "s1").await);
    assert_eq!(sent["threadId"], json!(thread));
    let inputs = t.inputs(&thread);
    assert_eq!(inputs.len(), before + 1);
    let input = inputs.last().unwrap();
    assert_eq!(json!(input.input_id), sent["inputId"]);
    assert_eq!(input.from, InputSource::System);
    assert_eq!(input.text, "see attached");
    assert_eq!(input.attachments.len(), 1);
    assert_eq!(input.attachments[0].id, id);
    assert!(input.attachments[0].blob.is_some());
    let start = Instant::now();
    while !t
        .fake
        .input_attachments()
        .iter()
        .any(|(t_id, a)| t_id == &thread && a.iter().any(|a| a.id == id))
    {
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "the engine got no attachment"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    // Sent: off the pending list and never discarded.
    assert!(t.pending(&caller).await.is_empty());
    assert_eq!(reason(t.discard(&caller, &id).await), "already_sent");
    // The same send again is the command's own replay (the router's key store is in front of it
    // on the wire): no second input.
    assert_eq!(
        ok(t.send(&caller, Some(&thread), &id, "s1").await)["inputId"],
        sent["inputId"]
    );
    assert_eq!(t.inputs(&thread).len(), before + 1);
    t.host.shutdown().await;
}

/// discard -> pending_list empty; a repeat answers discarded; the prepare key replays the
/// discarded claim with expiresAt 0 and its URL takes no bytes.
#[tokio::test]
async fn a_discarded_upload_keeps_its_key() {
    let t = setup().await;
    let (_, caller) = t.running("a").await;
    let up = ok(t.prepare(&caller, "k2", PNG.len()).await);
    let id = up["attachmentId"].as_str().unwrap().to_string();
    assert_eq!(t.put(up["relativeUrl"].as_str().unwrap(), PNG).await, 200);
    assert_eq!(ok(t.discard(&caller, &id).await), json!({}));
    assert!(t.pending(&caller).await.is_empty());
    assert_eq!(reason(t.discard(&caller, &id).await), "discarded");
    let again = ok(t.prepare(&caller, "k2", PNG.len()).await);
    assert_eq!(again["attachmentId"], up["attachmentId"]);
    assert_eq!(again["expiresAt"], 0);
    assert_eq!(
        t.put(again["relativeUrl"].as_str().unwrap(), PNG).await,
        404
    );
    assert_eq!(
        reason(t.send(&caller, None, &id, "s2").await),
        "attachment_not_uploaded"
    );
    t.host.shutdown().await;
}

/// A child target is not_available with no effect; once the caller's run ended, every write
/// answers no_active_run and changes nothing.
#[tokio::test]
async fn other_targets_and_ended_runs_change_nothing() {
    let t = setup().await;
    let (thread, caller) = t.running("a").await;
    let engine: EngineConfig = serde_json::from_value(json!({"providerInstanceId":"codex","modelSelection":{"instanceId":"codex","model":"test"},"runtimeMode":"full-access","cwd":"/tmp"})).unwrap();
    let child = ThreadId::from("child");
    t.host
        .store()
        .create(
            &child,
            ThreadCreated {
                kind: ThreadKind::Worker,
                title: "child".into(),
                project_id: None,
                bot_id: None,
                parent: Some(ParentRef {
                    thread_id: thread.clone(),
                    by_item_id: ItemId::from("item"),
                }),
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine,
                follow_up_mode: FollowUpMode::Steer,
            },
        )
        .unwrap();
    let up = ok(t.prepare(&caller, "k3", PNG.len()).await);
    let id = up["attachmentId"].as_str().unwrap().to_string();
    assert_eq!(t.put(up["relativeUrl"].as_str().unwrap(), PNG).await, 200);
    let args: ThreadSendAttachmentsArgs = serde_json::from_value(json!({
        "threadId": child,
        "attachments": [{"type":"image","id":id,"name":"shot.png","mimeType":"image/png","sizeBytes":PNG.len()}],
        "clientRequestId": "c1",
    }))
    .unwrap();
    assert_eq!(
        t.host
            .authorize_thread_send_attachments(&caller, &args)
            .await
            .unwrap_err()
            .reason,
        "not_available"
    );
    assert_eq!(
        reason(t.host.thread_send_attachments(&caller, args).await),
        "not_available"
    );
    assert!(t.inputs(&child).is_empty());
    assert_eq!(t.pending(&caller).await.len(), 1, "still pending");
    let inputs = t.inputs(&thread).len();
    // A caller the fence still takes for live (its run id is the active one) but the actor does
    // not (another process generation): the actor's own admission check refuses the input. The
    // upload was already marked sent by the shared send path, so it leaves the pending list and
    // stays sendable (assets/uploads.rs: a send refused after the mark keeps the upload).
    let other = ok(t.prepare(&caller, "k5", PNG.len()).await);
    let other_id = other["attachmentId"].as_str().unwrap().to_string();
    assert_eq!(
        t.put(other["relativeUrl"].as_str().unwrap(), PNG).await,
        200
    );
    let stale = Caller {
        process_generation: caller.process_generation + 1,
        ..caller.clone()
    };
    assert_eq!(
        reason(t.send(&stale, None, &other_id, "g1").await),
        "no_active_run"
    );
    assert_eq!(t.inputs(&thread).len(), inputs, "the actor wrote nothing");
    assert_eq!(t.pending(&caller).await.len(), 1);
    // End the caller's run.
    assert!(t.fake.finish_turn(&thread, "done"));
    tokio::time::timeout(Duration::from_secs(10), async {
        while t
            .host
            .store()
            .read_after(&thread, 0)
            .unwrap()
            .iter()
            .all(|l| !matches!(l.event, LogEvent::RunFinished(_)))
        {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        reason(t.send(&caller, None, &id, "s3").await),
        "no_active_run"
    );
    assert_eq!(
        reason(t.prepare(&caller, "k4", PNG.len()).await),
        "no_active_run"
    );
    assert_eq!(reason(t.discard(&caller, &id).await), "no_active_run");
    assert_eq!(t.inputs(&thread).len(), inputs, "no input was written");
    let listed = t.pending(&caller).await;
    assert_eq!(listed.len(), 1, "{listed:?}");
    assert_eq!(listed[0]["attachmentId"], json!(id));
    t.host.shutdown().await;
}
