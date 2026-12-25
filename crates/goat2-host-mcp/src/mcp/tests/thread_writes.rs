#[tokio::test]
async fn fork_and_merge_authorize_before_dispatch_on_every_call() {
    let dir = tempfile::tempdir().unwrap();
    let (url, host) = serve_with(Some(dir.path().to_path_buf())).await;
    let invoke_fork = |args: Value| {
        call(
            &url,
            "good",
            "goat_call",
            json!({"path":"thread.fork", "args":args}),
        )
    };
    let args = json!({"threadId":"child", "sourcePoint":{"type":"latest_stable"}, "clientRequestId":"key"});
    let before = host.routes.lock().unwrap().len();
    assert_eq!(
        invoke_fork(json!({})).await["error"]["reason"],
        "invalid_params"
    );
    for invalid_args in [
        json!({"sourcePoint":{"type":"latest_stable"},"clientRequestId":"k","runId":"r"}),
        json!({"sourcePoint":{"type":"latest_stable"},"clientRequestId":"k","worktree":{}}),
        json!({"sourcePoint":{"type":"latest_stable"},"clientRequestId":"k","workspace":null}),
        json!({"sourcePoint":{"type":"latest_stable"},"clientRequestId":"k","workspace":{"type":"worktree","branch":"custom"}}),
        json!({"sourcePoint":{"type":"latest_stable"},"clientRequestId":"k","title":""}),
        json!({"sourcePoint":{"type":"latest_stable"},"clientRequestId":"k","title":"   "}),
    ] {
        assert_eq!(
            invoke_fork(invalid_args).await["error"]["reason"],
            "invalid_params"
        );
    }
    // No longer offered in the schema, but an older caller still gets the typed refusal.
    let unsupported = json!({
        "code": "unavailable", "reason": "not_available", "retryable": false,
        "message": "checkpoint source points are not supported; pass a run or latest_stable",
    });
    assert_eq!(
        invoke_fork(
            json!({"sourcePoint":{"type":"checkpoint","checkpointId":"c"},"clientRequestId":"k"})
        )
        .await["error"],
        unsupported
    );
    assert_eq!(host.routes.lock().unwrap().len(), before);
    assert_eq!(invoke_fork(args.clone()).await["status"], "ok");
    host.deny_organize.store(true, Ordering::SeqCst);
    let denied = invoke_fork(args).await;
    assert_eq!(
        invoke_fork(json!({"threadId":"child", "sourcePoint":{"type":"latest_stable"}, "clientRequestId":"fresh"})).await,
        denied
    );
    assert_eq!(denied["error"]["reason"], "not_your_child");
    assert_eq!(host.routes.lock().unwrap().len(), before + 1);
    host.deny_organize.store(false, Ordering::SeqCst);
    for path in ["thread.merge_back"] {
        let invoke =
            |args: Value| call(&url, "good", "goat_call", json!({"path":path, "args":args}));
        let mut args = json!({"sourceThreadId":"child", "sourcePoint":{"type":"latest_stable"}, "clientRequestId":"key"});
        if path == "thread.merge_back" {
            args["targetThreadId"] = json!("good");
        }
        let before = host.routes.lock().unwrap().len();
        let mut missing = args.clone();
        missing.as_object_mut().unwrap().remove("clientRequestId");
        assert_eq!(invoke(missing).await["error"]["reason"], "invalid_params");
        let mut empty = args.clone();
        empty["clientRequestId"] = json!("  ");
        assert_eq!(invoke(empty).await["error"]["reason"], "invalid_params");
        assert_eq!(host.routes.lock().unwrap().len(), before);
        let mut checkpoint = args.clone();
        checkpoint["sourcePoint"] = json!({"type":"checkpoint","checkpointId":"c"});
        assert_eq!(invoke(checkpoint).await["error"], unsupported);
        assert_eq!(host.routes.lock().unwrap().len(), before);
        let mut implicit = args.clone();
        implicit.as_object_mut().unwrap().remove("sourceThreadId");
        assert_eq!(invoke(implicit).await["status"], "ok");
        assert_eq!(
            host.merge_source.lock().unwrap().as_ref().unwrap().as_str(),
            "good"
        );
        for _ in 0..2 {
            assert_eq!(invoke(args.clone()).await["status"], "ok");
        }
        assert_eq!(host.routes.lock().unwrap().len(), before + 3);
        host.deny_organize.store(true, Ordering::SeqCst);
        let denied = invoke(args.clone()).await;
        args["clientRequestId"] = json!("fresh");
        assert_eq!(invoke(args).await, denied);
        assert_eq!(denied["error"]["reason"], "not_your_child");
        assert_eq!(host.routes.lock().unwrap().len(), before + 3);
        host.deny_organize.store(false, Ordering::SeqCst);
    }
}

