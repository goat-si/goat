use super::*;

fn cell_request() -> CellRequest<'static> {
    static HINTS: super::super::ScreenBindingHints = super::super::ScreenBindingHints::EMPTY;
    CellRequest {
        brain_deadline: None,
        run_id: "run",
        turn_id: "turn",
        cell_id: "cell",
        code: "",
        reset: false,
        limits: json!({}),
        wall_ms: 30_000,
        mode: super::super::goat_port::CellMode::Screen,
        code_ctx: None,
        binding_hints: &HINTS,
        upload_roots: &[],
    }
}
/// A child that speaks the frame protocol directly, so the host's own checks are tested
/// without the real child's checks in front of them. The handshake (ready line) proves it
/// started before the cell deadline is armed.
fn protocol_child(dir: &std::path::Path, calls: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let body = format!(
        "#!/bin/sh\necho '{{\"t\":\"hello\",\"version\":1}}'\nread boot\necho '{{\"t\":\"ready\",\"version\":1}}'\nread cell\n{calls}echo '{{\"t\":\"result\",\"cellId\":\"cell\",\"status\":\"completed\"}}'\nread end\n"
    );
    let path = dir.join("protocol-child");
    let source = dir.join("protocol-child.src");
    std::fs::write(&source, body).unwrap();
    assert!(
        std::process::Command::new("cp")
            .arg(&source)
            .arg(&path)
            .status()
            .unwrap()
            .success()
    );
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
    path
}

fn call_line(id: u64, method: &str, args: &str, target: Option<&str>) -> String {
    let target = target
        .map(|t| format!(",\"targetRef\":{t}"))
        .unwrap_or_default();
    format!(
        "echo '{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":{id},\"method\":\"{method}\",\"args\":[{args}]{target}}}'\nread reply\n"
    )
}

async fn run_protocol_child(
    calls: &str,
) -> (
    Result<Value, ChildError>,
    std::sync::Arc<super::super::app_port::fake::FakeApp>,
    std::collections::BTreeSet<u64>,
) {
    let dir = tempfile::tempdir().unwrap();
    let app = std::sync::Arc::new(super::super::app_port::fake::FakeApp::new());
    let landed = std::sync::Arc::new(std::sync::Mutex::new(Default::default()));
    let mut child = ScreenChild::spawn(&protocol_child(dir.path(), calls))
        .await
        .unwrap();
    let result = child
        .run_with_engine(
            cell_request(),
            "thread",
            Some(app.clone()),
            None,
            None,
            Default::default(),
            landed.clone(),
            Default::default(),
            Default::default(),
        )
        .await
        .map(|o| o.frame);
    let landed = landed.lock().unwrap().clone();
    (result, app, landed)
}

#[tokio::test]
async fn paused_app_receipt_is_recorded_after_dispatcher_refuses() {
    let dir = tempfile::tempdir().unwrap();
    let app = std::sync::Arc::new(super::super::app_port::fake::FakeApp::new());
    app.set_not_ready("screen_paused", "Resume computer use");
    let actions = std::sync::Arc::new(std::sync::Mutex::new(
        super::super::supervisor::CellActions::default(),
    ));
    let mut child = ScreenChild::spawn(&protocol_child(
        dir.path(),
        &call_line(1, "type_text", "{\"text\":\"private\"}", None),
    ))
    .await
    .unwrap();
    child
        .run_with_engine(
            cell_request(),
            "thread",
            Some(app),
            None,
            None,
            Default::default(),
            Default::default(),
            Default::default(),
            actions.clone(),
        )
        .await
        .unwrap();
    let calls = &actions.lock().unwrap().calls;
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].outcome, "refused");
    assert_eq!(calls[0].error_code.as_deref(), Some("screen_paused"));
    assert!(!serde_json::to_string(calls).unwrap().contains("private"));
}

/// C4 review R2 P1: a cell of the Pool's main bot runs under the absolute end of its brain
/// permit. Started after it (it waited for a slot or the machine slept: here the wall clock is
/// past it) or reaching it on either clock, every call is refused unsent and nothing reaches
/// the engine; a permit still good lets the same call through.
#[tokio::test]
async fn a_cell_past_its_brain_permit_sends_nothing() {
    let wall_now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let calls = call_line(1, "launch_app", "{\"name\":\"X\"}", None);
    let run = |deadline: Option<(std::time::Instant, u64)>| {
        let calls = calls.clone();
        async move {
            let dir = tempfile::tempdir().unwrap();
            let app = std::sync::Arc::new(super::super::app_port::fake::FakeApp::new());
            let landed = std::sync::Arc::new(std::sync::Mutex::new(Default::default()));
            let mut child = ScreenChild::spawn(&protocol_child(dir.path(), &calls))
                .await
                .unwrap();
            let result = child
                .run_with_engine(
                    CellRequest {
                        brain_deadline: deadline,
                        ..cell_request()
                    },
                    "thread",
                    Some(app.clone()),
                    None,
                    None,
                    Default::default(),
                    landed.clone(),
                    Default::default(),
                    Default::default(),
                )
                .await
                .map(|o| o.frame);
            let landed = landed.lock().unwrap().clone();
            (result, app.calls().len(), landed)
        }
    };
    let later = std::time::Instant::now() + Duration::from_secs(60);
    // The wall clock is past the permit (slept, or started late): refused, nothing landed.
    let (result, sent, landed) = run(Some((later, wall_now.saturating_sub(1)))).await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(sent, 0, "nothing reached the engine");
    assert!(landed.is_empty());
    // The monotonic clock is past it (the cell's own deadline is no later): nothing sent.
    let (_, sent, landed) = run(Some((std::time::Instant::now(), wall_now + 60_000))).await;
    assert_eq!(sent, 0, "nothing reached the engine");
    assert!(landed.is_empty());
    // A permit still good: the call runs.
    let (result, sent, _) = run(Some((later, wall_now + 60_000))).await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(sent, 1);
}

#[tokio::test]
async fn a_reused_call_id_ends_the_cell_and_keeps_the_possibly_landed_call() {
    let calls = call_line(1, "launch_app", "{\"name\":\"X\"}", None)
        + &call_line(1, "list_apps", "{}", None);
    let (result, app, landed) = run_protocol_child(&calls).await;
    assert!(matches!(result, Err(ChildError::Protocol)), "{result:?}");
    assert_eq!(
        app.calls().len(),
        1,
        "the reused id never reaches the engine"
    );
    assert!(
        landed.contains(&1),
        "a later result cannot erase a possibly landed call"
    );
}

#[tokio::test]
async fn the_host_refuses_a_sixty_fifth_call_from_a_child_without_its_own_limit() {
    let calls: String = (1..=65)
        .map(|id| call_line(id, "list_apps", "{}", None))
        .collect();
    let (result, app, _) = run_protocol_child(&calls).await;
    assert!(result.is_ok(), "{result:?}");
    assert_eq!(app.calls().len(), 64);
}

#[tokio::test]
async fn the_host_refuses_a_forged_target_from_a_child_without_its_own_checks() {
    let calls = call_line(
        1,
        "click",
        "{}",
        Some("{\"kind\":\"app\",\"id\":\"forged\"}"),
    ) + &call_line(2, "click", "{}", None);
    let (result, app, landed) = run_protocol_child(&calls).await;
    assert!(result.is_ok(), "{result:?}");
    assert!(
        app.calls().is_empty(),
        "no engine call for a forged or missing target"
    );
    assert!(landed.is_empty());
}

#[test]
fn host_call_budget_refuses_sixty_fifth_call() {
    let mut budget = CallBudget::default();
    for _ in 0..64 {
        assert!(budget.admit());
    }
    assert!(!budget.admit());
    assert!(!budget.admit());
}

