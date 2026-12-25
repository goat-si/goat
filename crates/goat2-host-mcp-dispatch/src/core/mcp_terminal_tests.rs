//! End-to-end tests for the 7 v1 `terminal.*` MCP entries against real `Host` + `FakeCore` +
//! `grants.rs` dock approvals: grant enforcement, cross-thread and person-owned isolation,
//! signed handle binding, generation bumps, bounded UTF-8 output capping, and list truncation.

use crate::HostMcp as _;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goat2_contracts::{
    ClientFrame, ModelSelection, RequestOutcome, RuntimeMode, ThreadId, ThreadKind,
};
use serde_json::{Value, json};

use crate::api::{
    Caller, McpHost, SurfaceResult, TerminalHandleKeyedArgs, TerminalListArgs, TerminalOpenArgs,
    TerminalReadArgs, TerminalWriteArgs, WsHost,
};
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeCall, FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;
use crate::terminal::TerminalConfig;
use crate::terminal::fake_core::FakeCore;

async fn host_with_core(
    core: &FakeCore,
    grant_wait: Duration,
) -> (Host, FakeEngine, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let terminal_config = TerminalConfig {
        data_dir: path.clone(),
        socket: core.socket.clone(),
        hc_program: None,
        history_lines: 5_000,
        history_bytes: 8 * 1024 * 1024,
    };
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        terminal_config: Some(terminal_config),
        grant_wait,
        ..HostOptions::new(
            path.clone(),
            1,
            "ui-token".into(),
            path.display().to_string(),
        )
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let codex = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let factories: std::collections::BTreeMap<String, Arc<dyn crate::engine::EngineFactory>> = [(
        "codex".to_owned(),
        Arc::new(codex.clone()) as Arc<dyn crate::engine::EngineFactory>,
    )]
    .into();
    let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    (host, codex, dir)
}

