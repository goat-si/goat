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
    AttachmentDeliverArgs, AttachmentDiscardArgs, AttachmentPendingListArgs,
    AttachmentPrepareUploadArgs, Caller, McpHost, SurfaceResult, ThreadSendArgs,
    ThreadSendAttachmentsArgs, WsHost,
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
    setup_with_home(None).await
}

async fn setup_with_home(home: Option<&std::path::Path>) -> T {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let (store, _) = LaneAStore::open(&path).unwrap();
    let fail_decided = Arc::new(AtomicBool::new(false));
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let mut options = HostOptions::new(path.clone(), 1, "token".into(), "/tmp".into());
    if let Some(home) = home {
        options.skills_home_dir = Some(home.to_owned());
    }
    let host = Host::open(
        options,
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
        self.start(key, None).await
    }

    async fn running_in(
        &self,
        key: &str,
        mode: goat2_contracts::RuntimeMode,
    ) -> (ThreadId, Caller) {
        self.start(key, Some(mode)).await
    }

    async fn start(
        &self,
        key: &str,
        runtime_mode: Option<goat2_contracts::RuntimeMode>,
    ) -> (ThreadId, Caller) {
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
                runtime_mode,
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
                    google_workspace_connectors: None,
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

fn synthetic_mp4_15s_1280x720() -> Vec<u8> {
    let bx = |fourcc: &[u8; 4], payload: &[u8]| -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + payload.len());
        out.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
        out.extend_from_slice(fourcc);
        out.extend_from_slice(payload);
        out
    };
    let mut ftyp_p = Vec::new();
    ftyp_p.extend_from_slice(b"isom");
    ftyp_p.extend_from_slice(&0u32.to_be_bytes());
    ftyp_p.extend_from_slice(b"isom");
    let ftyp = bx(b"ftyp", &ftyp_p);

    let mut mvhd_p = vec![0u8; 20];
    mvhd_p[12..16].copy_from_slice(&1000u32.to_be_bytes());
    mvhd_p[16..20].copy_from_slice(&15_000u32.to_be_bytes());
    let mvhd = bx(b"mvhd", &mvhd_p);

    let mut tkhd_p = vec![0u8; 84];
    tkhd_p[40..44].copy_from_slice(&0x0001_0000i32.to_be_bytes());
    tkhd_p[56..60].copy_from_slice(&0x0001_0000i32.to_be_bytes());
    tkhd_p[76..80].copy_from_slice(&(1280u32 << 16).to_be_bytes());
    tkhd_p[80..84].copy_from_slice(&(720u32 << 16).to_be_bytes());
    let tkhd = bx(b"tkhd", &tkhd_p);

    let mut hdlr_p = vec![0u8; 24];
    hdlr_p[8..12].copy_from_slice(b"vide");
    let mdia = bx(b"mdia", &bx(b"hdlr", &hdlr_p));
    let trak = bx(b"trak", &[tkhd, mdia].concat());
    let moov = bx(b"moov", &[mvhd, trak].concat());
    [ftyp, moov].concat()
}

fn synthetic_webm_1s_32x24() -> Vec<u8> {
    let el = |id: &[u8], payload: &[u8]| -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(id);
        out.push((payload.len() as u8) | 0x80);
        out.extend_from_slice(payload);
        out
    };
    let ebml = el(&[0x1A, 0x45, 0xDF, 0xA3], &el(&[0x42, 0x82], b"webm"));
    let info = el(
        &[0x15, 0x49, 0xA9, 0x66],
        &el(&[0x44, 0x89], &1000.0f32.to_be_bytes()),
    );
    let video = el(
        &[0xE0],
        &[
            el(&[0xB0], &32u16.to_be_bytes()),
            el(&[0xBA], &24u16.to_be_bytes()),
        ]
        .concat(),
    );
    let track_entry = el(&[0xAE], &[el(&[0x83], &[1]), video].concat());
    let tracks = el(&[0x16, 0x54, 0xAE, 0x6B], &track_entry);
    let seg = el(&[0x18, 0x53, 0x80, 0x67], &[info, tracks].concat());
    [ebml, seg].concat()
}

