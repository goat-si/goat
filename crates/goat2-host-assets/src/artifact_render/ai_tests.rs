//! P3 AI bridge over the render service (`docs/design/artifacts-p2-p4.md` section 3).

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use goat2_contracts::{
    ArtifactCapabilities, ArtifactId, ArtifactKind, ArtifactRender, ArtifactRenderCapabilities,
    ArtifactRenderShell, ArtifactShellKind, ArtifactSnapshotErrorCode as Code, ThreadId,
};
use goat2_host_store::artifacts::{
    ArtifactEdit, ArtifactStore, ArtifactStoreConfig, CreateArtifact, UpdateArtifact,
};
use serde_json::{Value, json};
use tokio::sync::Notify;

use super::*;
use crate::artifact_ai::ArtifactAiProvider;
use crate::artifact_ai::gate::ArtifactAiGate;
use crate::artifact_snapshot::{SnapshotError, refuse};

/// Answers `answer`, or waits for ever while `hang` is set.
struct FakeModel {
    answer: Mutex<Result<Value, Code>>,
    isolated: AtomicBool,
    /// Whose data the model may not receive.
    withheld: Mutex<Option<ThreadId>>,
    hang: AtomicBool,
    started: Notify,
    dropped: Arc<AtomicBool>,
    prompts: Mutex<Vec<(String, Option<Value>)>>,
}

struct SetOnDrop(Arc<AtomicBool>);
impl Drop for SetOnDrop {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

#[async_trait::async_trait]
impl ArtifactAiProvider for FakeModel {
    fn model(&self, holder: &ThreadId) -> Result<String, SnapshotError> {
        if self.withheld.lock().unwrap().as_ref() == Some(holder) {
            return Err(refuse(Code::GoogleAiTransferBlocked, "withheld"));
        }
        if self.isolated.load(Ordering::SeqCst) {
            Ok("Test model".into())
        } else {
            Err(refuse(Code::ProviderNotIsolated, "not isolated"))
        }
    }
    async fn complete(
        &self,
        _holder: &ThreadId,
        capabilities: ArtifactCapabilities,
        prompt: String,
        schema: Option<Value>,
    ) -> Result<Value, SnapshotError> {
        assert!(capabilities.ai);
        self.prompts.lock().unwrap().push((prompt, schema));
        let _running = SetOnDrop(self.dropped.clone());
        self.started.notify_one();
        if self.hang.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        self.answer
            .lock()
            .unwrap()
            .clone()
            .map_err(|code| refuse(code, "failed"))
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    store: ArtifactStore,
    svc: Arc<ArtifactRenderService>,
    model: Arc<FakeModel>,
    owner: OwnerSession,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = ArtifactStoreConfig::new(dir.path(), "host-a");
    cfg.limits.min_free_disk_bytes = 0;
    let store = ArtifactStore::open(cfg).unwrap().0;
    let svc = Arc::new(ArtifactRenderService::new(store.clone(), false));
    let model = Arc::new(FakeModel {
        answer: Mutex::new(Ok(json!("answer"))),
        isolated: AtomicBool::new(true),
        withheld: Mutex::default(),
        hang: AtomicBool::new(false),
        started: Notify::new(),
        dropped: Arc::default(),
        prompts: Mutex::default(),
    });
    let gate = ArtifactAiGate::open(&dir.path().join("ai.json"), system_clock());
    svc.set_ai(Arc::new(gate), model.clone());
    Fixture {
        _dir: dir,
        store,
        svc,
        model,
        owner: OwnerSession {
            conn_id: 1,
            alive: Arc::new(AtomicBool::new(true)),
        },
    }
}

impl Fixture {
    fn create(&self, ai: bool) -> ArtifactId {
        self.store
            .create(CreateArtifact {
                request: None,
                title: "t".into(),
                kind: ArtifactKind::Html,
                project_id: None,
                project_from_thread: false,
                thread_id: None,
                origin: Default::default(),
                capabilities: ArtifactCapabilities {
                    ai,
                    ..Default::default()
                },
                labels: Default::default(),
                text: "<p>x</p>".into(),
            })
            .unwrap()
            .artifact
            .artifact_id
    }
    fn open(&self, id: &ArtifactId, ai: bool) -> ArtifactRender {
        self.svc
            .open_local(OpenRender {
                owner: self.owner.clone(),
                artifact_id: id.clone(),
                version: None,
                shell: ArtifactRenderShell {
                    kind: ArtifactShellKind::Desktop,
                    origin: Some("goat2://app".into()),
                },
                capabilities: ArtifactRenderCapabilities { storage: false, ai },
            })
            .unwrap()
    }
    async fn call(
        &self,
        render: &ArtifactRender,
        op: &str,
        args: Value,
    ) -> Result<Value, &'static str> {
        call(&self.svc, render, op, args).await
    }
}

async fn call(
    svc: &ArtifactRenderService,
    render: &ArtifactRender,
    op: &str,
    mut args: Value,
) -> Result<Value, &'static str> {
    args["frameGeneration"] = json!(render.frame_generation);
    svc.ai(
        render.bridge_handle.as_deref(),
        op,
        args.to_string().as_bytes(),
    )
    .await
    .map(|a| a.value["value"].clone())
    .map_err(|r| r.code)
}