#[tokio::test]
async fn interrupt_validates_authorizes_and_replays_before_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let (url, host) = serve_with(Some(dir.path().to_path_buf())).await;
    let invoke = |args: Value| {
        call(
            &url,
            "good",
            "goat_call",
            json!({"path":"thread.interrupt", "args":args}),
        )
    };
    let args = json!({"threadId":"child", "runId":"run-1", "clientRequestId":"key"});
    assert_eq!(
        invoke(json!({"threadId":"child", "runId":"run-1"})).await["error"]["reason"],
        "invalid_params"
    );
    // runId is required: a retry must never select a later run (final approval review P1).
    assert_eq!(
        invoke(json!({"threadId":"child", "sourcePoint":{"type":"latest_stable"}, "clientRequestId":"key"})).await["error"]["reason"],
        "invalid_params"
    );
    assert_eq!(
        invoke(json!({"threadId":"child", "runId":"run-1", "clientRequestId":"key", "stopCascade":true}))
            .await["error"]["reason"],
        "invalid_params"
    );
    assert!(host.routes.lock().unwrap().is_empty());
    let first = invoke(args.clone()).await;
    assert_eq!(first["status"], "ok");
    assert_eq!(invoke(args.clone()).await, first);
    assert_eq!(host.routes.lock().unwrap().len(), 1);
    assert_eq!(
        invoke(json!({"threadId":"child", "runId":"run-1", "reason":"changed", "clientRequestId":"key"}))
            .await["error"]["reason"],
        "idempotency_mismatch"
    );
    host.deny_organize.store(true, Ordering::SeqCst);
    let denied = invoke(args).await;
    assert_eq!(denied["error"]["reason"], "not_your_child");
    assert_eq!(
        denied,
        invoke(json!({"threadId":"child", "runId":"run-1", "clientRequestId":"unused"})).await
    );
    assert_eq!(host.routes.lock().unwrap().len(), 1);
}

/// queued_run.start goes through the keyed path: a retry with the same clientRequestId replays
/// the first outcome without starting again, also after a restart; other arguments conflict.
#[tokio::test]
async fn queued_run_start_retries_replay_the_first_outcome() {
    let dir = tempfile::tempdir().unwrap();
    let (url, first) = serve_with(Some(dir.path().to_path_buf())).await;
    let start = |queued: &str| json!({"path":"queued_run.start","args":{"threadId":"child","queuedRunId":queued,"clientRequestId":"start-1"}});
    let r = call(&url, "good", "goat_call", start("in-2")).await;
    assert_eq!(r["value"]["runId"], "run-0", "{r}");
    assert_eq!(r, call(&url, "good", "goat_call", start("in-2")).await);
    assert_eq!(first.starts.load(Ordering::SeqCst), 1);
    let other = call(&url, "good", "goat_call", start("in-3")).await;
    assert_eq!(other["error"]["reason"], "idempotency_mismatch");
    {
        let (url, second) = serve_with(Some(dir.path().to_path_buf())).await;
        assert_eq!(r, call(&url, "good", "goat_call", start("in-2")).await);
        assert_eq!(
            second.starts.load(Ordering::SeqCst),
            0,
            "replayed, not run again"
        );
    }
}

