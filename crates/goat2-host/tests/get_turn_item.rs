//! Command-level coverage for reading completed turn items from the thread log.

use std::sync::Arc;

use goat2_contracts::{
    ClientFrame, EngineItemLocator, ItemCompleted, LogEvent, ModelSelection, ThreadId, ThreadKind,
    TurnItem, TurnItemBody, TurnItemStatus,
};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

struct Fixture {
    host: Host,
    fake: FakeEngine,
    thread: ThreadId,
    _dir: tempfile::TempDir,
}

impl Fixture {
    async fn new() -> Self {
        Self::with(|_| {}).await
    }

    async fn with(tune: impl FnOnce(&mut HostOptions)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let (store, report) = LaneAStore::open(dir.path()).unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        assert!(report.settled.is_empty());
        let mut opts = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
        tune(&mut opts);
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(fake.clone()),
            StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.start(&[]).await.unwrap();
        let thread = host
            .command(ClientFrame::StartThread {
                machine: None,
                req_id: "start".into(),
                client_request_id: "start".into(),
                kind: ThreadKind::User,
                title: Some("detail test".into()),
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
                text: None,
                mode: None,
                workspace_strategy: None,
            })
            .await
            .unwrap()
            .thread_id
            .unwrap();
        Self {
            host,
            fake,
            thread,
            _dir: dir,
        }
    }

    fn item(&self, id: &str, body: TurnItemBody) -> TurnItem {
        TurnItem {
            id: id.into(),
            thread_id: self.thread.clone(),
            run_id: Some("run-1".into()),
            provider_thread_id: None,
            provider_turn_id: None,
            native_item_ref: None,
            parent_item_id: None,
            ordinal: 7,
            status: TurnItemStatus::Completed,
            title: Some("kept title".into()),
            started_at: None,
            completed_at: None,
            updated_at: "2026-01-01T00:00:00Z".into(),
            body,
        }
    }

    fn append(&self, item: TurnItem, locator: Option<EngineItemLocator>) {
        self.host
            .store()
            .append(
                &self.thread,
                vec![LogEvent::ItemCompleted(Box::new(ItemCompleted {
                    run_id: "run-1".into(),
                    item,
                    engine_locator: locator,
                    blob: None,
                }))],
            )
            .unwrap();
    }

    async fn get(
        &self,
        id: &str,
    ) -> Result<goat2_contracts::CommandValue, goat2_contracts::CommandError> {
        self.get_keyed(id, &format!("get-{id}")).await
    }

    async fn get_keyed(
        &self,
        id: &str,
        key: &str,
    ) -> Result<goat2_contracts::CommandValue, goat2_contracts::CommandError> {
        self.host
            .command(ClientFrame::GetTurnItem {
                req_id: format!("get-{id}"),
                client_request_id: key.into(),
                thread_id: self.thread.clone(),
                item_id: id.into(),
            })
            .await
    }
}

#[tokio::test]
async fn returns_the_latest_kept_item() {
    let f = Fixture::new().await;
    let body = |text: &str| TurnItemBody::Reasoning {
        text: text.into(),
        streaming: false,
    };
    f.append(f.item("item", body("old")), None);
    let expected = f.item("item", body("new"));
    f.append(expected.clone(), None);
    assert_eq!(f.get("item").await.unwrap().turn_item, Some(expected));
}

#[tokio::test]
async fn restores_the_full_body_from_a_blob() {
    let f = Fixture::new().await;
    let text = "full detail 🐐".repeat(8000);
    let expected = f.item(
        "blob",
        TurnItemBody::Reasoning {
            text,
            streaming: false,
        },
    );
    f.append(expected.clone(), None);
    let lines = f.host.store().read_after(&f.thread, 0).unwrap();
    assert!(lines.iter().any(|line| matches!(&line.event,
        LogEvent::ItemCompleted(item) if item.item.id.as_str() == "blob" && item.blob.is_some())));
    assert_eq!(f.get("blob").await.unwrap().turn_item, Some(expected));
}

