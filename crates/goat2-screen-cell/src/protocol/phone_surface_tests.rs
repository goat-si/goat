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
#[test]
fn phone_app_and_assert_calls_check_their_arguments_unsent() {
    let out = run_phone_cell(
        r#"
            const out = [];
            for (const call of [
                () => phone.listApps({ query: '' }),
                () => phone.listApps({ filter: 'hidden' }),
                () => phone.listApps({ limit: 3 }),
                () => phone.openApp('  '),
                () => phone.assert(),
                () => phone.assert({}),
                () => phone.assert({ contains: 'x' }),
                () => phone.observe({ annotate: 'yes' }),
                () => phone.observe({ ifChangedSince: '' }),
                () => phone.batch([{ method: 'observe' }], { finalObserve: { token: 'x' } }),
                () => phone.batch([{ method: 'openUrl' }]),
            ]) {
                try { await call(); out.push('accepted'); }
                catch (e) { out.push(e.code + ':' + e.nothingSent); }
            }
            return out;
        "#,
        &[],
    );
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(
        out["value"],
        json!(vec!["invalid_argument:true"; 11]),
        "{out}"
    );
}

#[test]
fn an_unchanged_phone_observation_keeps_the_earlier_refs() {
    let seen = json!({ "snapshotId": "snap-1", "elements": [
        { "elementRef": { "refId": "@e1", "snapshotId": "snap-1" }, "label": "Wi-Fi" }
    ]});
    let out = run_phone_cell(
        r#"
            const before = await phone.observe();
            const row = before.ref(1);
            const again = await phone.observe({ ifChangedSince: before.snapshotId });
            let hint;
            try { again.ref(1); } catch (e) { hint = e.message; }
            await phone.tap(row);
            await phone.tap(before.ref(1));
            return { unchanged: again.unchanged, hint };
        "#,
        &[
            seen,
            json!({ "unchanged": true, "snapshotId": "snap-1" }),
            json!({ "ok": true }),
            json!({ "ok": true }),
        ],
    );
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"]["unchanged"], json!(true), "{out}");
    let hint = out["value"]["hint"].as_str().unwrap();
    assert!(hint.contains("observation you compared with"), "{hint}");
}

#[test]
fn a_batch_hands_out_refs_of_its_final_observation_and_retires_older_ones() {
    let screen = |snap: &str| {
        json!({ "snapshotId": snap, "elements": [
            { "elementRef": { "refId": "@e1", "snapshotId": snap }, "label": "Wi-Fi" }
        ]})
    };
    let out = run_phone_cell(
        r#"
            const before = await phone.observe();
            const old = before.ref(1);
            const run = await phone.batch([
                { method: 'openApp', args: { bundleId: '설정' } },
                { method: 'waitFor', args: { text: 'Wi-Fi' } },
                { method: 'sleep', args: { ms: 100 } },
                { method: 'assert', args: { text: 'Wi-Fi' } },
            ], { finalObserve: { screenshot: true } });
            let stale;
            try { await phone.tap(old); } catch (e) { stale = e.code; }
            await phone.tap(run.finalObservation.ref(1));
            const plain = await phone.batch([{ method: 'observe' }]);
            return { stale, halted: run.halted, plain };
        "#,
        &[
            screen("snap-1"),
            json!({ "halted": false, "finalObservation": screen("snap-2") }),
            json!({ "ok": true }),
            json!({ "halted": false, "finalObserve": { "skipped": "return_budget" } }),
        ],
    );
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"]["stale"], "stale_reference", "{out}");
    assert_eq!(out["value"]["halted"], json!(false), "{out}");
    assert_eq!(
        out["value"]["plain"]["finalObserve"]["skipped"], "return_budget",
        "{out}"
    );
}

