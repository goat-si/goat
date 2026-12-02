use super::*;

#[tokio::test]
async fn terminal_frames_open_stream_type_list_and_close_and_refuse_foreign_terminals() {
    use crate::terminal::fake_core::{FakeCore, record};
    let core = FakeCore::start(vec![record("t1", json!({}), "live")]).await;
    let terminals = Arc::new(crate::terminal::TerminalService::new(
        crate::terminal::TerminalConfig {
            data_dir: "/Users/test/.goat2-dev".into(),
            socket: core.socket.clone(),
            hc_program: None,
            history_lines: 5_000,
            history_bytes: 1 << 20,
        },
    ));
    let (_dir, _host, url) = setup_with(Some(terminals)).await;
    let mut ws = connect(&url).await;
    let result =
        |req: &'static str| move |f: &Value| f["type"] == "command_result" && f["reqId"] == req;

    write(&mut ws, json!({"type":"terminal_open","reqId":"o1","clientRequestId":"k1","threadId":"t","cols":80,"rows":24})).await;
    let opened = read_until(&mut ws, result("o1")).await;
    assert_eq!(opened["ok"], true, "{opened}");
    let terminal = opened["value"]["terminal"].clone();
    assert_eq!(
        terminal["cwd"], "/tmp",
        "the thread's folder is the default"
    );
    assert_eq!(terminal["threadId"], "t");
    let id = terminal["terminalId"].as_str().unwrap().to_string();

    write(
        &mut ws,
        json!({"type":"subscribe_terminal","subId":"s1","terminalId":id,"cols":80,"rows":24}),
    )
    .await;
    let mut shown = String::new();
    while !shown.contains("PAINT") {
        let out = read_until(&mut ws, |f| f["type"] == "terminal_output").await;
        assert!(out["cursor"]["epoch"].is_u64());
        shown.push_str(out["data"].as_str().unwrap());
    }
    write(
        &mut ws,
        json!({"type":"terminal_input","terminalId":id,"data":"ls\r"}),
    )
    .await;
    let echo = read_until(&mut ws, |f| f["type"] == "terminal_output").await;
    assert_eq!(echo["data"], "echo:ls\r");

    write(
        &mut ws,
        json!({"type":"terminal_list","reqId":"l1","clientRequestId":"k2","threadId":"t"}),
    )
    .await;
    let listed = read_until(&mut ws, result("l1")).await;
    assert_eq!(
        listed["value"]["terminals"].as_array().unwrap().len(),
        1,
        "{listed}"
    );

    // A person's own terminal: refused, and input to it is an error frame.
    write(
        &mut ws,
        json!({"type":"terminal_close","reqId":"c0","clientRequestId":"k3","terminalId":"t1"}),
    )
    .await;
    let refused = read_until(&mut ws, result("c0")).await;
    assert_eq!(refused["ok"], false);
    assert_eq!(refused["error"]["reason"], "not_allowed");
    write(
        &mut ws,
        json!({"type":"terminal_input","terminalId":"t1","data":"rm -rf /\r"}),
    )
    .await;
    let err = read_until(&mut ws, |f| f["type"] == "error").await;
    assert_eq!(err["code"], "terminal_error");

    // terminal_clear: refused for a person's own terminal, accepted for GOAT's with a reset view.
    write(
        &mut ws,
        json!({"type":"terminal_clear","reqId":"x0","clientRequestId":"k5","terminalId":"t1"}),
    )
    .await;
    let refused = read_until(&mut ws, result("x0")).await;
    assert_eq!(refused["error"]["reason"], "not_allowed", "{refused}");
    write(
        &mut ws,
        json!({"type":"terminal_clear","reqId":"x1","clientRequestId":"k6","terminalId":id}),
    )
    .await;
    // The view's reset and the answer come in either order.
    let (mut accepted, mut reset) = (false, false);
    while !(accepted && reset) {
        let f = read_until(&mut ws, |f| {
            result("x1")(f) || f["type"] == "terminal_output"
        })
        .await;
        accepted |= f["value"]["accepted"] == true;
        reset |= f["reset"] == true && f["data"] == "";
    }

    write(
        &mut ws,
        json!({"type":"terminal_close","reqId":"c1","clientRequestId":"k4","terminalId":id}),
    )
    .await;
    let exited = read_until(&mut ws, |f| f["type"] == "terminal_exited").await;
    assert_eq!(exited["reason"], "killed");
    assert_eq!(exited["subId"], "s1");
    assert!(
        core.log().iter().all(|l| l.split(' ').nth(1) != Some("t1")),
        "{:?}",
        core.log()
    );

    // terminal_restart: v1's grid bounds, then the same terminal under a new id.
    write(&mut ws, json!({"type":"terminal_open","reqId":"o2","clientRequestId":"k7","threadId":"t","cols":80,"rows":24})).await;
    let id = read_until(&mut ws, result("o2")).await["value"]["terminal"]["terminalId"].clone();
    write(&mut ws, json!({"type":"terminal_restart","reqId":"r0","clientRequestId":"k8","terminalId":id,"cols":0,"rows":24})).await;
    assert_eq!(
        read_until(&mut ws, result("r0")).await["error"]["reason"],
        "invalid_request"
    );
    write(&mut ws, json!({"type":"terminal_restart","reqId":"r1","clientRequestId":"k9","terminalId":id,"cols":100,"rows":30})).await;
    let restarted = read_until(&mut ws, result("r1")).await;
    let terminal = &restarted["value"]["terminal"];
    assert_ne!(terminal["terminalId"], id, "{restarted}");
    assert_eq!(
        (terminal["cwd"].clone(), terminal["cols"].clone()),
        (json!("/tmp"), json!(100))
    );
}

