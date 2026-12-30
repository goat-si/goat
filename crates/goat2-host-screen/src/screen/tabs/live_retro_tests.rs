//! Live retro 2026-12-11: a desktop click refused before dispatch (clipped / covered target) reaches the agent as
//! nothing sent, with a step that says to scroll or close the layer.

use super::*;
use goat2_contracts::screen_relay::ScreenTabRefusalReason;

#[test]
fn clipped_or_covered_click_refusals_are_nothing_sent_with_a_scroll_or_dismiss_step() {
    for (reason, step_word) in [
        ("not_in_viewport", "Scroll"),
        ("occluded", "covering layer"),
    ] {
        let Err((err, landed)) = relay_send::unwrap_tab_outcome(
            ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::Unknown(reason.to_owned()),
                receipt: None,
                diagnostic: None,
            },
            true,
        ) else {
            panic!("{reason}: expected a refusal");
        };
        assert!(
            !landed,
            "{reason}: a pre-dispatch refusal never may have landed"
        );
        assert_eq!(err["error"]["code"], json!(reason));
        assert_eq!(err["error"]["effectStarted"], json!(false));
        assert!(
            err["error"].get("safety").is_none(),
            "{reason}: no possibleCommit"
        );
        let step = err["error"]["nextStep"].as_str().unwrap_or_default();
        assert!(step.contains(step_word), "{reason}: {step}");
    }
}

#[test]
fn a_refusal_after_a_scroll_or_a_focusing_click_reports_what_went_out() {
    let scrolled = json!({"clickSent": false, "scrolled": true});
    let clicked = json!({"clickSent": true, "textSent": false});
    for (reason, code, detail) in [
        ("scrolled_not_in_viewport", "not_in_viewport", &scrolled),
        ("scrolled_occluded", "occluded", &scrolled),
        ("focus_mismatch", "focus_mismatch", &clicked),
    ] {
        let Err((err, landed)) = relay_send::unwrap_tab_outcome(
            ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::Unknown(reason.to_owned()),
                receipt: None,
                diagnostic: None,
            },
            true,
        ) else {
            panic!("{reason}: expected a refusal");
        };
        assert!(landed, "{reason}: something went out");
        assert_eq!(err["error"]["code"], json!(code));
        assert_eq!(
            err["error"]["effectStarted"],
            json!(true),
            "{reason}: never nothing sent"
        );
        assert_eq!(&err["error"]["detail"], detail);
        assert!(
            err["error"].get("safety").is_none(),
            "{reason}: what went out is known"
        );
    }
}

fn direct_ctx(hints: &crate::screen::ScreenBindingHints) -> TabCallCtx<'_> {
    TabCallCtx {
        binding_hints: hints,
        upload_roots: &[],
        thread: "t",
        run_id: "run",
        turn_id: "turn-retro",
        cell_id: "cell-retro",
        call_id: 1,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        return_bytes: 65_536,
        image_bytes: 1_048_576,
        cursor_phases: None,
        secret_requests: None,
        site_notes: None,
        browser_policy: &crate::screen::browser_policy::AllowAllBrowserPolicy,
    }
}

fn confirmed(evidence: &str) -> Value {
    json!({"verdict": "confirmed", "evidence": [evidence]})
}

/// A cleanly opened tab and a read-only evaluate the desktop proved side-effect free read confirmed; an evaluate
/// without that proof stays unverifiable (no c), and the open verdict never leaks into the bound tab.
#[tokio::test]
async fn opened_tab_and_proven_read_only_evaluate_read_confirmed() {
    use crate::screen::relay::fake::{FakeDesktop, tab};
    use goat2_contracts::screen_relay::{ScreenRelayValue, ScreenTabRequest};
    let relay = std::sync::Arc::new(crate::screen::relay::TabRelay::with_credential(
        crate::screen::relay::new_credential(),
    ));
    relay.set_environment("env".into());
    let evaluations = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = evaluations.clone();
    let _desktop = FakeDesktop::attach(&relay, move |request| {
        let ok = |value: Value| ScreenTabOutcome::Ok {
            tab_ref: None,
            value: ScreenRelayValue::new(value),
            truncated: false,
            receipt: None,
        };
        Some(match request {
            ScreenTabRequest::Open { .. } => ScreenTabOutcome::Ok {
                tab_ref: Some(tab("env:t", "tab-1", 1)),
                value: ScreenRelayValue::new(
                    json!({"_verification": confirmed("observed:tab_opened")}),
                ),
                truncated: false,
                receipt: None,
            },
            ScreenTabRequest::Evaluate { .. } => {
                if seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                    ok(
                        json!({"result": 42, "_verification": confirmed("observed:side_effect_free")}),
                    )
                } else {
                    ok(json!({"result": 43}))
                }
            }
            _ => ok(json!({})),
        })
    });
    let mut bindings = crate::screen::child::Bindings::default();
    bindings.turn = "turn-retro".into();
    let bindings = std::sync::Mutex::new(bindings);
    let images = std::sync::Mutex::new(Vec::new());
    let hints = crate::screen::ScreenBindingHints::EMPTY;
    let ctx = direct_ctx(&hints);
    let (opened, _) = call(
        Some(relay.as_ref()),
        &ctx,
        TabMethod::Open,
        &json!({"method": "open_tab", "args": [{"url": "http://localhost:3000"}]}),
        &bindings,
        &images,
    )
    .await;
    assert_eq!(opened["result"]["c"], json!("confirmed"), "{opened}");
    assert_eq!(
        opened["result"]["e"],
        json!(["observed:tab_opened"]),
        "{opened}"
    );
    assert!(
        opened["result"]["v"]["tab"].get("_verification").is_none(),
        "{opened}"
    );
    let target_ref = opened["result"]["v"]["targetRef"].clone();
    let frame = json!({"method": "evaluate", "targetRef": target_ref, "args": [{"targetRef": target_ref, "expression": "document.title"}]});
    let (read_only, _) = call(
        Some(relay.as_ref()),
        &ctx,
        TabMethod::Evaluate,
        &frame,
        &bindings,
        &images,
    )
    .await;
    assert_eq!(read_only["result"]["c"], json!("confirmed"), "{read_only}");
    assert_eq!(
        read_only["result"]["v"],
        json!({"result": 42}),
        "{read_only}"
    );
    let (unproven, _) = call(
        Some(relay.as_ref()),
        &ctx,
        TabMethod::Evaluate,
        &frame,
        &bindings,
        &images,
    )
    .await;
    assert!(
        unproven["result"].get("c").is_none(),
        "an unproven evaluate stays unverifiable: {unproven}"
    );
}