#[test]
fn references_match_minted_fields_and_a_generation_the_engine_issued() {
    use super::super::app_port::AppBinding;
    let minted = json!({"kind":"app","environmentId":"t","runId":"r","turnId":"one","id":"opaque","generation":1});
    let at = |generation: u64| {
        let mut reference = minted.clone();
        reference["generation"] = json!(generation);
        reference
    };
    let mut table = Bindings {
        turn: "one".into(),
        ..Bindings::default()
    };
    table.mint(
        "opaque".into(),
        minted.clone(),
        AppBinding {
            pid: 2,
            window_id: 3,
        },
    );
    let ok = |table: &Bindings, reference: &Value| {
        table
            .resolve("one", Some(reference), Some(reference))
            .is_some()
    };
    assert!(ok(&table, &minted));
    assert!(
        !ok(&table, &at(2)),
        "a generation the engine never returned"
    );
    assert!(!ok(&table, &at(0)), "below the minted generation");
    // The engine raises it (v1: observe followed a sheet); older issued ones stay accepted.
    table.learn(Some(&minted), &json!({"targetRef": at(3)}));
    assert!(ok(&table, &at(3)));
    assert!(ok(&table, &at(2)));
    assert!(ok(&table, &minted));
    assert!(!ok(&table, &at(4)));
    // A raised ref for another turn teaches nothing; a lower one never lowers it.
    let mut other = at(9);
    other["turnId"] = json!("two");
    table.learn(Some(&minted), &json!({"observation": {"targetRef": other}}));
    table.learn(Some(&minted), &json!({"targetRef": at(2)}));
    assert!(!ok(&table, &at(9)));
    assert!(ok(&table, &at(3)));
    // Only the ref accepted for the call can be raised: a reply to a call on another
    // target, or to a targetless call, raises nothing (review P1).
    let other_minted = json!({"kind":"app","environmentId":"t","runId":"r","turnId":"one","id":"other","generation":1});
    table.mint(
        "other".into(),
        other_minted.clone(),
        AppBinding {
            pid: 4,
            window_id: 5,
        },
    );
    let mut other_raised = other_minted.clone();
    other_raised["generation"] = json!(7);
    table.learn(Some(&minted), &json!({"targetRef": other_raised}));
    table.learn(None, &json!({"targetRef": other_raised}));
    assert!(
        !ok(&table, &other_raised),
        "raised through another target's call"
    );
    table.learn(None, &json!({"targetRef": at(5)}));
    assert!(!ok(&table, &at(5)), "raised through a targetless call");
    table.learn(Some(&other_minted), &json!({"targetRef": other_raised}));
    assert!(ok(&table, &other_raised), "raised through its own call");
    // Every other field must equal the minted ref, the turn must match, and the frame's
    // targetRef must equal the one in the args.
    let mut forged = minted.clone();
    forged["kind"] = json!("tab");
    assert!(!ok(&table, &forged));
    assert!(!ok(&table, &json!({"id":"forged","generation":1})));
    assert!(table.resolve("two", Some(&minted), Some(&minted)).is_none());
    assert!(table.resolve("one", Some(&minted), Some(&at(3))).is_none());
}

/// Generation flow through the real dispatcher with a protocol-level child: bind, observe
/// (the engine raises the generation), then input at the raised, an older issued and a
/// never-issued generation.
#[tokio::test]
async fn the_host_follows_engine_generations_and_refuses_a_generation_never_issued() {
    use super::super::app_port::{AppMethod, Effect};
    let reference = |g: u32| {
        format!(
            r#"{{\"environmentId\":\"thread\",\"generation\":{g},\"id\":\"$ID\",\"kind\":\"app\",\"runId\":\"run\",\"turnId\":\"turn\"}}"#
        )
    };
    let call = |id: u32, method: &str, g: u32| {
        let r = reference(g);
        format!(
            r#"echo "{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":{id},\"method\":\"{method}\",\"args\":[{{\"targetRef\":{r}}}],\"targetRef\":{r}}}"
read reply
"#
        )
    };
    let calls = call_line(1, "bind_app", "{\"name\":\"X\"}", None)
        + r#"ID=$(printf '%s' "$reply" | sed -n 's/.*"id":"\(target[^"]*\)".*/\1/p')
"# + &call(2, "get_window_state", 1)
        + &call(3, "click", 2)
        + &call(4, "click", 1)
        + &call(5, "click", 3);
    let dir = tempfile::tempdir().unwrap();
    let app = std::sync::Arc::new(super::super::app_port::fake::FakeApp::new());
    app.reply(
        AppMethod::BindApp,
        json!({"binding": {"pid": 1, "windowId": 2}}),
        Effect::NotSent,
    );
    app.bump_target_ref(AppMethod::GetWindowState);
    let mut child = ScreenChild::spawn(&protocol_child(dir.path(), &calls))
        .await
        .unwrap();
    let result = child
        .run_with_engine(
            cell_request(),
            "thread",
            Some(app.clone()),
            None,
            None,
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .await;
    assert!(result.is_ok(), "{result:?}");
    let calls = app.calls();
    let seen: Vec<_> = calls
        .iter()
        .map(|c| {
            (
                c.method,
                c.ctx
                    .target_ref
                    .as_ref()
                    .and_then(|r| r["generation"].as_u64()),
            )
        })
        .collect();
    assert_eq!(
        seen,
        vec![
            (AppMethod::BindApp, None),
            (AppMethod::GetWindowState, Some(1)),
            (AppMethod::Click, Some(2)),
            (AppMethod::Click, Some(1)),
        ],
        "generation 3 was never issued, so its click never reaches the engine"
    );
    let id = calls[1].ctx.target_ref.as_ref().unwrap()["id"]
        .as_str()
        .unwrap();
    assert!(id.starts_with("target"), "{id}");
    assert_eq!(
        calls[1].ctx.limits,
        super::super::app_port::AppLimits::default(),
        "no lowered limits: the contract defaults"
    );
    assert!(
        calls[1].args.get("targetRef").is_none(),
        "targetRef stays out of args"
    );
}

#[tokio::test]
async fn app_calls_without_engine_explain_unavailability() {
    let mut child = ScreenChild::spawn(&crate::screen::test_support::ensure_helper())
        .await
        .unwrap();
    let result = child.run(CellRequest { code: "try { return await screen.list_apps() } catch (e) { return ({code:e.code, nextStep:e.nextStep, nothingSent:e.nothingSent}) }", ..cell_request() }).await.unwrap();
    assert_eq!(
        result["value"],
        json!({"code":"computer_use_unavailable", "nextStep":"Computer use is not available on this device yet", "nothingSent":true})
    );
}

#[tokio::test]
async fn helper_has_own_process_group_and_lower_priority() {
    let mut child = ScreenChild::spawn(&crate::screen::test_support::ensure_helper())
        .await
        .unwrap();
    let pid = child.child.id().unwrap() as libc::pid_t;
    // SAFETY: querying the live child does not change process state.
    let (group, priority, host) = unsafe {
        (
            libc::getpgid(pid),
            libc::getpriority(libc::PRIO_PROCESS, pid as libc::id_t),
            libc::getpriority(libc::PRIO_PROCESS, 0),
        )
    };
    child.kill().await;
    assert_eq!(group, pid);
    assert_eq!(
        priority,
        (host + 10).min(19),
        "the cell runs 10 below the spawning thread"
    );
}

/// The engine sees the cell's lowered limits, and a reply larger than the return limit is
/// refused with a typed error that keeps whether the call may have acted.
#[tokio::test]
async fn app_calls_carry_the_cell_limits_and_oversized_replies_are_refused() {
    use super::super::app_port::{AppLimits, AppMethod, Effect};
    let record = "printf '%s\\n' \"$reply\" >> \"$0.replies\"\n";
    let calls = call_line(1, "list_apps", "{}", None)
        + record
        + &call_line(2, "launch_app", "{\"name\":\"X\"}", None)
        + record;
    let dir = tempfile::tempdir().unwrap();
    let app = std::sync::Arc::new(super::super::app_port::fake::FakeApp::new());
    app.reply(
        AppMethod::ListApps,
        json!({"apps": "x".repeat(200)}),
        Effect::NotSent,
    );
    app.reply(
        AppMethod::LaunchApp,
        json!({"log": "y".repeat(200)}),
        Effect::Started,
    );
    let landed = std::sync::Arc::new(std::sync::Mutex::new(Default::default()));
    let path = protocol_child(dir.path(), &calls);
    let mut child = ScreenChild::spawn(&path).await.unwrap();
    let result = child
        .run_with_engine(
            CellRequest {
                limits: json!({"returnBytes": 64, "treeBytes": 512}),
                ..cell_request()
            },
            "thread",
            Some(app.clone()),
            None,
            None,
            Default::default(),
            landed.clone(),
            Default::default(),
            Default::default(),
        )
        .await;
    assert!(result.is_ok(), "{result:?}");
    let calls = app.calls();
    assert_eq!(calls.len(), 2);
    for call in &calls {
        assert_eq!(
            call.ctx.limits,
            AppLimits {
                tree_bytes: 512,
                return_bytes: 64,
                image_bytes: goat2_contracts::screen_run::SCREEN_IMAGE_BYTES,
            }
        );
    }
    // The child wrote its result line only after recording every reply, so the file is complete.
    let replies: Vec<Value> = std::fs::read_to_string(path.with_extension("replies"))
        .or_else(|_| std::fs::read_to_string(format!("{}.replies", path.display())))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 2);
    assert_eq!(
        replies[0]["error"]["code"], "reply_too_large",
        "{}",
        replies[0]
    );
    assert_eq!(replies[0]["error"]["effectStarted"], false);
    assert_eq!(
        replies[1]["error"]["code"], "reply_too_large",
        "{}",
        replies[1]
    );
    assert_eq!(replies[1]["error"]["effectStarted"], true);
    assert!(landed.lock().unwrap().contains(&2));
    assert!(!landed.lock().unwrap().contains(&1));
}