#[tokio::test]
async fn omitted_output_without_a_session_is_not_available() {
    let f = Fixture::new().await;
    let body: TurnItemBody = serde_json::from_value(serde_json::json!({
        "type": "command_execution", "input": "echo detail", "output": "full output"
    }))
    .unwrap();
    f.append(
        f.item("omitted", body),
        Some(EngineItemLocator {
            turn_id: "turn-1".into(),
            item_id: "native-1".into(),
        }),
    );
    let lines = f.host.store().read_after(&f.thread, 0).unwrap();
    assert!(lines.iter().any(|line| matches!(&line.event,
        LogEvent::ItemCompleted(item) if matches!(&item.item.body,
            TurnItemBody::CommandExecution { output: None, output_omitted: Some(true), .. }))));
    assert_eq!(f.get("omitted").await.unwrap_err().reason, "not_available");
}

#[tokio::test]
async fn unknown_item_is_reported() {
    let f = Fixture::new().await;
    assert_eq!(
        f.get("missing").await.unwrap_err().reason,
        "request_not_found"
    );
}

/// A read keeps no reply: a repeat with the same key reads again (lane E review: the dedupe cache
/// would otherwise hold whole items and replay a stale refusal).
#[tokio::test]
async fn a_repeated_read_reads_again() {
    let f = Fixture::new().await;
    assert_eq!(
        f.get_keyed("later", "same-key").await.unwrap_err().reason,
        "request_not_found"
    );
    let item = f.item(
        "later",
        TurnItemBody::Reasoning {
            text: "now here".into(),
            streaming: false,
        },
    );
    f.append(item.clone(), None);
    let again = f.get_keyed("later", "same-key").await.unwrap();
    assert_eq!(again.turn_item, Some(item));
    assert_ne!(again.deduped, Some(true));
}

/// Text restored from a blob is bounded like output (v1 WireProjection detail limit).
#[tokio::test]
async fn blob_text_is_bounded() {
    let f = Fixture::new().await;
    let item = f.item(
        "huge",
        TurnItemBody::Reasoning {
            text: "x".repeat(600 * 1024),
            streaming: false,
        },
    );
    f.append(item, None);
    let Some(TurnItemBody::Reasoning { text, .. }) =
        f.get("huge").await.unwrap().turn_item.map(|i| i.body)
    else {
        panic!("reasoning item")
    };
    assert!(text.len() <= 256 * 1024, "{}", text.len());
    assert!(text.ends_with("output truncated for transport"));
}

/// With a live session, only the omitted output comes from the engine; the item's identity,
/// status and title stay the log's. An engine that lost the item answers not_available.
#[tokio::test]
async fn omitted_output_is_read_from_the_live_session() {
    let f = Fixture::new().await;
    // A message starts the thread's engine session.
    f.host
        .command(ClientFrame::SendInput {
            req_id: "go".into(),
            client_request_id: "go".into(),
            thread_id: f.thread.clone(),
            text: "go".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
        })
        .await
        .unwrap();
    let logged: TurnItemBody = serde_json::from_value(serde_json::json!({
        "type": "command_execution", "input": "echo detail", "output": "full output"
    }))
    .unwrap();
    f.append(
        f.item("live", logged),
        Some(EngineItemLocator {
            turn_id: "turn-1".into(),
            item_id: "native-live".into(),
        }),
    );
    let mut engine_item = f.item(
        "other-id",
        serde_json::from_value(serde_json::json!({
            "type": "command_execution", "input": "engine input", "output": "the whole output"
        }))
        .unwrap(),
    );
    engine_item.title = Some("engine title".into());
    engine_item.status = TurnItemStatus::Failed;
    f.fake.set_read_item("turn-1", "native-live", engine_item);
    let mut got = None;
    for _ in 0..100 {
        match f.get_keyed("live", &format!("k{}", got.is_none())).await {
            Ok(v) => {
                got = v.turn_item;
                break;
            }
            Err(_) => tokio::time::sleep(std::time::Duration::from_millis(50)).await,
        }
    }
    let got = got.expect("read through the live session");
    assert_eq!(got.id.as_str(), "live");
    assert_eq!(got.title.as_deref(), Some("kept title"));
    assert_eq!(got.status, TurnItemStatus::Completed);
    assert!(matches!(got.body,
        TurnItemBody::CommandExecution { input, output: Some(output), output_omitted: None, .. }
            if input == "echo detail" && output == "the whole output"));
}

