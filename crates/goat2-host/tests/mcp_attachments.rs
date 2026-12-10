//! MCP attachments on a real Host with the fake engine (C5-36 over MCP, P5-M):
//! attachment.prepare_upload / pending_list / discard and thread.send_attachments, through the
//! host's own upload record (assets/uploads.rs) and the person's send_input path.

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_mcp_dispatch::HostMcp as _;
use goat2_host_testkit as _;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use goat2_contracts::{
    BlobRef, CardCursor, ClientFrame, EngineConfig, Epoch, Fold, FollowUpMode, InputSource, ItemId,
    LogEvent, LogLine, ModelSelection, ParentRef, RunId, ThreadCard, ThreadChanged, ThreadCreated,
    ThreadCursor, ThreadId, ThreadKind,
};
use goat2_host::api::{
    AttachmentDiscardArgs, AttachmentPendingListArgs, AttachmentPrepareUploadArgs, Caller, McpHost,
    SurfaceResult, ThreadSendArgs, ThreadSendAttachmentsArgs, WsHost,
};
use goat2_host::assets::uploads::DiscardError;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeCall, FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::{
    Appended, CardsAfter, LaneAStore, StoreCardUpdate, StoreError, StoreResult, ThreadStore,
};
use serde_json::{Value, json};

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n-not-really-a-png";

/// Lane A's store with one injected failure: while `fail_decided` is set, the next decided
/// append (an input's write) fails with a store error, so the actor fences the thread and the
/// input's outcome is not a passing refusal.
struct FailingStore {
    inner: LaneAStore,
    fail_decided: Arc<AtomicBool>,
}