/// Video attachments expose sniffed durationMs, width and height on attachment.pending_list and
/// thread.read (both uploaded MP4s and legacy/pre-existing WebM thread blobs), while corrupt video
/// payloads degrade gracefully without failing uploads or reads.
#[tokio::test]
async fn video_upload_exposes_duration_and_resolution_on_pending_list_and_thread_read() {
    let t = setup().await;
    let (thread, caller) = t.running("vid").await;

    // 1. Valid synthetic MP4 (15s, 1280x720) through prepare_upload -> PUT -> pending_list -> send -> thread.read
    let mp4 = synthetic_mp4_15s_1280x720();
    let prep = ok(t
        .host
        .mcp()
        .attachment_prepare_upload(
            &caller,
            AttachmentPrepareUploadArgs {
                upload: serde_json::from_value(json!({
                    "type": "file",
                    "name": "regression.mp4",
                    "mimeType": "video/mp4",
                    "sizeBytes": mp4.len(),
                }))
                .unwrap(),
                client_request_id: "vid-mp4-1".into(),
            },
        )
        .await);
    let mp4_id = prep["attachmentId"].as_str().unwrap().to_string();
    let mp4_url = prep["relativeUrl"].as_str().unwrap().to_string();
    let put_resp = reqwest::Client::new()
        .put(format!("{}{mp4_url}", t.base))
        .body(mp4.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(put_resp.status().as_u16(), 200);
    let put_attachment: Value = put_resp.json().await.unwrap();
    assert_eq!(put_attachment["durationMs"], json!(15_000));
    assert_eq!(put_attachment["width"], json!(1280));
    assert_eq!(put_attachment["height"], json!(720));

    let pending = t.pending(&caller).await;
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0]["attachmentId"], json!(mp4_id));
    assert_eq!(pending[0]["durationMs"], json!(15_000));
    assert_eq!(pending[0]["width"], json!(1280));
    assert_eq!(pending[0]["height"], json!(720));

    // Forwarding the exact PUT response JSON (including durationMs/width/height) directly into
    // thread.send_attachments must succeed and remain authoritative to the host's record.
    let send_mp4_args: ThreadSendAttachmentsArgs = serde_json::from_value(json!({
        "message": "check recording",
        "attachments": [put_attachment],
        "clientRequestId": "vid-send-1",
    }))
    .unwrap();
    ok(t.host
        .mcp()
        .thread_send_attachments(&caller, send_mp4_args)
        .await);

    // 2. Corrupt video upload succeeds cleanly with metadata omitted (no crash / no tool error).
    let corrupt = b"not-a-valid-mp4-header-payload";
    let bad_prep = ok(t
        .host
        .mcp()
        .attachment_prepare_upload(
            &caller,
            AttachmentPrepareUploadArgs {
                upload: serde_json::from_value(json!({
                    "type": "file",
                    "name": "corrupt.mp4",
                    "mimeType": "video/mp4",
                    "sizeBytes": corrupt.len(),
                }))
                .unwrap(),
                client_request_id: "vid-corrupt-1".into(),
            },
        )
        .await);
    let bad_id = bad_prep["attachmentId"].as_str().unwrap().to_string();
    assert_eq!(
        t.put(bad_prep["relativeUrl"].as_str().unwrap(), corrupt)
            .await,
        200
    );
    let bad_pending = t.pending(&caller).await;
    let bad_entry = bad_pending
        .iter()
        .find(|u| u["attachmentId"] == json!(bad_id))
        .unwrap();
    assert!(bad_entry.get("durationMs").is_none());
    assert!(bad_entry.get("width").is_none());
    assert!(bad_entry.get("height").is_none());

    // 3. Legacy WebM attachment written to the thread log without sniffed metadata is lazily
    // enriched by thread.read from its on-disk thread blob.
    let webm = synthetic_webm_1s_32x24();
    let blob_ref = t
        .host
        .store()
        .put_blob(&thread, "legacy-clip.webm", &webm)
        .unwrap();
    let legacy_input: goat2_contracts::InputAccepted = serde_json::from_value(json!({
        "inputId": "inp_legacy_webm",
        "from": InputSource::User,
        "mode": "steer",
        "text": "legacy webm",
        "clientRequestId": "legacy-webm-req-1",
        "attachments": [{
            "type": "file",
            "id": "att_legacy_webm",
            "name": "legacy-clip.webm",
            "mimeType": "video/webm",
            "sizeBytes": webm.len(),
            "blob": blob_ref,
        }],
    }))
    .unwrap();
    t.host
        .store()
        .append(&thread, vec![LogEvent::InputAccepted(legacy_input)])
        .unwrap();

    let read = ok(t
        .host
        .mcp()
        .thread_read(
            &caller,
            goat2_host::api::ThreadReadArgs {
                thread_id: thread.clone(),
                host: None,
                before: None,
                limit: Some(50),
                view: None,
                tail: None,
                after_position: None,
                run_limit: None,
                max_chars_per_item: None,
            },
        )
        .await);
    let lines = read["lines"].as_array().unwrap();
    let find_att = |id: &str| -> Value {
        lines
            .iter()
            .filter_map(|l| l.get("attachments").and_then(Value::as_array))
            .flatten()
            .find(|a| a["id"] == json!(id))
            .cloned()
            .unwrap_or_else(|| panic!("attachment {id} missing from thread.read lines: {lines:?}"))
    };

    let read_mp4 = find_att(&mp4_id);
    assert_eq!(read_mp4["durationMs"], json!(15_000));
    assert_eq!(read_mp4["width"], json!(1280));
    assert_eq!(read_mp4["height"], json!(720));

    let read_webm = find_att("att_legacy_webm");
    assert_eq!(read_webm["durationMs"], json!(1_000));
    assert_eq!(read_webm["width"], json!(32));
    assert_eq!(read_webm["height"], json!(24));

    // Incremental read (`afterPosition`) filters before enrichment and still enriches the kept line.
    let prev_seq = lines
        .iter()
        .find(|l| {
            l.get("attachments")
                .and_then(Value::as_array)
                .is_some_and(|a| a.iter().any(|x| x["id"] == json!(mp4_id)))
        })
        .and_then(|l| l["seq"].as_u64())
        .unwrap();
    let incremental = ok(t
        .host
        .mcp()
        .thread_read(
            &caller,
            goat2_host::api::ThreadReadArgs {
                thread_id: thread.clone(),
                host: None,
                before: None,
                limit: Some(50),
                view: Some("messages".into()),
                tail: None,
                after_position: Some(prev_seq),
                run_limit: None,
                max_chars_per_item: None,
            },
        )
        .await);
    let inc_lines = incremental["lines"].as_array().unwrap();
    let inc_webm = inc_lines
        .iter()
        .filter_map(|l| l.get("attachments").and_then(Value::as_array))
        .flatten()
        .find(|a| a["id"] == json!("att_legacy_webm"))
        .expect("legacy webm in incremental messages read");
    assert_eq!(inc_webm["durationMs"], json!(1_000));
    assert_eq!(inc_webm["width"], json!(32));
    assert_eq!(inc_webm["height"], json!(24));

    t.host.shutdown().await;
}

