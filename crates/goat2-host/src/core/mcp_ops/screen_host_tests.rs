use std::sync::Arc;

use goat2_contracts::{LogEvent, ModelSelection, RunId, RuntimeMode, ThreadId, ThreadKind};

use super::screen_tests::{screen_value, test_host, test_host_with_app};
use crate::api::{Caller, McpHost, SurfaceResult};
use crate::core::Host;
use crate::core::commands::{NewThread, create_thread};

#[tokio::test]
async fn screen_host_binds_and_clicks_app() {
    use crate::screen::app_port::{AppBinding, AppMethod, Effect, fake::FakeApp};
    crate::screen::test_support::ensure_helper();
    let app = Arc::new(FakeApp::new());
    app.reply(
        AppMethod::BindApp,
        serde_json::json!({"pid":42,"windowId":7}),
        Effect::NotSent,
    );
    app.reply(
        AppMethod::Click,
        serde_json::json!({"clicked":true}),
        Effect::Started,
    );
    let (_dir, host, _, caller) = test_host_with_app(Some(app.clone()));
    let value = screen_value(&host, &caller, "screen.debug=true; const a=await screen.app({window_id:7}); const r=await a.click({window:[3,4]}); return ({windowId:a.windowId, result:r.result.debug.value})").await;
    assert_eq!(
        value,
        serde_json::json!({"windowId":7,"result":{"clicked":true}})
    );
    let calls = app.calls();
    assert_eq!(
        calls.iter().map(|c| c.method).collect::<Vec<_>>(),
        vec![AppMethod::BindApp, AppMethod::Click]
    );
    assert_eq!(
        calls[1].ctx.binding,
        Some(AppBinding {
            pid: 42,
            window_id: 7
        })
    );
    assert_eq!(
        calls[1].args,
        serde_json::json!({"x":3,"y":4,"coordinate_space":"window_points"})
    );
}

#[tokio::test]
async fn screen_host_refuses_seventeenth_app_call_without_sending() {
    use crate::screen::app_port::fake::FakeApp;
    crate::screen::test_support::ensure_helper();
    let app = Arc::new(FakeApp::new());
    let (_dir, host, _, caller) = test_host_with_app(Some(app.clone()));
    let value = screen_value(&host,&caller,"for (let i=0;i<16;i++) await screen.list_apps(); try { await screen.list_apps(); return 'sent' } catch(e) { return ({code:e.code,nothingSent:e.nothingSent,message:e.message}) }").await;
    assert_eq!(value["nothingSent"], true, "{value}");
    assert_eq!(value["code"], "call_limit", "{value}");
    assert_eq!(app.calls().len(), 16);
}

#[tokio::test]
async fn screen_host_mixed_app_tab_calls_keep_order() {
    use crate::screen::app_port::{AppMethod, fake::FakeApp};
    crate::screen::test_support::ensure_helper();
    let app = Arc::new(FakeApp::new());
    let (_dir, host, _, caller) = test_host_with_app(Some(app.clone()));
    let value = screen_value(&host,&caller,"await screen.list_apps(); let error; try { await screen.listTabs() } catch(e) { error={code:e.code,nothingSent:e.nothingSent} } await screen.list_windows(); return error").await;
    assert_eq!(
        value,
        serde_json::json!({"code":"browser_unavailable","nothingSent":true})
    );
    assert_eq!(
        app.calls().iter().map(|c| c.method).collect::<Vec<_>>(),
        vec![AppMethod::ListApps, AppMethod::ListWindows]
    );
}