/// Screenshot rules at the host: the image must name itself as the value's imageRef, be
/// png or jpeg, be new in the cell and fit the cell's image budget; each refusal keeps the
/// call's effect and nothing refused is held.
#[tokio::test]
async fn screenshots_are_checked_against_their_reply_and_the_cell_image_budget() {
    use super::super::app_port::{AppImage, AppMethod, Effect};
    let record = "printf '%s\\n' \"$reply\" >> \"$0.replies\"\n";
    let calls: String = (1..=4)
        .map(|id| call_line(id, "list_apps", "{}", None) + record)
        .chain(std::iter::once(
            call_line(5, "launch_app", "{\"name\":\"X\"}", None) + record,
        ))
        .collect();
    let image = |r: &str, mime: &'static str, len: usize| AppImage {
        image_ref: r.into(),
        mime_type: mime,
        bytes: vec![1; len],
    };
    let dir = tempfile::tempdir().unwrap();
    let app = std::sync::Arc::new(super::super::app_port::fake::FakeApp::new());
    let list = |value: Value, img: AppImage| {
        app.reply_with_image(AppMethod::ListApps, value, img, Effect::NotSent)
    };
    list(json!({"imageRef":"a"}), image("a", "image/png", 4));
    list(json!({"imageRef":"x"}), image("b", "image/png", 1));
    list(json!({"imageRef":"c"}), image("c", "image/gif", 1));
    list(json!({"imageRef":"a"}), image("a", "image/jpeg", 1));
    app.reply_with_image(
        AppMethod::LaunchApp,
        json!({"imageRef":"d"}),
        image("d", "image/png", 8),
        Effect::Started,
    );
    let landed = std::sync::Arc::new(std::sync::Mutex::new(Default::default()));
    let held = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let path = protocol_child(dir.path(), &calls);
    let mut child = ScreenChild::spawn(&path).await.unwrap();
    let result = child
        .run_with_engine(
            CellRequest {
                limits: json!({"imageBytes": 10}),
                ..cell_request()
            },
            "thread",
            Some(app.clone()),
            None,
            None,
            Default::default(),
            landed.clone(),
            held.clone(),
            Default::default(),
        )
        .await;
    assert!(result.is_ok(), "{result:?}");
    // The child wrote its result line only after recording every reply, so the file is complete.
    let replies: Vec<Value> = std::fs::read_to_string(format!("{}.replies", path.display()))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 5);
    assert_eq!(replies[0]["result"]["v"]["imageRef"], "a", "{}", replies[0]);
    for (reply, code, started) in [
        (&replies[1], "invalid_image", false),
        (&replies[2], "invalid_image", false),
        (&replies[3], "invalid_image", false),
        (&replies[4], "image_too_large", true),
    ] {
        assert_eq!(reply["error"]["code"], code, "{reply}");
        assert_eq!(reply["error"]["effectStarted"], started, "{reply}");
    }
    let held = held.lock().unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].image_ref, "a");
    assert!(landed.lock().unwrap().contains(&5));
}

struct MockGoatPort {
    read_barrier: Option<Arc<tokio::sync::Barrier>>,
    write_active: std::sync::atomic::AtomicUsize,
    write_max_overlap: std::sync::atomic::AtomicUsize,
    calls: std::sync::Mutex<Vec<(String, Value, Option<String>)>>,
    needs_human_on: Option<String>,
}

impl MockGoatPort {
    fn new() -> Self {
        Self {
            read_barrier: None,
            write_active: std::sync::atomic::AtomicUsize::new(0),
            write_max_overlap: std::sync::atomic::AtomicUsize::new(0),
            calls: std::sync::Mutex::new(Vec::new()),
            needs_human_on: None,
        }
    }
}

#[async_trait::async_trait]
impl super::super::goat_port::GoatCallPort for MockGoatPort {
    fn is_read_only(&self, path: &str) -> Option<bool> {
        match path {
            "thread.list" | "thread.read" | "workspace.read" | "goat.describe" => Some(true),
            "provider.update" | "thread.send" | "task.create" => Some(false),
            _ => None,
        }
    }

    async fn call(
        &self,
        path: &str,
        args: Value,
        idempotency_key: Option<String>,
        _meta: super::super::goat_port::CodeCellCallMeta,
    ) -> super::super::goat_port::GoatCallOutcome {
        use super::super::goat_port::GoatCallOutcome;
        self.calls
            .lock()
            .unwrap()
            .push((path.to_owned(), args.clone(), idempotency_key.clone()));

        if self.needs_human_on.as_deref() == Some(path) {
            return GoatCallOutcome::NeedsHuman {
                handoff: crate::api::Handoff {
                    handoff_id: "req_code_approval".to_owned(),
                    approval: None,
                    kind: "approval".to_owned(),
                    title: format!("Approve {path}"),
                    state: "pending".to_owned(),
                    expires_at: None,
                    target_path: path.to_owned(),
                },
                next: Some(crate::api::NextCall {
                    after: "approval".to_owned(),
                    path: "code.run".to_owned(),
                    args: None,
                }),
            };
        }

        if self.is_read_only(path) == Some(true) {
            if let Some(barrier) = &self.read_barrier {
                barrier.wait().await;
            }
            return GoatCallOutcome::Ok {
                value: json!({"ok": true, "path": path, "args": args, "key": idempotency_key}),
            };
        }

        // Write path: track concurrency to prove writes are strictly serialized.
        let active = self.write_active.fetch_add(1, Ordering::SeqCst) + 1;
        self.write_max_overlap.fetch_max(active, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(25)).await;
        self.write_active.fetch_sub(1, Ordering::SeqCst);
        GoatCallOutcome::Ok {
            value: json!({"written": true, "path": path, "args": args, "key": idempotency_key}),
        }
    }

    fn redact_text(&self, text: &str) -> String {
        text.replace("SECRET_KEY_VALUE", "[REDACTED]")
    }
}