async fn open_and_watch(ws: &mut Socket) -> String {
    write(ws, json!({"type":"terminal_open","reqId":"o1","clientRequestId":"k1","threadId":"t","cols":80,"rows":24})).await;
    let opened = read_until(ws, |f| f["type"] == "command_result" && f["reqId"] == "o1").await;
    let id = opened["value"]["terminal"]["terminalId"]
        .as_str()
        .unwrap()
        .to_string();
    write(
        ws,
        json!({"type":"subscribe_terminal","subId":"s1","terminalId":id,"cols":80,"rows":24}),
    )
    .await;
    let mut shown = String::new();
    while !shown.contains("PAINT") {
        shown.push_str(
            read_until(ws, |f| f["type"] == "terminal_output").await["data"]
                .as_str()
                .unwrap(),
        );
    }
    id
}

async fn terminal_setup() -> (
    crate::terminal::fake_core::FakeCore,
    tempfile::TempDir,
    String,
) {
    let core = crate::terminal::fake_core::FakeCore::start(vec![]).await;
    let terminals = Arc::new(crate::terminal::TerminalService::new(
        crate::terminal::TerminalConfig {
            data_dir: "/Users/test/.goat2-dev".into(),
            socket: core.socket.clone(),
            hc_program: None,
            history_lines: 5_000,
            history_bytes: 1 << 20,
        },
    ));
    let (dir, _host, url) = setup_with(Some(terminals)).await;
    (core, dir, url)
}

#[tokio::test]
async fn a_terminal_that_loses_goats_labels_ends_its_stream_with_not_owned() {
    let (core, _dir, url) = terminal_setup().await;
    let mut ws = connect(&url).await;
    let id = open_and_watch(&mut ws).await;
    core.relabel(&id, json!({}));
    let exited = read_until(&mut ws, |f| f["type"] == "terminal_exited").await;
    assert_eq!(exited["reason"], "not_owned");
}