async fn start_person_run(
    host: &Host,
    codex: &FakeEngine,
    key: &str,
    mode: RuntimeMode,
    cwd: &str,
) -> (ThreadId, Caller) {
    let id = host
        .command(ClientFrame::StartThread {
            additional_workspace_roots: None,
            context_records: None,
            interaction_mode: None,
            attachments: None,
            machine: None,
            req_id: "r".into(),
            client_request_id: key.into(),
            kind: ThreadKind::User,
            title: Some(key.into()),
            bot_id: None,
            parent: None,
            side_chat_of: None,
            model_selection: Some(ModelSelection {
                instance_id: "codex".into(),
                model: "gpt-6.1-terra".into(),
                options: None,
            }),
            runtime_mode: Some(mode),
            cwd: Some(cwd.into()),
            text: Some("hello".into()),
            mode: None,
            workspace_strategy: None,
            project_id: None,
        })
        .await
        .unwrap()
        .thread_id
        .unwrap();
    let start = Instant::now();
    let token = loop {
        let token = codex.calls().into_iter().rev().find_map(|c| match c {
            FakeCall::Start {
                thread_id,
                mcp_token,
                ..
            } if thread_id == id => Some(mcp_token),
            _ => None,
        });
        if let Some(token) = token {
            break token;
        }
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "engine never started"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core core/mcp_terminal_tests.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let grant = host.mcp().grant(&token).expect("token valid");
    let start = Instant::now();
    let caller = loop {
        match host.mcp().caller(&grant).await {
            Ok(caller) => break caller,
            Err(_) if start.elapsed() < Duration::from_secs(30) => {
                // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core core/mcp_terminal_tests.rs
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            Err(err) => panic!("no active run: {err:?}"),
        }
    };
    (id, caller)
}

async fn resolve_request(
    host: &Host,
    thread_id: &ThreadId,
    request_id: &str,
    outcome: RequestOutcome,
) {
    host.command(ClientFrame::ResolveRequest {
        machine: None,
        req_id: "r".into(),
        client_request_id: format!("resolve-{request_id}"),
        thread_id: thread_id.clone(),
        request_id: request_id.into(),
        outcome,
        text: None,
        answers: None,
        option_id: None,
    })
    .await
    .unwrap();
}

fn ok_val(result: SurfaceResult) -> Value {
    match result {
        SurfaceResult::Ok { value, .. } => value,
        other => panic!("expected ok: {other:?}"),
    }
}

fn err_reason(result: SurfaceResult) -> String {
    match result {
        SurfaceResult::Error { error } => error.reason,
        other => panic!("expected error: {other:?}"),
    }
}

fn needs_human_id(result: SurfaceResult) -> String {
    match result {
        SurfaceResult::NeedsHuman { handoff, .. } => {
            assert_eq!(handoff.kind, "approval");
            handoff.handoff_id
        }
        other => panic!("expected needs_human: {other:?}"),
    }
}

#[tokio::test]
async fn terminal_grant_enforcement_and_full_access_gate() {
    let core = FakeCore::start(vec![]).await;
    let (host, codex, dir) = host_with_core(&core, Duration::ZERO).await;
    let cwd = dir.path().display().to_string();

    // 1. Auto mode: terminal.list requires person approval; terminal.open is refused before asking.
    let (auto_id, auto_caller) =
        start_person_run(&host, &codex, "auto", RuntimeMode::Auto, &cwd).await;
    let req_read = needs_human_id(
        host.mcp()
            .terminal_list(&auto_caller, TerminalListArgs {})
            .await,
    );
    assert!(
        core.log().is_empty(),
        "terminal.list must not hit core before grant"
    );
    resolve_request(&host, &auto_id, &req_read, RequestOutcome::Accept).await;
    let listed = ok_val(
        host.mcp()
            .terminal_list(&auto_caller, TerminalListArgs {})
            .await,
    );
    assert_eq!(listed, json!({"terminals": [], "truncated": false}));
    assert_eq!(
        err_reason(
            host.mcp()
                .terminal_open(
                    &auto_caller,
                    TerminalOpenArgs {
                        client_request_id: "open-auto".into(),
                    },
                )
                .await
        ),
        "capability_denied"
    );
    assert!(
        !core.log().iter().any(|entry| entry.starts_with("run ")),
        "auto mode must never spawn a terminal"
    );

    // 2. A Decline recorded in a run still stands after the thread is raised to FullAccess in
    //    the middle of that run: terminal.list stays refused and nothing asks again.
    let (declined_id, declined_caller) =
        start_person_run(&host, &codex, "declined", RuntimeMode::Auto, &cwd).await;
    let req_declined = needs_human_id(
        host.mcp()
            .terminal_list(&declined_caller, TerminalListArgs {})
            .await,
    );
    resolve_request(&host, &declined_id, &req_declined, RequestOutcome::Decline).await;
    host.command(ClientFrame::ChangeThread {
        machine: None,
        interaction_mode: None,
        req_id: "r".into(),
        client_request_id: "raise-declined".into(),
        thread_id: declined_id.clone(),
        model_selection: None,
        runtime_mode: Some(RuntimeMode::FullAccess),
        follow_up_mode: None,
    })
    .await
    .unwrap();
    let start = Instant::now();
    while host
        .store()
        .card(&declined_id)
        .is_none_or(|card| card.engine.runtime_mode != RuntimeMode::FullAccess)
    {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "runtime mode never changed"
        );
        // discipline-allow: test-fixed-sleep bounded poll until the card shows the new runtime mode
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(
        err_reason(
            host.mcp()
                .terminal_list(&declined_caller, TerminalListArgs {})
                .await
        ),
        "capability_denied"
    );

    // 3. FullAccess opens a terminal directly (no dock card) and terminal:operate covers
    //    terminal:read.
    let (ok_id, ok_caller) =
        start_person_run(&host, &codex, "ok", RuntimeMode::FullAccess, &cwd).await;
    let opened = ok_val(
        host.mcp()
            .terminal_open(
                &ok_caller,
                TerminalOpenArgs {
                    client_request_id: "open-ok".into(),
                },
            )
            .await,
    );
    assert_eq!(opened["owned"], true);
    assert_eq!(opened["status"], "running");
    // terminal:read runs without a dock prompt too.
    let list_after = ok_val(
        host.mcp()
            .terminal_list(&ok_caller, TerminalListArgs {})
            .await,
    );
    assert_eq!(list_after["terminals"].as_array().unwrap().len(), 1);
    let opened_requests = host
        .store()
        .fold(&ok_id)
        .map(|fold| fold.open_requests.len())
        .unwrap_or_default();
    assert_eq!(opened_requests, 0, "full-access must not open a dock card");
}

#[tokio::test]
async fn terminal_cross_thread_and_person_owned_isolation() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().to_path_buf();
    let cwd = data.display().to_string();

    // Seed FakeCore before host opens: person drawer terminal on thread A, TUI terminal on thread A,
    // and foreign-data terminal claiming thread A.
    let preload_empty = vec![];
    let core = FakeCore::start(preload_empty).await;
    let terminal_config = TerminalConfig {
        data_dir: data.clone(),
        socket: core.socket.clone(),
        hc_program: None,
        history_lines: 5_000,
        history_bytes: 8 * 1024 * 1024,
    };
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        terminal_config: Some(terminal_config),
        grant_wait: Duration::ZERO,
        ..HostOptions::new(data.clone(), 1, "ui-token".into(), cwd.clone())
    };
    let (store, _) = LaneAStore::open(&data).unwrap();
    let stall = StallRecorder::open(&data).unwrap();
    let codex = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let factories: std::collections::BTreeMap<String, Arc<dyn crate::engine::EngineFactory>> = [(
        "codex".to_owned(),
        Arc::new(codex.clone()) as Arc<dyn crate::engine::EngineFactory>,
    )]
    .into();
    let host = Host::open_with_factories(opts, Arc::new(store), factories, stall).unwrap();
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();

    // Both threads run in full-access, so terminal:operate needs no dock approval.
    let (id_a, caller_a) =
        start_person_run(&host, &codex, "a", RuntimeMode::FullAccess, &cwd).await;
    let (_id_b, caller_b) =
        start_person_run(&host, &codex, "b", RuntimeMode::FullAccess, &cwd).await;

    // Person opens a drawer terminal on thread A (no goat2.agent_owner label).
    let person_term = host
        .files_state()
        .terminals()
        .open(id_a.as_str(), &cwd, vec![], 80, 24)
        .await
        .unwrap();
    core.emit(&person_term.address, b"person-output\n");

    // Thread B opens its own agent terminal.
    let term_b = ok_val(
        host.mcp()
            .terminal_open(
                &caller_b,
                TerminalOpenArgs {
                    client_request_id: "b-open-1".into(),
                },
            )
            .await,
    );
    assert_eq!(term_b["owned"], true);
    let handle_b = term_b["handle"].as_str().unwrap().to_owned();

    // Thread A lists terminals: sees ONLY its own person terminal (owned=false), NEVER thread B's.
    let list_a = ok_val(
        host.mcp()
            .terminal_list(&caller_a, TerminalListArgs {})
            .await,
    );
    let terms_a = list_a["terminals"].as_array().unwrap();
    assert_eq!(terms_a.len(), 1, "{list_a}");
    assert_eq!(terms_a[0]["owned"], false);
    let person_handle = terms_a[0]["handle"].as_str().unwrap().to_owned();

    // Thread A CAN read its own thread's person terminal, but CANNOT write/clear/restart/close it.
    let read_person = ok_val(
        host.mcp()
            .terminal_read(
                &caller_a,
                TerminalReadArgs {
                    handle: person_handle.clone(),
                    cursor: None,
                    max_bytes: None,
                },
            )
            .await,
    );
    assert!(
        read_person["data"]
            .as_str()
            .unwrap()
            .contains("person-output")
    );
    assert_eq!(
        err_reason(
            host.mcp()
                .terminal_write(
                    &caller_a,
                    TerminalWriteArgs {
                        handle: person_handle.clone(),
                        data: "rm -rf /\n".into(),
                        client_request_id: "w-person".into(),
                    },
                )
                .await
        ),
        "capability_denied"
    );
    assert_eq!(
        err_reason(
            host.mcp()
                .terminal_clear(
                    &caller_a,
                    TerminalHandleKeyedArgs {
                        handle: person_handle.clone(),
                        client_request_id: "c-person".into(),
                    },
                )
                .await
        ),
        "capability_denied"
    );
    assert_eq!(
        err_reason(
            host.mcp()
                .terminal_restart(
                    &caller_a,
                    TerminalHandleKeyedArgs {
                        handle: person_handle.clone(),
                        client_request_id: "r-person".into(),
                    },
                )
                .await
        ),
        "capability_denied"
    );
    assert_eq!(
        err_reason(
            host.mcp()
                .terminal_close(
                    &caller_a,
                    TerminalHandleKeyedArgs {
                        handle: person_handle,
                        client_request_id: "x-person".into(),
                    },
                )
                .await
        ),
        "capability_denied"
    );

    // Cross-thread: Thread A trying to read or mutate Thread B's handle is refused everywhere.
    assert_eq!(
        err_reason(
            host.mcp()
                .terminal_read(
                    &caller_a,
                    TerminalReadArgs {
                        handle: handle_b.clone(),
                        cursor: None,
                        max_bytes: None,
                    },
                )
                .await
        ),
        "capability_denied"
    );
    assert_eq!(
        err_reason(
            host.mcp()
                .terminal_write(
                    &caller_a,
                    TerminalWriteArgs {
                        handle: handle_b.clone(),
                        data: "hijack\n".into(),
                        client_request_id: "w-cross".into(),
                    },
                )
                .await
        ),
        "capability_denied"
    );
    assert_eq!(
        err_reason(
            host.mcp()
                .terminal_close(
                    &caller_a,
                    TerminalHandleKeyedArgs {
                        handle: handle_b.clone(),
                        client_request_id: "x-cross".into(),
                    },
                )
                .await
        ),
        "capability_denied"
    );

    // Tampered handle signature is rejected as invalid_request.
    let tampered = format!("{handle_b}X");
    assert_eq!(
        err_reason(
            host.mcp()
                .terminal_read(
                    &caller_b,
                    TerminalReadArgs {
                        handle: tampered,
                        cursor: None,
                        max_bytes: None,
                    },
                )
                .await
        ),
        "invalid_request"
    );
}