impl T {
    /// The thread's own folder, one of the places a file may be delivered from.
    fn folder(&self, thread: &ThreadId) -> std::path::PathBuf {
        let folder = self._dir.path().join("threads").join(thread.as_str());
        std::fs::canonicalize(folder).unwrap()
    }

    async fn deliver(
        &self,
        caller: &Caller,
        paths: &[&std::path::Path],
        key: &str,
    ) -> SurfaceResult {
        let paths = paths.iter().map(|p| p.to_str().unwrap().to_owned());
        self.host
            .mcp()
            .attachment_deliver(
                caller,
                AttachmentDeliverArgs {
                    paths: paths.collect(),
                    client_request_id: key.into(),
                },
            )
            .await
    }

    /// Every assistant message of the thread: its text and the names of its files.
    fn replies(&self, thread: &ThreadId) -> Vec<(String, Vec<String>)> {
        let lines = self.host.store().read_after(thread, 0).unwrap();
        lines
            .into_iter()
            .filter_map(|line| match line.event {
                LogEvent::ItemCompleted(done) => match done.item.body {
                    goat2_contracts::TurnItemBody::AssistantMessage {
                        text, attachments, ..
                    } => {
                        let files = attachments.unwrap_or_default();
                        Some((text, files.into_iter().map(|f| f.name).collect()))
                    }
                    _ => None,
                },
                _ => None,
            })
            .collect()
    }
}