#[tokio::test]
async fn output_split_inside_a_character_arrives_whole() {
    let (core, _dir, url) = terminal_setup().await;
    let mut ws = connect(&url).await;
    let id = open_and_watch(&mut ws).await;
    core.emit(&id, &[0xEA, 0xB0]);
    core.emit(&id, &[0x80, b'!']);
    let mut shown = String::new();
    while !shown.contains('!') {
        shown.push_str(
            read_until(&mut ws, |f| f["type"] == "terminal_output").await["data"]
                .as_str()
                .unwrap(),
        );
    }
    assert_eq!(shown, "가!");
}

#[tokio::test]
async fn a_kept_terminal_reports_its_loss_once_then_follows_the_new_shell() {
    let (core, _dir, url) = terminal_setup().await;
    let mut ws = connect(&url).await;
    let id = open_and_watch(&mut ws).await;
    core.refuse_attach(true);
    core.close_streams(&id, json!({"reason": "signaled", "signal": 9}));
    let exited = read_until(&mut ws, |f| f["type"] == "terminal_exited").await;
    assert_eq!(exited["reason"], "signaled");
    // Several restart waits pass with nothing sent (the test build waits 300 ms each).
    let quiet = tokio::time::timeout(
        Duration::from_millis(1_200),
        read_until(&mut ws, |f| f["type"] != "ping"),
    )
    .await;
    assert!(
        quiet.is_err(),
        "nothing while the new shell starts: {quiet:?}"
    );
    core.refuse_attach(false);
    core.event("restarted", &id);
    let fresh = read_until(&mut ws, |f| f["type"] == "terminal_output").await;
    assert_eq!(fresh["reset"], true, "{fresh}");
    assert!(fresh["data"].as_str().unwrap().contains("PAINT"));
    write(
        &mut ws,
        json!({"type":"terminal_input","terminalId":id,"data":"pwd\r"}),
    )
    .await;
    let echo = read_until(&mut ws, |f| {
        f["type"] == "terminal_output" && f["data"] != ""
    })
    .await;
    assert_eq!(echo["data"], "echo:pwd\r");
}

#[tokio::test]
async fn a_kept_terminal_the_core_gives_up_on_reports_its_final_reason() {
    let (core, _dir, url) = terminal_setup().await;
    let mut ws = connect(&url).await;
    let id = open_and_watch(&mut ws).await;
    core.refuse_attach(true);
    core.close_streams(&id, json!({"reason": "signaled", "signal": 9}));
    assert_eq!(
        read_until(&mut ws, |f| f["type"] == "terminal_exited").await["reason"],
        "signaled"
    );
    core.finish(&id, "exited", Some(0));
    let last = read_until(&mut ws, |f| f["type"] == "terminal_exited").await;
    assert_eq!(
        (last["reason"].clone(), last["exitCode"].clone()),
        (json!("exited"), json!(0))
    );
}

#[tokio::test]
async fn subscribe_with_a_zero_size_is_refused() {
    let (_core, _dir, url) = terminal_setup().await;
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_terminal","subId":"s9","terminalId":"t1","cols":0,"rows":24}),
    )
    .await;
    let err = read_until(&mut ws, |f| f["type"] == "error").await;
    assert_eq!(err["subId"], "s9");
}

