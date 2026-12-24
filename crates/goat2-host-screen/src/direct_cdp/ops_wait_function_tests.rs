use super::*;
use crate::direct_cdp::test_support::*;

const PAGE: &str = concat!(
    r#"<html><body><input id="pw" type="password" value="correct-horse-9">"#,
    // discipline-allow: test-fixed-sleep the page's own delayed update is what the wait must observe
    r#"<script>window.n = 0; setTimeout(() => { window.app = {ready: true, name: 'Ada'}; }, 400);</script>"#,
    "</body></html>"
);

#[test]
fn truthiness_follows_javascript() {
    for (result, wanted) in [
        (json!({"type": "undefined"}), false),
        (
            json!({"type": "object", "subtype": "null", "value": null}),
            false,
        ),
        (json!({"type": "boolean", "value": false}), false),
        (json!({"type": "number", "value": 0}), false),
        (json!({"type": "string", "value": ""}), false),
        (
            json!({"type": "number", "unserializableValue": "NaN"}),
            false,
        ),
        (
            json!({"type": "bigint", "unserializableValue": "0n"}),
            false,
        ),
        (
            json!({"type": "number", "unserializableValue": "Infinity"}),
            true,
        ),
        (json!({"type": "string", "value": "0"}), true),
        (json!({"type": "object", "value": {}}), true),
        (json!({"type": "object", "value": []}), true),
    ] {
        assert_eq!(truthy(&result), wanted, "{result}");
    }
}

#[tokio::test]
async fn a_function_wait_is_read_only_bounded_and_masked() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(html(PAGE)).await;
    let tab = open(&port, &server.url("/")).await;
    let ask = |expression: &str, timeout: u64| {
        let request = json!({"op": "wait_for_function", "tabRef": tab, "expression": expression, "timeoutMs": timeout, "pollingMs": 50});
        send(&port, request)
    };
    let (_, met) = ok_parts(ask("window.app?.ready && window.app.name", 5_000).await);
    let met = met.unwrap();
    assert_eq!((&met["status"], &met["met"]), (&json!("met"), &json!(true)));
    assert_eq!(met["value"], "Ada");
    let (_, timeout) = ok_parts(ask("window.never", 200).await);
    let timeout = timeout.unwrap();
    assert_eq!(timeout["status"], "timeout");
    assert!(timeout["polls"].as_u64().unwrap() >= 2, "{timeout}");

    // Refusals, never "may have landed": nothing changed.
    assert_eq!(
        refusal(ask("missing.thing", 500).await),
        "evaluation_failed"
    );
    assert_eq!(refusal(ask("(", 500).await), "evaluation_failed");
    assert_eq!(refusal(ask("++window.n", 500).await), "evaluation_failed");
    assert_eq!(
        refusal(ask("while(true){}", 500).await),
        "evaluation_failed"
    );
    assert_eq!(
        refusal(ask("document.cookie", 500).await),
        "redaction_refused"
    );
    assert_eq!(
        refusal(ask("localStorage.getItem('a')", 500).await),
        "redaction_refused"
    );
    let (_, untouched) = ok_parts(ask("window.n === 0", 500).await);
    assert_eq!(untouched.unwrap()["met"], true);

    // querySelector: Chrome before 159 counts document.getElementById as a side effect.
    let (_, masked) = ok_parts(ask("({v: document.querySelector('#pw').value})", 500).await);
    let masked = masked.unwrap();
    // The page's value was read (an object is truthy even when its field is missing) and left masked.
    assert_eq!(masked["met"], true, "{masked}");
    assert!(
        masked["value"]["v"].as_str().is_some_and(|v| !v.is_empty()),
        "{masked}"
    );
    assert!(!masked.to_string().contains("correct-horse-9"), "{masked}");
    port.shutdown().await;
}