#[tokio::test]
async fn a_frame_asks_only_after_a_person_allowed_it_and_stop_ends_it() {
    let f = fixture();
    let render = f.open(&f.create(true), true);
    assert!(render.capabilities.ai);
    let ask = || f.call(&render, "complete", json!({"prompt": "hello"}));
    assert_eq!(ask().await, Err("ai_consent_required"));
    assert!(f.model.prompts.lock().unwrap().is_empty());
    let status = f.call(&render, "allow", json!({})).await.unwrap();
    assert_eq!(status["allowed"], true);
    assert_eq!(status["model"], "Test model");
    assert_eq!(status["changedSinceConsent"], false);
    assert_eq!(ask().await, Ok(json!("answer")));
    let limits = f.call(&render, "limits", json!({})).await.unwrap();
    assert_eq!(limits["callsLeftToday"], 99);
    // The script never learns which model or machine answers.
    assert!(limits.get("model").is_none());
    f.call(&render, "pause", json!({})).await.unwrap();
    assert_eq!(ask().await, Err("ai_paused"));
    f.call(&render, "resume", json!({})).await.unwrap();
    f.call(&render, "stop", json!({})).await.unwrap();
    assert_eq!(ask().await, Err("ai_consent_required"));
}

#[tokio::test]
async fn ai_is_granted_only_when_declared_asked_for_and_turned_on() {
    let f = fixture();
    let plain = f.open(&f.create(false), true);
    assert!(!plain.capabilities.ai);
    assert_eq!(
        f.call(&plain, "allow", json!({})).await,
        Err("capability_not_granted")
    );
    let unasked = f.open(&f.create(true), false);
    assert!(unasked.bridge_handle.is_none());
    assert_eq!(
        f.call(&unasked, "status", json!({})).await,
        Err("forbidden")
    );
    let off = ArtifactRenderService::new(f.store.clone(), false);
    let id = f.create(true);
    let render = off
        .open_local(OpenRender {
            owner: f.owner.clone(),
            artifact_id: id,
            version: None,
            shell: ArtifactRenderShell {
                kind: ArtifactShellKind::Desktop,
                origin: Some("goat2://app".into()),
            },
            capabilities: ArtifactRenderCapabilities {
                storage: false,
                ai: true,
            },
        })
        .unwrap();
    assert!(!render.capabilities.ai);
}