#[tokio::test]
async fn out_of_bounds_input_and_resize_are_refused_naming_only_the_terminal() {
    let (_core, _dir, url) = terminal_setup().await;
    let mut ws = connect(&url).await;
    let id = open_and_watch(&mut ws).await;
    let secret = "hunter2-".repeat(8193); // 65,544 units, over v1's 65,536
    for (frame, problem) in [
        (
            json!({"type":"terminal_input","terminalId":id,"data":""}),
            "empty",
        ),
        (
            json!({"type":"terminal_input","terminalId":id,"data":secret}),
            "65536",
        ),
        (
            json!({"type":"terminal_resize","terminalId":id,"cols":1001,"rows":24}),
            "at most",
        ),
        (
            json!({"type":"terminal_resize","terminalId":id,"cols":80,"rows":501}),
            "at most",
        ),
        (
            json!({"type":"terminal_resize","terminalId":id,"cols":0,"rows":24}),
            "at least",
        ),
    ] {
        write(&mut ws, frame).await;
        let err = read_until(&mut ws, |f| f["type"] == "error").await;
        let message = err["message"].as_str().unwrap();
        assert!(message.starts_with(&format!("{id}: ")), "{message}");
        assert!(message.contains(problem), "{message}");
        assert!(!message.contains("hunter2"), "{message}");
        assert!(err.get("subId").is_none());
    }
    // Nothing refused reached the shell, and input still works afterwards.
    write(
        &mut ws,
        json!({"type":"terminal_input","terminalId":id,"data":"pwd\r"}),
    )
    .await;
    let echo = read_until(&mut ws, |f| {
        f["type"] == "terminal_output" && f["data"] != ""
    })
    .await;
    assert_eq!(echo["data"], "echo:pwd\r");
}

#[tokio::test]
async fn a_message_over_the_size_cap_closes_the_connection() {
    let (_core, _dir, url) = terminal_setup().await;
    let mut ws = connect(&url).await;
    let big = "x".repeat(goat2_contracts::limits::WS_MAX_CLIENT_MESSAGE_BYTES + 1);
    let _ = ws.send(ClientMessage::Text(big.into())).await;
    let closed = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            match ws.next().await {
                None | Some(Err(_)) | Some(Ok(ClientMessage::Close(_))) => return,
                Some(Ok(_)) => {}
            }
        }
    })
    .await;
    assert!(
        closed.is_ok(),
        "connection stayed open after an oversized message"
    );
}

#[tokio::test]
async fn a_takeover_while_the_shell_restarts_ends_with_not_owned_at_once() {
    let (core, _dir, url) = terminal_setup().await;
    let mut ws = connect(&url).await;
    let id = open_and_watch(&mut ws).await;
    core.refuse_attach(true);
    core.close_streams(&id, json!({"reason": "signaled", "signal": 9}));
    assert_eq!(
        read_until(&mut ws, |f| f["type"] == "terminal_exited").await["reason"],
        "signaled"
    );
    core.relabel(&id, json!({}));
    let last = tokio::time::timeout(
        Duration::from_millis(150),
        read_until(&mut ws, |f| {
            f["type"] == "terminal_exited" || f["type"] == "error"
        }),
    )
    .await
    .expect("before the next restart check (300 ms in tests)");
    assert_eq!(
        (last["type"].clone(), last["reason"].clone()),
        (json!("terminal_exited"), json!("not_owned"))
    );
}

#[tokio::test]
async fn the_core_finishing_a_restarting_terminal_reports_the_final_reason_at_once() {
    let (core, _dir, url) = terminal_setup().await;
    let mut ws = connect(&url).await;
    let id = open_and_watch(&mut ws).await;
    core.refuse_attach(true);
    core.close_streams(&id, json!({"reason": "signaled", "signal": 9}));
    assert_eq!(
        read_until(&mut ws, |f| f["type"] == "terminal_exited").await["reason"],
        "signaled"
    );
    core.finish(&id, "killed", None);
    core.event_with(
        "finished",
        &id,
        json!({"reason": "killed", "exit_code": null, "signal": null, "finished_ms": 1}),
    );
    let last = tokio::time::timeout(
        Duration::from_millis(150),
        read_until(&mut ws, |f| f["type"] == "terminal_exited"),
    )
    .await
    .expect("before the next restart check (300 ms in tests)");
    assert_eq!(last["reason"], "killed");
}