#[tokio::test]
async fn code_mode_runs_reads_in_parallel_and_serializes_writes_fifo() {
    let mut port_raw = MockGoatPort::new();
    // Barrier of 2 proves BOTH read calls are simultaneously in flight on the JoinSet!
    port_raw.read_barrier = Some(Arc::new(tokio::sync::Barrier::new(2)));
    let port = Arc::new(port_raw);
    let journal = Arc::new(super::super::journal::CellJournalStore::new());
    let ctx = super::super::goat_port::CodeCellRunContext {
        lineage_id: "lin_par".to_owned(),
        port: port.clone(),
        journal,
        turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
    };

    // Emit 2 parallel reads AND 2 pipelined writes before reading replies.
    let calls = concat!(
        "echo '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":1,\"method\":\"goat.call\",\"path\":\"workspace.read\",\"args\":[{\"path\":\"a.txt\"}],\"parallel\":true}'\n",
        "echo '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":2,\"method\":\"goat.call\",\"path\":\"workspace.read\",\"args\":[{\"path\":\"b.txt\"}],\"parallel\":true}'\n",
        "echo '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":3,\"method\":\"goat.call\",\"path\":\"thread.send\",\"args\":[{\"seq\":1}]}'\n",
        "echo '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":4,\"method\":\"goat.call\",\"path\":\"thread.send\",\"args\":[{\"seq\":2}]}'\n",
        "read r1\nprintf '%s\\n' \"$r1\" >> \"$0.replies\"\n",
        "read r2\nprintf '%s\\n' \"$r2\" >> \"$0.replies\"\n",
        "read r3\nprintf '%s\\n' \"$r3\" >> \"$0.replies\"\n",
        "read r4\nprintf '%s\\n' \"$r4\" >> \"$0.replies\"\n",
    );
    let dir = tempfile::tempdir().unwrap();
    let path = protocol_child(dir.path(), calls);
    let mut child = ScreenChild::spawn(&path).await.unwrap();
    let out = child
        .run_with_engine(
            CellRequest {
                wall_ms: 10_000,
                mode: super::super::goat_port::CellMode::Code,
                code_ctx: Some(ctx),
                ..cell_request()
            },
            "thread",
            None,
            None,
            None,
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .await
        .unwrap();
    assert_eq!(out.frame["status"], "completed");
    assert!(out.needs_human.is_none());
    assert_eq!(
        port.write_max_overlap.load(Ordering::SeqCst),
        1,
        "writes must never overlap"
    );
    let recorded = port.calls.lock().unwrap();
    let write_seqs: Vec<u64> = recorded
        .iter()
        .filter(|(p, _, _)| p == "thread.send")
        .map(|(_, a, _)| a["seq"].as_u64().unwrap())
        .collect();
    assert_eq!(write_seqs, vec![1, 2], "writes must execute strictly FIFO");
    // Also verify workspace.read preserved its own `path` argument (not confused with tool path).
    let read_files: Vec<&str> = recorded
        .iter()
        .filter(|(p, _, _)| p == "workspace.read")
        .map(|(_, a, _)| a["path"].as_str().unwrap())
        .collect();
    assert_eq!(read_files.len(), 2);
    assert!(read_files.contains(&"a.txt") && read_files.contains(&"b.txt"));
}

#[tokio::test]
async fn code_mode_rejects_parallel_write_and_wait_and_enforces_task_caps() {
    let port = Arc::new(MockGoatPort::new());
    let journal = Arc::new(super::super::journal::CellJournalStore::new());
    let turn_tasks = Arc::new(std::sync::atomic::AtomicU32::new(6)); // Only 2 left in turn!
    let ctx = super::super::goat_port::CodeCellRunContext {
        lineage_id: "lin_guards".to_owned(),
        port: port.clone(),
        journal,
        turn_task_count: turn_tasks.clone(),
    };
    let record = "printf '%s\\n' \"$reply\" >> \"$0.replies\"\n";
    let calls = format!(
        "echo '{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":1,\"method\":\"goat.call\",\"path\":\"provider.update\",\"args\":[{{}}],\"parallel\":true}}'\nread reply\n{record}\
             echo '{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":2,\"method\":\"goat.call\",\"path\":\"thread.wait\",\"args\":[{{}}]}}'\nread reply\n{record}\
             echo '{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":3,\"method\":\"goat.task\",\"args\":[{{\"task\":\"a\",\"mode\":\"wait\"}}]}}'\nread reply\n{record}\
             echo '{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":4,\"method\":\"goat.task\",\"args\":[{{\"task\":\"t1\"}}]}}'\nread reply\n{record}\
             echo '{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":5,\"method\":\"goat.task\",\"args\":[{{\"task\":\"t2\"}}]}}'\nread reply\n{record}\
             echo '{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":6,\"method\":\"goat.task\",\"args\":[{{\"task\":\"t3\"}}]}}'\nread reply\n{record}"
    );
    let dir = tempfile::tempdir().unwrap();
    let path = protocol_child(dir.path(), &calls);
    let mut child = ScreenChild::spawn(&path).await.unwrap();
    let out = child
        .run_with_engine(
            CellRequest {
                wall_ms: 10_000,
                mode: super::super::goat_port::CellMode::Code,
                code_ctx: Some(ctx),
                ..cell_request()
            },
            "thread",
            None,
            None,
            None,
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .await
        .unwrap();
    assert_eq!(out.frame["status"], "completed");
    let replies: Vec<Value> = std::fs::read_to_string(format!("{}.replies", path.display()))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(replies[0]["error"]["code"], "parallel_read_only");
    assert_eq!(replies[1]["error"]["code"], "invalid_argument");
    assert_eq!(replies[2]["error"]["code"], "invalid_argument");
    assert_eq!(replies[3]["result"]["v"]["args"]["mode"], "async");
    assert_eq!(replies[4]["result"]["v"]["args"]["mode"], "async");
    assert_eq!(replies[5]["error"]["code"], "task_limit");
    assert_eq!(turn_tasks.load(Ordering::SeqCst), 8);
}

#[tokio::test]
async fn code_mode_needs_human_aborts_cell_and_resume_replays_completed_steps() {
    let mut port_raw = MockGoatPort::new();
    port_raw.needs_human_on = Some("provider.update".to_owned());
    let port = Arc::new(port_raw);
    let journal = Arc::new(super::super::journal::CellJournalStore::new());

    // Step 0 completes (`thread.list`), Step 1 blocks (`provider.update` with a secret in args).
    // Child reads the `abort` frame and replies with `status: "aborted"`.
    let calls1 = concat!(
        "echo '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":1,\"method\":\"goat.call\",\"path\":\"thread.list\",\"args\":[{\"limit\":5}],\"callLine\":2}'\n",
        "read r1\n",
        "echo '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":2,\"method\":\"goat.call\",\"path\":\"provider.update\",\"args\":[{\"token\":\"SECRET_KEY_VALUE\"}],\"callLine\":4}'\n",
        "read abort_frame\n",
        "printf '%s\\n' \"$abort_frame\" > \"$0.abort\"\n",
        "echo '{\"t\":\"result\",\"cellId\":\"cell\",\"status\":\"aborted\",\"console\":[]}'\n",
    );
    let dir = tempfile::tempdir().unwrap();
    let path1 = protocol_child(dir.path(), calls1);
    let mut child1 = ScreenChild::spawn(&path1).await.unwrap();
    let ctx1 = super::super::goat_port::CodeCellRunContext {
        lineage_id: "lin_resume".to_owned(),
        port: port.clone(),
        journal: journal.clone(),
        turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
    };
    let out1 = child1
        .run_with_engine(
            CellRequest {
                wall_ms: 10_000,
                mode: super::super::goat_port::CellMode::Code,
                code_ctx: Some(ctx1),
                ..cell_request()
            },
            "thread",
            None,
            None,
            None,
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .await
        .unwrap();
    assert!(out1.poisoned);
    let abort = out1.needs_human.expect("needs_human abort");
    assert_eq!(abort.blocked_step, 1);
    assert_eq!(abort.blocked_path, "provider.update");
    assert_eq!(abort.blocked_line, Some(4));
    assert_eq!(abort.cell_abort.completed_count, 1);
    assert_eq!(
        abort.cell_abort.recent_keys,
        vec!["codecell:lin_resume:step:0"]
    );
    let summary_str = abort
        .cell_abort
        .blocked_call
        .args_summary
        .as_deref()
        .unwrap();
    assert!(!summary_str.contains("SECRET_KEY_VALUE"));
    assert!(summary_str.contains("[REDACTED]"));
    let abort_wire: Value = serde_json::from_str(
        &std::fs::read_to_string(format!("{}.abort", path1.display())).unwrap(),
    )
    .unwrap();
    assert_eq!(abort_wire["t"], "abort");
    assert_eq!(abort_wire["reason"], "needs_human");

    // Now resume with same lineage_id: Step 0 replays from journal (port NOT called again),
    // and a mutated Step 0 in a separate run returns `idempotency_conflict`.
    let port2 = Arc::new(MockGoatPort::new());
    let ctx2 = super::super::goat_port::CodeCellRunContext {
        lineage_id: "lin_resume".to_owned(),
        port: port2.clone(),
        journal: journal.clone(),
        turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
    };
    let record = "printf '%s\\n' \"$reply\" >> \"$0.replies\"\n";
    let calls2 = format!(
        "echo '{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":1,\"method\":\"goat.call\",\"path\":\"thread.list\",\"args\":[{{\"limit\":5}}]}}'\nread reply\n{record}\
             echo '{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":2,\"method\":\"goat.call\",\"path\":\"provider.update\",\"args\":[{{\"enabled\":true}}]}}'\nread reply\n{record}"
    );
    let path2 = protocol_child(dir.path(), &calls2);
    let mut child2 = ScreenChild::spawn(&path2).await.unwrap();
    let out2 = child2
        .run_with_engine(
            CellRequest {
                wall_ms: 10_000,
                mode: super::super::goat_port::CellMode::Code,
                code_ctx: Some(ctx2),
                ..cell_request()
            },
            "thread",
            None,
            None,
            None,
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .await
        .unwrap();
    assert_eq!(out2.frame["status"], "completed");
    let calls_made = port2.calls.lock().unwrap();
    assert_eq!(
        calls_made.len(),
        1,
        "step 0 must replay without calling port"
    );
    assert_eq!(calls_made[0].0, "provider.update");
    assert_eq!(
        calls_made[0].2.as_deref(),
        Some("codecell:lin_resume:step:1")
    );
}

struct BlockingWritePort {
    started: Arc<tokio::sync::Notify>,
    calls: std::sync::Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl super::super::goat_port::GoatCallPort for BlockingWritePort {
    fn is_read_only(&self, _path: &str) -> Option<bool> {
        Some(false)
    }
    async fn call(
        &self,
        path: &str,
        _args: Value,
        _idempotency_key: Option<String>,
        _meta: super::super::goat_port::CodeCellCallMeta,
    ) -> super::super::goat_port::GoatCallOutcome {
        self.calls.lock().unwrap().push(path.to_owned());
        self.started.notify_one();
        std::future::pending::<()>().await;
        unreachable!()
    }
    fn redact_text(&self, text: &str) -> String {
        text.to_owned()
    }
}

/// R2-P1-A (case 1): an unkeyed write (`user.send`) still running when the child sends its
/// `result` frame (e.g. cell deadline or unawaited write) MUST be persisted as
/// `unknown_outcome`, so resuming with that `lineageId` returns `UnknownOutcome` and invokes
/// the write tool ZERO times.
#[tokio::test]
async fn p1_a_unkeyed_write_interrupted_by_child_result_never_runs_twice_on_resume() {
    let dir = tempfile::tempdir().unwrap();
    let journal = Arc::new(super::super::journal::CellJournalStore::new());
    journal.create_lineage("thread", "lin_p1a_result");

    let started = Arc::new(tokio::sync::Notify::new());
    let port1 = Arc::new(BlockingWritePort {
        started: started.clone(),
        calls: std::sync::Mutex::new(Vec::new()),
    });
    let gate_file = dir.path().join("release_result");
    // Child emits unkeyed write call `user.send`, then waits for host to confirm the write
    // started (`gate_file`) before returning `result` (status: deadline) without waiting.
    let calls1 = format!(
        "echo '{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":1,\"method\":\"goat.call\",\"path\":\"user.send\",\"args\":[{{\"text\":\"hi\"}}]}}'\n\
             while [ ! -f \"{}\" ]; do :; done\n\
             echo '{{\"t\":\"result\",\"cellId\":\"cell\",\"status\":\"deadline\"}}'\n",
        gate_file.display()
    );
    let path1 = protocol_child(dir.path(), &calls1);
    let mut child1 = ScreenChild::spawn(&path1).await.unwrap();
    let gate_file_clone = gate_file.clone();
    let release_task = tokio::spawn(async move {
        started.notified().await;
        std::fs::write(&gate_file_clone, b"go").unwrap();
    });
    let ctx1 = super::super::goat_port::CodeCellRunContext {
        lineage_id: "lin_p1a_result".to_owned(),
        port: port1.clone(),
        journal: journal.clone(),
        turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
    };
    let landed = Arc::new(std::sync::Mutex::new(std::collections::BTreeSet::new()));
    let out1 = child1
        .run_with_engine(
            CellRequest {
                wall_ms: 10_000,
                mode: super::super::goat_port::CellMode::Code,
                code_ctx: Some(ctx1),
                ..cell_request()
            },
            "thread",
            None,
            None,
            None,
            Default::default(),
            landed.clone(),
            Default::default(),
            Default::default(),
        )
        .await
        .unwrap();
    release_task.await.unwrap();
    assert_eq!(out1.frame["status"], "deadline");
    assert!(landed.lock().unwrap().contains(&1));
    assert_eq!(port1.calls.lock().unwrap().len(), 1);

    // Resume with the same `lineageId`: MUST fail closed with `UnknownOutcome` and NEVER call
    // `user.send` again.
    let port2 = Arc::new(BlockingWritePort {
        started: Arc::new(tokio::sync::Notify::new()),
        calls: std::sync::Mutex::new(Vec::new()),
    });
    let calls2 = "echo '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":1,\"method\":\"goat.call\",\"path\":\"user.send\",\"args\":[{\"text\":\"hi\"}]}'\nread reply\n";
    let path2 = protocol_child(dir.path(), calls2);
    let mut child2 = ScreenChild::spawn(&path2).await.unwrap();
    let ctx2 = super::super::goat_port::CodeCellRunContext {
        lineage_id: "lin_p1a_result".to_owned(),
        port: port2.clone(),
        journal: journal.clone(),
        turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
    };
    let out2 = child2
        .run_with_engine(
            CellRequest {
                wall_ms: 10_000,
                mode: super::super::goat_port::CellMode::Code,
                code_ctx: Some(ctx2),
                ..cell_request()
            },
            "thread",
            None,
            None,
            None,
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .await
        .unwrap();
    assert_eq!(
        out2.unknown_outcome,
        Some((0, "user.send".to_owned())),
        "resuming interrupted write must fail closed with UnknownOutcome"
    );
    assert!(
        port2.calls.lock().unwrap().is_empty(),
        "user.send must NEVER run a second time on resume"
    );
}

/// R2-P1-A (case 2): an unkeyed write still running when the cell future is dropped (e.g.
/// backstop timeout or stop cancellation) MUST be persisted as `unknown_outcome` by
/// `InFlightWrite::drop`, so resuming with that `lineageId` returns `UnknownOutcome` and calls
/// the write tool ZERO times.
#[tokio::test]
async fn p1_a_unkeyed_write_interrupted_by_cancel_drop_never_runs_twice_on_resume() {
    let dir = tempfile::tempdir().unwrap();
    let journal = Arc::new(super::super::journal::CellJournalStore::new());
    journal.create_lineage("thread", "lin_p1a_cancel");

    let started = Arc::new(tokio::sync::Notify::new());
    let port1 = Arc::new(BlockingWritePort {
        started: started.clone(),
        calls: std::sync::Mutex::new(Vec::new()),
    });
    let calls1 = "echo '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":1,\"method\":\"goat.call\",\"path\":\"user.send\",\"args\":[{\"text\":\"stop-me\"}]}'\nread reply\n";
    let path1 = protocol_child(dir.path(), calls1);
    let mut child1 = ScreenChild::spawn(&path1).await.unwrap();
    let ctx1 = super::super::goat_port::CodeCellRunContext {
        lineage_id: "lin_p1a_cancel".to_owned(),
        port: port1.clone(),
        journal: journal.clone(),
        turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
    };
    let landed = Arc::new(std::sync::Mutex::new(std::collections::BTreeSet::new()));
    let run_fut = child1.run_with_engine(
        CellRequest {
            mode: super::super::goat_port::CellMode::Code,
            code_ctx: Some(ctx1),
            ..cell_request()
        },
        "thread",
        None,
        None,
        None,
        Default::default(),
        landed.clone(),
        Default::default(),
        Default::default(),
    );
    // Cancel (drop) the running cell the instant the write is proved in-flight.
    tokio::select! {
        _ = run_fut => panic!("run_fut should not complete while write is blocked"),
        _ = started.notified() => {}
    }
    assert!(landed.lock().unwrap().contains(&1));
    assert_eq!(port1.calls.lock().unwrap().len(), 1);
    assert_eq!(
        journal.replay_or_admit(
            "thread",
            "lin_p1a_cancel",
            0,
            "user.send",
            &json!({"text": "stop-me"}),
        ),
        super::super::journal::ReplayDecision::UnknownOutcome {
            step_index: 0,
            path: "user.send".to_owned(),
        },
        "dropping cell with in-flight write must durably record unknown_outcome"
    );
}

struct EffectStartedErrorPort {
    calls: std::sync::Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl super::super::goat_port::GoatCallPort for EffectStartedErrorPort {
    fn is_read_only(&self, _path: &str) -> Option<bool> {
        Some(false)
    }
    async fn call(
        &self,
        path: &str,
        _args: Value,
        _idempotency_key: Option<String>,
        _meta: super::super::goat_port::CodeCellCallMeta,
    ) -> super::super::goat_port::GoatCallOutcome {
        self.calls.lock().unwrap().push(path.to_owned());
        super::super::goat_port::GoatCallOutcome::Error {
            code: "unknown_outcome".to_owned(),
            reason: "transport_cut".to_owned(),
            message: "connection dropped after send".to_owned(),
            retryable: false,
            effect_started: true,
        }
    }
    fn redact_text(&self, text: &str) -> String {
        text.to_owned()
    }
}

/// R2-P1-A (case 3): a write returning `Error { effect_started: true }` MUST be persisted as
/// `unknown_outcome` even if the script catches the error and finishes (or hits `NeedsHuman`
/// later), so resuming with that `lineageId` returns `UnknownOutcome` and calls the tool ZERO
/// times.
#[tokio::test]
async fn p1_a_write_effect_started_error_caught_by_script_never_runs_twice_on_resume() {
    let dir = tempfile::tempdir().unwrap();
    let journal = Arc::new(super::super::journal::CellJournalStore::new());
    journal.create_lineage("thread", "lin_p1a_err");

    let port1 = Arc::new(EffectStartedErrorPort {
        calls: std::sync::Mutex::new(Vec::new()),
    });
    let calls1 = "echo '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":1,\"method\":\"goat.call\",\"path\":\"user.send\",\"args\":[{\"text\":\"maybe\"}]}'\nread reply\n";
    let path1 = protocol_child(dir.path(), calls1);
    let mut child1 = ScreenChild::spawn(&path1).await.unwrap();
    let ctx1 = super::super::goat_port::CodeCellRunContext {
        lineage_id: "lin_p1a_err".to_owned(),
        port: port1.clone(),
        journal: journal.clone(),
        turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
    };
    let out1 = child1
        .run_with_engine(
            CellRequest {
                wall_ms: 10_000,
                mode: super::super::goat_port::CellMode::Code,
                code_ctx: Some(ctx1),
                ..cell_request()
            },
            "thread",
            None,
            None,
            None,
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .await
        .unwrap();
    assert_eq!(out1.frame["status"], "completed");
    assert_eq!(port1.calls.lock().unwrap().len(), 1);

    // Resume with same `lineageId`: MUST fail closed with `UnknownOutcome` and ZERO port calls.
    let port2 = Arc::new(EffectStartedErrorPort {
        calls: std::sync::Mutex::new(Vec::new()),
    });
    let path2 = protocol_child(dir.path(), calls1);
    let mut child2 = ScreenChild::spawn(&path2).await.unwrap();
    let ctx2 = super::super::goat_port::CodeCellRunContext {
        lineage_id: "lin_p1a_err".to_owned(),
        port: port2.clone(),
        journal: journal.clone(),
        turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
    };
    let out2 = child2
        .run_with_engine(
            CellRequest {
                wall_ms: 10_000,
                mode: super::super::goat_port::CellMode::Code,
                code_ctx: Some(ctx2),
                ..cell_request()
            },
            "thread",
            None,
            None,
            None,
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .await
        .unwrap();
    assert_eq!(out2.unknown_outcome, Some((0, "user.send".to_owned())));
    assert!(
        port2.calls.lock().unwrap().is_empty(),
        "user.send must NEVER run a second time after effect_started error"
    );
}

#[tokio::test]
async fn host_rejects_malformed_cursor_calls_and_theme_motion_overrides_from_raw_child() {
    let record = "printf '%s\\n' \"$reply\" >> \"$0.replies\"\n";
    let calls: String = [
        // 1. Non-boolean enabled
        call_line(1, "cursor_set_enabled", "{\"enabled\":\"true\"}", None),
        // 2. Attempt to pass theme/motion override alongside enabled
        call_line(
            2,
            "cursor_set_enabled",
            "{\"enabled\":true,\"theme\":\"custom\"}",
            None,
        ),
        // 3. targetRef attached to cursor_state
        call_line(
            3,
            "cursor_state",
            "{}",
            Some("{\"kind\":\"app\",\"id\":\"t1\"}"),
        ),
        // 4. Unexpected argument on cursor_state
        call_line(4, "cursor_state", "{\"motion\":\"fast\"}", None),
        // 5. Valid cursor_set_enabled(true) while host ceiling is false
        call_line(5, "cursor_set_enabled", "{\"enabled\":true}", None),
    ]
    .into_iter()
    .map(|line| line + record)
    .collect();

    let dir = tempfile::tempdir().unwrap();
    let app = std::sync::Arc::new(super::super::app_port::fake::FakeApp::new());
    app.set_host_cursor_allowed(false);
    let phases = crate::cursor::ScreenCursorPhases::new(|_| {});
    let landed = std::sync::Arc::new(std::sync::Mutex::new(Default::default()));
    let path = protocol_child(dir.path(), &calls);
    let mut child = ScreenChild::spawn(&path).await.unwrap();
    let result = child
        .run_with_engine(
            cell_request(),
            "thread",
            Some(app),
            None,
            Some(phases),
            Default::default(),
            landed.clone(),
            Default::default(),
            Default::default(),
        )
        .await;
    assert!(result.is_ok(), "{result:?}");
    let replies: Vec<Value> = std::fs::read_to_string(format!("{}.replies", path.display()))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 5);
    for reply in &replies[0..4] {
        assert_eq!(reply["error"]["code"], "invalid_argument", "{reply}");
        assert_eq!(reply["error"]["effectStarted"], false, "{reply}");
    }
    assert_eq!(
        replies[4]["result"]["v"],
        json!({"enabled": false, "visible": false}),
        "{}",
        replies[4]
    );
    assert!(landed.lock().unwrap().is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn code_cell_in_plan_mode_refuses_screen_tab_cursor_and_app_calls_with_plan_mode_read_only() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct PlanReadOnlyPort {
        reads: AtomicUsize,
    }
    #[async_trait::async_trait]
    impl super::super::goat_port::GoatCallPort for PlanReadOnlyPort {
        fn is_read_only(&self, path: &str) -> Option<bool> {
            Some(path == "thread.list")
        }
        async fn call(
            &self,
            path: &str,
            _args: Value,
            _idempotency_key: Option<String>,
            _meta: super::super::goat_port::CodeCellCallMeta,
        ) -> super::super::goat_port::GoatCallOutcome {
            self.reads.fetch_add(1, Ordering::AcqRel);
            super::super::goat_port::GoatCallOutcome::Ok {
                value: json!({ "path": path, "ok": true }),
            }
        }
        fn redact_text(&self, text: &str) -> String {
            text.to_owned()
        }
        async fn is_plan_mode(&self) -> bool {
            true
        }
    }

    struct SpyTabPort {
        sends: AtomicUsize,
    }
    #[async_trait::async_trait]
    impl super::super::relay::TabPort for SpyTabPort {
        fn thread_key(
            &self,
            thread: &goat2_contracts::ThreadId,
        ) -> Option<goat2_contracts::screen_relay::ScreenRelayThreadKey> {
            goat2_contracts::screen_relay::ScreenRelayThreadKey::new(format!(
                "env:{}",
                thread.as_str()
            ))
        }
        async fn send(
            &self,
            _thread: &goat2_contracts::ThreadId,
            _request: goat2_contracts::screen_relay::ScreenTabRequest,
            _deadline: tokio::time::Instant,
        ) -> super::super::relay::TabSend {
            self.sends.fetch_add(1, Ordering::AcqRel);
            panic!("Plan mode must never dispatch tab requests to TabPort");
        }
    }

    let record = "printf '%s\\n' \"$reply\" >> \"$0.replies\"\n";
    let calls: String = [
        // 1. Browser open_tab from goat_run in Plan mode -> must be refused
        call_line(1, "open_tab", "{\"url\":\"https://example.com\"}", None),
        // 2. Tab click on a tab target -> must be refused
        call_line(
            2,
            "click",
            "{\"ref\":1}",
            Some("{\"kind\":\"tab\",\"id\":\"tab-1\"}"),
        ),
        // 3. Tab type_text -> must be refused
        call_line(
            3,
            "type_text",
            "{\"text\":\"secret\"}",
            Some("{\"kind\":\"tab\",\"id\":\"tab-1\"}"),
        ),
        // 4. Tab evaluate -> must be refused
        call_line(
            4,
            "tab_evaluate",
            "{\"expression\":\"document.cookie\"}",
            Some("{\"kind\":\"tab\",\"id\":\"tab-1\"}"),
        ),
        // 5. Tab upload -> must be refused
        call_line(
            5,
            "tab_upload",
            "{\"ref\":1,\"paths\":[\"/etc/passwd\"]}",
            Some("{\"kind\":\"tab\",\"id\":\"tab-1\"}"),
        ),
        // 6. Cursor toggle -> must be refused
        call_line(6, "cursor_set_enabled", "{\"enabled\":true}", None),
        // 7. Desktop app click -> must be refused
        call_line(
            7,
            "click",
            "{\"ref\":1}",
            Some("{\"kind\":\"app\",\"id\":\"app-1\"}"),
        ),
        // 8. Read-only goat.call inside the same Plan code cell -> stays allowed
        "echo '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":8,\"method\":\"goat.call\",\"path\":\"thread.list\",\"args\":[{}]}'\nread reply\n"
            .to_owned(),
    ]
    .into_iter()
    .map(|line| line + record)
    .collect();

    let dir = tempfile::tempdir().unwrap();
    let port = std::sync::Arc::new(PlanReadOnlyPort {
        reads: AtomicUsize::new(0),
    });
    let spy_tabs = std::sync::Arc::new(SpyTabPort {
        sends: AtomicUsize::new(0),
    });
    let app = std::sync::Arc::new(super::super::app_port::fake::FakeApp::new());
    let journal = std::sync::Arc::new(super::super::journal::CellJournalStore::new());
    journal.create_lineage("plan-thread", "lineage-plan-1");
    let landed = std::sync::Arc::new(std::sync::Mutex::new(Default::default()));
    let path = protocol_child(dir.path(), &calls);
    let mut child = ScreenChild::spawn(&path).await.unwrap();
    let result = child
        .run_with_engine(
            CellRequest {
                mode: super::super::goat_port::CellMode::Code,
                code_ctx: Some(super::super::goat_port::CodeCellRunContext {
                    lineage_id: "lineage-plan-1".to_owned(),
                    port: port.clone(),
                    journal,
                    turn_task_count: std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0)),
                }),
                ..cell_request()
            },
            "plan-thread",
            Some(app),
            Some(spy_tabs.clone()),
            None,
            Default::default(),
            landed.clone(),
            Default::default(),
            Default::default(),
        )
        .await;
    assert!(result.is_ok(), "{result:?}");
    let replies: Vec<Value> = std::fs::read_to_string(format!("{}.replies", path.display()))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 8, "expected 8 replies, got {replies:?}");
    for reply in &replies[0..7] {
        assert_eq!(reply["error"]["code"], "plan_mode_read_only", "{reply}");
        assert_eq!(reply["error"]["effectStarted"], false, "{reply}");
        assert_eq!(reply["error"]["nothingSent"], true, "{reply}");
    }
    assert_eq!(
        replies[7]["result"]["v"],
        json!({"path": "thread.list", "ok": true}),
        "read-only goat_call must still succeed in Plan code cell: {}",
        replies[7]
    );
    assert_eq!(spy_tabs.sends.load(Ordering::Acquire), 0);
    assert_eq!(port.reads.load(Ordering::Acquire), 1);
    assert!(landed.lock().unwrap().is_empty());
}

struct CustomPayloadGoatPort {
    read_payload: Value,
    write_payload: Value,
    calls: std::sync::Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl super::super::goat_port::GoatCallPort for CustomPayloadGoatPort {
    fn is_read_only(&self, path: &str) -> Option<bool> {
        match path {
            "workspace.read" | "thread.list" => Some(true),
            "thread.send" => Some(false),
            _ => None,
        }
    }

    async fn call(
        &self,
        path: &str,
        _args: Value,
        _idempotency_key: Option<String>,
        _meta: super::super::goat_port::CodeCellCallMeta,
    ) -> super::super::goat_port::GoatCallOutcome {
        self.calls.lock().unwrap().push(path.to_owned());
        if self.is_read_only(path) == Some(true) {
            super::super::goat_port::GoatCallOutcome::Ok {
                value: self.read_payload.clone(),
            }
        } else {
            super::super::goat_port::GoatCallOutcome::Ok {
                value: self.write_payload.clone(),
            }
        }
    }

    fn redact_text(&self, text: &str) -> String {
        text.to_owned()
    }
}

#[tokio::test]
async fn code_mode_allows_large_read_reply_up_to_512kib_without_truncation() {
    let large_payload = json!({
        "path": "big.txt",
        "content": "a".repeat(200 * 1024),
    });
    let port = Arc::new(CustomPayloadGoatPort {
        read_payload: large_payload.clone(),
        write_payload: json!({}),
        calls: std::sync::Mutex::new(Vec::new()),
    });
    let journal = Arc::new(super::super::journal::CellJournalStore::new());
    let ctx = super::super::goat_port::CodeCellRunContext {
        lineage_id: "lin_large_read_ok".to_owned(),
        port: port.clone(),
        journal,
        turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
    };
    let calls = concat!(
        "echo '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":1,\"method\":\"goat.call\",\"path\":\"workspace.read\",\"args\":[{\"path\":\"big.txt\"}]}'\n",
        "IFS= read -r reply\n",
        "printf '%s\\n' \"$reply\" >> \"$0.replies\"\n",
    );
    let dir = tempfile::tempdir().unwrap();
    let path = protocol_child(dir.path(), calls);
    let mut child = ScreenChild::spawn(&path).await.unwrap();
    let out = child
        .run_with_engine(
            CellRequest {
                wall_ms: 10_000,
                mode: super::super::goat_port::CellMode::Code,
                code_ctx: Some(ctx),
                ..cell_request()
            },
            "thread",
            None,
            None,
            None,
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .await
        .unwrap();
    assert_eq!(out.frame["status"], "completed");
    let replies: Vec<Value> = std::fs::read_to_string(format!("{}.replies", path.display()))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 1);
    assert!(replies[0].get("error").is_none(), "{}", replies[0]);
    assert_eq!(replies[0]["result"]["v"], large_payload);
}

#[tokio::test]
async fn code_mode_truncates_oversized_read_reply_into_structured_envelope_and_replays_deterministically()
 {
    // >512 KiB payload with multi-byte UTF-8 ("é🚀" = 6 bytes * 100_000 = 600_000 bytes)
    // plus paging metadata.
    let huge_read = json!({
        "content": "é🚀".repeat(100_000),
        "nextCursor": "cur_page_2",
        "total": 999,
        "hasMore": true,
    });
    let raw_len = serde_json::to_string(&huge_read).unwrap().len();
    assert!(raw_len > goat2_contracts::CODE_RETURN_BYTES as usize);

    let dir = tempfile::tempdir().unwrap();
    let journal = Arc::new(super::super::journal::CellJournalStore::new());
    let port1 = Arc::new(CustomPayloadGoatPort {
        read_payload: huge_read.clone(),
        write_payload: json!({}),
        calls: std::sync::Mutex::new(Vec::new()),
    });
    let calls = concat!(
        "echo '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":1,\"method\":\"goat.call\",\"path\":\"thread.list\",\"args\":[{\"limit\":100}]}'\n",
        "IFS= read -r reply\n",
        "printf '%s\\n' \"$reply\" >> \"$0.replies\"\n",
    );

    let path1 = protocol_child(dir.path(), calls);
    let mut child1 = ScreenChild::spawn(&path1).await.unwrap();
    let out1 = child1
        .run_with_engine(
            CellRequest {
                wall_ms: 10_000,
                mode: super::super::goat_port::CellMode::Code,
                code_ctx: Some(super::super::goat_port::CodeCellRunContext {
                    lineage_id: "lin_trunc_read".to_owned(),
                    port: port1.clone(),
                    journal: journal.clone(),
                    turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
                }),
                ..cell_request()
            },
            "thread",
            None,
            None,
            None,
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .await
        .unwrap();
    assert_eq!(out1.frame["status"], "completed");
    let replies1: Vec<Value> = std::fs::read_to_string(format!("{}.replies", path1.display()))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies1.len(), 1);
    let v1 = &replies1[0]["result"]["v"];
    assert_eq!(v1["truncated"], true, "{v1}");
    assert_eq!(v1["originalBytes"], json!(raw_len));
    assert_eq!(v1["maxBytes"], json!(goat2_contracts::CODE_RETURN_BYTES));
    assert!(
        v1["preview"].as_str().is_some_and(|p| !p.is_empty()),
        "{v1}"
    );
    assert!(
        v1["hint"]
            .as_str()
            .is_some_and(|h| h.contains("returnBytes")),
        "{v1}"
    );
    assert_eq!(v1["nextCursor"], "cur_page_2");
    assert_eq!(v1["paging"]["nextCursor"], "cur_page_2");
    assert_eq!(v1["paging"]["total"], 999);
    assert_eq!(v1["paging"]["hasMore"], true);
    assert!(
        serde_json::to_vec(&replies1[0]["result"]).unwrap().len()
            <= goat2_contracts::CODE_RETURN_BYTES as usize
    );

    // Journal replay produces the exact same bounded envelope without calling the port again.
    let port2 = Arc::new(CustomPayloadGoatPort {
        read_payload: json!({"shouldNotRun": true}),
        write_payload: json!({}),
        calls: std::sync::Mutex::new(Vec::new()),
    });
    let dir2 = tempfile::tempdir().unwrap();
    let path2 = protocol_child(dir2.path(), calls);
    let mut child2 = ScreenChild::spawn(&path2).await.unwrap();
    let out2 = child2
        .run_with_engine(
            CellRequest {
                wall_ms: 10_000,
                mode: super::super::goat_port::CellMode::Code,
                code_ctx: Some(super::super::goat_port::CodeCellRunContext {
                    lineage_id: "lin_trunc_read".to_owned(),
                    port: port2.clone(),
                    journal: journal.clone(),
                    turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
                }),
                ..cell_request()
            },
            "thread",
            None,
            None,
            None,
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .await
        .unwrap();
    assert_eq!(out2.frame["status"], "completed");
    assert!(
        port2.calls.lock().unwrap().is_empty(),
        "replay must not re-invoke port"
    );
    let replies2: Vec<Value> = std::fs::read_to_string(format!("{}.replies", path2.display()))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies2[0]["result"]["v"], *v1);

    // Lowered `returnBytes` (2048) clamps the truncated envelope strictly inside 2048 bytes.
    let dir3 = tempfile::tempdir().unwrap();
    let path3 = protocol_child(dir3.path(), calls);
    let mut child3 = ScreenChild::spawn(&path3).await.unwrap();
    let port3 = Arc::new(CustomPayloadGoatPort {
        read_payload: json!({
            "content": "é🚀".repeat(2_000),
            "nextCursor": "cur_small",
            "total": 42,
        }),
        write_payload: json!({}),
        calls: std::sync::Mutex::new(Vec::new()),
    });
    let out3 = child3
        .run_with_engine(
            CellRequest {
                limits: json!({"returnBytes": 2048}),
                wall_ms: 10_000,
                mode: super::super::goat_port::CellMode::Code,
                code_ctx: Some(super::super::goat_port::CodeCellRunContext {
                    lineage_id: "lin_trunc_read_2048".to_owned(),
                    port: port3,
                    journal: journal.clone(),
                    turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
                }),
                ..cell_request()
            },
            "thread",
            None,
            None,
            None,
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .await
        .unwrap();
    assert_eq!(out3.frame["status"], "completed");
    let replies3: Vec<Value> = std::fs::read_to_string(format!("{}.replies", path3.display()))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let v3 = &replies3[0]["result"]["v"];
    assert_eq!(v3["truncated"], true, "{v3}");
    assert_eq!(v3["maxBytes"], 2048);
    assert_eq!(v3["nextCursor"], "cur_small");
    assert_eq!(v3["paging"]["total"], 42);
    assert!(
        serde_json::to_vec(&replies3[0]["result"]).unwrap().len() <= 2048,
        "result exceeded lowered returnBytes=2048"
    );
}

#[tokio::test]
async fn code_mode_oversized_write_reply_fails_closed_with_structured_detail_and_effect_started() {
    let huge_write = json!({
        "output": "w".repeat(600 * 1024),
    });
    let raw_len = serde_json::to_string(&huge_write).unwrap().len();
    assert!(raw_len > goat2_contracts::CODE_RETURN_BYTES as usize);

    let dir = tempfile::tempdir().unwrap();
    let journal = Arc::new(super::super::journal::CellJournalStore::new());
    let port1 = Arc::new(CustomPayloadGoatPort {
        read_payload: json!({}),
        write_payload: huge_write,
        calls: std::sync::Mutex::new(Vec::new()),
    });
    let landed = Arc::new(std::sync::Mutex::new(std::collections::BTreeSet::new()));
    let calls = concat!(
        "echo '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":1,\"method\":\"goat.call\",\"path\":\"thread.send\",\"args\":[{\"message\":\"hi\"}]}'\n",
        "IFS= read -r reply\n",
        "printf '%s\\n' \"$reply\" >> \"$0.replies\"\n",
    );
    let path1 = protocol_child(dir.path(), calls);
    let mut child1 = ScreenChild::spawn(&path1).await.unwrap();
    let out1 = child1
        .run_with_engine(
            CellRequest {
                wall_ms: 10_000,
                mode: super::super::goat_port::CellMode::Code,
                code_ctx: Some(super::super::goat_port::CodeCellRunContext {
                    lineage_id: "lin_oversized_write".to_owned(),
                    port: port1.clone(),
                    journal: journal.clone(),
                    turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
                }),
                ..cell_request()
            },
            "thread",
            None,
            None,
            None,
            Default::default(),
            landed.clone(),
            Default::default(),
            Default::default(),
        )
        .await
        .unwrap();
    assert_eq!(out1.frame["status"], "completed");
    assert!(landed.lock().unwrap().contains(&1));
    assert_eq!(port1.calls.lock().unwrap().len(), 1);

    let replies1: Vec<Value> = std::fs::read_to_string(format!("{}.replies", path1.display()))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies1.len(), 1);
    assert!(replies1[0].get("result").is_none(), "{}", replies1[0]);
    let err = &replies1[0]["error"];
    assert_eq!(err["code"], "reply_too_large", "{err}");
    assert_eq!(err["effectStarted"], true);
    assert_eq!(err["safety"]["possibleCommit"], true);
    assert_eq!(err["detail"]["originalBytes"], json!(raw_len));
    assert_eq!(
        err["detail"]["maxBytes"],
        json!(goat2_contracts::CODE_RETURN_BYTES)
    );
    assert!(
        err["detail"]["hint"]
            .as_str()
            .is_some_and(|h| h.contains("returnBytes")),
        "{err}"
    );
    assert_eq!(err["limit"]["originalBytes"], json!(raw_len));
    assert_eq!(
        err["limit"]["maxBytes"],
        json!(goat2_contracts::CODE_RETURN_BYTES)
    );

    // Resuming the same lineage replays the error without re-executing the write.
    let port2 = Arc::new(CustomPayloadGoatPort {
        read_payload: json!({}),
        write_payload: json!({"shouldNotRun": true}),
        calls: std::sync::Mutex::new(Vec::new()),
    });
    let dir2 = tempfile::tempdir().unwrap();
    let path2 = protocol_child(dir2.path(), calls);
    let mut child2 = ScreenChild::spawn(&path2).await.unwrap();
    let out2 = child2
        .run_with_engine(
            CellRequest {
                wall_ms: 10_000,
                mode: super::super::goat_port::CellMode::Code,
                code_ctx: Some(super::super::goat_port::CodeCellRunContext {
                    lineage_id: "lin_oversized_write".to_owned(),
                    port: port2.clone(),
                    journal,
                    turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
                }),
                ..cell_request()
            },
            "thread",
            None,
            None,
            None,
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .await
        .unwrap();
    assert_eq!(out2.frame["status"], "completed");
    assert!(
        port2.calls.lock().unwrap().is_empty(),
        "oversized write must be journaled and never re-executed on resume"
    );
    let replies2: Vec<Value> = std::fs::read_to_string(format!("{}.replies", path2.display()))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies2[0]["error"], *err);
}

#[tokio::test]
async fn code_mode_parallel_supports_32_concurrent_reads() {
    let mut port_raw = MockGoatPort::new();
    // Barrier of 32 proves all 32 parallel reads are admitted simultaneously by `read_sem`.
    port_raw.read_barrier = Some(Arc::new(tokio::sync::Barrier::new(32)));
    let port = Arc::new(port_raw);
    let journal = Arc::new(super::super::journal::CellJournalStore::new());
    let ctx = super::super::goat_port::CodeCellRunContext {
        lineage_id: "lin_par_32".to_owned(),
        port: port.clone(),
        journal,
        turn_task_count: Arc::new(std::sync::atomic::AtomicU32::new(0)),
    };

    // Split 32 reads across two read-only tools (16 each) to stay within per-tool cap (16).
    let mut calls = String::new();
    for id in 1..=32u64 {
        let tool = if id <= 16 {
            "workspace.read"
        } else {
            "thread.read"
        };
        calls.push_str(&format!(
            "echo '{{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":{id},\"method\":\"goat.call\",\"path\":\"{tool}\",\"args\":[{{\"id\":{id}}}],\"parallel\":true}}'\n"
        ));
    }
    for _ in 1..=32 {
        calls.push_str("IFS= read -r reply\nprintf '%s\\n' \"$reply\" >> \"$0.replies\"\n");
    }

    let dir = tempfile::tempdir().unwrap();
    let path = protocol_child(dir.path(), &calls);
    let mut child = ScreenChild::spawn(&path).await.unwrap();
    let out = child
        .run_with_engine(
            CellRequest {
                wall_ms: 10_000,
                mode: super::super::goat_port::CellMode::Code,
                code_ctx: Some(ctx),
                ..cell_request()
            },
            "thread",
            None,
            None,
            None,
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .await
        .unwrap();
    assert_eq!(out.frame["status"], "completed");
    assert!(out.needs_human.is_none());
    assert_eq!(port.calls.lock().unwrap().len(), 32);
    let replies: Vec<Value> = std::fs::read_to_string(format!("{}.replies", path.display()))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 32);
    for reply in &replies {
        assert_eq!(reply["result"]["v"]["ok"], true, "{reply}");
    }
}

#[tokio::test]
async fn screen_mode_refuses_goat_call_and_kv_with_non_retryable_guidance() {
    let calls = concat!(
        "echo '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":1,\"method\":\"goat.call\",\"path\":\"artifact.create\",\"args\":[{\"title\":\"Big\",\"kind\":\"html\"}]}'\n",
        "IFS= read -r r1\nprintf '%s\\n' \"$r1\" >> \"$0.replies\"\n",
        "echo '{\"t\":\"call\",\"runId\":\"run\",\"turnId\":\"turn\",\"cellId\":\"cell\",\"callId\":2,\"method\":\"goat.store\",\"path\":\"goat.store\",\"args\":[{\"key\":\"k\",\"value\":1}]}'\n",
        "IFS= read -r r2\nprintf '%s\\n' \"$r2\" >> \"$0.replies\"\n",
    );
    let dir = tempfile::tempdir().unwrap();
    let path = protocol_child(dir.path(), calls);
    let mut child = ScreenChild::spawn(&path).await.unwrap();
    let out = child
        .run_with_engine(
            CellRequest {
                wall_ms: 10_000,
                mode: super::super::goat_port::CellMode::Screen,
                code_ctx: None,
                ..cell_request()
            },
            "thread",
            None,
            None,
            None,
            Default::default(),
            Default::default(),
            Default::default(),
            Default::default(),
        )
        .await
        .unwrap();
    assert_eq!(out.frame["status"], "completed");
    let replies: Vec<Value> = std::fs::read_to_string(format!("{}.replies", path.display()))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(replies.len(), 2, "{replies:?}");
    for (reply, api) in [(&replies[0], "goat.call"), (&replies[1], "goat.store")] {
        let err = &reply["error"];
        assert_eq!(err["code"], "unsupported", "{api}: {reply}");
        assert_eq!(
            err["reason"], "code_mode_bridge_unsupported_in_screen_cell",
            "{api}: {reply}"
        );
        assert_eq!(err["retryable"], false, "{api}: {reply}");
        assert_eq!(err["effectStarted"], false, "{api}: {reply}");
        assert_eq!(err["nothingSent"], true, "{api}: {reply}");
        let msg = err["message"].as_str().unwrap_or("");
        assert!(
            msg.contains(api) && msg.contains("goat_screen_run"),
            "{api}: {reply}"
        );
        let next = err["nextStep"].as_str().unwrap_or("");
        assert!(
            next.contains("goat_call")
                && next.contains("artifact.create")
                && next.contains("artifact.update")
                && next.contains("code.run"),
            "{api}: {reply}"
        );
        assert!(
            !next.contains("Inspect the cell and retry"),
            "{api}: {reply}"
        );
    }
}
