//! Host-level tests of bot waits: registration, polling, wakes and their fences.

use crate::bot::HostBots as _;
use std::fs;

use super::*;
use crate::api::{BotCancelWaitArgs, BotListWaitsArgs, BotWaitUntilArgs};
use goat2_contracts::{ClientFrame, InputMode, ThreadKind};
use std::sync::Arc;

mod delivery_tests;
mod url_tests;

static FINISH_FAKE: std::sync::Mutex<Option<Arc<crate::engine::fake::FakeEngine>>> =
    std::sync::Mutex::new(None);

fn finish_run_while_wake_holds_fence(host: &Host, thread: &ThreadId) {
    let fake = FINISH_FAKE.lock().unwrap().as_ref().unwrap().clone();
    assert!(fake.finish_turn(thread, "finished"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !host
        .runtime_of(thread)
        .is_some_and(|runtime| runtime.stopping)
    {
        assert!(
            std::time::Instant::now() < deadline,
            "actor did not reach its run fence"
        );
        std::thread::yield_now();
    }
}

async fn fixture(dir: &Path) -> (Host, Caller) {
    let (host, caller, _) = fixture_with_fake(dir).await;
    (host, caller)
}

async fn fixture_with_fake(dir: &Path) -> (Host, Caller, Arc<crate::engine::fake::FakeEngine>) {
    let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
    let fake = Arc::new(crate::engine::fake::FakeEngine::new(
        crate::engine::fake::FakeScript {
            auto_finish: false,
            ..Default::default()
        },
    ));
    let host = Host::open(
        {
            let mut opts =
                crate::core::HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into());
            opts.bot_runtime = Some(crate::BotService::FACTORY);
            opts
        },
        Arc::new(store),
        fake.clone(),
        crate::stall::StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    let bot = host.bots_snapshot()[0].clone();
    crate::api::WsHost::command(
        &host,
        ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "r".into(),
            client_request_id: "input".into(),
            thread_id: bot.session_thread_id.clone(),
            text: "test".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        },
    )
    .await
    .unwrap();
    let card = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let card = host.store().card(&bot.session_thread_id).unwrap();
            if card.active_run_id.is_some() {
                break card;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("run started");
    let caller = Caller {
        thread_id: card.id,
        run_id: card.active_run_id.unwrap(),
        process_generation: 0,
        kind: ThreadKind::Bot,
    };
    (host, caller, fake)
}
fn args(path: &Path, key: Option<&str>) -> BotWaitUntilArgs {
    BotWaitUntilArgs {
        condition: WaitCondition::FileExists {
            path: path.to_string_lossy().into_owned(),
        },
        ttl_seconds: None,
        label: None,
        client_request_id: key.map(str::to_owned),
    }
}
fn value(result: SurfaceResult) -> serde_json::Value {
    match result {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("unexpected {other:?}"),
    }
}
fn reason(result: SurfaceResult) -> String {
    match result {
        SurfaceResult::Error { error } => error.reason,
        other => panic!("unexpected {other:?}"),
    }
}
async fn mock_server() -> (
    String,
    Arc<std::sync::Mutex<String>>,
    tokio::task::JoinHandle<()>,
) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let reply = Arc::new(std::sync::Mutex::new(response("200 OK", "", "absent")));
    let shared = reply.clone();
    let task = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let shared = shared.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 4096];
                if stream.read(&mut buf).await.is_ok() {
                    let response = shared.lock().unwrap().clone();
                    let _ = stream.write_all(response.as_bytes()).await;
                }
            });
        }
    });
    (format!("http://{addr}/"), reply, task)
}