#[tokio::test]
async fn queued_start_requires_key_and_authorizes_before_replay() {
    let dir = tempfile::tempdir().unwrap();
    let (url, host) = serve_with(Some(dir.path().to_path_buf())).await;
    let invoke = |args: Value| {
        call(
            &url,
            "good",
            "goat_call",
            json!({"path":"queued_run.start", "args":args}),
        )
    };
    for key in [None, Some(""), Some("   ")] {
        let mut args = json!({"threadId":"child", "queuedRunId":"input"});
        if let Some(key) = key {
            args["clientRequestId"] = json!(key);
        }
        assert_eq!(invoke(args).await["error"]["reason"], "invalid_params");
    }
    assert_eq!(host.starts.load(Ordering::SeqCst), 0);
    let args = json!({"threadId":"child", "queuedRunId":"input", "clientRequestId":"used"});
    assert_eq!(invoke(args.clone()).await["status"], "ok");
    host.deny_organize.store(true, Ordering::SeqCst);
    let denied = invoke(args.clone()).await;
    let mut fresh = args.clone();
    fresh["clientRequestId"] = json!("unused");
    assert_eq!(denied, invoke(fresh).await);
    assert_eq!(denied["error"]["reason"], "not_your_child");
    assert_eq!(host.starts.load(Ordering::SeqCst), 1);
    host.deny_organize.store(false, Ordering::SeqCst);
    assert_eq!(invoke(args).await["status"], "ok");
    assert_eq!(host.starts.load(Ordering::SeqCst), 1);
}

#[test]
fn screen_images_become_base64_image_blocks_outside_the_json() {
    use crate::screen::app_port::AppImage;
    let result = SurfaceResult::Ok {
        value: json!({"status": "completed", "value": {"imageRef": "shot-1"}}),
        meta: None,
        images: vec![AppImage {
            image_ref: "shot-1".into(),
            mime_type: "image/jpeg",
            bytes: b"JPEGBYTES".to_vec(),
        }],
    };
    let output = tool_result(result).unwrap();
    let content = serde_json::to_value(&output.content).unwrap();
    assert_eq!(content.as_array().unwrap().len(), 2, "{content}");
    assert_eq!(content[0]["type"], "text");
    assert!(
        !content[0]["text"]
            .as_str()
            .unwrap()
            .contains("SlBFR0JZVEVT")
    );
    assert_eq!(content[1]["type"], "image", "{content}");
    assert_eq!(content[1]["data"], "SlBFR0JZVEVT");
    assert_eq!(content[1]["mimeType"], "image/jpeg");
    let structured = output.structured_content.unwrap().to_string();
    assert!(!structured.contains("SlBFR0JZVEVT") && !structured.contains("JPEGBYTES"));
    assert_eq!(output.is_error, Some(false));
}

#[tokio::test]
async fn worktree_cleanup_validates_and_replays() {
    let dir = tempfile::tempdir().unwrap();
    let (url, host) = serve_with(Some(dir.path().to_path_buf())).await;
    let invoke = |args: Value| {
        call(
            &url,
            "good",
            "goat_call",
            json!({"path":"worktree.cleanup", "args":args}),
        )
    };
    for bad in [
        json!({}),
        json!({"clientRequestId":""}),
        json!({"clientRequestId":"k", "host":"remote"}),
        json!({"clientRequestId":"k", "unknown":true}),
        json!({"clientRequestId":"k", "repo":null}),
    ] {
        assert_eq!(invoke(bad).await["error"]["reason"], "invalid_params");
    }
    let removing = json!({"clientRequestId":"removing", "dryRun":false});
    let result = invoke(removing.clone()).await;
    assert_eq!(result["status"], "ok");
    assert_eq!(invoke(removing).await, result);
    let args = json!({"clientRequestId":"k", "repo":abs_path("/one")});
    let first = invoke(args.clone()).await;
    assert_eq!(first["status"], "ok");
    assert_eq!(invoke(args).await, first);
    assert_eq!(
        invoke(json!({"clientRequestId":"k", "repo":abs_path("/two")})).await["error"]["reason"],
        "idempotency_mismatch"
    );
    assert_eq!(
        host.routes.lock().unwrap().as_slice(),
        &["worktree.cleanup", "worktree.cleanup"]
    );
}