#[tokio::test]
async fn screen_host_refuses_forged_previous_turn_and_other_thread_references() {
    use crate::screen::app_port::{AppMethod, Effect, fake::FakeApp};
    crate::screen::test_support::ensure_helper();
    let app = Arc::new(FakeApp::new());
    app.reply(
        AppMethod::BindApp,
        serde_json::json!({"pid":42,"windowId":7}),
        Effect::NotSent,
    );
    let (dir, host, thread, caller) = test_host_with_app(Some(app.clone()));
    let bound = screen_value(
        &host,
        &caller,
        "return await screen.bind_app({window_id:7})",
    )
    .await;
    let reference = bound["targetRef"].clone();
    assert!(reference["id"].is_string(), "{bound}");
    let try_ref = |reference: &serde_json::Value| {
        format!(
            "try {{ await screen.click({{targetRef:{reference}, x:3,y:4}}); return 'sent' }} catch(e) {{ return ({{code:e.code,nothingSent:e.nothingSent}}) }}"
        )
    };
    let before = app.calls().len();
    let forged = screen_value(
        &host,
        &caller,
        &try_ref(&serde_json::json!({"id":"forged","kind":"app"})),
    )
    .await;
    assert_eq!(
        forged,
        serde_json::json!({"code":"stale_reference","nothingSent":true})
    );
    assert_eq!(app.calls().len(), before);
    host.runtime_update(&thread, |rt| rt.screen_turn_id = Some("next-turn".into()));
    let stale = screen_value(&host, &caller, &try_ref(&reference)).await;
    assert_eq!(
        stale,
        serde_json::json!({"code":"stale_reference","nothingSent":true})
    );
    assert_eq!(app.calls().len(), before);
    let card = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "Another thread".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: goat2_contracts::EngineConfig {
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5.3-codex".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::ApprovalRequired,
                cwd: dir.path().display().to_string(),
            },
        },
    )
    .unwrap();
    let other_run = RunId::new("other_run");
    host.runtime_update(&card.id, |rt| {
        rt.kind = Some(ThreadKind::User);
        rt.active_run = Some(other_run.clone());
        rt.session_alive = true;
        rt.process_generation = 1;
    });
    let other = Caller {
        thread_id: card.id,
        run_id: other_run,
        process_generation: 1,
        kind: ThreadKind::User,
    };
    let cross_thread = screen_value(&host, &other, &try_ref(&reference)).await;
    assert_eq!(
        cross_thread,
        serde_json::json!({"code":"stale_reference","nothingSent":true})
    );
    assert_eq!(app.calls().len(), before);
}

#[tokio::test]
async fn dropped_screen_request_keeps_started_call_row_before_run_end() {
    use crate::screen::app_port::{
        AppCallCtx, AppEngine, AppError, AppMethod, AppReadiness, AppReply,
    };
    struct BlockingApp {
        started: tokio::sync::Notify,
        release: tokio::sync::Notify,
    }
    #[async_trait::async_trait]
    impl AppEngine for BlockingApp {
        async fn readiness(&self, _: &ThreadId) -> AppReadiness {
            AppReadiness::Ready
        }
        async fn call(
            &self,
            _: AppCallCtx,
            _: AppMethod,
            _: serde_json::Value,
        ) -> Result<AppReply, AppError> {
            self.started.notify_one();
            self.release.notified().await;
            Ok(AppReply {
                value: serde_json::json!({}),
                effect: crate::screen::app_port::Effect::Started,
                image: None,
            })
        }
    }
    crate::screen::test_support::ensure_helper();
    let app = Arc::new(BlockingApp {
        started: tokio::sync::Notify::new(),
        release: tokio::sync::Notify::new(),
    });
    let (dir, host, thread, caller) = test_host_with_app(Some(app.clone()));
    host.append(
        &thread,
        vec![LogEvent::RunStarted(goat2_contracts::RunStarted {
            run_id: caller.run_id.clone(),
            input_ids: vec![],
            generation: 1,
            engine_ref: None,
        })],
    )
    .unwrap();
    let worker = host.clone();
    let invoking = caller.clone();
    let task = tokio::spawn(async move {
        worker
            .screen_run(
                &invoking,
                serde_json::from_value(
                    serde_json::json!({"code":"return await screen.launch({name:'Example'})"}),
                )
                .unwrap(),
                true,
            )
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), app.started.notified())
        .await
        .unwrap();
    task.abort();
    let _ = task.await;
    host.inner.screen.cancel(thread.as_str());
    app.release.notify_one();
    let guard = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        host.fence_lock(&thread).lock_owned(),
    )
    .await
    .unwrap();
    host.runtime_update(&thread, |rt| rt.active_run = None);
    host.append(
        &thread,
        vec![LogEvent::RunFinished(goat2_contracts::RunFinished {
            run_id: caller.run_id.clone(),
            outcome: goat2_contracts::RunOutcome::Interrupted,
            stopped_by: None,
            reason: None,
            token_usage: None,
        })],
    )
    .unwrap();
    drop(guard);
    let log = std::fs::read_to_string(
        dir.path()
            .join("threads")
            .join(thread.as_str())
            .join("goat.jsonl"),
    )
    .unwrap();
    assert!(log.contains("item.completed"), "missing cell row: {log}");
    assert!(log.find("item.completed").unwrap() < log.find("run.finished").unwrap());
}