#[tokio::test]
async fn a_repeated_terminal_open_says_deduped() {
    let (_core, _dir, url) = terminal_setup().await;
    let mut ws = connect(&url).await;
    for (req, deduped) in [("o1", serde_json::Value::Null), ("o2", json!(true))] {
        write(&mut ws, json!({"type":"terminal_open","reqId":req,"clientRequestId":"same","threadId":"t","cols":80,"rows":24})).await;
        let reply = read_until(&mut ws, |f| {
            f["type"] == "command_result" && f["reqId"] == req
        })
        .await;
        assert_eq!(reply["value"]["deduped"], deduped, "{reply}");
    }
}

// v1 Manager.ts:2699-2707: a write to an exited session returns quietly; an unknown one fails, and so does
// one to a session a person closed (v1 closeSession deletes it, Manager.ts:1912; S13 follow-up 1: the host
// removes a closed terminal from the core).
#[tokio::test]
async fn typing_into_an_ended_terminal_is_ignored_but_an_unknown_terminal_is_refused() {
    let (core, _dir, url) = terminal_setup().await;
    let mut ws = connect(&url).await;
    let id = open_and_watch(&mut ws).await;
    core.finish(&id, "exited", Some(0));
    core.close_streams(&id, json!({"reason": "exited", "exit_code": 0}));
    let exited = read_until(&mut ws, |f| f["type"] == "terminal_exited").await;
    assert_eq!(exited["reason"], "exited");
    for frame in [
        json!({"type":"terminal_input","terminalId":id,"data":"ls\r"}),
        json!({"type":"terminal_resize","terminalId":id,"cols":100,"rows":30}),
        // One queue serves the connection in order: this refusal comes after the two above.
        json!({"type":"terminal_input","terminalId":"t999","data":"x"}),
    ] {
        write(&mut ws, frame).await;
    }
    let err = read_until(&mut ws, |f| f["type"] == "error").await;
    assert_eq!(err["code"], "terminal_error");
    assert_eq!(err["message"], "t999: terminal t999 is not attached");

    write(
        &mut ws,
        json!({"type":"terminal_close","reqId":"c1","clientRequestId":"k4","terminalId":id}),
    )
    .await;
    let closed = read_until(&mut ws, |f| f["reqId"] == "c1").await;
    assert_eq!(closed["ok"], true, "{closed}");
    write(
        &mut ws,
        json!({"type":"terminal_input","terminalId":id,"data":"ls\r"}),
    )
    .await;
    let err = read_until(&mut ws, |f| f["type"] == "error").await;
    assert_eq!(
        err["message"],
        format!("{id}: terminal {id} is not attached")
    );
    assert!(
        !core
            .log()
            .iter()
            .any(|l| l.starts_with(&format!("input {id} ls"))),
        "{:?}",
        core.log()
    );
}

// v1 Manager.ts:1401-1413 (assertValidCwd, run first by every open, :2162) and its messages
// (contracts terminal.ts:415-417, 426-428).
#[tokio::test]
async fn terminal_open_refuses_a_missing_folder_or_a_file_with_v1s_message() {
    let (core, dir, url) = terminal_setup().await;
    let mut ws = connect(&url).await;
    let missing = dir.path().join("gone").display().to_string();
    let file = dir.path().join("notes.txt");
    std::fs::write(&file, "x").unwrap();
    let file = file.display().to_string();
    for (req, cwd, message) in [
        (
            "o1",
            &missing,
            format!(
                "Terminal folder does not exist: {missing}. Restore the folder at this path before retrying."
            ),
        ),
        (
            "o2",
            &file,
            format!("Terminal cwd is not a directory: {file}"),
        ),
    ] {
        write(&mut ws, json!({"type":"terminal_open","reqId":req,"clientRequestId":req,"threadId":"t","cwd":cwd,"cols":80,"rows":24})).await;
        let reply = read_until(&mut ws, |f| {
            f["type"] == "command_result" && f["reqId"] == req
        })
        .await;
        assert_eq!(reply["ok"], false, "{reply}");
        assert_eq!(reply["error"]["reason"], "invalid_request", "{reply}");
        assert_eq!(reply["error"]["message"], message, "{reply}");
    }
    assert!(
        !core.log().iter().any(|l| l.starts_with("run")),
        "{:?}",
        core.log()
    );
    let folder = dir.path().display().to_string();
    write(&mut ws, json!({"type":"terminal_open","reqId":"o3","clientRequestId":"o3","threadId":"t","cwd":folder,"cols":80,"rows":24})).await;
    let opened = read_until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "o3"
    })
    .await;
    assert_eq!(opened["value"]["terminal"]["cwd"], folder, "{opened}");
}