fn response(status: &str, headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn url_args(url: String, missing: bool) -> BotWaitUntilArgs {
    let condition = if missing {
        WaitCondition::UrlMissing {
            url,
            text: "needle".into(),
        }
    } else {
        WaitCondition::UrlContains {
            url,
            text: "needle".into(),
        }
    };
    BotWaitUntilArgs {
        condition,
        ttl_seconds: None,
        label: None,
        client_request_id: None,
    }
}

fn fill_outbox(host: &Host, caller: &Caller) {
    let bot = host.bots_snapshot()[0].clone();
    let mut state = host.bot_services().waits.lock().unwrap();
    state.fence_refused = true;
    for i in 0..MAX_PENDING_WAKES {
        state.pending.push(PendingWake {
            wait_id: format!("fill-{i}"),
            bot_id: bot.bot_id.clone(),
            thread: caller.thread_id.clone(),
            reason: "matched".into(),
            kind: "file_exists".into(),
            target: String::new(),
            label: None,
            attempts: 0,
            next_attempt_at: (chrono::Utc::now() + chrono::Duration::days(2)).to_rfc3339(),
            fired_at: None,
            legacy_identity: None,
        });
    }
}
fn assert_next_poll(host: &Host, now: Now, seconds: i64) {
    let state = host.bot_services().waits.lock().unwrap();
    let next = chrono::DateTime::parse_from_rfc3339(&state.entries[0].next_poll_at).unwrap();
    assert_eq!(
        (next.with_timezone(&chrono::Utc) - now).num_seconds(),
        seconds
    );
}
#[tokio::test]
async fn already_idempotency_cancel_and_quota() {
    let dir = tempfile::tempdir().unwrap();
    let (host, caller) = fixture(dir.path()).await;
    let existing = dir.path().join("existing");
    fs::write(&existing, b"x").unwrap();
    let result = value(wait_until(&host, &caller, args(&existing, None)).await);
    assert_eq!(result["state"], "already");
    assert!(host.bot_services().waits.lock().unwrap().entries.is_empty());
    assert!(!dir.path().join("bot-waits.json").exists());
    let missing = dir.path().join("missing");
    for ttl in [59, 168 * 3600 + 1] {
        let mut invalid = args(&missing, None);
        invalid.ttl_seconds = Some(ttl);
        assert_eq!(
            reason(wait_until(&host, &caller, invalid).await),
            "invalid_argument"
        );
    }
    if let Some(home) = std::env::var_os("HOME") {
        let protected = Path::new(&home).join(".ssh/id_rsa");
        assert_eq!(
            reason(wait_until(&host, &caller, args(&protected, None)).await),
            "not_allowed"
        );
    }
    let first = value(wait_until(&host, &caller, args(&missing, Some("one"))).await);
    let second = value(wait_until(&host, &caller, args(&missing, Some("one"))).await);
    assert_eq!(first["waitId"], second["waitId"]);
    for i in 0..9 {
        assert_eq!(
            value(wait_until(&host, &caller, args(&missing, Some(&format!("other-{i}")))).await)["state"],
            "watching"
        );
    }
    assert_eq!(
        reason(wait_until(&host, &caller, args(&missing, Some("overflow"))).await),
        "quota_exceeded"
    );
    let wait_id = first["waitId"].as_str().unwrap().to_owned();
    let cancelled = value(cancel_wait(
        &host,
        &caller,
        BotCancelWaitArgs {
            wait_id: wait_id.clone(),
            client_request_id: None,
        },
    ));
    assert_eq!(cancelled["cancelled"], true);
    assert_eq!(
        reason(cancel_wait(
            &host,
            &caller,
            BotCancelWaitArgs {
                wait_id: wait_id.clone(),
                client_request_id: None
            }
        )),
        "not_found"
    );
    let stored = fs::read_to_string(dir.path().join("bot-waits.json")).unwrap();
    assert!(!stored.contains(&wait_id));
    assert_eq!(
        value(list_waits(&host, &caller, BotListWaitsArgs {}))["waits"]
            .as_array()
            .unwrap()
            .len(),
        9
    );
    host.shutdown().await;
}

#[tokio::test]
async fn archive_race_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let (host, caller) = fixture(dir.path()).await;
    host.bot_services().waits.lock().unwrap().race_hook = Some(|host| {
        host.test_lock_bots().unwrap()[0].archived_at = Some("2026-01-01T00:00:00Z".into());
    });
    assert_eq!(
        reason(wait_until(&host, &caller, args(&dir.path().join("missing"), None)).await),
        "state_changed"
    );
    assert!(host.bot_services().waits.lock().unwrap().entries.is_empty());
    host.shutdown().await;
}

#[tokio::test]
async fn quota_race_is_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let (host, caller) = fixture(dir.path()).await;
    let missing = dir.path().join("missing");
    value(wait_until(&host, &caller, args(&missing, Some("seed"))).await);
    host.bot_services().waits.lock().unwrap().race_hook = Some(|host| {
        let mut state = host.bot_services().waits.lock().unwrap();
        let seed = state.entries[0].clone();
        for i in 0..9 {
            let mut entry = seed.clone();
            entry.wait_id = format!("raced-{i}");
            entry.idem_key = None;
            state.entries.push(entry);
        }
    });
    assert_eq!(
        reason(wait_until(&host, &caller, args(&missing, Some("raced"))).await),
        "quota_exceeded"
    );
    assert_eq!(host.bot_services().waits.lock().unwrap().entries.len(), 10);
    let stored = fs::read_to_string(dir.path().join("bot-waits.json")).unwrap();
    assert!(!stored.contains("raced-"));
    host.shutdown().await;
}