#[tokio::test]
async fn cancelled_in_flight_call_reports_unknown_outcome() {
    use crate::screen::app_port::{
        AppCallCtx, AppEngine, AppError, AppMethod, AppReadiness, AppReply,
    };
    struct BlockingApp(tokio::sync::Notify);
    #[async_trait::async_trait]
    impl AppEngine for BlockingApp {
        async fn readiness(&self, _: &ThreadId) -> AppReadiness {
            AppReadiness::Ready
        }
        async fn call(
            &self,
            _: AppCallCtx,
            _: AppMethod,
            _: serde_json::Value,
        ) -> Result<AppReply, AppError> {
            self.0.notify_one();
            std::future::pending().await
        }
    }
    crate::screen::test_support::ensure_helper();
    let app = Arc::new(BlockingApp(tokio::sync::Notify::new()));
    let (_dir, host, thread, caller) = test_host_with_app(Some(app.clone()));
    let worker = host.clone();
    let invoking = caller.clone();
    let task = tokio::spawn(async move {
        worker
            .screen_run(
                &invoking,
                serde_json::from_value(
                    serde_json::json!({"code":"return await screen.launch({name:'Example'})"}),
                )
                .unwrap(),
                true,
            )
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(10), app.0.notified())
        .await
        .unwrap();
    host.inner.screen.cancel(thread.as_str());
    let result = tokio::time::timeout(std::time::Duration::from_secs(10), task)
        .await
        .unwrap()
        .unwrap();
    let SurfaceResult::Ok { value, .. } = result else {
        panic!("unexpected result")
    };
    assert_eq!(value["error"]["code"], "unknown_outcome");
    assert_eq!(value["error"]["effectStarted"], true);
    assert_eq!(value["possiblyLandedCallIds"], serde_json::json!([1]));
}

/// G30: the screen_run tool's own registry example (registry.json screen.run, return 1) runs
/// end to end and returns 1.
#[tokio::test]
async fn the_registry_example_cell_returns_its_value() {
    crate::screen::test_support::ensure_helper();
    let registry: serde_json::Value =
        serde_json::from_str(include_str!("../../mcp/registry.json")).unwrap();
    let entry = registry
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["path"] == "screen.run")
        .expect("screen.run in the registry");
    let example = entry["examples"][0]["args"].clone();
    assert_eq!(example, serde_json::json!({"code":"return 1"}));
    let (_dir, host, _thread, caller) = test_host();
    let SurfaceResult::Ok { value, .. } = host
        .screen_run(&caller, serde_json::from_value(example).unwrap(), true)
        .await
    else {
        panic!("unexpected result")
    };
    assert_eq!(value["status"], "completed", "{value}");
    assert_eq!(value["value"], 1, "{value}");
}