/// The owner's report of 2026-12-26: the bot made a .hwp and a .pdf and could only name the folder.
/// Any file type goes with the run's one final message, under its own name, and its bytes stay
/// readable from the thread after the original is gone.
#[tokio::test]
async fn delivered_files_go_with_the_final_message() {
    let t = setup().await;
    let (thread, caller) = t.running("deliver").await;
    let folder = t.folder(&thread);
    let hwp = folder.join("3. 팀 서약서_작성본.hwp");
    let odd = folder.join("data.zzz");
    std::fs::write(&hwp, b"hwp bytes").unwrap();
    std::fs::write(&odd, b"odd bytes").unwrap();
    let sent = ok(t.deliver(&caller, &[&hwp, &odd], "d1").await);
    assert_eq!(sent["files"][0]["name"], "3. 팀 서약서_작성본.hwp");
    std::fs::remove_file(&hwp).unwrap();
    t.finish_run(&thread).await;
    assert_eq!(
        t.replies(&thread),
        vec![(
            "done".to_owned(),
            vec!["3. 팀 서약서_작성본.hwp".to_owned(), "data.zzz".to_owned()]
        )]
    );
    let id = sent["files"][0]["attachmentId"].as_str().unwrap();
    let (stored, _) = t
        .host
        .attachment_uploads()
        .stored_upload(&thread, id)
        .unwrap();
    assert_eq!(stored.mime_type, "application/x-hwp");
    let blob = stored.blob.unwrap();
    assert_eq!(
        t.host.store().read_blob(&thread, &blob).unwrap(),
        b"hwp bytes"
    );
    // Sent, so the sweep of forgotten uploads never takes it.
    assert!(t.pending_ids(&thread).is_empty());
    t.host.shutdown().await;
}

/// Only files the agent may hand over: no link, no secret, no record of GOAT's, nothing from
/// another thread, nothing outside. One refusal attaches nothing.
#[tokio::test]
async fn delivery_refuses_links_secrets_and_files_of_others() {
    let t = setup().await;
    let (thread, caller) = t.running("deliver").await;
    let (other, _) = t.running("other").await;
    let folder = t.folder(&thread);
    let good = folder.join("good.docx");
    std::fs::write(&good, b"docx").unwrap();
    let secret = folder.join(".env");
    std::fs::write(&secret, b"KEY=1").unwrap();
    // A harmless name. This call skips the check of the path, as a file swapped in after that check does.
    let key = folder.join("notes.txt");
    let words = [
        "-----BEGIN RSA PRIVATE",
        " KEY-----\nMIIE\n-----END RSA PRIVATE",
        " KEY-----",
    ];
    std::fs::write(&key, words.concat()).unwrap();
    let foreign = t.folder(&other).join("theirs.pdf");
    std::fs::write(&foreign, b"pdf").unwrap();
    #[cfg(unix)]
    let link = folder.join("link.pdf");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&foreign, &link).unwrap();
    let cases = [
        (secret, "attachment_secret_path"),
        (key, "outbound_upload_secret_blocked"),
        (folder.join("card.json"), "attachment_host_file"),
        (foreign.clone(), "attachment_outside_boundary"),
        (folder.join("gone.pdf"), "attachment_not_found"),
        (folder.join("../x.pdf"), "invalid_params"),
        (folder.clone(), "not_a_file"),
        #[cfg(unix)]
        (link, "attachment_symlink"),
    ];
    for (i, (bad, why)) in cases.iter().enumerate() {
        let result = t.deliver(&caller, &[&good, bad], &format!("bad{i}")).await;
        assert_eq!(reason(result), *why, "{}", bad.display());
    }
    t.finish_run(&thread).await;
    assert_eq!(t.replies(&thread), vec![("done".to_owned(), vec![])]);
    // The run is over: nothing can join its reply any more.
    assert_eq!(
        reason(t.deliver(&caller, &[&good], "late").await),
        "no_active_run"
    );
    t.host.shutdown().await;
}