#[tokio::test]
async fn host_quota_counts_waits_across_bots() {
    let dir = tempfile::tempdir().unwrap();
    let (host, caller) = fixture(dir.path()).await;
    let missing = dir.path().join("missing");
    value(wait_until(&host, &caller, args(&missing, None)).await);
    {
        let mut state = host.bot_services().waits.lock().unwrap();
        let seed = state.entries[0].clone();
        for i in 0..49 {
            let mut entry = seed.clone();
            entry.wait_id = format!("host-{i}");
            entry.bot_id = BotId::new(format!("bot-{}", i / 9));
            state.entries.push(entry);
        }
    }
    assert_eq!(
        reason(wait_until(&host, &caller, args(&missing, None)).await),
        "quota_exceeded"
    );
    host.shutdown().await;
}

#[tokio::test]
async fn worker_is_limited_to_one_wait() {
    use goat2_contracts::{ChildStarted, ItemId, LogEvent, ParentRef};
    let dir = tempfile::tempdir().unwrap();
    let (host, bot_caller) = fixture(dir.path()).await;
    let missing = dir.path().join("missing");
    let bot_wait = value(wait_until(&host, &bot_caller, args(&missing, None)).await);
    let bot_wait_id = bot_wait["waitId"].as_str().unwrap().to_owned();
    let bot_card = host.store().card(&bot_caller.thread_id).unwrap();
    let item = ItemId::new("worker-item");
    let worker = crate::core::commands::create_thread(
        &host,
        None,
        crate::core::commands::NewThread {
            project_id: None,
            kind: ThreadKind::Worker,
            title: "worker".into(),
            bot_id: None,
            parent: Some(ParentRef {
                thread_id: bot_caller.thread_id.clone(),
                by_item_id: item.clone(),
                wake_policy: Default::default(),
            }),
            launched_by: None,
            bot_work_kind: None,
            side_chat_of: None,
            engine: bot_card.engine,
        },
    )
    .unwrap();
    host.append(
        &bot_caller.thread_id,
        vec![LogEvent::ChildStarted(ChildStarted {
            child_thread_id: worker.id.clone(),
            task: "worker".into(),
            by_item_id: item,
        })],
    )
    .unwrap();
    crate::api::WsHost::command(
        &host,
        ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "worker-r".into(),
            client_request_id: "worker-input".into(),
            thread_id: worker.id.clone(),
            text: "test".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        },
    )
    .await
    .unwrap();
    let card = tokio::time::timeout(std::time::Duration::from_secs(10), async {
        loop {
            let card = host.store().card(&worker.id).unwrap();
            if card.active_run_id.is_some() {
                break card;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("worker started");
    let caller = Caller {
        thread_id: card.id,
        run_id: card.active_run_id.unwrap(),
        process_generation: 0,
        kind: ThreadKind::Worker,
    };
    assert_eq!(
        value(wait_until(&host, &caller, args(&missing, None)).await)["state"],
        "watching"
    );
    assert_eq!(
        reason(wait_until(&host, &caller, args(&missing, None)).await),
        "quota_exceeded"
    );
    assert_eq!(
        value(list_waits(&host, &caller, BotListWaitsArgs {}))["waits"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        reason(cancel_wait(
            &host,
            &caller,
            BotCancelWaitArgs {
                wait_id: bot_wait_id.clone(),
                client_request_id: None
            }
        )),
        "not_found"
    );
    let worker_wait = value(list_waits(&host, &caller, BotListWaitsArgs {}))["waits"][0]["waitId"]
        .as_str()
        .unwrap()
        .to_owned();
    host.bot_services().waits.lock().unwrap().fence_refused = true;
    fire(&host, &bot_wait_id, "matched", chrono::Utc::now());
    fire(&host, &worker_wait, "matched", chrono::Utc::now());
    let worker_view = value(list_waits(&host, &caller, BotListWaitsArgs {}));
    let bot_view = value(list_waits(&host, &bot_caller, BotListWaitsArgs {}));
    assert_eq!(worker_view["pendingWakes"], 1);
    assert_eq!(worker_view["pendingWakeDetails"][0]["waitId"], worker_wait);
    assert_eq!(bot_view["pendingWakes"], 2);
    host.shutdown().await;
}

#[tokio::test]
async fn matched_wait_is_durable_while_fenced() {
    let dir = tempfile::tempdir().unwrap();
    let (host, caller) = fixture(dir.path()).await;
    let missing = dir.path().join("later");
    let wait = value(wait_until(&host, &caller, args(&missing, None)).await);
    let id = wait["waitId"].as_str().unwrap().to_owned();
    host.bot_services().waits.lock().unwrap().fence_refused = true;
    fs::write(&missing, b"ready").unwrap();
    let now = chrono::Utc::now() + chrono::Duration::seconds(10);
    tick_once(&host, now).await;
    let persisted_wake = {
        let state = host.bot_services().waits.lock().unwrap();
        assert!(state.entries.is_empty());
        assert_eq!(state.pending.len(), 1);
        assert_eq!(state.pending[0].reason, "matched");
        assert_eq!(state.pending[0].attempts, 1);
        state.pending[0].clone()
    };
    assert!(
        fs::read_to_string(dir.path().join("bot-waits.json"))
            .unwrap()
            .contains(&id)
    );
    host.bot_services().waits.lock().unwrap().fence_refused = false;
    tick_once(&host, now + chrono::Duration::minutes(2)).await;
    // Simulate a crash after input acceptance but before removing the durable outbox row.
    {
        let mut state = host.bot_services().waits.lock().unwrap();
        assert!(state.pending.is_empty());
        state.pending.push(persisted_wake);
        save(&dir.path().join("bot-waits.json"), &state).unwrap();
    }
    tick_once(&host, now + chrono::Duration::minutes(3)).await;
    assert!(host.bot_services().waits.lock().unwrap().pending.is_empty());
    let key = format!("bot-wait:{id}:matched");
    let count = host.store().read_after(&caller.thread_id, 0).unwrap().into_iter().filter(|line| matches!(&line.event, goat2_contracts::LogEvent::InputAccepted(a) if a.client_request_id == key)).count();
    assert_eq!(count, 1);
    host.shutdown().await;
}

#[tokio::test]
async fn human_input_with_same_key_does_not_hide_system_wake() {
    let dir = tempfile::tempdir().unwrap();
    let (host, caller) = fixture(dir.path()).await;
    let path = dir.path().join("later");
    let wait = value(wait_until(&host, &caller, args(&path, None)).await);
    let key = format!("bot-wait:{}:matched", wait["waitId"].as_str().unwrap());
    crate::api::WsHost::command(
        &host,
        ClientFrame::SendInput {
            machine: None,
            context_records: None,
            req_id: "collision".into(),
            client_request_id: key.clone(),
            thread_id: caller.thread_id.clone(),
            text: "human input".into(),
            mode: InputMode::Followup,
            attachments: None,
            workspace_strategy: None,
            expected_pool_owner: None,
            model_override: None,
            quoted_message: None,
        },
    )
    .await
    .unwrap();
    fs::write(&path, b"ready").unwrap();
    tick_once(&host, chrono::Utc::now() + chrono::Duration::seconds(10)).await;
    let system_count = host.store().read_after(&caller.thread_id, 0).unwrap().into_iter().filter(|line| matches!(&line.event, goat2_contracts::LogEvent::InputAccepted(a) if a.client_request_id == key && matches!(a.from, goat2_contracts::InputSource::System))).count();
    assert_eq!(system_count, 1);
    host.shutdown().await;
}

#[tokio::test]
async fn ui_hooks_list_filter_and_cancel_active_waits_with_persistence() {
    let dir = tempfile::tempdir().unwrap();
    let (host, caller) = fixture(dir.path()).await;
    let path = dir.path().join("deploy.flag");
    let created = value(
        wait_until(
            &host,
            &caller,
            BotWaitUntilArgs {
                condition: WaitCondition::FileExists {
                    path: path.to_string_lossy().into_owned(),
                },
                ttl_seconds: Some(3600),
                label: Some("Wait for deploy flag".into()),
                client_request_id: Some("ui-hook-wait-1".into()),
            },
        )
        .await,
    );
    let wait_id = created["waitId"].as_str().unwrap().to_owned();

    let all = list_waits_for_ui(&host, None).expect("list all waits");
    assert_eq!(all.waits.len(), 1);
    assert_eq!(all.waits[0].wait_id, wait_id);
    assert_eq!(all.waits[0].kind, "file_exists");
    assert_eq!(all.waits[0].label.as_deref(), Some("Wait for deploy flag"));

    let matched_bot = list_waits_for_ui(&host, Some(&BotId::new("goat"))).expect("filter goat");
    assert_eq!(matched_bot.waits.len(), 1);
    let other_bot = list_waits_for_ui(&host, Some(&BotId::new("other"))).expect("filter other");
    assert!(other_bot.waits.is_empty());

    let cancelled = cancel_wait_for_ui(&host, &wait_id).expect("cancel wait");
    assert!(cancelled.cancelled);
    assert_eq!(cancelled.wait_id, wait_id);

    let after = list_waits_for_ui(&host, None).expect("list after cancel");
    assert!(after.waits.is_empty());
    let reloaded = load(&dir.path().join("bot-waits.json")).expect("reload persisted waits");
    assert!(reloaded.entries.is_empty());

    let missing = cancel_wait_for_ui(&host, &wait_id).expect_err("second cancel must fail");
    assert_eq!(missing.reason, "not_found");
    let blank = cancel_wait_for_ui(&host, "   ").expect_err("blank id must fail");
    assert_eq!(blank.reason, "invalid_request");

    host.shutdown().await;
}
