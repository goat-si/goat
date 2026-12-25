//! Unit tests of [super::RoutingAppEngine]: local calls stay local, `host` calls go out typed with a
//! synthetic local binding, and secrets never reach the transport.

use super::*;
use crate::screen::app_port::AppLimits;
use crate::screen::app_port::fake::FakeApp;
use goat2_contracts::{RemoteAppReply, RunId};
use serde_json::json;
use std::collections::VecDeque;

#[derive(Default)]
struct ScriptedTransport {
    sent: Mutex<Vec<(String, RemoteAppCommand)>>,
    answers: Mutex<VecDeque<Result<RemoteAppOutcome, RemoteAppSendError>>>,
}

impl ScriptedTransport {
    fn answer(&self, outcome: Result<RemoteAppOutcome, RemoteAppSendError>) {
        self.answers.lock().unwrap().push_back(outcome);
    }
    fn reply(&self, value: Value, effect: RemoteAppEffect) {
        self.answer(Ok(RemoteAppOutcome::Reply(RemoteAppReply {
            value,
            effect,
            image: None,
        })));
    }
    fn sent(&self) -> Vec<(String, RemoteAppCommand)> {
        self.sent.lock().unwrap().clone()
    }
}

#[async_trait]
impl RemoteAppTransport for ScriptedTransport {
    async fn send(
        &self,
        host: &str,
        command: RemoteAppCommand,
        _deadline: tokio::time::Instant,
    ) -> Result<RemoteAppOutcome, RemoteAppSendError> {
        self.sent.lock().unwrap().push((host.to_owned(), command));
        self.answers
            .lock()
            .unwrap()
            .pop_front()
            .unwrap_or(Err(RemoteAppSendError::Unreachable))
    }
}

fn ctx(call_id: u64, binding: Option<AppBinding>) -> AppCallCtx {
    AppCallCtx {
        thread: ThreadId::new("thr_caller"),
        run_id: RunId::new("run_1"),
        turn_id: "turn_1".into(),
        cell_id: "cell_1".into(),
        call_id,
        binding,
        target_ref: None,
        limits: AppLimits::default(),
        binding_hints: Default::default(),
        secret_requests: None,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(30),
    }
}

fn engine() -> (RoutingAppEngine, Arc<FakeApp>, Arc<ScriptedTransport>) {
    let local = Arc::new(FakeApp::new());
    let transport = Arc::new(ScriptedTransport::default());
    (
        RoutingAppEngine::new(local.clone(), transport.clone()),
        local,
        transport,
    )
}

#[tokio::test]
async fn calls_without_host_stay_on_this_machine() {
    let (engine, local, transport) = engine();
    engine
        .call(ctx(1, None), AppMethod::ListApps, json!({}))
        .await
        .unwrap();
    assert_eq!(local.calls().len(), 1);
    assert!(transport.sent().is_empty());
}

#[tokio::test]
async fn a_remote_bind_routes_later_calls_to_that_machine_with_its_real_pid() {
    let (engine, local, transport) = engine();
    transport.reply(
        json!({"pid": 4242, "windowId": 7, "app_name": "TextEdit"}),
        RemoteAppEffect::NotSent,
    );
    let bound = engine
        .call(
            ctx(1, None),
            AppMethod::BindApp,
            json!({"host": "Mac B", "name": "TextEdit"}),
        )
        .await
        .unwrap();
    let synthetic = bound.value["pid"].as_i64().unwrap();
    assert!(synthetic < 0, "{}", bound.value);
    assert_eq!(bound.value["windowId"], 7);
    assert_eq!(bound.value["host"], "Mac B");
    let (host, command) = &transport.sent()[0];
    assert_eq!(host, "Mac B");
    assert_eq!(command.method, "bind_app");
    assert_eq!(
        command.args,
        json!({"name": "TextEdit"}),
        "host is stripped"
    );
    assert!(command.binding.is_none());

    transport.reply(json!({"ok": true}), RemoteAppEffect::Started);
    let clicked = engine
        .call(
            ctx(
                2,
                Some(AppBinding {
                    pid: synthetic,
                    window_id: 7,
                }),
            ),
            AppMethod::Click,
            json!({"x": 1, "y": 2}),
        )
        .await
        .unwrap();
    assert_eq!(clicked.effect, Effect::Started);
    let (host, command) = &transport.sent()[1];
    assert_eq!(host, "Mac B");
    assert_eq!(command.method, "click");
    assert_eq!(
        command.binding,
        Some(RemoteAppBinding {
            pid: 4242,
            window_id: 7
        })
    );
    assert!(
        local.calls().is_empty(),
        "the local engine never saw a remote call"
    );
}

#[tokio::test]
async fn secrets_are_refused_before_anything_is_sent() {
    let (engine, _local, transport) = engine();
    for args in [
        json!({"host": "Mac B", "name": "Safari", "secretRef": "ref_1"}),
        json!({"host": "Mac B", "name": "Safari", "nested": {"password": "p"}}),
    ] {
        let error = engine
            .call(ctx(1, None), AppMethod::BindApp, args)
            .await
            .unwrap_err();
        assert_eq!(error.code(), remote_app_codes::SECRET_REFUSED);
        assert!(error.nothing_sent());
    }
    assert!(transport.sent().is_empty());
    let batch = engine
        .preflight_batch(&[(
            ctx(9, None),
            AppMethod::ListWindows,
            json!({"host": "Mac B", "otp": "1"}),
        )])
        .await
        .unwrap();
    assert_eq!(batch[0].0, 9);
    assert_eq!(batch[0].1.code(), remote_app_codes::SECRET_REFUSED);
}

