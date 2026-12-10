// Bounded setTimeout / clearTimeout and screen.emitImage, run through the real cell engine.

fn run_cell(engine: &mut Engine, id: &str, code: &str, wall_ms: u64) -> Json {
    let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();
    let mut input = Input::empty();
    let frame = json!({"cellId": id, "code": code, "deadlineMs": now_ms() + wall_ms});
    evaluate(
        engine,
        &mut input,
        &frame,
        limits,
        Instant::now() + Duration::from_millis(wall_ms),
    )
}

#[test]
fn set_timeout_runs_function_callbacks_in_due_order() {
    let mut engine = Engine::new(0).unwrap();
    let out = run_cell(
        &mut engine,
        "t1",
        // discipline-allow: test-fixed-sleep the in-cell timers are the behavior under test; no child process is involved
        "const order = []; setTimeout(() => order.push('late'), 40); setTimeout(() => order.push('early'), 5); setTimeout(() => order.push('zero')); await sleep(120); return order;",
        5_000,
    );
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"], json!(["zero", "early", "late"]), "{out}");
}

#[test]
fn clear_timeout_cancels_and_ignores_unknown_ids() {
    let mut engine = Engine::new(0).unwrap();
    let out = run_cell(
        &mut engine,
        "t2",
        // discipline-allow: test-fixed-sleep the in-cell timers are the behavior under test; no child process is involved
        "let hit = false; const id = setTimeout(() => { hit = true; }, 10); clearTimeout(id); clearTimeout(id); clearTimeout(987654); clearTimeout('x'); await sleep(60); return { hit, type: typeof id };",
        5_000,
    );
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"], json!({"hit": false, "type": "number"}), "{out}");
}

#[test]
fn set_timeout_refuses_strings_and_bad_delays_without_evaluating() {
    let mut engine = Engine::new(0).unwrap();
    let out = run_cell(
        &mut engine,
        "t3",
        // discipline-allow: test-fixed-sleep the in-cell timers are the behavior under test; no child process is involved
        "const codes = []; for (const [fn, ms] of [['screen.state.ran = 1', 0], [() => {}, -1], [() => {}, Infinity], [() => {}, '5']]) { try { setTimeout(fn, ms); codes.push('scheduled'); } catch (e) { codes.push(e.code); } } await sleep(20); return { codes, ran: screen.state.ran ?? null };",
        5_000,
    );
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(
        out["value"],
        json!({"codes": ["invalid_argument", "invalid_argument", "invalid_argument", "invalid_argument"], "ran": null}),
        "{out}"
    );
}

#[test]
fn set_timeout_shares_the_pending_timer_cap() {
    let mut engine = Engine::new(0).unwrap();
    let out = run_cell(
        &mut engine,
        "t4",
        // discipline-allow: test-fixed-sleep the in-cell timers are the behavior under test; no child process is involved
        "let n = 0; try { for (; n < 100; n++) setTimeout(() => {}, 1000); return 'no cap'; } catch (e) { return { code: e.code, n }; }",
        5_000,
    );
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"]["code"], "call_limit", "{out}");
    assert_eq!(out["value"]["n"], MAX_PENDING_TIMERS, "{out}");
    // The next cell starts with no pending timers of the last one.
    let next = run_cell(
        &mut engine,
        "t4b",
        // discipline-allow: test-fixed-sleep the in-cell timers are the behavior under test; no child process is involved
        "let ran = 0; setTimeout(() => { ran++; }, 1); await sleep(30); return ran;",
        5_000,
    );
    assert_eq!(next["value"], 1, "{next}");
}

#[test]
fn a_throwing_timer_callback_fails_the_cell() {
    let mut engine = Engine::new(0).unwrap();
    let out = run_cell(
        &mut engine,
        "t5",
        // discipline-allow: test-fixed-sleep the in-cell timers are the behavior under test; no child process is involved
        "setTimeout(() => { throw new Error('timer boom'); }, 5); await sleep(80); return 'survived';",
        5_000,
    );
    assert_eq!(out["status"], "failed", "{out}");
    assert!(out.to_string().contains("timer boom"), "{out}");
}

#[test]
fn a_long_timer_never_outlives_the_cell_deadline() {
    let mut engine = Engine::new(0).unwrap();
    let started = Instant::now();
    let out = run_cell(
        &mut engine,
        "t6",
        // discipline-allow: test-fixed-sleep the in-cell timers are the behavior under test; no child process is involved
        "await new Promise((resolve) => setTimeout(() => resolve('woke'), 600000)); return 'done';",
        1_500,
    );
    assert!(started.elapsed() < Duration::from_millis(3_000), "{out}");
    assert_ne!(out["value"], json!("never"), "{out}");
}

#[test]
fn emitted_image_refs_reach_a_completed_result_only() {
    let mut engine = Engine::new(0).unwrap();
    let out = run_cell(
        &mut engine,
        "e1",
        "screen.emitImage({ imageRef: 'img-1', width: 10 }); screen.emitImage('img-1'); screen.emitImage({ image: { imageRef: 'img-2' } }); let code; try { screen.emitImage({}); } catch (e) { code = e.code; } return code;",
        5_000,
    );
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"], "invalid_argument", "{out}");
    assert_eq!(out["emittedImageRefs"], json!(["img-1", "img-2"]), "{out}");
    let next = run_cell(&mut engine, "e2", "return 1", 5_000);
    assert!(next.get("emittedImageRefs").is_none(), "emits reset per cell: {next}");
    let failed = run_cell(
        &mut engine,
        "e3",
        "screen.emitImage('img-3'); throw new Error('boom');",
        5_000,
    );
    assert_eq!(failed["status"], "failed", "{failed}");
    assert!(failed.get("emittedImageRefs").is_none(), "{failed}");
}