/// P3-S (owner 2026-12-01): screen_run says whether tabs are ready, host_status follows the
/// desktop's attachment, and nothing is ready without an attached desktop.
#[tokio::test]
async fn tabs_are_ready_only_while_a_desktop_is_attached() {
    use crate::api::WsHost;
    crate::screen::test_support::ensure_helper();
    let (_dir, host, _thread, caller) = test_host();
    let run = |host: Host, caller: Caller| async move {
        let SurfaceResult::Ok { value, .. } = host
            .screen_run(
                &caller,
                serde_json::from_value(serde_json::json!({"code":"1"})).unwrap(),
                true,
            )
            .await
        else {
            panic!("unexpected result")
        };
        value["availability"].clone()
    };
    assert_eq!(
        run(host.clone(), caller.clone()).await,
        serde_json::json!([{"kind":"tab","available":false,"reason":"helper_unavailable"}])
    );
    assert!(!host.host_status().unwrap().screen_relay_ready);
    let mut status = host.watch_host_status().unwrap();
    status.borrow_and_update();
    let relay = host.inner.screen_relay.clone();
    relay.serve_for_tests();
    relay.set_environment("env".into());
    let desktop = crate::screen::relay::fake::FakeDesktop::attach(&relay, |_| None);
    assert!(status.has_changed().unwrap(), "attaching wakes host_status");
    assert!(host.host_status().unwrap().screen_relay_ready);
    assert_eq!(
        run(host.clone(), caller.clone()).await,
        serde_json::json!([{"kind":"tab","available":true}])
    );
    relay.detach(desktop.seq);
    assert!(!host.host_status().unwrap().screen_relay_ready);
}

#[tokio::test]
async fn host_initializes_screen_relay_with_local_environment_id_immediately() {
    use crate::screen::relay::TabPort;
    let (_dir, host, _thread, _caller) = test_host();
    let key = host
        .inner
        .screen_relay
        .thread_key(&ThreadId::new("t1"))
        .expect("screen_relay must have goat2-local environment set at host creation");
    assert_eq!(key.as_str(), "goat2-local:t1");
}

#[tokio::test]
async fn screen_cell_does_not_follow_finished_run() {
    crate::screen::test_support::ensure_helper();
    let (dir, host, thread, caller) = test_host();
    host.append(
        &thread,
        vec![LogEvent::RunStarted(goat2_contracts::RunStarted {
            run_id: caller.run_id.clone(),
            input_ids: vec![],
            generation: 1,
            engine_ref: None,
        })],
    )
    .unwrap();
    let worker = host.clone();
    let invoking = caller.clone();
    let task = tokio::spawn(async move {
        worker
            .screen_run(
                &invoking,
                serde_json::from_value(serde_json::json!({"code":"while(true) {}"})).unwrap(),
                true,
            )
            .await
    });
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            if matches!(
                host.inner.screen.admit(thread.as_str()),
                Err(crate::screen::supervisor::SupervisorError::PendingLimit)
            ) {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let guard = host.fence_lock(&thread).lock_owned().await;
    host.inner.screen.cancel(thread.as_str());
    host.runtime_update(&thread, |rt| rt.active_run = None);
    host.append(
        &thread,
        vec![LogEvent::RunFinished(goat2_contracts::RunFinished {
            run_id: caller.run_id.clone(),
            outcome: goat2_contracts::RunOutcome::Interrupted,
            stopped_by: None,
            reason: None,
            token_usage: None,
        })],
    )
    .unwrap();
    drop(guard);
    let _ = task.await.unwrap();
    let log = std::fs::read_to_string(
        dir.path()
            .join("threads")
            .join(thread.as_str())
            .join("goat.jsonl"),
    )
    .unwrap();
    let tail = log.split("run.finished").last().unwrap();
    assert!(
        !tail.contains("item.completed"),
        "cell followed run.finished: {log}"
    );
}