/// The home folder is open to a run only while both it and its thread have full access. The person may change the
/// thread while a run is active, and that run keeps the engine it started with.
#[tokio::test]
async fn the_home_folder_needs_full_access_of_the_run_and_of_its_thread() {
    use goat2_contracts::RuntimeMode;
    let home_dir = tempfile::tempdir().unwrap();
    let home = std::fs::canonicalize(home_dir.path()).unwrap();
    std::fs::create_dir(home.join("Downloads")).unwrap();
    let report = home.join("Downloads/report.docx");
    std::fs::write(&report, b"docx").unwrap();
    let t = setup_with_home(Some(&home)).await;
    let set_mode = async |thread: &ThreadId, mode: RuntimeMode, key: &str| {
        t.host
            .command(ClientFrame::ChangeThread {
                machine: None,
                req_id: key.into(),
                client_request_id: key.into(),
                thread_id: thread.clone(),
                model_selection: None,
                runtime_mode: Some(mode),
                interaction_mode: None,
                follow_up_mode: None,
            })
            .await
            .unwrap();
    };

    let (full, full_caller) = t.running("full").await;
    ok(t.deliver(&full_caller, &[&report], "d1").await);
    set_mode(&full, RuntimeMode::ApprovalRequired, "lower").await;
    assert_eq!(
        reason(t.deliver(&full_caller, &[&report], "d2").await),
        "attachment_outside_boundary"
    );

    let (limited, limited_caller) = t.running_in("limited", RuntimeMode::ApprovalRequired).await;
    assert_eq!(
        reason(t.deliver(&limited_caller, &[&report], "d3").await),
        "attachment_outside_boundary"
    );
    set_mode(&limited, RuntimeMode::FullAccess, "raise").await;
    assert_eq!(
        reason(t.deliver(&limited_caller, &[&report], "d4").await),
        "attachment_outside_boundary",
        "the run still has the engine it started with"
    );

    // The person lowers the thread while the files of a call are read. The lock of the run stops the call just before
    // they join the reply. A file of the thread itself needs no full access, so it still goes.
    for (key, from_home) in [("reading", true), ("own", false)] {
        let (reading, caller) = t.running(key).await;
        let own = t.folder(&reading).join("own.docx");
        std::fs::write(&own, b"own").unwrap();
        let lock = t.host.fence(&caller).await.map_err(|_| ()).unwrap();
        let copies = t.folder(&reading).join("blobs");
        let lower = async {
            // The copy is in the thread, so the files were admitted.
            while std::fs::read_dir(&copies).map_or(0, Iterator::count) == 0 {
                // discipline-allow: test-fixed-sleep bounded poll for the copy, within the 20 s limit below
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            set_mode(
                &reading,
                RuntimeMode::ApprovalRequired,
                &format!("lower-{key}"),
            )
            .await;
            drop(lock);
        };
        let paths = [if from_home {
            report.as_path()
        } else {
            own.as_path()
        }];
        let both = async { tokio::join!(t.deliver(&caller, &paths, "late"), lower) };
        let (late, ()) = tokio::time::timeout(Duration::from_secs(20), both)
            .await
            .unwrap();
        if from_home {
            assert_eq!(reason(late), "runtime_mode_changed");
        } else {
            ok(late);
        }
        t.finish_run(&reading).await;
        let files = if from_home {
            vec![]
        } else {
            vec!["own.docx".to_owned()]
        };
        assert_eq!(t.replies(&reading), vec![("done".to_owned(), files)]);
    }
    t.host.shutdown().await;
}