#[tokio::test]
async fn app_batch_is_refused_whole_on_another_machine() {
    let (engine, _, transport) = engine();
    let step =
        |index: u64| json!({"host": "Mac B", "batch": {"index": index, "size": 2, "steps": true}});
    let calls = [
        (ctx(1, None), AppMethod::ListApps, step(0)),
        (ctx(2, None), AppMethod::ListApps, step(1)),
    ];
    let refused = engine.preflight_batch(&calls).await.expect("refused");
    assert_eq!(refused.len(), 2);
    for (_, error) in &refused {
        assert_eq!(
            (error.code(), error.effect()),
            ("unsupported", Effect::NotSent)
        );
    }
    assert!(engine.call_action_batch(&calls).await.is_none());
    assert!(transport.sent().is_empty());
}

#[tokio::test]
async fn a_mixed_batch_keeps_the_local_preflight_and_mentions_never_go_out() {
    let (engine, local, transport) = engine();
    local.push_preflight_batch(Some(vec![(
        2,
        AppError::new("target_missing", "fake", Effect::NotSent),
    )]));
    let refused = engine
        .preflight_batch(&[
            (ctx(1, None), AppMethod::ListApps, json!({"host": "Mac B"})),
            (ctx(2, None), AppMethod::ListApps, json!({})),
        ])
        .await
        .expect("the local member's refusal holds for the whole group");
    assert_eq!(refused[0].0, 2);
    let error = engine
        .call(
            ctx(3, None),
            AppMethod::BindApp,
            json!({"host": "Mac B", "mentionId": "m1"}),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code(), "unsupported");
    assert!(transport.sent().is_empty());
}

#[tokio::test]
async fn host_is_taken_only_by_targetless_calls_and_unknown_routes_are_stale() {
    let (engine, _local, transport) = engine();
    let error = engine
        .call(ctx(1, None), AppMethod::Click, json!({"host": "Mac B"}))
        .await
        .unwrap_err();
    assert_eq!(error.code(), "invalid_argument");
    let error = engine
        .call(
            ctx(
                2,
                Some(AppBinding {
                    pid: -99,
                    window_id: 1,
                }),
            ),
            AppMethod::Click,
            json!({}),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code(), "stale_reference");
    assert!(transport.sent().is_empty());
}

#[tokio::test]
async fn remote_refusals_use_fixed_texts_and_lost_answers_keep_the_effect_honest() {
    let (engine, _local, transport) = engine();
    transport.answer(Ok(RemoteAppOutcome::Refused(RemoteAppRefusal::not_sent(
        "live_access_view_only",
    ))));
    let error = engine
        .call(
            ctx(1, None),
            AppMethod::LaunchApp,
            json!({"host": "Mac B", "name": "Notes"}),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code(), "live_access_view_only");
    assert!(error.nothing_sent());

    transport.answer(Ok(RemoteAppOutcome::Refused(RemoteAppRefusal {
        code: "Some Runtime Text".into(),
        effect: RemoteAppEffect::Unknown,
        raw_code: None,
        retry_after_ms: None,
    })));
    let error = engine
        .call(
            ctx(2, None),
            AppMethod::LaunchApp,
            json!({"host": "Mac B", "name": "Notes"}),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code(), "remote_app_refused");
    assert_eq!(error.raw_code().unwrap().as_str(), SafeRefusalCode::UNKNOWN);
    assert!(!error.nothing_sent());

    transport.answer(Err(RemoteAppSendError::Lost));
    let error = engine
        .call(ctx(3, None), AppMethod::ListApps, json!({"host": "Mac B"}))
        .await
        .unwrap_err();
    assert!(error.nothing_sent(), "a lost read changed nothing");
    transport.answer(Err(RemoteAppSendError::Lost));
    let error = engine
        .call(
            ctx(4, None),
            AppMethod::LaunchApp,
            json!({"host": "Mac B", "name": "Notes"}),
        )
        .await
        .unwrap_err();
    assert_eq!(error.code(), "remote_unknown_outcome");
    assert_eq!(error.effect(), Effect::Unknown);
}

/// An app runs without the fence, here and on the other machine, so an agent behind it gets none.
#[tokio::test]
async fn an_agent_behind_the_vault_fence_uses_no_app_anywhere() {
    use goat2_engine_api::vault_fence::{FenceDecision, FixedFence, fence_for_this_thread};
    let (engine, local, transport) = engine();
    let fenced = |method, args| {
        let mut ctx = ctx(1, None);
        ctx.thread = ThreadId::new("fenced");
        engine.call(ctx, method, args)
    };
    let _seen = fence_for_this_thread(FixedFence::new(FenceDecision::Plain).shared());
    for (method, args) in [
        (AppMethod::ListApps, json!({})),
        (AppMethod::LaunchApp, json!({"name": "Terminal"})),
        (
            AppMethod::BindApp,
            json!({"name": "Terminal", "host": "Mac B"}),
        ),
    ] {
        let refused = fenced(method, args).await.unwrap_err();
        assert_eq!(
            (refused.code(), refused.effect()),
            ("vault_fence", Effect::NotSent)
        );
    }
    let mut call = ctx(7, None);
    call.thread = ThreadId::new("fenced");
    let batch = [(call, AppMethod::Click, json!({"x": 1, "y": 2}))];
    let refused = engine.preflight_batch(&batch).await.unwrap();
    assert_eq!((refused[0].0, refused[0].1.code()), (7, "vault_fence"));
    assert!(local.calls().is_empty() && transport.sent().is_empty());
    engine
        .call(ctx(1, None), AppMethod::ListApps, json!({}))
        .await
        .unwrap();
    assert_eq!(local.calls().len(), 1);
}