#[tokio::test]
async fn an_older_frame_a_closed_window_and_a_bad_body_are_refused() {
    let f = fixture();
    let id = f.create(true);
    let old = f.open(&id, true);
    f.call(&old, "allow", json!({})).await.unwrap();
    let new = f.open(&id, true);
    let ask = json!({"prompt": "hello"});
    assert_eq!(
        f.call(&old, "complete", ask.clone()).await,
        Err("stale_frame")
    );
    assert_eq!(f.call(&old, "resume", json!({})).await, Err("stale_frame"));
    for bad in [
        json!({}),
        json!({"prompt": "  "}),
        json!({"prompt": "x".repeat(64 * 1024 + 1)}),
        json!({"prompt": "x", "schema": {"type": "object"}}),
        json!({"prompt": "x", "other": 1}),
    ] {
        assert_eq!(f.call(&new, "complete", bad).await, Err("invalid_request"));
    }
    assert_eq!(
        f.call(&new, "delete", json!({})).await,
        Err("invalid_request")
    );
    f.owner.alive.store(false, Ordering::SeqCst);
    assert_eq!(f.call(&new, "complete", ask).await, Err("forbidden"));
}

#[tokio::test]
async fn json_answers_follow_a_schema_or_are_parsed() {
    let f = fixture();
    let render = f.open(&f.create(true), true);
    f.call(&render, "allow", json!({})).await.unwrap();
    *f.model.answer.lock().unwrap() = Ok(json!([1, 2]));
    let schema = json!({"type": "array"});
    let asked = json!({"prompt": "list", "schema": schema});
    assert_eq!(f.call(&render, "json", asked).await, Ok(json!([1, 2])));
    assert_eq!(f.model.prompts.lock().unwrap()[0].1, Some(schema));
    *f.model.answer.lock().unwrap() = Ok(json!("{\"a\": 1}"));
    let free = |p: &str| json!({ "prompt": p });
    assert_eq!(
        f.call(&render, "json", free("one")).await,
        Ok(json!({"a": 1}))
    );
    *f.model.answer.lock().unwrap() = Ok(json!("not json"));
    assert_eq!(
        f.call(&render, "json", free("two")).await,
        Err("provider_failed")
    );
    let elsewhere = json!({"prompt": "x", "schema": {"$ref": "#"}});
    assert_eq!(
        f.call(&render, "json", elsewhere).await,
        Err("invalid_request")
    );
}

#[tokio::test]
async fn an_artifact_whose_chat_holds_withheld_data_is_never_sent_to_the_model() {
    let f = fixture();
    let id = f.create(true);
    let render = f.open(&id, true);
    f.call(&render, "allow", json!({})).await.unwrap();
    // Without a chat the artifact is known by its own id.
    *f.model.withheld.lock().unwrap() = Some(ThreadId::new(id.as_str()));
    let status = f.call(&render, "status", json!({})).await.unwrap();
    assert_eq!(status["unavailable"], "google_ai_transfer_blocked");
    for op in ["complete", "json"] {
        assert_eq!(
            f.call(&render, op, json!({"prompt": "x"})).await,
            Err("google_ai_transfer_blocked")
        );
    }
    assert!(f.model.prompts.lock().unwrap().is_empty());
    *f.model.withheld.lock().unwrap() = Some(ThreadId::new("thr_other"));
    let answer = f.call(&render, "complete", json!({"prompt": "x"})).await;
    assert_eq!(answer, Ok(json!("answer")));
}

#[tokio::test]
async fn a_model_that_cannot_prove_isolation_is_never_asked_and_spends_nothing() {
    let f = fixture();
    let render = f.open(&f.create(true), true);
    f.model.isolated.store(false, Ordering::SeqCst);
    let status = f.call(&render, "allow", json!({})).await.unwrap();
    assert_eq!(status["unavailable"], "provider_not_isolated");
    assert_eq!(
        f.call(&render, "complete", json!({"prompt": "x"})).await,
        Err("provider_not_isolated")
    );
    assert!(f.model.prompts.lock().unwrap().is_empty());
    let limits = f.call(&render, "limits", json!({})).await.unwrap();
    assert_eq!(limits["callsLeftToday"], 100);
}