impl ThreadStore for FailingStore {
    fn append_recovery_decided(
        &self,
        id: &ThreadId,
        boundary: &ThreadCursor,
        build: &mut dyn FnMut(&ThreadCard) -> Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        self.inner.append_recovery_decided(id, boundary, build)
    }
    fn recovery_boundary(&self, id: &ThreadId) -> StoreResult<ThreadCursor> {
        self.inner.recovery_boundary(id)
    }
    fn recovery_scan(
        &self,
        id: &ThreadId,
        lower: &ThreadCursor,
    ) -> StoreResult<(ThreadCursor, Vec<Vec<u8>>)> {
        self.inner.recovery_scan(id, lower)
    }
    fn append_recovery_checked(
        &self,
        id: &ThreadId,
        boundary: &ThreadCursor,
        events: Vec<LogEvent>,
    ) -> StoreResult<Appended> {
        self.inner.append_recovery_checked(id, boundary, events)
    }
    fn index_epoch(&self) -> Epoch {
        self.inner.index_epoch()
    }
    fn create(&self, id: &ThreadId, created: ThreadCreated) -> StoreResult<Appended> {
        self.inner.create(id, created)
    }
    fn append(&self, id: &ThreadId, events: Vec<LogEvent>) -> StoreResult<Appended> {
        self.inner.append(id, events)
    }
    fn append_if(
        &self,
        id: &ThreadId,
        expected: &ThreadCursor,
        events: Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        self.inner.append_if(id, expected, events)
    }
    fn append_decided(
        &self,
        id: &ThreadId,
        build: &mut dyn FnMut(&ThreadCard) -> Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        if self.fail_decided.swap(false, Ordering::SeqCst) {
            return Err(StoreError::ThreadMissing(format!(
                "{id} (injected write failure)"
            )));
        }
        self.inner.append_decided(id, build)
    }
    fn card(&self, id: &ThreadId) -> Option<ThreadCard> {
        self.inner.card(id)
    }
    fn card_checked(&self, id: &ThreadId) -> StoreResult<Option<ThreadCard>> {
        self.inner.card_checked(id)
    }
    fn fold(&self, id: &ThreadId) -> Option<Fold> {
        self.inner.fold(id)
    }
    fn fold_checked(&self, id: &ThreadId) -> StoreResult<Option<Fold>> {
        self.inner.fold_checked(id)
    }
    fn cards(&self) -> Vec<ThreadCard> {
        self.inner.cards()
    }
    fn cards_after(&self, after: Option<&CardCursor>) -> CardsAfter {
        self.inner.cards_after(after)
    }
    fn subscribe_cards(
        &self,
        after: Option<&CardCursor>,
    ) -> (CardsAfter, std::sync::mpsc::Receiver<StoreCardUpdate>) {
        self.inner.subscribe_cards(after)
    }
    fn delete(&self, id: &ThreadId) -> StoreResult<()> {
        self.inner.delete(id)
    }
    fn delete_seq(&self, id: &ThreadId) -> (Option<u64>, StoreResult<()>) {
        self.inner.delete_seq(id)
    }
    fn thread_epoch(&self, id: &ThreadId) -> Option<Epoch> {
        self.inner.thread_epoch(id)
    }
    fn last_seq(&self, id: &ThreadId) -> Option<u64> {
        self.inner.last_seq(id)
    }
    fn read_after(&self, id: &ThreadId, after: u64) -> StoreResult<Vec<LogLine>> {
        self.inner.read_after(id, after)
    }
    fn read_page(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<(Vec<LogLine>, bool)> {
        self.inner.read_page(id, before, limit)
    }
    fn read_page_cursor(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<(Vec<LogLine>, bool, Option<u64>)> {
        self.inner.read_page_cursor(id, before, limit)
    }
    fn read_blob(&self, id: &ThreadId, blob: &BlobRef) -> StoreResult<Vec<u8>> {
        self.inner.read_blob(id, blob)
    }
    fn read_blob_bounded(
        &self,
        id: &ThreadId,
        blob: &BlobRef,
        max_bytes: usize,
    ) -> StoreResult<Vec<u8>> {
        self.inner.read_blob_bounded(id, blob, max_bytes)
    }
    fn put_blob(&self, id: &ThreadId, name_hint: &str, bytes: &[u8]) -> StoreResult<BlobRef> {
        self.inner.put_blob(id, name_hint, bytes)
    }
    fn with_thread_write_gate(
        &self,
        id: &ThreadId,
        write: &mut dyn FnMut(&std::path::Path),
    ) -> StoreResult<()> {
        self.inner.with_thread_write_gate(id, write)
    }
    fn write_refusal(&self) -> Option<String> {
        self.inner.write_refusal()
    }
    fn latest_checkpoint_seq(&self, id: &ThreadId) -> StoreResult<Option<u64>> {
        self.inner.latest_checkpoint_seq(id)
    }
    fn latest_run_started(&self, id: &ThreadId) -> StoreResult<Option<RunId>> {
        self.inner.latest_run_started(id)
    }
    fn flush(&self) -> StoreResult<()> {
        self.inner.flush()
    }
}

struct T {
    host: Host,
    fake: FakeEngine,
    base: String,
    fail_decided: Arc<AtomicBool>,
    _server: tokio::task::JoinHandle<()>,
    _dir: tempfile::TempDir,
}

async fn setup() -> T {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let (store, _) = LaneAStore::open(&path).unwrap();
    let fail_decided = Arc::new(AtomicBool::new(false));
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let host = Host::open(
        HostOptions::new(path.clone(), 1, "token".into(), "/tmp".into()),
        Arc::new(FailingStore {
            inner: store,
            fail_decided: fail_decided.clone(),
        }),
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
        fail_decided,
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
                additional_workspace_roots: None,
                context_records: None,
                interaction_mode: None,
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
                if let Some(grant) = token.as_deref().and_then(|t| self.host.mcp().grant(t))
                    && let Ok(caller) = self.host.mcp().caller(&grant).await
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
            .mcp()
            .authorize_attachment_prepare_upload(caller, &args)
            .await
        {
            return error.into();
        }
        self.host
            .mcp()
            .attachment_prepare_upload(caller, args)
            .await
    }

    fn child(&self, parent: &ThreadId, key: &str) -> ThreadId {
        let engine: EngineConfig = serde_json::from_value(json!({"providerInstanceId":"codex","modelSelection":{"instanceId":"codex","model":"test"},"runtimeMode":"full-access","cwd":"/tmp"})).unwrap();
        let child = ThreadId::from(key);
        self.host
            .store()
            .create(
                &child,
                ThreadCreated {
                    capability_ceiling: None,
                    kind: ThreadKind::Worker,
                    title: key.into(),
                    project_id: None,
                    bot_id: None,
                    parent: Some(ParentRef {
                        thread_id: parent.clone(),
                        by_item_id: ItemId::from("item"),
                        wake_policy: Default::default(),
                    }),
                    launched_by: None,
                    side_chat_of: None,
                    forked_from: None,
                    engine_ref: None,
                    workspace: None,
                    client_request_id: None,
                    request_hash: None,
                    engine,
                    follow_up_mode: FollowUpMode::Steer,
                    bot_work_kind: None,
                },
            )
            .unwrap();
        child
    }

    async fn pending(&self, caller: &Caller) -> Vec<Value> {
        let listed = ok(self
            .host
            .mcp()
            .attachment_pending_list(caller, AttachmentPendingListArgs {})
            .await);
        listed["uploads"].as_array().unwrap().clone()
    }

    async fn discard(&self, caller: &Caller, id: &str) -> SurfaceResult {
        self.host
            .mcp()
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
        self.send_many(caller, target, &[id], key).await
    }

    async fn send_many(
        &self,
        caller: &Caller,
        target: Option<&ThreadId>,
        ids: &[&str],
        key: &str,
    ) -> SurfaceResult {
        let args = send_args(target, ids, key);
        if let Err(error) = self
            .host
            .mcp()
            .authorize_thread_send_attachments(caller, &args)
            .await
        {
            return error.into();
        }
        self.host.mcp().thread_send_attachments(caller, args).await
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

    /// An uploaded upload of the caller's own thread: its attachmentId.
    async fn uploaded(&self, caller: &Caller, key: &str) -> String {
        let up = ok(self.prepare(caller, key, PNG.len()).await);
        assert_eq!(
            self.put(up["relativeUrl"].as_str().unwrap(), PNG).await,
            200
        );
        up["attachmentId"].as_str().unwrap().to_string()
    }

    /// The upload's state in the host's record, read directly (the MCP discard needs a live run):
    /// whether it is pending, and what a discard answers (it discards a pending one).
    fn pending_ids(&self, thread: &ThreadId) -> Vec<String> {
        self.host
            .attachment_uploads()
            .pending(thread, thread)
            .into_iter()
            .map(|p| p.attachment_id)
            .collect()
    }

    /// End the thread's running turn and wait for its run.finished line.
    async fn finish_run(&self, thread: &ThreadId) {
        assert!(self.fake.finish_turn(thread, "done"));
        tokio::time::timeout(Duration::from_secs(10), async {
            while self
                .host
                .store()
                .read_after(thread, 0)
                .unwrap()
                .iter()
                .all(|l| !matches!(l.event, LogEvent::RunFinished(_)))
            {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
    }
}

fn ok(result: SurfaceResult) -> Value {
    match result {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("expected success: {other:?}"),
    }
}

fn send_args(target: Option<&ThreadId>, ids: &[&str], key: &str) -> ThreadSendAttachmentsArgs {
    let attachments: Vec<Value> = ids
        .iter()
        .map(|id| json!({"type":"image","id":id,"name":"shot.png","mimeType":"image/png","sizeBytes":PNG.len()}))
        .collect();
    serde_json::from_value(json!({
        "threadId": target,
        "message": "see attached",
        "attachments": attachments,
        "clientRequestId": key,
    }))
    .unwrap()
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
    let (stranger_thread, stranger) = t.running("b").await;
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
    // Nor send it: neither into the owner's thread nor into its own. Nothing is written anywhere
    // and the upload stays the owner's, unsent.
    let (owner_inputs, stranger_inputs) =
        (t.inputs(&thread).len(), t.inputs(&stranger_thread).len());
    assert_eq!(
        reason(t.send(&stranger, Some(&thread), &id, "x1").await),
        "attachment_not_uploaded"
    );
    assert_eq!(
        reason(t.send(&stranger, None, &id, "x2").await),
        "attachment_not_uploaded"
    );
    assert_eq!(t.inputs(&thread).len(), owner_inputs);
    assert_eq!(t.inputs(&stranger_thread).len(), stranger_inputs);
    assert_eq!(
        t.pending(&caller).await.len(),
        1,
        "still the owner's, unsent"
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

/// A parent can copy its uploaded bytes to its own child. Missing and unfinished uploads are
/// refused, and the keyed retry replays the first input without delivering it twice.
#[tokio::test]
async fn a_parent_sends_an_upload_to_its_child_once() {
    let t = setup().await;
    let (thread, caller) = t.running("a").await;
    let child = t.child(&thread, "child");
    assert_eq!(
        reason(
            t.send(&caller, Some(&child), "att_missing", "missing")
                .await
        ),
        "attachment_not_uploaded"
    );
    let unfinished = ok(t.prepare(&caller, "unfinished", PNG.len()).await);
    let unfinished_id = unfinished["attachmentId"].as_str().unwrap().to_string();
    assert_eq!(
        reason(
            t.send(&caller, Some(&child), &unfinished_id, "unfinished-send")
                .await
        ),
        "attachment_not_uploaded"
    );
    let up = ok(t.prepare(&caller, "k3", PNG.len()).await);
    let id = up["attachmentId"].as_str().unwrap().to_string();
    assert_eq!(t.put(up["relativeUrl"].as_str().unwrap(), PNG).await, 200);
    let sent = ok(t.send(&caller, Some(&child), &id, "c1").await);
    let inputs = t.inputs(&child);
    assert_eq!(inputs.len(), 1);
    let input = &inputs[0];
    assert_eq!(json!(input.input_id), sent["inputId"]);
    assert_eq!(input.text, "see attached");
    assert_eq!(input.attachments.len(), 1);
    let copied = &input.attachments[0];
    assert_eq!(copied.name, "shot.png");
    assert_eq!(copied.mime_type, "image/png");
    assert_eq!(copied.size_bytes, PNG.len() as u64);
    let copied_bytes = t
        .host
        .store()
        .read_blob(&child, copied.blob.as_ref().unwrap())
        .unwrap();
    assert_eq!(copied_bytes, PNG);
    assert!(
        t.pending(&caller)
            .await
            .iter()
            .all(|upload| upload["attachmentId"] != json!(id))
    );
    assert_eq!(reason(t.discard(&caller, &id).await), "already_sent");
    let replayed = ok(t.send(&caller, Some(&child), &id, "c1").await);
    assert_eq!(replayed["inputId"], sent["inputId"]);
    assert_eq!(t.inputs(&child).len(), 1, "the retry delivered once");
    t.host.shutdown().await;
}

/// A target thread.send cannot reach gives its exact refusal and leaves the source upload pending.
#[tokio::test]
async fn a_cross_thread_send_uses_thread_send_authorization() {
    let t = setup().await;
    let (thread, caller) = t.running("a").await;
    let child = t.child(&thread, "archived-child");
    t.host
        .store()
        .append(
            &child,
            vec![LogEvent::ThreadChanged(Box::new(ThreadChanged {
                archived_at: Some(Some("2026-12-18T00:00:00.000Z".into())),
                ..Default::default()
            }))],
        )
        .unwrap();
    let id = t.uploaded(&caller, "archived-upload").await;
    let send_args: ThreadSendArgs = serde_json::from_value(json!({
        "threadId": child,
        "text": "see attached",
        "clientRequestId": "plain-send",
    }))
    .unwrap();
    let expected = t.host.mcp().thread_send(&caller, send_args).await;
    let actual = t.send(&caller, Some(&child), &id, "attachment-send").await;
    match (expected, actual) {
        (SurfaceResult::Error { error: expected }, SurfaceResult::Error { error: actual }) => {
            assert_eq!(actual.code, expected.code);
            assert_eq!(actual.reason, expected.reason);
            assert_eq!(actual.message, expected.message);
            assert_eq!(actual.retryable, expected.retryable);
        }
        (expected, actual) => panic!("expected matching refusals: {expected:?} / {actual:?}"),
    }
    assert!(t.inputs(&child).is_empty());
    assert_eq!(t.pending(&caller).await.len(), 1, "still pending");
    t.host.shutdown().await;
}

/// Once the caller's run ended, every write answers no_active_run and changes nothing.
#[tokio::test]
async fn ended_runs_change_nothing() {
    let t = setup().await;
    let (thread, caller) = t.running("a").await;
    let id = t.uploaded(&caller, "k3").await;
    let inputs = t.inputs(&thread).len();
    // A caller the fence still takes for live (its run id is the active one) but of another
    // process generation: the send's pre-check refuses it before anything is marked sent, so the
    // upload stays pending (and discardable) with the first one.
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
    assert_eq!(t.pending(&caller).await.len(), 2, "nothing was marked sent");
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
    let mut listed: Vec<Value> = t
        .pending(&caller)
        .await
        .into_iter()
        .map(|u| u["attachmentId"].clone())
        .collect();
    listed.sort_by_key(|v| v.to_string());
    let mut both = vec![json!(id), json!(other_id)];
    both.sort_by_key(|v| v.to_string());
    assert_eq!(listed, both);
    t.host.shutdown().await;
}

/// The actor refuses the input after the send marked its uploads (the caller's run ended in
/// between): a passing refusal, nothing written, so the upload this send marked is pending and
/// discardable again; one an earlier input already sent (named in the log) stays sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_send_refused_after_the_mark_leaves_its_uploads_pending() {
    let t = setup().await;
    let (thread, caller) = t.running("a").await;
    let earlier = t.uploaded(&caller, "k1").await;
    ok(t.send(&caller, None, &earlier, "s1").await);
    let fresh = t.uploaded(&caller, "k2").await;
    assert_eq!(t.pending_ids(&thread), vec![fresh.clone()]);
    let inputs = t.inputs(&thread).len();
    let (marked_tx, marked_rx) = std::sync::mpsc::channel();
    let (go_tx, go_rx) = std::sync::mpsc::channel::<()>();
    t.host
        .attachment_uploads()
        .after_next_mark_for_tests(move || {
            marked_tx.send(()).unwrap();
            go_rx.recv_timeout(Duration::from_secs(20)).unwrap();
        });
    let send = {
        let (host, caller) = (t.host.clone(), caller.clone());
        let args = send_args(None, &[&earlier, &fresh], "s2");
        tokio::spawn(async move { host.mcp().thread_send_attachments(&caller, args).await })
    };
    tokio::task::spawn_blocking(move || marked_rx.recv_timeout(Duration::from_secs(20)).unwrap())
        .await
        .unwrap();
    assert!(
        t.pending_ids(&thread).is_empty(),
        "marked sent while the send runs"
    );
    t.finish_run(&thread).await;
    go_tx.send(()).unwrap();
    assert_eq!(reason(send.await.unwrap()), "no_active_run");
    assert_eq!(t.inputs(&thread).len(), inputs, "the actor wrote nothing");
    assert_eq!(t.pending_ids(&thread), vec![fresh.clone()]);
    let uploads = t.host.attachment_uploads();
    assert_eq!(
        uploads.discard(&thread, &thread, &earlier),
        Err(DiscardError::Sent)
    );
    assert_eq!(uploads.discard(&thread, &thread, &fresh), Ok(()));
    t.host.shutdown().await;
}

/// The input's write fails after the mark (a store error: the thread is fenced, the outcome is
/// not a passing refusal), so the upload stays marked sent: never listed, discarded or swept.
#[tokio::test]
async fn a_send_whose_write_fails_keeps_its_uploads_sent() {
    let t = setup().await;
    let (thread, caller) = t.running("a").await;
    let id = t.uploaded(&caller, "k1").await;
    let fail = t.fail_decided.clone();
    t.host
        .attachment_uploads()
        .after_next_mark_for_tests(move || fail.store(true, Ordering::SeqCst));
    let refused = reason(t.send(&caller, None, &id, "s1").await);
    assert!(
        !t.fail_decided.load(Ordering::SeqCst),
        "the input's write failed ({refused})"
    );
    assert_ne!(refused, "no_active_run");
    assert!(t.pending_ids(&thread).is_empty());
    assert_eq!(
        t.host.attachment_uploads().discard(&thread, &thread, &id),
        Err(DiscardError::Sent)
    );
    t.host.shutdown().await;
}