// v1 projectScriptRuntimeEnv (packages/shared/src/projectScripts.ts:96-108, legacy names
// legacyT3Names.ts) on every drawer terminal (useThreadTerminalActions.ts:110): the host derives
// it from the thread's workspace, so a terminal_open carries no environment.
#[tokio::test]
async fn terminal_open_sets_v1s_project_env_from_the_threads_workspace() {
    let core = crate::terminal::fake_core::FakeCore::start(vec![]).await;
    let terminals = Arc::new(crate::terminal::TerminalService::new(
        crate::terminal::TerminalConfig {
            data_dir: "/Users/test/.goat2-dev".into(),
            socket: core.socket.clone(),
            hc_program: None,
            history_lines: 5_000,
            history_bytes: 1 << 20,
        },
    ));
    let (dir, host, url) = setup_with(Some(terminals)).await;
    let root = dir.path().display().to_string();
    let worktree = dir.path().join("wt");
    std::fs::create_dir(&worktree).unwrap();
    let worktree = worktree.display().to_string();
    for (id, mode, worktree_path) in [
        (
            "w",
            goat2_contracts::ThreadEnvMode::Worktree,
            Some(worktree.clone()),
        ),
        ("l", goat2_contracts::ThreadEnvMode::Local, None),
    ] {
        let mut thread = created();
        thread.engine.cwd = worktree_path.clone().unwrap_or_else(|| root.clone());
        thread.workspace = Some(goat2_contracts::ThreadWorkspace {
            mode,
            root: root.clone(),
            worktree_path,
            branch: None,
            base_ref: None,
            managed: false,
            preparation: None,
            note: None,
            repository: None,
            same_repository: None,
        });
        host.store.create(&ThreadId::from(id), thread).unwrap();
    }
    let mut ws = connect(&url).await;
    let mut ids = Vec::new();
    for thread in ["w", "l", "t"] {
        write(&mut ws, json!({"type":"terminal_open","reqId":thread,"clientRequestId":thread,"threadId":thread,"cols":80,"rows":24})).await;
        let opened = read_until(&mut ws, |f| {
            f["type"] == "command_result" && f["reqId"] == thread
        })
        .await;
        assert_eq!(opened["ok"], true, "{opened}");
        ids.push(opened["value"]["terminal"]["terminalId"].clone());
    }
    // terminal_restart runs the terminal again with its thread's environment, as terminal_open.
    write(&mut ws, json!({"type":"terminal_restart","reqId":"r","clientRequestId":"r","terminalId":ids[0],"cols":80,"rows":24})).await;
    let restarted = read_until(&mut ws, |f| {
        f["type"] == "command_result" && f["reqId"] == "r"
    })
    .await;
    assert_eq!(restarted["ok"], true, "{restarted}");
    let worktree_env = json!({
        "GOAT_PROJECT_ROOT": root,
        "GOAT_WORKTREE_PATH": worktree,
        "T3CODE_PROJECT_ROOT": root,
        "T3CODE_WORKTREE_PATH": worktree,
    });
    assert_eq!(
        core.run_envs(),
        vec![
            worktree_env.clone(),
            json!({"GOAT_PROJECT_ROOT": root, "T3CODE_PROJECT_ROOT": root}),
            json!({}),
            worktree_env,
        ],
        "worktree thread, local project thread, thread without a workspace, restarted worktree terminal"
    );
}