/// On Windows a path without a drive ("/a") is not absolute: worktree and project.clone calls naming
/// one are refused before they reach the host, as a relative path is on every OS.
#[tokio::test]
async fn worktree_paths_that_are_not_absolute_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (url, host) = serve_with(Some(dir.path().to_path_buf())).await;
    let mut not_absolute = vec!["a", "./a"];
    if cfg!(windows) {
        not_absolute.extend(["/a", "\\a", "C:a"]);
    }
    for p in not_absolute {
        for (path, args) in [
            ("worktree.remove", json!({"clientRequestId":"k", "path":p})),
            ("worktree.cleanup", json!({"clientRequestId":"k", "repo":p})),
            ("worktree.inventory", json!({"repo":p})),
            (
                "project.clone",
                json!({"repository":"https://github.com/o/r.git", "targetDir":p, "clientRequestId":"k"}),
            ),
        ] {
            let result = call(&url, "good", "goat_call", json!({"path":path, "args":args})).await;
            assert_eq!(
                result["error"]["reason"], "invalid_params",
                "{path} {p:?}: {result}"
            );
        }
    }
    assert!(host.routes.lock().unwrap().is_empty());
}

#[tokio::test]
async fn worktree_remove_validates_authorizes_and_replays() {
    let dir = tempfile::tempdir().unwrap();
    let (url, host) = serve_with(Some(dir.path().to_path_buf())).await;
    let invoke = |args: Value| {
        call(
            &url,
            "good",
            "goat_call",
            json!({"path":"worktree.remove", "args":args}),
        )
    };
    for bad in [
        json!({"path":abs_path("/a")}),
        json!({"clientRequestId":"", "path":abs_path("/a")}),
        json!({"clientRequestId":"k"}),
        json!({"clientRequestId":"k", "path":abs_path("/a"), "threadId":"t"}),
        json!({"clientRequestId":"k", "path":abs_path("/a"), "host":"remote"}),
        json!({"clientRequestId":"k", "path":abs_path("/a"), "extra":true}),
    ] {
        assert_eq!(invoke(bad).await["error"]["reason"], "invalid_params");
    }
    assert_eq!(host.caller_calls.load(Ordering::SeqCst), 0);
    let args = json!({"clientRequestId":"k", "path":abs_path("/a")});
    let first = invoke(args.clone()).await;
    assert_eq!(first["status"], "ok");
    assert_eq!(invoke(args.clone()).await, first);
    assert_eq!(
        invoke(json!({"clientRequestId":"k", "path":abs_path("/b")})).await["error"]["reason"],
        "idempotency_mismatch"
    );
    host.deny_workspace_write.store(true, Ordering::SeqCst);
    let used = invoke(args).await;
    let unused = invoke(json!({"clientRequestId":"new", "path":abs_path("/a")})).await;
    assert_eq!(used, unused);
    assert_eq!(used["error"]["reason"], "not_allowed");
    assert_eq!(host.routes.lock().unwrap().as_slice(), &["worktree.remove"]);
}

#[tokio::test]
async fn worktree_list_bad_args_never_reach_host() {
    let (url, host) = serve().await;
    for args in [
        json!({"host":"remote"}),
        json!({"unknown":true}),
        json!({"limit":0}),
        json!({"limit":201}),
    ] {
        let before = host.routes.lock().unwrap().len();
        let result = call(
            &url,
            "good",
            "goat_call",
            json!({"path":"worktree.list", "args":args}),
        )
        .await;
        assert_eq!(result["error"]["reason"], "invalid_params", "{result}");
        assert_eq!(host.routes.lock().unwrap().len(), before);
    }
}

/// A retry in one run answers from the first call. The next run's reply is another one, so the same
/// key attaches the files again instead of reporting a success that shows nothing.
#[tokio::test]
async fn a_delivery_key_holds_for_one_run() {
    let (url, host) = serve().await;
    let deliver =
        json!({"path":"attachment.deliver","args":{"paths":["/none/report.docx"],"clientRequestId":"k"}});
    for (later, calls) in [(false, 1), (false, 1), (true, 2)] {
        host.later_run.store(later, Ordering::SeqCst);
        let result = call(&url, "parent", "goat_call", deliver.clone()).await;
        assert_eq!(result["status"], "ok", "{result}");
        assert_eq!(host.routes.lock().unwrap().len(), calls);
    }
}

