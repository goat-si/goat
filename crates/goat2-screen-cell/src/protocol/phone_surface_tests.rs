/// Runs `code` with a bound `phone` in scope. Reply i of `replies` answers the call after the bind;
/// a call past the end of `replies` fails the cell.
fn run_phone_cell(code: &str, replies: &[serde_json::Value]) -> serde_json::Value {
    let mut engine = Engine::new(0).unwrap();
    let limits = Limits::parse(&json!({}), CellMode::Screen).unwrap();
    let phone_ref = json!({
        "kind": "phone", "environmentId": "env", "runId": "r1", "turnId": "t1",
        "id": "phone-1", "generation": 1
    });
    let mut wire = format!(
        "{}\n",
        json!({"t":"reply","cellId":"c-surface","callId":1,"result":{"v":{"deviceId":"sim-1","targetRef":phone_ref}}})
    );
    for (i, reply) in replies.iter().enumerate() {
        wire.push_str(&format!(
            "{}\n",
            json!({"t":"reply","cellId":"c-surface","callId":i + 2,"result":{"v":reply}})
        ));
    }
    let mut input = Input::from_bytes(wire.into_bytes());
    let frame = json!({
        "runId": "r1", "turnId": "t1", "cellId": "c-surface",
        "code": format!("const phone = await screen.phone('sim-1');\n{code}"),
        "deadlineMs": now_ms() + 10_000
    });
    evaluate(
        &mut engine,
        &mut input,
        &frame,
        limits,
        Instant::now() + Duration::from_secs(10),
    )
}

#[test]
fn phone_capabilities_list_every_public_method() {
    let out = run_phone_cell(
        "const methods = Object.keys(phone).filter((key) => typeof phone[key] === 'function');
         return { methods: methods.sort(), capabilities: [...phone.capabilities].sort() };",
        &[],
    );
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(
        out["value"]["methods"], out["value"]["capabilities"],
        "{out}"
    );
    for method in ["openUrl", "clipboard", "batch", "scrollUntilVisible"] {
        assert!(
            out["value"]["capabilities"].to_string().contains(method),
            "{out}"
        );
    }
}

#[test]
fn phone_names_of_other_surfaces_name_the_right_call_and_send_nothing() {
    let out = run_phone_cell(
        r#"
            const out = {};
            for (const name of ['status', 'screenshot', 'click', 'scroll', 'close']) {
                try { await phone[name]({ x: 1, y: 2 }); out[name] = 'accepted'; }
                catch (e) {
                    out[name] = {
                        screenError: e.name, code: e.code, nothingSent: e.nothingSent,
                        text: e.message + ' ' + e.nextStep,
                        listed: Object.keys(phone).includes(name) || phone.capabilities.includes(name),
                    };
                }
            }
            return out;
        "#,
        &[],
    );
    assert_eq!(out["status"], "completed", "{out}");
    for (name, right_call) in [
        ("status", "phone.describe()"),
        ("screenshot", "phone.observe({ screenshot: true })"),
        ("click", "phone.tap("),
        ("scroll", "phone.scrollUntilVisible("),
        ("close", "phone.releaseControl()"),
    ] {
        let hint = &out["value"][name];
        assert_eq!(hint["screenError"], "ScreenError", "{name}: {out}");
        assert_eq!(hint["code"], "unsupported", "{name}: {out}");
        assert_eq!(hint["nothingSent"], json!(true), "{name}: {out}");
        assert_eq!(hint["listed"], json!(false), "{name}: {out}");
        assert!(
            hint["text"].as_str().unwrap().contains(right_call),
            "{name} names {right_call}: {out}"
        );
    }
}

#[test]
fn phone_tap_refuses_hold_on_an_element_ref_unsent() {
    let out = run_phone_cell(
        r#"
            const errors = [];
            for (const target of ['@e1', { ref: '@e1' }]) {
                try { await phone.tap(target, { holdMs: 800 }); errors.push('accepted'); }
                catch (e) { errors.push([e.code, e.nothingSent, e.message.includes('{ x, y }')]); }
            }
            const held = await phone.tap({ x: 10, y: 20 }, { holdMs: 800 });
            return { errors, held };
        "#,
        &[json!({"verdict": "delivered"})],
    );
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(
        out["value"]["errors"],
        json!([
            ["invalid_argument", true, true],
            ["invalid_argument", true, true]
        ]),
        "{out}"
    );
    assert_eq!(out["value"]["held"]["verdict"], "delivered", "{out}");
}

#[test]
fn phone_gesture_numbers_out_of_range_are_refused_unsent() {
    let out = run_phone_cell(
        r#"
            const at = { x: 100, y: 200 };
            const scroll = (extra) => phone.scrollUntilVisible({ targetText: 'Row', ...extra });
            const calls = [
                () => scroll({ maxSwipes: 0 }), () => scroll({ maxSwipes: 51 }),
                () => scroll({ maxSwipes: 2.5 }), () => scroll({ maxSwipes: '4' }),
                () => scroll({ maxSwipes: NaN }), () => scroll({ stepRatio: 0 }),
                () => scroll({ stepRatio: 1.5 }), () => scroll({ stepRatio: Infinity }),
                () => scroll({ minVisibleRatio: 0 }), () => scroll({ minVisibleRatio: '0.5' }),
                () => scroll({ spinnerGraceMs: -1 }), () => scroll({ spinnerGraceMs: 60001 }),
                () => scroll({ centerTarget: 'yes' }), () => scroll({ direction: 'sideways' }),
                () => scroll({ movement: 1 }), () => phone.scrollUntilVisible({}),
                () => phone.scrollUntilVisible({ targetText: 7 }),
                () => phone.pinch(at, 0), () => phone.pinch(at, 2, { spanPt: -1 }),
                () => phone.pinch(at, 2, { durationMs: 'fast' }), () => phone.pinch(at, 2, { durationMs: 0 }),
                () => phone.pinch(at, 2, { durationMs: NaN }), () => phone.pinch(at, 2, { coordSpace: 'pixels' }),
                () => phone.rotate(at, NaN), () => phone.rotate(at, 1, { radiusPt: 0 }),
                () => phone.rotate(at, 1, { durationMs: 30001 }), () => phone.rotate(at, 1, { durationMs: 1.5 }),
            ];
            const wrong = [];
            for (const [i, call] of calls.entries()) {
                try { await call(); wrong.push(i + ': accepted'); }
                catch (e) { if (e.code !== 'invalid_argument' || e.nothingSent !== true) wrong.push(i + ': ' + e.code); }
            }
            return wrong;
        "#,
        &[],
    );
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"], json!([]), "{out}");
}
