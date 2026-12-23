// Mixed action batches through the engine. The fake driver answers run_steps the way the pinned driver
// does (observed on 0.79.2-goat.4): a closed list of step tools, one effect per step, a stale token
// without an effect, and a failed step's code repeated for the whole call.

#[cfg(unix)]
struct BatchRig {
    dir: tempfile::TempDir,
    engine: CuaAppEngine,
    desk: Arc<Desk>,
    refs: std::collections::HashMap<u64, Value>,
}

#[cfg(unix)]
const BATCH_DRIVER: &str = r#"
        def flag(n):
            return os.path.exists(os.path.join(FLAGS, n))
        def snap():
            p = os.path.join(FLAGS, "snap")
            return int(open(p).read()) if os.path.exists(p) else 1
        def current(tok):
            return tok is None or tok.startswith("s%d:" % snap())
        def act(tool, a):
            if not current(a.get("element_token")):
                return {"ok": False, "code": "stale_element_token", "message": "element_token is stale", "phase": "action"}
            return {"ok": True, "effect": "unverifiable" if tool == "press_key" else "confirmed", "message": "did it"}
        if name == "get_window_state":
            if flag("read"):
                following = snap() + 1
                open(os.path.join(FLAGS, "snap"), "w").write(str(following))
            open(os.path.join(FLAGS, "read"), "w").close()
            s = "s%d:" % snap()
            rows = [
                ("AXWindow", "People", None, (0, 0, 600, 400), None),
                ("AXButton", "Save", None, (500, 10, 80, 24), None),
                ("AXTextField", "Name", None, (10, 10, 200, 24), None),
                ("AXTextField", "PIN", None, (10, 50, 200, 24), "AXSecureTextField"),
                ("AXStaticText", "Alice", None, (10, 100, 80, 20), None),
                ("AXButton", "Delete", None, (400, 100, 60, 24), None),
                ("AXStaticText", "Bob", None, (10, 140, 80, 20), None),
                ("AXButton", "Delete", None, (400, 140, 60, 24), None),
            ]
            if flag("bob_gone"):
                rows = rows[:6]
            els = []
            for i, (role, label, _, f, sub) in enumerate(rows):
                e = {"element_index": i, "element_token": s + str(i), "role": role, "label": label, "actions": ["AXPress"],
                     "frame": {"x": f[0], "y": f[1], "w": f[2], "h": f[3]}}
                if i > 0:
                    e["parent_index"] = 0
                if sub:
                    e["subrole"] = sub
                els.append(e)
            md = "\n".join(("- " if i == 0 else "  - ") + '[%d] %s "%s"' % (i, r[0], r[1]) for i, r in enumerate(rows))
            send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({
                "pid": 42, "window_id": 7, "window_title": "People",
                "window_bounds": {"x": 0, "y": 0, "width": 600, "height": 400},
                "tree_markdown": md, "elements_complete": True, "snapshot_id": "snap-%d" % snap(), "elements": els})})
            handled = True
        elif name == "run_steps":
            steps = args.get("steps", [])
            allowed = {"click", "double_click", "right_click", "set_value", "type_text", "press_key", "hotkey", "scroll", "drag", "move_cursor"}
            bad = [i for i, st in enumerate(steps) if st["tool"] not in allowed]
            if bad:
                send({"jsonrpc": "2.0", "id": req_id, "result": err_result({"ok": False, "code": "invalid_batch", "executed": 0, "failed_step": bad[0], "detail": "cannot run in a batch"})})
            else:
                reports, failed = [], None
                for i, st in enumerate(steps):
                    r = act(st["tool"], st["args"])
                    if flag("stale_second") and i == 1:
                        r = {"ok": False, "code": "stale_element_token", "message": "element_token is stale", "phase": "action"}
                    if flag("session_ends") and i == 1:
                        r = {"ok": False, "code": "session_ended", "message": "session ended", "phase": "action"}
                    r.update({"index": i, "tool": st["tool"], "ms": 4})
                    reports.append(r)
                    if not r["ok"]:
                        failed = i
                        break
                body = {"ok": failed is None, "total": len(steps), "executed": len(reports), "failed_step": failed, "steps": reports}
                if failed is None:
                    send({"jsonrpc": "2.0", "id": req_id, "result": ok_result(body)})
                else:
                    body["code"] = reports[-1]["code"]
                    if failed > 0:
                        body["effect"] = "partial"
                    send({"jsonrpc": "2.0", "id": req_id, "result": err_result(body, "a step failed")})
            handled = True
        elif name in ("click", "right_click", "type_text", "set_value", "press_key", "scroll", "invoke_menu", "select_text"):
            if name == "invoke_menu" and flag("no_menu"):
                send({"jsonrpc": "2.0", "id": req_id, "result": err_result({"status": "refused", "refusal": {"code": "menu_path_unavailable", "message": "no such menu"}}, "refused")})
            else:
                r = act(name, args)
                if r["ok"]:
                    send({"jsonrpc": "2.0", "id": req_id, "result": ok_result({"effect": r["effect"]})})
                else:
                    send({"jsonrpc": "2.0", "id": req_id, "result": err_result({"status": "refused", "refusal": {"code": r["code"], "message": r["message"]}}, "refused")})
            handled = True
