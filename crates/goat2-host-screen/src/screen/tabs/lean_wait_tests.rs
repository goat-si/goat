//! Browser-Lean-A (2026-12-10): waitFor takes { selector } and the { timeout } alias on the wire it always
//! had, and a no-arg tab.screenshot() is one screenshot call with no observation snapshot before it.

use super::*;

#[tokio::test]
async fn load_states_take_any_letter_case_and_an_unknown_one_names_the_valid_ones() {
    let (s, recorded) = tab_session(desktop);
    let code = r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            for (const load of ['domcontentloaded', 'DOMContentLoaded', 'networkidle', 'LOAD']) await t.waitFor({ load });
            await t.verify({ load: 'networkIdle' });
            let error = null;
            try { await t.waitFor({ load: 'networkidle2' }); } catch (e) { error = [e.code, e.nothingSent, String(e.nextStep ?? e.message)]; }
            return error;
        "#;
    let res = completed_cell(&s, "turn-load", "c-load", code).await;
    assert_eq!(
        wire_requests(&recorded)
            .filter(|r| r["op"] == "wait_for" || r["op"] == "verify_state")
            .map(|r| r["condition"]["loadState"].clone())
            .collect::<Vec<_>>(),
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
    let (s, recorded) = tab_session(desktop);
    let code = r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            const a = await t.waitFor({ selector: '[data-testid="panel"]', state: 'visible' }, { timeout: 1500 });
            const b = await t.waitFor({ text: 'Terminals (1)' }, { timeout: 700, timeoutMs: 700 });
            let clash = null;
            try { await t.waitFor({ text: 'x' }, { timeout: 1, timeoutMs: 2 }); }
            catch (e) { clash = [e.code, e.nothingSent]; }
            const shot = await t.screenshot();
            return { a: a.met, b: b.met, clash, mime: shot.mimeType };
        "#;
    let res = completed_cell(&s, "turn-lean-a", "c-lean-a", code).await;
    assert_eq!(
        res.frame["value"],
        json!({"a": true, "b": true, "clash": ["invalid_argument", true], "mime": "image/png"}),
        "{}",
        res.frame
    );
    assert_eq!(
        tab_requests(&recorded),
        vec![
            json!({"op": "wait_for", "condition": {"target": {"kind": "selector", "selector": "[data-testid=\"panel\"]"}, "state": "visible"}, "timeoutMs": 1500}),
            json!({"op": "wait_for", "condition": {"text": "Terminals (1)"}, "timeoutMs": 700}),
            json!({"op": "screenshot"}),
        ]
    );
}