#[test]
fn phone_device_tools_check_their_arguments_unsent() {
    let out = run_phone_cell(
        r#"
            const out = [];
            for (const call of [
                () => phone.syslog(),
                () => phone.syslog({ bundleId: ' ' }),
                () => phone.syslog({ bundleId: 'com.example.app', follow: true }),
                () => phone.record(),
                () => phone.record({ action: 'pause' }),
                () => phone.record({ action: 'start', path: '/tmp/x.mp4' }),
                () => phone.dnd({ enabled: 'yes' }),
                () => phone.voiceover({ enabled: 1 }),
                () => phone.voiceover({ on: true }),
                () => phone.files(),
                () => phone.files({ action: 'toString' }),
                () => phone.files({ action: 'list', id: 'f1' }),
                () => phone.files({ action: 'pull' }),
                () => phone.files({ action: 'push', id: 'f1' }),
                () => phone.files({ action: 'push', id: 'f1', path: '/w/a.txt' }),
                () => phone.openUrl('https://example.com', { waitPackage: '' }),
                () => phone.openUrl('https://example.com', { timeoutMs: 500 }),
                () => phone.openUrl('https://example.com', { waitPackage: 'com.example.app', timeoutMs: 60001 }),
            ]) {
                try { await call(); out.push('accepted'); }
                catch (e) { out.push(e.code + ':' + e.nothingSent); }
            }
            return out;
        "#,
        &[],
    );
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(
        out["value"],
        json!(vec!["invalid_argument:true"; 18]),
        "{out}"
    );
}

#[test]
fn phone_device_tools_send_one_call_each_and_return_its_reply() {
    let replies: Vec<_> = (0..7).map(|n| json!({ "n": n })).collect();
    let out = run_phone_cell(
        r#"
            const seen = [];
            for (const call of [
                () => phone.syslog({ bundleId: 'com.example.app', lines: 20, sinceMs: 1000 }),
                () => phone.record({ action: 'start', maxMs: 5000 }),
                () => phone.record({ action: 'stop' }),
                () => phone.dnd(),
                () => phone.voiceover({ enabled: false }),
                () => phone.files({ action: 'push', path: '/w/a.txt' }),
                () => phone.openUrl('https://example.com', { waitPackage: 'com.example.app', timeoutMs: 500 }),
            ]) seen.push((await call()).n);
            return seen;
        "#,
        &replies,
    );
    assert_eq!(out["status"], "completed", "{out}");
    assert_eq!(out["value"], json!([0, 1, 2, 3, 4, 5, 6]), "{out}");
}

/// The cell that `scripts/bench-phone-use.ts` prints, as a phone runs it.
#[test]
fn the_phone_benchmark_cell_runs_in_the_real_cell_engine() {
    let bench = json!({
        "source": "phone", "input": true, "iterations": 2, "warmup": 0, "budgetMs": 100_000,
        "steps": [
            { "name": "observe", "method": "observe", "args": [{ "screenshot": false }] },
            { "name": "swipe_up", "method": "swipe",
              "args": [{ "x": 200, "y": 550 }, { "x": 200, "y": 300 }, { "durationMs": 200 }] },
            { "name": "batch_of_3", "method": "batch", "args": [[
                { "method": "assert", "args": { "foregroundBundle": "com.example.app" } },
                { "method": "observe" },
                { "method": "assert", "args": { "foregroundBundle": "com.example.app" } }
            ]] },
        ],
        "config": { "iterations": 2, "warmup": 0, "steps": ["observe", "swipe_up", "batch_of_3"] },
    });
    let bound = json!({ "deviceId": "sim-1", "targetRef": {
        "kind": "phone", "environmentId": "env", "runId": "r1", "turnId": "t1",
        "id": "phone-1", "generation": 1
    }});
    let observed = json!({ "snapshotId": "snap-1", "elements": [] });
    let done = json!({ "verdict": "confirmed" });
    let refused = json!({ "verdict": "refused", "code": "foreground_changed" });
    let round = [observed, done.clone(), refused];
    let mut replies = vec![bound, json!({ "controlEpoch": 1 })];
    replies.extend(round.iter().cloned());
    replies.extend(round);
    replies.push(json!({ "released": true }));
    let out = run_phone_cell(
        &format!(
            "return await (async () => {{ const BENCH = {bench};\n{} }})();",
            include_str!("../../../../scripts/bench/phone-use/cell.js")
        ),
        &replies,
    );
    assert_eq!(out["status"], "completed", "{out}");
    let value = &out["value"];
    assert_eq!(value["schema"], "goat2.phone-bench-samples/1", "{out}");
    assert_eq!(value["stopped"], json!(null), "{out}");
    let seen: Vec<_> = value["samples"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| (s["step"].as_str().unwrap(), s["ok"].as_bool().unwrap()))
        .collect();
    let round = [("observe", true), ("swipe_up", true), ("batch_of_3", false)];
    assert_eq!(seen, [round, round].concat(), "{out}");
    assert_eq!(value["samples"][2]["code"], "foreground_changed", "{out}");
}