"#;

#[cfg(unix)]
impl BatchRig {
    async fn start() -> Self {
        let dir = tempfile::Builder::new()
            .prefix("cua-mixed-batch-")
            .tempdir_in("/tmp")
            .unwrap();
        let log = dir.path().join("calls.jsonl");
        let extra = format!("\n        FLAGS = {:?}{BATCH_DRIVER}", dir.path());
        let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
        let exe = write_fake_mcp_executable(dir.path(), "mixed-batch-driver", &script);
        let launch = DriverLaunch {
            executable: exe,
            state_dir: dir.path().join("cua"),
            helper: None,
        };
        let desk = Arc::new(Desk::default());
        *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
        let engine = CuaAppEngine::new(Some(launch), None, desk.clone());
        wait_fake_driver_startup(
            &log,
            engine.call(
                startup_ctx(),
                AppMethod::BindApp,
                json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
            ),
        )
        .await
        .expect("bind");
        let observed = engine
            .call(Self::ctx(1), AppMethod::GetWindowState, json!({}))
            .await
            .expect("observe");
        let refs = observed.value["elements"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|e| Some((e["index"].as_u64()?, e["ref"].clone())))
            .collect();
        Self {
            dir,
            engine,
            desk,
            refs,
        }
    }

    fn ctx(call_id: u64) -> AppCallCtx {
        let mut ctx = bound_ctx();
        ctx.call_id = call_id;
        ctx.deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        ctx
    }

    fn flag(&self, name: &str) {
        std::fs::write(self.dir.path().join(name), "").unwrap();
    }

    /// Another reader took a snapshot, so every token this host holds went stale.
    fn retire_tokens(&self) {
        std::fs::write(self.dir.path().join("snap"), "9").unwrap();
    }

    fn on(&self, index: u64, mut args: Value) -> Value {
        args["elementRef"] = self.refs[&index].clone();
        args
    }

    fn anchored(&self, indexes: &[u64], key: &str, text: &str) -> Value {
        let mut element = self.refs[&indexes[0]].clone();
        let ids: Vec<Value> = indexes.iter().map(|i| self.refs[i]["id"].clone()).collect();
        element["id"] = json!("");
        element["anchor"] = json!({"candidateIds": ids, key: text});
        json!({"elementRef": element})
    }

    fn calls(steps: Vec<(AppMethod, Value)>) -> Vec<(AppCallCtx, AppMethod, Value)> {
        steps
            .into_iter()
            .enumerate()
            .map(|(i, (method, args))| (Self::ctx(20 + i as u64), method, args))
            .collect()
    }

    fn as_app_batch(steps: Vec<(AppMethod, Value)>) -> Vec<(AppCallCtx, AppMethod, Value)> {
        let mut calls = Self::calls(steps);
        let size = calls.len();
        for (index, (_, _, args)) in calls.iter_mut().enumerate() {
            args["batch"] = json!({"index": index, "size": size, "steps": true});
        }
        calls
    }

    /// Inputs the driver was asked for, in order: a tool, or run_steps with its step tools.
    fn sent(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join("calls.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter_map(|event| {
                let tool = event["tool"].as_str()?;
                let steps = event["args"]["steps"].as_array().map(|steps| {
                    let tools: Vec<&str> =
                        steps.iter().filter_map(|step| step["tool"].as_str()).collect();
                    format!("run_steps({})", tools.join(","))
                });
                matches!(
                    tool,
                    "run_steps"
                        | "click"
                        | "right_click"
                        | "type_text"
                        | "set_value"
                        | "press_key"
                        | "scroll"
                        | "invoke_menu"
                        | "select_text"
                        | "bring_to_front"
                )
                .then(|| steps.unwrap_or_else(|| tool.to_owned()))
            })
            .collect()
    }

    fn logged(&self, tool: &str) -> Vec<Value> {
        std::fs::read_to_string(self.dir.path().join("calls.jsonl"))
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap())
            .filter(|event| event["tool"].as_str() == Some(tool))
            .collect()
    }
}