/// A goat_call is logged with only its target ({path}); expanding it shows the engine's full
/// arguments (lane B 13b; v1's detail view returned the whole input).
#[tokio::test]
async fn the_engines_full_input_replaces_the_logged_target() {
    let f = Fixture::new().await;
    f.host
        .command(ClientFrame::SendInput {
            req_id: "go".into(),
            client_request_id: "go".into(),
            thread_id: f.thread.clone(),
            text: "go".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
        })
        .await
        .unwrap();
    let logged: TurnItemBody = serde_json::from_value(serde_json::json!({
        "type": "dynamic_tool", "toolName": "goat.goat_call", "input": {"path": "html.render"}, "outputOmitted": true
    }))
    .unwrap();
    f.append(
        f.item("call", logged),
        Some(EngineItemLocator {
            turn_id: "turn-1".into(),
            item_id: "native-call".into(),
        }),
    );
    let full_input =
        serde_json::json!({"path": "html.render", "args": {"title": "Report", "height": 240}});
    f.fake.set_read_item(
        "turn-1",
        "native-call",
        f.item(
            "call",
            serde_json::from_value(serde_json::json!({
                "type": "dynamic_tool", "toolName": "goat.goat_call", "input": full_input, "output": {"status": "ok"}
            }))
            .unwrap(),
        ),
    );
    let mut got = None;
    for n in 0..100 {
        match f.get_keyed("call", &format!("k{n}")).await {
            Ok(v) => {
                got = v.turn_item;
                break;
            }
            Err(_) => tokio::time::sleep(std::time::Duration::from_millis(50)).await,
        }
    }
    let Some(TurnItemBody::DynamicTool { input, output, .. }) = got.map(|i| i.body) else {
        panic!("dynamic tool read through the live session")
    };
    assert_eq!(input, full_input);
    assert_eq!(output, Some(serde_json::json!({"status": "ok"})));
}