/// Starts a call that never answers, ends it with `end`, and returns its refusal.
async fn ended_by(f: &Fixture, render: &ArtifactRender, end: impl AsyncFnOnce()) -> &'static str {
    f.model.hang.store(true, Ordering::SeqCst);
    f.model.dropped.store(false, Ordering::SeqCst);
    let (svc, shown) = (f.svc.clone(), render.clone());
    let running =
        tokio::spawn(
            async move { call(&svc, &shown, "complete", json!({"prompt": "long"})).await },
        );
    f.model.started.notified().await;
    end().await;
    let refusal = tokio::time::timeout(std::time::Duration::from_secs(10), running)
        .await
        .expect("the call goes on")
        .unwrap()
        .unwrap_err();
    assert!(
        f.model.dropped.load(Ordering::SeqCst),
        "the model still runs"
    );
    refusal
}

#[tokio::test]
async fn pause_stop_delete_a_newer_frame_and_a_closed_window_end_a_running_call() {
    let f = fixture();
    let id = f.create(true);
    let render = f.open(&id, true);
    f.call(&render, "allow", json!({})).await.unwrap();
    let paused = ended_by(&f, &render, async || {
        f.call(&render, "pause", json!({})).await.unwrap();
    });
    assert_eq!(paused.await, "ai_paused");
    f.call(&render, "resume", json!({})).await.unwrap();
    let stopped = ended_by(&f, &render, async || {
        f.call(&render, "stop", json!({})).await.unwrap();
    });
    assert_eq!(stopped.await, "ai_consent_required");
    f.call(&render, "allow", json!({})).await.unwrap();
    let gone = ended_by(&f, &render, async || f.svc.forget_ai(&id));
    assert_eq!(gone.await, "ai_consent_required");
    f.call(&render, "allow", json!({})).await.unwrap();
    // The same prompt a fourth time would be a loop, so the last two use another artifact.
    let id = f.create(true);
    let first = f.open(&id, true);
    f.call(&first, "allow", json!({})).await.unwrap();
    let replaced = ended_by(&f, &first, async || {
        f.open(&id, true);
    });
    assert_eq!(replaced.await, "stale_frame");
    let second = f.open(&id, true);
    let closed = ended_by(&f, &second, async || f.svc.disconnect(1));
    assert_eq!(closed.await, "stale_frame");
}

#[tokio::test]
async fn a_version_after_the_consent_is_told_to_the_person() {
    let f = fixture();
    let id = f.create(true);
    let render = f.open(&id, true);
    f.call(&render, "allow", json!({})).await.unwrap();
    f.store
        .update(UpdateArtifact {
            request: None,
            artifact_id: id,
            expected_version: 1,
            edit: ArtifactEdit::Replace {
                text: "<p>new</p>".into(),
            },
        })
        .unwrap();
    let status = f.call(&render, "status", json!({})).await.unwrap();
    assert_eq!(status["changedSinceConsent"], true);
}

#[test]
fn a_guest_document_locks_the_network_and_has_no_bridge() {
    let html = guest_document(&ArtifactKind::Html, "<!doctype html><p>x</p>").unwrap();
    assert!(html.starts_with("<!doctype html><script>"));
    assert!(html.contains("__goatSandboxEgressLocked") && html.contains("no_live_channel"));
    assert!(!html.contains("goat.bridge.hello"));
    let hidden = "<div><template shadowrootmode=closed>x</template></div>";
    let hidden = guest_document(&ArtifactKind::Html, hidden).unwrap();
    assert!(hidden.contains("shadowrootmodx=closed") && !hidden.contains("shadowrootmode=closed"));
    let svg = guest_document(&ArtifactKind::Svg, "<svg onload=\"x()\"/>").unwrap();
    assert!(svg.contains("data:image/svg+xml;base64,") && !svg.contains("onload"));
    assert_eq!(guest_document(&ArtifactKind::Markdown, "# x"), None);
    assert_eq!(
        FrameAncestor::SelfOrigin.directive(),
        "frame-ancestors 'self'"
    );
}