/// How one outcome reads: a category, or an error code with its effect.
#[cfg(unix)]
fn told(outcome: &Result<AppReply, AppError>) -> String {
    match outcome {
        Ok(reply) => reply.value["category"].as_str().unwrap_or("?").to_owned(),
        Err(error) => format!("{} {:?}", error.code(), error.effect()),
    }
}

#[cfg(unix)]
fn tell(outcomes: &[Result<AppReply, AppError>]) -> Vec<String> {
    outcomes.iter().map(told).collect()
}

#[cfg(unix)]
#[tokio::test]
async fn a_mixed_batch_goes_out_in_order_with_the_drivers_own_verdicts() {
    let rig = BatchRig::start().await;
    let audits = rig.desk.audit_records.lock().unwrap().len();
    let calls = BatchRig::calls(vec![
        (AppMethod::Click, rig.on(1, json!({}))),
        (AppMethod::SetValue, rig.on(2, json!({"value": "Ada"}))),
        (AppMethod::InvokeMenu, json!({"path": ["File", "New"]})),
        (AppMethod::PressKey, json!({"key": "Tab"})),
        (AppMethod::PressKey, json!({"key": "End"})),
        (AppMethod::Click, rig.on(5, json!({}))),
    ]);
    let outcomes = rig.engine.call_action_batch(&calls).await.expect("batched");
    // One of two Delete buttons never rides in run_steps, where the driver looks elements up by name.
    assert_eq!(
        rig.sent(),
        [
            "run_steps(click,set_value)",
            "invoke_menu",
            "run_steps(press_key,press_key)",
            "click"
        ]
    );
    // A set value without a read-back is not proven, and neither is a key.
    assert_eq!(
        tell(&outcomes),
        ["confirmed", "unverifiable", "confirmed", "unverifiable", "unverifiable", "confirmed"]
    );
    for (index, outcome) in outcomes.iter().enumerate() {
        assert_eq!(outcome.as_ref().unwrap().value["result"]["stepIndex"], index);
    }
    let batch = &rig.logged("run_steps")[0]["args"];
    assert_eq!(batch["app_scope"]["delivery"], "background");
    for step in batch["steps"].as_array().unwrap() {
        assert_eq!((&step["args"]["pid"], &step["args"]["window_id"]), (&json!(42), &json!(7)));
        assert!(step["args"].get("target").is_none());
        assert!(step["args"].get("elementRef").is_none());
    }
    assert_eq!(
        rig.desk.audit_records.lock().unwrap().len() - audits,
        2 * calls.len(),
        "an attempt and an outcome for every step"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn nothing_goes_out_when_any_step_may_not_run_in_a_batch() {
    let rig = BatchRig::start().await;
    let fine = || (AppMethod::Click, rig.on(1, json!({})));
    let cases = [
        ("secure field", (AppMethod::TypeText, rig.on(3, json!({"text": "1234"}))), "secure_field"),
        ("paste", (AppMethod::PressKey, json!({"key": "v", "modifiers": ["control"]})), "permission_denied"),
        ("paste menu", (AppMethod::InvokeMenu, json!({"path": ["Edit", "Paste"]})), "permission_denied"),
        ("destructive", (AppMethod::PressKey, json!({"key": "a", "destructive": true})), "permission_denied"),
        ("quit", (AppMethod::PressKey, json!({"key": "q", "modifiers": ["command"]})), "permission_denied"),
        ("foreground", (AppMethod::PressKey, json!({"key": "a", "delivery_mode": "foreground"})), "invalid_argument"),
        ("secret", (AppMethod::FillSecret, json!({"secretRef": "s"})), "invalid_argument"),
        ("login", (AppMethod::FillLogin, json!({"secretRef": "s"})), "invalid_argument"),
        ("front", (AppMethod::BringToFront, json!({})), "invalid_argument"),
    ];
    for (what, step, code) in cases {
        // The bad step is the last one, behind steps that could have run.
        let steps = || vec![fine(), fine(), (step.0, step.1.clone())];
        let grouped = BatchRig::calls(steps());
        assert!(rig.engine.call_action_batch(&grouped).await.is_none(), "{what}");
        let refused = rig
            .engine
            .preflight_batch(&BatchRig::as_app_batch(steps()))
            .await
            .unwrap_or_else(|| panic!("{what} is refused"));
        let codes: Vec<&str> = refused.iter().map(|(_, error)| error.code()).collect();
        assert_eq!(codes, ["not_run", "not_run", code], "{what}");
        assert!(refused.iter().all(|(_, e)| e.effect() == Effect::NotSent));
        // One step is still a batch.
        let alone = BatchRig::as_app_batch(vec![(step.0, step.1.clone())]);
        let alone = rig.engine.preflight_batch(&alone).await.expect("refused");
        assert_eq!(alone[0].1.code(), code, "{what}");
    }
    // A step that would only be refused at its turn holds the batch back too.
    let mut stale = rig.on(2, json!({"value": "Ada"}));
    stale["elementRef"]["id"] = json!("gone");
    let late = BatchRig::as_app_batch(vec![fine(), fine(), (AppMethod::SetValue, stale)]);
    let refused = rig.engine.preflight_batch(&late).await.expect("refused");
    let codes: Vec<&str> = refused.iter().map(|(_, error)| error.code()).collect();
    assert_eq!(codes, ["not_run", "not_run", "stale_reference"]);
    let good = BatchRig::as_app_batch(vec![fine(), fine()]);
    assert!(rig.engine.preflight_batch(&good).await.is_none());
    let many = BatchRig::calls(vec![(AppMethod::PressKey, json!({"key": "a"})); 26]);
    assert!(rig.engine.call_action_batch(&many).await.is_none());
    assert!(rig.sent().is_empty(), "{:?}", rig.sent());
}

#[cfg(unix)]
#[tokio::test]
async fn a_stale_first_step_is_found_again_once() {
    let rig = BatchRig::start().await;
    rig.retire_tokens();
    let calls = BatchRig::calls(vec![
        (AppMethod::Click, rig.on(1, json!({}))),
        (AppMethod::SetValue, rig.on(2, json!({"value": "Ada"}))),
    ]);
    let reads = rig.logged("get_window_state").len();
    let outcomes = rig.engine.call_action_batch(&calls).await.expect("batched");
    assert_eq!(tell(&outcomes), ["confirmed", "unverifiable"]);
    assert_eq!(rig.sent(), ["run_steps(click,set_value)"; 2]);
    assert_eq!(rig.logged("get_window_state").len() - reads, 1);
    let evidence = &outcomes[0].as_ref().unwrap().value["evidence"];
    assert!(
        evidence
            .as_array()
            .unwrap()
            .contains(&json!("observed:element_recovered:ancestors")),
        "{evidence}"
    );
    // The cell's own references follow, so the next call needs no recovery.
    rig.engine
        .call(BatchRig::ctx(40), AppMethod::Click, rig.on(1, json!({})))
        .await
        .expect("click");
    assert_eq!(rig.sent().len(), 3);
}

#[cfg(unix)]
#[tokio::test]
async fn nothing_is_sent_again_after_a_step_ran() {
    for (flag, second) in [
        ("stale_second", "refused"),
        // The code of a dead session, which a single call is resent after, repeated for a batch that
        // had already clicked.
        ("session_ends", "refused"),
    ] {
        let rig = BatchRig::start().await;
        rig.flag(flag);
        let calls = BatchRig::calls(vec![
            (AppMethod::Click, rig.on(1, json!({}))),
            (AppMethod::SetValue, rig.on(2, json!({"value": "Ada"}))),
            (AppMethod::InvokeMenu, json!({"path": ["File", "New"]})),
        ]);
        let outcomes = rig.engine.call_action_batch(&calls).await.expect("batched");
        assert_eq!(rig.sent(), ["run_steps(click,set_value)"], "{flag}");
        let told = tell(&outcomes);
        assert_eq!((told[0].as_str(), told[2].as_str()), ("confirmed", "not_run NotSent"));
        assert!(told[1].starts_with(second) || told[1].ends_with("Unknown"), "{told:?}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_refused_middle_call_ends_the_batch() {
    let rig = BatchRig::start().await;
    rig.flag("no_menu");
    let calls = BatchRig::calls(vec![
        (AppMethod::Click, rig.on(1, json!({}))),
        (AppMethod::InvokeMenu, json!({"path": ["File", "Nope"]})),
        (AppMethod::PressKey, json!({"key": "Tab"})),
    ]);
    let outcomes = rig.engine.call_action_batch(&calls).await.expect("batched");
    assert_eq!(rig.sent(), ["click", "invoke_menu"]);
    assert_eq!(tell(&outcomes), ["confirmed", "refused", "not_run NotSent"]);
}

#[cfg(unix)]
#[tokio::test]
async fn an_anchor_picks_one_row_or_refuses_the_batch() {
    let rig = BatchRig::start().await;
    let bob = rig.anchored(&[5, 7], "rowAnchor", "Bob");
    let calls = BatchRig::calls(vec![
        (AppMethod::Click, bob.clone()),
        (AppMethod::PressKey, json!({"key": "Tab"})),
    ]);
    let outcomes = rig.engine.call_action_batch(&calls).await.expect("batched");
    assert_eq!(tell(&outcomes), ["confirmed", "unverifiable"]);
    assert_eq!(rig.sent(), ["click", "press_key"]);
    assert_eq!(rig.logged("click")[0]["args"]["element_token"], "s1:7");

    // The same target in a single call.
    rig.engine
        .call(BatchRig::ctx(41), AppMethod::Click, bob.clone())
        .await
        .expect("click");
    assert_eq!(rig.logged("click")[1]["args"]["element_token"], "s1:7");

    let nobody = rig.anchored(&[5, 7], "rowAnchor", "Carol");
    let error = rig
        .engine
        .call(BatchRig::ctx(42), AppMethod::Click, nobody.clone())
        .await
        .expect_err("no such row");
    assert_eq!((error.code(), error.effect()), ("ambiguous_target", Effect::NotSent));
    let grouped = BatchRig::as_app_batch(vec![
        (AppMethod::PressKey, json!({"key": "Tab"})),
        (AppMethod::Click, nobody),
    ]);
    let refused = rig.engine.preflight_batch(&grouped).await.expect("refused");
    let codes: Vec<&str> = refused.iter().map(|(_, error)| error.code()).collect();
    assert_eq!(codes, ["not_run", "ambiguous_target"]);

    // Bob's row goes away and the tokens go stale: the Delete that is left is Alice's.
    rig.flag("bob_gone");
    rig.retire_tokens();
    let before = rig.sent().len();
    let error = rig
        .engine
        .call(BatchRig::ctx(43), AppMethod::Click, bob)
        .await
        .expect_err("Bob is gone");
    assert_eq!((error.code(), error.effect()), ("ambiguous_target", Effect::NotSent));
    assert_eq!(rig.sent().len() - before, 1, "the stale click only");
}

#[cfg(unix)]
#[tokio::test]
async fn a_person_taking_over_stops_the_rest_of_a_batch() {
    let rig = BatchRig::start().await;
    let calls = BatchRig::calls(vec![
        (AppMethod::PressKey, json!({"key": "a"})),
        (AppMethod::PressKey, json!({"key": "b"})),
    ]);
    rig.engine.emergency_stop_all("test").await;
    assert!(rig.engine.call_action_batch(&calls).await.is_none());
    assert!(rig.sent().is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn a_step_batch_that_goes_one_by_one_is_not_sent_twice_after_its_first_step() {
    let rig = BatchRig::start().await;
    rig.retire_tokens();
    let mut second = rig.on(1, json!({}));
    second["batch"] = json!({"index": 1, "size": 2, "steps": true});
    let reply = rig
        .engine
        .call(BatchRig::ctx(50), AppMethod::Click, second)
        .await
        .expect("a refusal the cell can read");
    assert_eq!(reply.value["category"], "refused");
    assert_eq!(rig.sent(), ["click"]);
    let mut first = rig.on(1, json!({}));
    first["batch"] = json!({"index": 0, "size": 2, "steps": true});
    let reply = rig
        .engine
        .call(BatchRig::ctx(51), AppMethod::Click, first)
        .await
        .expect("found again");
    assert_eq!(reply.value["category"], "confirmed");
    assert_eq!(rig.sent(), ["click", "click", "click"]);
}

#[cfg(unix)]
#[tokio::test]
async fn settle_reads_only_and_reports_how_it_went() {
    let rig = BatchRig::start().await;
    let settled = rig
        .engine
        .settle_action_batch(&BatchRig::ctx(60))
        .await
        .expect("an answer");
    assert!(settled["outcome"].is_string(), "{settled}");
    assert!(rig.sent().is_empty());
}