/// Shared setup for the goat_call read cases: a live session and a call logged with its target.
async fn goat_call_read(engine_body: serde_json::Value) -> TurnItemBody {
    let f = Fixture::new().await;
    f.host
        .command(ClientFrame::SendInput {
            req_id: "go".into(),
            client_request_id: "go".into(),
            thread_id: f.thread.clone(),
            text: "go".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
        })
        .await
        .unwrap();
    let logged: TurnItemBody = serde_json::from_value(serde_json::json!({
        "type": "dynamic_tool", "toolName": "goat.goat_call", "input": {"path": "html.render"}, "outputOmitted": true
    }))
    .unwrap();
    f.append(
        f.item("call", logged),
        Some(EngineItemLocator {
            turn_id: "turn-1".into(),
            item_id: "native-call".into(),
        }),
    );
    f.fake.set_read_item(
        "turn-1",
        "native-call",
        f.item("call", serde_json::from_value(engine_body).unwrap()),
    );
    for n in 0..100 {
        if let Ok(v) = f.get_keyed("call", &format!("k{n}")).await {
            return v.turn_item.unwrap().body;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("no live session read")
}

/// An engine read without arguments keeps the logged target.
#[tokio::test]
async fn an_engine_read_without_input_keeps_the_logged_target() {
    let body = goat_call_read(serde_json::json!({
        "type": "dynamic_tool", "toolName": "goat.goat_call", "input": null, "output": {"status": "ok"}
    }))
    .await;
    let TurnItemBody::DynamicTool { input, .. } = body else {
        panic!("dynamic tool")
    };
    assert_eq!(input, serde_json::json!({"path": "html.render"}));
}

/// Arguments and output share one 256 KiB budget (lane E): both large still fit in it.
#[tokio::test]
async fn arguments_and_output_share_the_detail_budget() {
    let big = "a".repeat(200 * 1024);
    let body = goat_call_read(serde_json::json!({
        "type": "dynamic_tool", "toolName": "goat.goat_call",
        "input": {"path": "html.render", "args": {"html": big}}, "output": big
    }))
    .await;
    let TurnItemBody::DynamicTool { input, output, .. } = body else {
        panic!("dynamic tool")
    };
    let size = |v: &serde_json::Value| v.as_str().map_or_else(|| v.to_string().len(), str::len);
    let total = size(&input) + size(&output.unwrap());
    assert!(total <= 256 * 1024, "{total}");
    assert!(
        input
            .as_str()
            .is_some_and(|s| s.ends_with("output truncated for transport"))
    );
}

/// Run one message so the card gets an engine session pointer, then wait (bounded) until the
/// idle stop has ended that session: the thread now has no live session.
async fn run_then_stop(f: &Fixture) {
    f.host
        .command(ClientFrame::SendInput {
            req_id: "go".into(),
            client_request_id: "go".into(),
            thread_id: f.thread.clone(),
            text: "go".into(),
            mode: goat2_contracts::InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
        })
        .await
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let stopped = f.fake.calls().iter().any(|call| {
            matches!(call, goat2_host::engine::fake::FakeCall::Shutdown { thread_id } if *thread_id == f.thread)
        });
        let pointer = f
            .host
            .store()
            .card(&f.thread)
            .and_then(|c| c.engine_ref)
            .is_some();
        if stopped && pointer {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the session never stopped"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

fn idle_stop(opts: &mut HostOptions) {
    opts.idle_stop = std::time::Duration::from_millis(50);
}

fn omitted_command(f: &Fixture, id: &str, native: &str) {
    let logged: TurnItemBody = serde_json::from_value(serde_json::json!({
        "type": "command_execution", "input": "echo detail", "output": "full output"
    }))
    .unwrap();
    f.append(
        f.item(id, logged),
        Some(EngineItemLocator {
            turn_id: "turn-1".into(),
            item_id: native.into(),
        }),
    );
}

fn engine_command(f: &Fixture, output: &str) -> TurnItem {
    let mut item = f.item(
        "engine-id",
        serde_json::from_value(serde_json::json!({
            "type": "command_execution", "input": "engine input", "output": output
        }))
        .unwrap(),
    );
    item.title = Some("engine title".into());
    item.status = TurnItemStatus::Failed;
    item
}

/// No live session: the thread's own provider re-reads the item from the engine's record (owner
/// decision ac9b0022) with the card's engine pointer and workspace; identity, status and title
/// stay the log's, as for a live read.
#[tokio::test]
async fn omitted_output_without_a_session_is_read_through_the_provider() {
    let f = Fixture::with(idle_stop).await;
    run_then_stop(&f).await;
    omitted_command(&f, "old", "native-old");
    f.fake.set_factory_read_item(
        "turn-1",
        "native-old",
        engine_command(&f, "the whole output"),
    );
    let got = f.get("old").await.unwrap().turn_item.unwrap();
    assert_eq!(got.id.as_str(), "old");
    assert_eq!(got.title.as_deref(), Some("kept title"));
    assert_eq!(got.status, TurnItemStatus::Completed);
    assert!(matches!(got.body,
        TurnItemBody::CommandExecution { input, output: Some(output), output_omitted: None, .. }
            if input == "echo detail" && output == "the whole output"));
    let (reads, _) = f.fake.factory_reads();
    let card = f.host.store().card(&f.thread).unwrap();
    assert_eq!(reads.len(), 1);
    assert_eq!(reads[0].thread_id, f.thread);
    assert_eq!(Some(&reads[0].engine_ref), card.engine_ref.as_ref());
    assert_eq!(reads[0].locator.item_id.as_str(), "native-old");
    assert_eq!(reads[0].cwd.as_deref(), Some("/tmp"));
}

/// The session-free read is bounded like a live one (256 KiB detail limit).
#[tokio::test]
async fn a_session_free_read_is_bounded() {
    let f = Fixture::with(idle_stop).await;
    run_then_stop(&f).await;
    omitted_command(&f, "big", "native-big");
    f.fake.set_factory_read_item(
        "turn-1",
        "native-big",
        engine_command(&f, &"y".repeat(600 * 1024)),
    );
    let Some(TurnItemBody::CommandExecution {
        output: Some(output),
        ..
    }) = f.get("big").await.unwrap().turn_item.map(|i| i.body)
    else {
        panic!("command item")
    };
    assert!(output.len() <= 256 * 1024, "{}", output.len());
    assert!(output.ends_with("output truncated for transport"));
}

/// An engine that cannot read without a session, or a read past the deadline, answers
/// not_available (retryable), never an error that reads as lost data.
#[tokio::test]
async fn an_unsupported_or_slow_session_free_read_is_not_available() {
    let f = Fixture::with(|opts| {
        idle_stop(opts);
        opts.item_read_deadline = std::time::Duration::from_secs(1);
    })
    .await;
    run_then_stop(&f).await;
    omitted_command(&f, "none", "native-none");
    assert_eq!(f.get("none").await.unwrap_err().reason, "not_available");
    omitted_command(&f, "slow", "native-slow");
    f.fake
        .set_factory_read_item("turn-1", "native-slow", engine_command(&f, "late"));
    f.fake
        .set_factory_read_delay(std::time::Duration::from_secs(5));
    let started = std::time::Instant::now();
    let err = f.get("slow").await.unwrap_err();
    assert_eq!(err.reason, "not_available");
    assert!(err.message.contains("took too long"), "{}", err.message);
    assert!(started.elapsed() < std::time::Duration::from_secs(30));
    // The timed-out read was dropped with its slot: a retry reads again at once.
    f.fake.set_factory_read_delay(std::time::Duration::ZERO);
    assert!(f.get("slow").await.is_ok());
}

/// At most two session-free reads run at once host-wide; the rest wait for a slot.
#[tokio::test]
async fn session_free_reads_run_at_most_two_at_once() {
    let f = Fixture::with(idle_stop).await;
    run_then_stop(&f).await;
    for i in 0..5 {
        let native = format!("native-{i}");
        omitted_command(&f, &format!("item-{i}"), &native);
        f.fake
            .set_factory_read_item("turn-1", &native, engine_command(&f, "out"));
    }
    f.fake
        .set_factory_read_delay(std::time::Duration::from_millis(100));
    let gets = (0..5).map(|i| {
        let f = &f;
        async move { f.get(&format!("item-{i}")).await }
    });
    for got in futures_util::future::join_all(gets).await {
        assert!(got.is_ok(), "{got:?}");
    }
    let (reads, peak) = f.fake.factory_reads();
    assert_eq!(reads.len(), 5);
    assert_eq!(peak, 2);
}

/// A machine whose pressure readings the test sets.
#[derive(Debug, Default)]
struct Scripted(std::sync::Mutex<goat2_host::pressure::Sample>);

impl goat2_host::pressure::Sampler for Scripted {
    fn sample(&self) -> goat2_host::pressure::Sample {
        self.0.lock().unwrap().clone()
    }
}

async fn wait_for_level(host: &Host, level: goat2_host::pressure::Level) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while host.pressure().level != level {
        assert!(
            std::time::Instant::now() < deadline,
            "pressure never reached {level:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

/// While host pressure is critical, a session-free read starts no helper and answers
/// not_available; once it clears, the same read goes through.
#[tokio::test]
async fn no_session_free_read_while_host_pressure_is_critical() {
    use goat2_host::pressure::{Level, Sample, Settings};
    let calm = Sample {
        load_per_core: Some(0.2),
        memory_free_ratio: Some(0.5),
        ..Sample::default()
    };
    let machine = Arc::new(Scripted(std::sync::Mutex::new(calm.clone())));
    let sampler = machine.clone();
    let f = Fixture::with(move |opts| {
        idle_stop(opts);
        opts.pressure_sampler = Some(sampler);
        opts.pressure_interval = std::time::Duration::from_millis(20);
        opts.pressure_settings = Settings {
            sustain: std::time::Duration::from_millis(1),
            recover: std::time::Duration::from_millis(1),
            ..Settings::default()
        };
    })
    .await;
    run_then_stop(&f).await;
    omitted_command(&f, "busy", "native-busy");
    f.fake
        .set_factory_read_item("turn-1", "native-busy", engine_command(&f, "out"));
    *machine.0.lock().unwrap() = Sample {
        load_per_core: Some(0.2),
        memory_free_ratio: Some(0.01),
        ..Sample::default()
    };
    wait_for_level(&f.host, Level::Critical).await;
    let err = f.get("busy").await.unwrap_err();
    assert_eq!(err.reason, "not_available");
    assert!(f.fake.factory_reads().0.is_empty());
    *machine.0.lock().unwrap() = calm;
    wait_for_level(&f.host, Level::Ok).await;
    assert!(f.get("busy").await.is_ok());
}
