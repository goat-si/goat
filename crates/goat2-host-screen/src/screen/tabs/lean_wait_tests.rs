//! Browser-Lean-A (2026-12-10): waitFor takes { selector } and the { timeout } alias on the wire it always
//! had, and a no-arg tab.screenshot() is one screenshot call with no observation snapshot before it.

use super::*;

#[tokio::test]
async fn load_states_take_any_letter_case_and_an_unknown_one_names_the_valid_ones() {
    let relay = relay();
    let seen = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let seen_c = seen.clone();
    let _desktop = FakeDesktop::attach(&relay, move |req| {
        let wire = serde_json::to_value(req).unwrap();
        if wire["op"] == "wait_for" || wire["op"] == "verify_state" {
            seen_c
                .lock()
                .unwrap()
                .push(wire["condition"]["loadState"].clone());
        }
        desktop(req)
    });
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-load",
        "c-load",
        r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            for (const load of ['domcontentloaded', 'DOMContentLoaded', 'networkidle', 'LOAD']) await t.waitFor({ load });
            await t.verify({ load: 'networkIdle' });
            let error = null;
            try { await t.waitFor({ load: 'networkidle2' }); } catch (e) { error = [e.code, e.nothingSent, String(e.nextStep ?? e.message)]; }
            return error;
        "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    assert_eq!(
        *seen.lock().unwrap(),
        [
            "domContentLoaded",
            "domContentLoaded",
            "networkIdle",
            "load",
            "networkIdle"
        ]
    );
    let error = &res.frame["value"];
    assert_eq!(error[0], "invalid_argument", "{error}");
    assert_eq!(error[1], true, "{error}");
    let step = error[2].as_str().unwrap();
    for valid in ["load", "domContentLoaded", "networkIdle"] {
        assert!(step.contains(valid), "{step}");
    }
}

#[tokio::test]
async fn wait_for_selector_and_timeout_alias_reach_the_wire_and_screenshot_sends_only_screenshot() {
    let relay = relay();
    let seen = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let seen_c = seen.clone();
    let _desktop = FakeDesktop::attach(&relay, move |req| {
        let wire = serde_json::to_value(req).unwrap();
        if wire["op"] != "open" {
            let mut wire = wire;
            wire.as_object_mut().map(|o| o.remove("tabRef"));
            seen_c.lock().unwrap().push(wire);
        }
        desktop(req)
    });
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-lean-a",
        "c-lean-a",
        r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            const a = await t.waitFor({ selector: '[data-testid="panel"]', state: 'visible' }, { timeout: 1500 });
            const b = await t.waitFor({ text: 'Terminals (1)' }, { timeout: 700, timeoutMs: 700 });
            let clash = null;
            try { await t.waitFor({ text: 'x' }, { timeout: 1, timeoutMs: 2 }); }
            catch (e) { clash = [e.code, e.nothingSent]; }
            const shot = await t.screenshot();
            return { a: a.met, b: b.met, clash, mime: shot.mimeType };
        "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    assert_eq!(
        res.frame["value"],
        json!({"a": true, "b": true, "clash": ["invalid_argument", true], "mime": "image/png"}),
        "{}",
        res.frame
    );
    assert_eq!(
        *seen.lock().unwrap(),
        vec![
            json!({"op": "wait_for", "condition": {"target": {"kind": "selector", "selector": "[data-testid=\"panel\"]"}, "state": "visible"}, "timeoutMs": 1500}),
            json!({"op": "wait_for", "condition": {"text": "Terminals (1)"}, "timeoutMs": 700}),
            json!({"op": "screenshot"}),
        ]
    );
}