/// C5-36 attachments over MCP: keys and targets are checked before the caller is resolved or the
/// host is asked; the keyed send replays its first outcome and refuses other arguments.
#[tokio::test]
async fn attachment_calls_check_keys_and_targets_before_the_host() {
    let (url, host) = serve().await;
    let image = json!({"type":"image","name":"shot.png","mimeType":"image/png","sizeBytes":4});
    let sent = json!([{"type":"image","id":"att_1","name":"shot.png","mimeType":"image/png","sizeBytes":4}]);
    for (path, args) in [
        ("attachment.prepare_upload", json!({"upload":image})),
        (
            "attachment.prepare_upload",
            json!({"upload":image,"clientRequestId":""}),
        ),
        (
            "attachment.prepare_upload",
            json!({"upload":image,"clientRequestId":"  "}),
        ),
        (
            "attachment.prepare_upload",
            json!({"upload":image,"clientRequestId":"k","host":"x"}),
        ),
        ("thread.send_attachments", json!({"attachments":sent})),
        (
            "thread.send_attachments",
            json!({"attachments":sent,"clientRequestId":""}),
        ),
        (
            "thread.send_attachments",
            json!({"attachments":[],"clientRequestId":"k"}),
        ),
        (
            "thread.send_attachments",
            json!({"attachments":sent,"clientRequestId":"k","message":"x".repeat(120_001)}),
        ),
        ("attachment.deliver", json!({"paths":["/a"]})),
        ("attachment.deliver", json!({"paths":[],"clientRequestId":"k"})),
        ("attachment.deliver", json!({"paths":[" "],"clientRequestId":"k"})),
        ("attachment.discard", json!({})),
        ("attachment.discard", json!({"attachmentId":" "})),
        ("attachment.pending_list", json!({"unknown":true})),
    ] {
        let result = call(
            &url,
            "parent",
            "goat_call",
            json!({"path":path,"args":args}),
        )
        .await;
        assert_eq!(
            result["error"]["reason"], "invalid_params",
            "{path}: {result}"
        );
    }
    assert_eq!(host.caller_calls.load(Ordering::SeqCst), 0);
    assert!(host.routes.lock().unwrap().is_empty());
    // Another thread reaches the host, which applies thread.send's authorization to the target.
    let other = json!({"path":"thread.send_attachments","args":{"threadId":"child","attachments":sent,"clientRequestId":"other"}});
    let first_other = call(&url, "parent", "goat_call", other.clone()).await;
    assert_eq!(first_other["status"], "ok", "{first_other}");
    assert_eq!(
        host.routes.lock().unwrap().as_slice(),
        &["thread.send_attachments"]
    );
    let own = json!({"path":"thread.send_attachments","args":{"threadId":"parent","attachments":sent,"clientRequestId":"k"}});
    let first = call(&url, "parent", "goat_call", own.clone()).await;
    assert_eq!(first["status"], "ok", "{first}");
    assert_eq!(first, call(&url, "parent", "goat_call", own).await);
    let changed = json!({"path":"thread.send_attachments","args":{"threadId":"parent","message":"other","attachments":sent,"clientRequestId":"k"}});
    let conflict = call(&url, "parent", "goat_call", changed).await;
    assert_eq!(
        conflict["error"]["reason"], "idempotency_mismatch",
        "{conflict}"
    );
    // Another target under the successful own-thread send's key conflicts with its arguments.
    let reused = call(
        &url,
        "parent",
        "goat_call",
        json!({"path":"thread.send_attachments","args":{"threadId":"child","attachments":sent,"clientRequestId":"k"}}),
    )
    .await;
    assert_eq!(reused["error"]["reason"], "idempotency_mismatch", "{reused}");
    let fresh = json!({"path":"thread.send_attachments","args":{"threadId":"child","attachments":sent,"clientRequestId":"unused"}});
    let fresh = call(&url, "parent", "goat_call", fresh).await;
    assert_eq!(fresh["status"], "ok", "{fresh}");
    assert_eq!(
        host.routes.lock().unwrap().as_slice(),
        &[
            "thread.send_attachments",
            "thread.send_attachments",
            "thread.send_attachments",
        ]
    );
}