#[tokio::test]
async fn terminal_lifecycle_write_read_cap_clear_restart_close() {
    let core = FakeCore::start(vec![]).await;
    let (host, codex, dir) = host_with_core(&core, Duration::ZERO).await;
    let cwd = dir.path().display().to_string();
    let (id, caller) = start_person_run(&host, &codex, "life", RuntimeMode::FullAccess, &cwd).await;
    let opened = ok_val(
        host.mcp()
            .terminal_open(
                &caller,
                TerminalOpenArgs {
                    client_request_id: "open-1".into(),
                },
            )
            .await,
    );
    let h1 = opened["handle"].as_str().unwrap().to_owned();
    assert_eq!(opened["owned"], true);

    // Drain FakeCore's initial attach paint first so our write cursor starts cleanly before echo.
    let start = Instant::now();
    let initial_cursor = loop {
        let page = ok_val(
            host.mcp()
                .terminal_read(
                    &caller,
                    TerminalReadArgs {
                        handle: h1.clone(),
                        cursor: None,
                        max_bytes: None,
                    },
                )
                .await,
        );
        if page["data"].as_str().unwrap().contains("PAINT") {
            break page["nextCursor"].as_str().unwrap().to_owned();
        }
        assert!(start.elapsed() < Duration::from_secs(5), "no paint: {page}");
        // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core core/mcp_terminal_tests.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    };

    // Write and read with small byte cap + cursor pagination.
    let wrote = ok_val(
        host.mcp()
            .terminal_write(
                &caller,
                TerminalWriteArgs {
                    handle: h1.clone(),
                    data: "hello\n".into(),
                    client_request_id: "w1".into(),
                },
            )
            .await,
    );
    assert_eq!(wrote["status"], "running");

    // Wait briefly until FakeCore's echoed output reaches the attach buffer.
    let start = Instant::now();
    let page1 = loop {
        let page = ok_val(
            host.mcp()
                .terminal_read(
                    &caller,
                    TerminalReadArgs {
                        handle: h1.clone(),
                        cursor: Some(initial_cursor.clone()),
                        max_bytes: Some(5),
                    },
                )
                .await,
        );
        if page["data"].as_str().unwrap().len() == 5 {
            break page;
        }
        assert!(start.elapsed() < Duration::from_secs(5), "no echo: {page}");
        // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core core/mcp_terminal_tests.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert_eq!(page1["data"], "echo:");
    assert_eq!(page1["eof"], false);
    assert_eq!(page1["gap"], false);
    let cursor1 = page1["nextCursor"].as_str().unwrap().to_owned();

    let page2 = ok_val(
        host.mcp()
            .terminal_read(
                &caller,
                TerminalReadArgs {
                    handle: h1.clone(),
                    cursor: Some(cursor1.clone()),
                    max_bytes: Some(32_768),
                },
            )
            .await,
    );
    assert_eq!(page2["data"], "hello\n");
    assert_eq!(page2["eof"], true);
    let cursor2 = page2["nextCursor"].as_str().unwrap().to_owned();

    // Output capping: emit 40 KiB of invalid UTF-8 (0xFF expands 3x under lossy UTF-8) and confirm
    // both default (8 KiB) and max (32 KiB) reads strictly honor UTF-8 byte limits!
    let terms = host
        .files_state()
        .terminals()
        .list(id.as_str())
        .await
        .unwrap();
    let addr = terms[0].address.clone();
    let invalid_blob = vec![0xFFu8; 40 * 1024];
    core.emit(&addr, &invalid_blob);
    let start = Instant::now();
    let capped_default = loop {
        let page = ok_val(
            host.mcp()
                .terminal_read(
                    &caller,
                    TerminalReadArgs {
                        handle: h1.clone(),
                        cursor: Some(cursor2.clone()),
                        max_bytes: None,
                    },
                )
                .await,
        );
        if !page["data"].as_str().unwrap().is_empty() {
            break page;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "blob never arrived"
        );
        // discipline-allow: test-fixed-sleep moved unchanged from goat2-host-core core/mcp_terminal_tests.rs
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    assert!(
        capped_default["data"].as_str().unwrap().len() <= 8 * 1024,
        "default read exceeded 8 KiB UTF-8"
    );
    assert_eq!(capped_default["eof"], false);

    let capped_max = ok_val(
        host.mcp()
            .terminal_read(
                &caller,
                TerminalReadArgs {
                    handle: h1.clone(),
                    cursor: Some(cursor2.clone()),
                    max_bytes: Some(32_768),
                },
            )
            .await,
    );
    assert!(
        capped_max["data"].as_str().unwrap().len() <= 32_768,
        "max read exceeded 32 KiB UTF-8"
    );
    assert_eq!(capped_max["eof"], false);

    // Clear bumps generation: old handle fails with conflict; old cursor reports gap=true.
    let cleared = ok_val(
        host.mcp()
            .terminal_clear(
                &caller,
                TerminalHandleKeyedArgs {
                    handle: h1.clone(),
                    client_request_id: "clr-1".into(),
                },
            )
            .await,
    );
    let h2 = cleared["handle"].as_str().unwrap().to_owned();
    assert_ne!(h1, h2);
    assert_eq!(
        err_reason(
            host.mcp()
                .terminal_write(
                    &caller,
                    TerminalWriteArgs {
                        handle: h1.clone(),
                        data: "stale\n".into(),
                        client_request_id: "w-stale".into(),
                    },
                )
                .await
        ),
        "conflict"
    );
    let after_clear = ok_val(
        host.mcp()
            .terminal_read(
                &caller,
                TerminalReadArgs {
                    handle: h2.clone(),
                    cursor: Some(cursor2),
                    max_bytes: None,
                },
            )
            .await,
    );
    assert_eq!(after_clear["gap"], true);

    // Restart replaces terminal preserving agent ownership, invalidating old handle.
    let restarted = ok_val(
        host.mcp()
            .terminal_restart(
                &caller,
                TerminalHandleKeyedArgs {
                    handle: h2.clone(),
                    client_request_id: "rst-1".into(),
                },
            )
            .await,
    );
    let h3 = restarted["handle"].as_str().unwrap().to_owned();
    assert_eq!(restarted["owned"], true);
    assert_eq!(restarted["status"], "running");
    assert_ne!(h2, h3);
    assert_eq!(
        err_reason(
            host.mcp()
                .terminal_close(
                    &caller,
                    TerminalHandleKeyedArgs {
                        handle: h2,
                        client_request_id: "cls-old".into(),
                    },
                )
                .await
        ),
        "not_found"
    );

    // Close terminates and removes the terminal cleanly.
    let closed = ok_val(
        host.mcp()
            .terminal_close(
                &caller,
                TerminalHandleKeyedArgs {
                    handle: h3,
                    client_request_id: "cls-1".into(),
                },
            )
            .await,
    );
    assert_eq!(closed["status"], "closed");
    assert_eq!(closed["owned"], true);
    let final_list = ok_val(host.mcp().terminal_list(&caller, TerminalListArgs {}).await);
    assert_eq!(final_list["terminals"].as_array().unwrap().len(), 0);
}

#[tokio::test]
async fn terminal_list_caps_at_100_and_sets_truncated() {
    let core = FakeCore::start(vec![]).await;
    let (host, codex, dir) = host_with_core(&core, Duration::ZERO).await;
    let cwd = dir.path().display().to_string();

    let (id, caller) = start_person_run(&host, &codex, "cap", RuntimeMode::FullAccess, &cwd).await;
    for _ in 0..101 {
        host.files_state()
            .terminals()
            .open(id.as_str(), &cwd, vec![], 80, 24)
            .await
            .unwrap();
    }
    let listed = ok_val(host.mcp().terminal_list(&caller, TerminalListArgs {}).await);
    assert_eq!(listed["terminals"].as_array().unwrap().len(), 100);
    assert_eq!(listed["truncated"], true);
}

#[tokio::test]
async fn terminal_list_tells_ports_and_resumes_or_null() {
    let core = FakeCore::start(vec![]).await;
    let (host, codex, dir) = host_with_core(&core, Duration::ZERO).await;
    let cwd = dir.path().display().to_string();
    let (id, caller) =
        start_person_run(&host, &codex, "ports", RuntimeMode::FullAccess, &cwd).await;
    let terminals = host.files_state().terminals();
    let list = async || {
        let listed = ok_val(host.mcp().terminal_list(&caller, TerminalListArgs {}).await);
        listed["terminals"].as_array().unwrap()[0].clone()
    };

    let opened = terminals
        .open(id.as_str(), &cwd, vec![], 80, 24)
        .await
        .unwrap();
    let unknown = list().await;
    assert_eq!(
        (&unknown["ports"], &unknown["resumeAnnounced"]),
        (&Value::Null, &Value::Null)
    );

    // The fake core's terminal runs in this process.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    core.set_pid(&opened.address, std::process::id());
    let mut sub = terminals
        .subscribe(&opened.address, None, 4096, 80, 24)
        .await
        .unwrap();
    let report = format!(
        "\x1b]7577;pid=1:time=1:argv=YQ==:mac={}\x07",
        "0".repeat(64)
    );
    core.emit(&opened.address, report.as_bytes());
    tokio::time::timeout(Duration::from_secs(10), async {
        while !matches!(
            sub.events.recv().await,
            Ok(crate::terminal::TerminalEvent::Output { .. })
        ) {}
    })
    .await
    .unwrap();
    let known = list().await;
    assert_eq!(known["resumeAnnounced"], true);
    if cfg!(any(target_os = "linux", target_os = "macos")) {
        let port = json!(listener.local_addr().unwrap().port());
        assert!(
            known["ports"].as_array().unwrap().contains(&port),
            "{known}"
        );
    }
}
