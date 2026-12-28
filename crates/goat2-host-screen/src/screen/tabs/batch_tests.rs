//! Tests for bounded `1..=25` atomic browser action batching (`tab_batch`) and
//! deterministic `<= 14,000`-char compressed accessibility/DOM snapshot truncation.

use super::*;
use crate::screen::browser_policy::{BrowserPolicy, BrowserPolicySource};
use crate::screen::child::CellRequest;
use crate::screen::relay::fake::{FakeDesktop, tab};
use crate::screen::relay::{TabPort, TabRelay};
use crate::screen::supervisor::{CellResult, Supervisor};
use goat2_contracts::screen_relay::{
    ScreenRelayValue, ScreenTabOutcome, ScreenTabRefusalReason, ScreenTabRequest,
    ScreenTabUnknownReason,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

static EMPTY_HINTS: crate::screen::ScreenBindingHints = crate::screen::ScreenBindingHints::EMPTY;

struct BlockedHostPolicy(Vec<String>);

impl BrowserPolicySource for BlockedHostPolicy {
    fn browser_policy(&self) -> BrowserPolicy {
        BrowserPolicy {
            agent_access: true,
            skill_disabled: false,
            blocked_hosts: self.0.clone(),
            capture_redaction: Default::default(),
        }
    }
}

fn relay() -> Arc<TabRelay> {
    let r = Arc::new(TabRelay::with_credential(
        crate::screen::relay::new_credential(),
    ));
    r.set_environment("env".into());
    r
}

fn ok(value: Value) -> ScreenTabOutcome {
    ScreenTabOutcome::Ok {
        tab_ref: None,
        value: Some(ScreenRelayValue::new(value).unwrap()),
        truncated: false,
        receipt: None,
    }
}

fn ok_with_tab(tab_ref: ScreenTabRef, value: Value) -> ScreenTabOutcome {
    ScreenTabOutcome::Ok {
        tab_ref: Some(tab_ref),
        value: Some(ScreenRelayValue::new(value).unwrap()),
        truncated: false,
        receipt: None,
    }
}

fn default_desktop(req: &ScreenTabRequest) -> Option<ScreenTabOutcome> {
    match req {
        ScreenTabRequest::Open { url } => Some(ok_with_tab(
            tab("env:t", "tab-1", 1),
            json!({"tab": {"tabId": "tab-1", "url": url.as_str()}}),
        )),
        ScreenTabRequest::Status { tab_ref } => Some(ok_with_tab(
            tab_ref.clone(),
            json!({"url": "https://example.com/", "title": "Example"}),
        )),
        ScreenTabRequest::Observe { tab_ref, .. } => Some(ok_with_tab(
            tab_ref.clone(),
            json!({
                "version": 1,
                "surfaceGeneration": 1,
                "url": "https://example.com/",
                "title": "Example",
                "frames": [{"frameId": "f", "parentFrameId": null, "url": "https://example.com/"}],
                "elements": [
                    {"frameId": "f", "backendNodeId": 1, "role": "button", "name": "Submit"},
                    {"frameId": "f", "backendNodeId": 2, "role": "textbox", "name": "Email"}
                ],
                "omitted": {"total": 0, "byReason": {}},
                "truncated": false
            }),
        )),
        ScreenTabRequest::Click { tab_ref, .. }
        | ScreenTabRequest::Hover { tab_ref, .. }
        | ScreenTabRequest::TypeText { tab_ref, .. }
        | ScreenTabRequest::PressKey { tab_ref, .. }
        | ScreenTabRequest::Scroll { tab_ref, .. }
        | ScreenTabRequest::SetValue { tab_ref, .. }
        | ScreenTabRequest::Drag { tab_ref, .. }
        | ScreenTabRequest::SelectText { tab_ref, .. }
        | ScreenTabRequest::Select { tab_ref, .. }
        | ScreenTabRequest::Navigate { tab_ref, .. }
        | ScreenTabRequest::History { tab_ref, .. }
        | ScreenTabRequest::Reload { tab_ref, .. }
        | ScreenTabRequest::WaitFor { tab_ref, .. }
        | ScreenTabRequest::VerifyState { tab_ref, .. } => Some(ok_with_tab(
            tab_ref.clone(),
            json!({"ok": true, "url": "https://example.com/"}),
        )),
        _ => None,
    }
}

fn direct_ctx<'a>(
    return_bytes: usize,
    policy: &'a dyn crate::screen::browser_policy::BrowserPolicySource,
    site_notes: Option<&'a crate::screen::site_notes::SiteNotesStore>,
) -> TabCallCtx<'a> {
    TabCallCtx {
        thread: "t",
        run_id: "run",
        turn_id: "turn-direct",
        cell_id: "cell-direct",
        call_id: 1,
        deadline: Instant::now() + Duration::from_secs(5),
        return_bytes,
        image_bytes: 1_048_576,
        cursor_phases: None,
        secret_requests: None,
        binding_hints: &EMPTY_HINTS,
        upload_roots: &[],
        site_notes,
        browser_policy: policy,
    }
}

fn seed_bound_tab(url: &str) -> (Value, Mutex<crate::screen::child::Bindings>) {
    let bindings = Mutex::new(crate::screen::child::Bindings::default());
    let minted = crate::screen::tabs::seed_tab_for_child_test(
        &bindings,
        "t",
        "run",
        "turn-direct",
        "tab-1",
        tab("env:t", "tab-1", 1),
        Some(url),
    );
    (minted, bindings)
}

fn test_supervisor(relay: &Arc<TabRelay>) -> Supervisor {
    Supervisor::with_app_engine(crate::screen::test_support::ensure_helper(), None)
        .with_tab_port(Some(relay.clone() as Arc<dyn TabPort>))
        .with_browser_policy(Arc::new(
            crate::screen::browser_policy::AllowAllBrowserPolicy,
        ))
}

async fn run_cell(s: &Supervisor, turn: &str, cell_id: &str, code: &str) -> CellResult {
    let request = CellRequest {
        brain_deadline: None,
        binding_hints: &EMPTY_HINTS,
        upload_roots: &[],
        run_id: "run",
        turn_id: turn,
        cell_id,
        code,
        reset: false,
        limits: json!({}),
        wall_ms: 15_000,
        mode: crate::screen::goat_port::CellMode::Screen,
        code_ctx: None,
    };
    s.run(s.admit("t").unwrap(), request).await.unwrap()
}

#[tokio::test]
async fn batch_enforces_1_to_25_bounds_and_atomic_preflight_refusals() {
    let r = relay();
    let sent = Arc::new(AtomicUsize::new(0));
    let sent_clone = sent.clone();
    let _desktop = FakeDesktop::attach(&r, move |req| {
        sent_clone.fetch_add(1, Ordering::SeqCst);
        default_desktop(req)
    });
    let (target_ref, bindings) = seed_bound_tab("https://example.com/");
    let images = Mutex::new(Vec::new());
    let policy = BlockedHostPolicy(vec!["blocked.example".to_owned()]);
    let ctx = direct_ctx(65_536, &policy, None);

    // 0 steps -> refused atomically
    let empty_frame = json!({
        "callId": 1,
        "method": "tab_batch",
        "targetRef": target_ref,
        "args": [{"targetRef": target_ref, "steps": []}]
    });
    let (res, landed) = super::call(
        Some(r.as_ref()),
        &ctx,
        TabMethod::Batch,
        &empty_frame,
        &bindings,
        &images,
    )
    .await;
    assert!(!landed);
    assert_eq!(res["error"]["code"], json!("invalid_argument"));

    // 26 steps -> refused atomically
    let steps_26: Vec<Value> = (0..26)
        .map(|_| json!({"method": "hover", "args": {"selector": "#btn"}}))
        .collect();
    let over_frame = json!({
        "callId": 2,
        "method": "tab_batch",
        "targetRef": target_ref,
        "args": [{"targetRef": target_ref, "steps": steps_26}]
    });
    let (res, landed) = super::call(
        Some(r.as_ref()),
        &ctx,
        TabMethod::Batch,
        &over_frame,
        &bindings,
        &images,
    )
    .await;
    assert!(!landed);
    assert_eq!(res["error"]["code"], json!("invalid_argument"));

    // stopOnFailure: false -> refused atomically
    let no_stop = json!({
        "callId": 3,
        "method": "tab_batch",
        "targetRef": target_ref,
        "args": [{"targetRef": target_ref, "stopOnFailure": false, "steps": [{"method": "hover", "args": {"selector": "#a"}}]}]
    });
    let (res, landed) = super::call(
        Some(r.as_ref()),
        &ctx,
        TabMethod::Batch,
        &no_stop,
        &bindings,
        &images,
    )
    .await;
    assert!(!landed);
    assert_eq!(res["error"]["code"], json!("invalid_argument"));

    // Forbidden methods (secrets, evaluate, upload, close, nested batch) + observe screenshot -> refused atomically
    for forbidden in [
        json!({"method": "tab_fill_secret", "args": {}}),
        json!({"method": "tab_evaluate", "args": {"expression": "1"}}),
        json!({"method": "tab_upload", "args": {}}),
        json!({"method": "close_tab", "args": {}}),
        json!({"method": "tab_clear_storage", "args": {}}),
        json!({"method": "tab_batch", "args": {"steps": []}}),
        json!({"method": "observe", "args": {"screenshot": true}}),
        json!({"method": "observe", "args": {"annotate": true}}),
    ] {
        let frame = json!({
            "callId": 4,
            "method": "tab_batch",
            "targetRef": target_ref,
            "args": [{"targetRef": target_ref, "steps": [
                {"method": "hover", "args": {"selector": "#ok"}},
                forbidden
            ]}]
        });
        let (res, landed) = super::call(
            Some(r.as_ref()),
            &ctx,
            TabMethod::Batch,
            &frame,
            &bindings,
            &images,
        )
        .await;
        assert!(!landed);
        assert_eq!(res["error"]["code"], json!("invalid_argument"), "{res}");
    }

    // Clipboard paste chord inside press_key step -> refused atomically
    for paste_step in [
        json!({"method": "press_key", "args": {"key": "cmd+v"}}),
        json!({"method": "press_key", "args": {"key": "v", "modifiers": ["ctrl"]}}),
        json!({"method": "press_key", "args": {"key": "Insert", "modifiers": ["shift"]}}),
    ] {
        let frame = json!({
            "callId": 5,
            "method": "tab_batch",
            "targetRef": target_ref,
            "args": [{"targetRef": target_ref, "steps": [
                {"method": "hover", "args": {"selector": "#ok"}},
                paste_step
            ]}]
        });
        let (res, landed) = super::call(
            Some(r.as_ref()),
            &ctx,
            TabMethod::Batch,
            &frame,
            &bindings,
            &images,
        )
        .await;
        assert!(!landed);
        assert_eq!(res["error"]["code"], json!("permission_denied"), "{res}");
        assert_eq!(res["error"]["detail"], json!("clipboard_paste_blocked"));
    }

    // Blocked host on final step (step 24) fails atomically BEFORE step 0 runs
    let mut steps_with_blocked: Vec<Value> = (0..24)
        .map(|_| json!({"method": "hover", "args": {"selector": "#btn"}}))
        .collect();
    steps_with_blocked
        .push(json!({"method": "navigate_tab", "args": {"url": "https://blocked.example/secret"}}));
    let blocked_frame = json!({
        "callId": 6,
        "method": "tab_batch",
        "targetRef": target_ref,
        "args": [{"targetRef": target_ref, "steps": steps_with_blocked}]
    });
    let (res, landed) = super::call(
        Some(r.as_ref()),
        &ctx,
        TabMethod::Batch,
        &blocked_frame,
        &bindings,
        &images,
    )
    .await;
    assert!(!landed);
    assert_eq!(res["error"]["code"], json!("blocked_host"), "{res}");
    assert_eq!(
        sent.load(Ordering::SeqCst),
        0,
        "atomic preflight must send ZERO relay calls on any rejected batch"
    );

    // Exactly 25 valid steps succeed cleanly
    let steps_25: Vec<Value> = (0..25)
        .map(|_| json!({"method": "hover", "args": {"selector": "#btn"}}))
        .collect();
    let ok_25_frame = json!({
        "callId": 7,
        "method": "tab_batch",
        "targetRef": target_ref,
        "args": [{"targetRef": target_ref, "steps": steps_25}]
    });
    let (res, landed) = super::call(
        Some(r.as_ref()),
        &ctx,
        TabMethod::Batch,
        &ok_25_frame,
        &bindings,
        &images,
    )
    .await;
    assert!(landed);
    let v = &res["result"]["v"];
    assert_eq!(v["halted"], json!(false), "{res}");
    assert_eq!(v["completedSteps"], json!(25));
    assert_eq!(v["totalSteps"], json!(25));
    assert_eq!(v["effect"], json!("started"));
    assert_eq!(v["steps"].as_array().map(Vec::len), Some(25));
    assert_eq!(sent.load(Ordering::SeqCst), 25);
}

#[tokio::test]
async fn batch_stop_on_refusal_effect_accounting_and_zero_retry() {
    let r = relay();
    let click_count = Arc::new(AtomicUsize::new(0));
    let click_count_clone = click_count.clone();
    let _desktop = FakeDesktop::attach(&r, move |req| match req {
        ScreenTabRequest::Click {
            tab_ref, target, ..
        } => {
            let n = click_count_clone.fetch_add(1, Ordering::SeqCst);
            let is_refuse_first = matches!(
                target,
                ScreenTabTarget::Selector { selector } if selector.as_str() == "#refuse-0"
            );
            let is_scrolled_occluded = matches!(
                target,
                ScreenTabTarget::Selector { selector } if selector.as_str() == "#scrolled-occ"
            );
            let is_unknown = matches!(
                target,
                ScreenTabTarget::Selector { selector } if selector.as_str() == "#unknown"
            );
            if is_refuse_first {
                Some(ScreenTabOutcome::Refused {
                    reason: serde_json::from_value::<ScreenTabRefusalReason>(json!(
                        "not_in_viewport"
                    ))
                    .unwrap(),
                    receipt: None,
                    diagnostic: None,
                })
            } else if is_scrolled_occluded {
                Some(ScreenTabOutcome::Refused {
                    reason: serde_json::from_value::<ScreenTabRefusalReason>(json!(
                        "scrolled_occluded"
                    ))
                    .unwrap(),
                    receipt: None,
                    diagnostic: None,
                })
            } else if is_unknown {
                Some(ScreenTabOutcome::Unknown {
                    reason: ScreenTabUnknownReason::LostChannel,
                })
            } else {
                Some(ok_with_tab(
                    tab_ref.clone(),
                    json!({"ok": true, "n": n, "url": "https://example.com/"}),
                ))
            }
        }
        other => default_desktop(other),
    });

    let (target_ref, bindings) = seed_bound_tab("https://example.com/");
    let images = Mutex::new(Vec::new());
    let policy = crate::screen::browser_policy::AllowAllBrowserPolicy;
    let ctx = direct_ctx(65_536, &policy, None);

    // 1. Step 0 clean refusal -> BatchEffect::NotSent (may_have_landed == false), step 1 not sent
    let f0 = json!({
        "callId": 1,
        "method": "tab_batch",
        "targetRef": target_ref,
        "args": [{"targetRef": target_ref, "steps": [
            {"method": "click", "args": {"selector": "#refuse-0"}},
            {"method": "click", "args": {"selector": "#never"}}
        ]}]
    });
    let (r0, landed0) = super::call(
        Some(r.as_ref()),
        &ctx,
        TabMethod::Batch,
        &f0,
        &bindings,
        &images,
    )
    .await;
    assert!(!landed0);
    assert_eq!(r0["result"]["v"]["halted"], json!(true));
    assert_eq!(r0["result"]["v"]["haltedAtStep"], json!(0));
    assert_eq!(r0["result"]["v"]["effect"], json!("not_sent"));
    assert_eq!(r0["result"]["v"]["nothingSent"], json!(true));
    assert_eq!(
        click_count.load(Ordering::SeqCst),
        1,
        "zero retry and step 1 skipped"
    );

    // 2. Step 1 scrolled_occluded refusal after step 0 succeeded -> BatchEffect::Started (not error!)
    click_count.store(0, Ordering::SeqCst);
    let f1 = json!({
        "callId": 2,
        "method": "tab_batch",
        "targetRef": target_ref,
        "args": [{"targetRef": target_ref, "steps": [
            {"method": "click", "args": {"selector": "#ok"}},
            {"method": "click", "args": {"selector": "#scrolled-occ"}},
            {"method": "click", "args": {"selector": "#never"}}
        ]}]
    });
    let (r1, landed1) = super::call(
        Some(r.as_ref()),
        &ctx,
        TabMethod::Batch,
        &f1,
        &bindings,
        &images,
    )
    .await;
    assert!(landed1);
    assert!(
        r1.get("error").is_none(),
        "clean/scrolled refusal returns halted result, not error: {r1}"
    );
    assert_eq!(r1["result"]["v"]["halted"], json!(true));
    assert_eq!(r1["result"]["v"]["haltedAtStep"], json!(1));
    assert_eq!(r1["result"]["v"]["completedSteps"], json!(1));
    assert_eq!(r1["result"]["v"]["effect"], json!("started"));
    assert_eq!(r1["result"]["v"]["effectStarted"], json!(true));
    assert_eq!(r1["result"]["v"]["nothingSent"], json!(false));
    assert_eq!(
        click_count.load(Ordering::SeqCst),
        2,
        "zero retry after scrolled_occluded"
    );

    // 3. Step 1 Unknown -> error frame with possibleCommit: true + PII-free batchSummary + zero retry
    click_count.store(0, Ordering::SeqCst);
    let f2 = json!({
        "callId": 3,
        "method": "tab_batch",
        "targetRef": target_ref,
        "args": [{"targetRef": target_ref, "steps": [
            {"method": "click", "args": {"selector": "#ok"}},
            {"method": "click", "args": {"selector": "#unknown"}},
            {"method": "click", "args": {"selector": "#never"}}
        ]}]
    });
    let (r2, landed2) = super::call(
        Some(r.as_ref()),
        &ctx,
        TabMethod::Batch,
        &f2,
        &bindings,
        &images,
    )
    .await;
    assert!(landed2);
    assert_eq!(r2["error"]["code"], json!("unknown_outcome"), "{r2}");
    assert_eq!(r2["error"]["effectStarted"], json!(true));
    assert_eq!(r2["error"]["safety"]["possibleCommit"], json!(true));
    assert_eq!(r2["error"]["batchSummary"]["effect"], json!("unknown"));
    assert_eq!(r2["error"]["batchSummary"]["haltedAtStep"], json!(1));
    assert_eq!(
        r2["error"]["batchSummary"]["steps"]
            .as_array()
            .map(Vec::len),
        Some(2)
    );
    assert_eq!(
        click_count.load(Ordering::SeqCst),
        2,
        "zero retry after Effect::Unknown"
    );
}

#[tokio::test]
async fn batch_retires_stale_element_refs_after_mutating_step_and_allows_leaving_tier_a() {
    let r = relay();
    let click_count = Arc::new(AtomicUsize::new(0));
    let click_count_clone = click_count.clone();
    let _desktop = FakeDesktop::attach(&r, move |req| match req {
        ScreenTabRequest::Click { tab_ref, .. } => {
            click_count_clone.fetch_add(1, Ordering::SeqCst);
            Some(ok_with_tab(
                tab_ref.clone(),
                json!({"ok": true, "url": "https://example.com/"}),
            ))
        }
        other => default_desktop(other),
    });

    // 1. Stale ref guard: after step 0 clicks obs1 ref, step 1 targeting obs1 ref halts BEFORE dispatch
    // AND even after an in-batch observe (obs2), a pre-serialized obs1 ref is STILL refused as stale_snapshot.
    let (target_ref, bindings) = seed_bound_tab("https://example.com/");
    let images = Mutex::new(Vec::new());
    let policy = crate::screen::browser_policy::AllowAllBrowserPolicy;
    let ctx = direct_ctx(65_536, &policy, None);

    let (observed, _) = super::call(
        Some(r.as_ref()),
        &ctx,
        TabMethod::Observe,
        &json!({"targetRef":target_ref,"args":[{"targetRef":target_ref}]}),
        &bindings,
        &images,
    )
    .await;
    let rows = &observed["result"]["v"]["elements"];
    let stale_frame = json!({
        "callId": 1,
        "method": "tab_batch",
        "targetRef": target_ref,
        "args": [{"targetRef": target_ref, "steps": [
            {"method": "click", "args": {"ref": rows[0]["ref"]}},
            {"method": "observe", "args": {}},
            {"method": "click", "args": {"ref": rows[1]["ref"]}}
        ]}]
    });
    let (res, landed) = super::call(
        Some(r.as_ref()),
        &ctx,
        TabMethod::Batch,
        &stale_frame,
        &bindings,
        &images,
    )
    .await;
    assert!(landed);
    assert_eq!(res["result"]["v"]["halted"], json!(true), "{res}");
    assert_eq!(res["result"]["v"]["haltReason"], json!("stale_snapshot"));
    assert_eq!(res["result"]["v"]["haltedAtStep"], json!(2));
    assert_eq!(
        click_count.load(Ordering::SeqCst),
        1,
        "stale ref step must not be dispatched"
    );

    // 2. Leaving a Tier A origin via [navigate_tab(safe), observe] succeeds cleanly
    let (tier_a_ref, tier_a_bindings) =
        seed_bound_tab("https://chromewebstore.google.com/detail/x");
    let leave_frame = json!({
        "callId": 2,
        "method": "tab_batch",
        "targetRef": tier_a_ref,
        "args": [{"targetRef": tier_a_ref, "steps": [
            {"method": "navigate_tab", "args": {"url": "https://example.com/"}},
            {"method": "observe", "args": {}}
        ]}]
    });
    let (res, landed) = super::call(
        Some(r.as_ref()),
        &ctx,
        TabMethod::Batch,
        &leave_frame,
        &tier_a_bindings,
        &images,
    )
    .await;
    assert!(landed);
    assert_eq!(res["result"]["v"]["halted"], json!(false), "{res}");
    assert_eq!(res["result"]["v"]["completedSteps"], json!(2));
}

#[tokio::test]
async fn compressed_snapshot_enforces_14000_char_cap_and_metadata_deterministically() {
    let r = relay();
    // 25,000-char ASCII page fits comfortably inside 64 KiB JSON bytes, so ONLY the 14,000-char cap triggers!
    let elements: Vec<Value> = (1..=320)
        .map(|i| {
            json!({
                "frameId": "f",
                "backendNodeId": i,
                "parentBackendNodeId": null,
                "role": "listitem",
                "name": format!("Deterministic item number {i:04} with padded description text alpha beta gamma"),
            })
        })
        .collect();
    let payload = json!({
        "version": 1,
        "surfaceGeneration": 1,
        "url": "https://example.com/list",
        "title": "Long List",
        "frames": [{"frameId": "f", "parentFrameId": null, "url": "https://example.com/list"}],
        "elements": elements,
        "omitted": {"total": 7, "byReason": {"hidden": 5, "offscreen": 2}},
        "truncated": false
    });
    let payload_for_desktop = payload.clone();
    let _desktop = FakeDesktop::attach(&r, move |req| match req {
        ScreenTabRequest::Observe { .. } => Some(ok(payload_for_desktop.clone())),
        other => default_desktop(other),
    });

    let (target_ref, bindings) = seed_bound_tab("https://example.com/list");
    let images = Mutex::new(Vec::new());
    let policy = crate::screen::browser_policy::AllowAllBrowserPolicy;
    let ctx = direct_ctx(65_536, &policy, None);
    let frame = json!({
        "callId": 1,
        "method": "observe",
        "targetRef": target_ref,
        "args": [{"targetRef": target_ref}]
    });

    let (rep1, landed1) = super::call(
        Some(r.as_ref()),
        &ctx,
        TabMethod::Observe,
        &frame,
        &bindings,
        &images,
    )
    .await;
    let (rep2, _) = super::call(
        Some(r.as_ref()),
        &ctx,
        TabMethod::Observe,
        &frame,
        &bindings,
        &images,
    )
    .await;
    assert!(!landed1);
    let v1 = &rep1["result"]["v"];
    let v2 = &rep2["result"]["v"];

    assert_eq!(v1["truncated"], json!(true), "{v1}");
    let text1 = v1["indexedText"].as_str().expect("indexedText");
    let text2 = v2["indexedText"].as_str().expect("indexedText");
    assert_eq!(
        text1, text2,
        "compressed snapshot truncation must be deterministic"
    );
    assert!(
        text1.chars().count() <= observe_budget::COMPRESSED_SNAPSHOT_MAX_CHARS,
        "indexedText chars {} exceeded 14,000",
        text1.chars().count()
    );
    // Both ends stay, with one line where the middle was.
    assert!(text1.lines().next().is_some_and(|l| l.starts_with("[1] ")));
    assert!(
        text1
            .lines()
            .last()
            .is_some_and(|l| l.starts_with("[320] "))
    );
    let gaps: Vec<&str> = text1
        .lines()
        .filter(|l| l.contains("rows left out here"))
        .collect();
    let left_out = 320 - v1["elements"].as_array().expect("elements").len();
    assert_eq!(
        gaps,
        [format!(
            "{OBSERVATION_TRUNCATION_MARKER} {left_out} rows left out here"
        )]
    );

    let total_chars = v1["totalChars"].as_u64().expect("totalChars");
    assert!(
        total_chars > 25_000,
        "expected pre-truncation totalChars > 25000, got {total_chars}"
    );
    let kept = v1["elements"].as_array().expect("elements").len() as u64;
    assert!(kept > 0 && kept < 320);
    let omitted_nodes = v1["omittedNodes"].as_u64().expect("omittedNodes");
    assert_eq!(
        omitted_nodes,
        7 + (320 - kept),
        "omittedNodes must equal backend omitted (7) + host dropped ({})",
        320 - kept
    );

    // End-to-end cell verification exposes obs.truncated, obs.totalChars, obs.omittedNodes, obs.text.length <= 14000
    let s = test_supervisor(&r);
    let out = run_cell(
        &s,
        "turn-14k",
        "c14k",
        "const t = await screen.openTab({ url: 'https://example.com/list' }); \
         const o = await t.observe(); \
         return { truncated: o.truncated, totalChars: o.totalChars, omittedNodes: o.omittedNodes, textLen: o.text.length };",
    )
    .await;
    assert_eq!(out.frame["status"], json!("completed"), "{}", out.frame);
    assert_eq!(out.frame["value"]["truncated"], json!(true));
    assert!(out.frame["value"]["totalChars"].as_u64().unwrap_or(0) > 25_000);
    assert_eq!(out.frame["value"]["omittedNodes"], json!(omitted_nodes));
    assert!(out.frame["value"]["textLen"].as_u64().unwrap_or(99_999) <= 14_000);
}

#[tokio::test]
async fn screen_cell_tab_batch_resolves_refs_charges_budget_and_halts_on_unknown() {
    let r = relay();
    let _desktop = FakeDesktop::attach(&r, move |req| match req {
        ScreenTabRequest::Click {
            tab_ref, target, ..
        } => {
            if matches!(target, ScreenTabTarget::Selector { selector } if selector.as_str() == "#boom")
            {
                Some(ScreenTabOutcome::Unknown {
                    reason: ScreenTabUnknownReason::LostChannel,
                })
            } else {
                Some(ok_with_tab(
                    tab_ref.clone(),
                    json!({"ok": true, "url": "https://example.com/"}),
                ))
            }
        }
        other => default_desktop(other),
    });

    let s = test_supervisor(&r);
    // 1. Resolves obs.ref(1) handle + friendly method names + trailing observe
    let ok_out = run_cell(
        &s,
        "turn-batch-ok",
        "c-ok",
        "const t = await screen.openTab({ url: 'https://example.com/' }); \
         const o = await t.observe(); \
         const res = await t.batch([ \
           { method: 'click', target: o.ref(1) }, \
           { method: 'type', args: { selector: '#email', text: 'a@b.c' } }, \
           { method: 'press', key: 'Enter' }, \
           { method: 'observe' } \
         ]); \
         return { halted: res.halted, completed: res.completedSteps, effect: res.effect, lastMethod: res.steps[3].method };",
    )
    .await;
    assert_eq!(
        ok_out.frame["value"],
        json!({"halted": false, "completed": 4, "effect": "started", "lastMethod": "observe"}),
        "{}",
        ok_out.frame
    );

    // 2. CallBudget charges all N steps atomically: 2x25 + 1 open = 51 calls; 3rd 25-step batch exceeds 64 -> call_limit
    let budget_out = run_cell(
        &s,
        "turn-batch-budget",
        "c-budget",
        "const t = await screen.openTab({ url: 'https://example.com/' }); \
         const batch25 = Array.from({ length: 25 }, () => ({ method: 'hover', args: { selector: '#x' } })); \
         await t.batch(batch25); \
         await t.batch(batch25); \
         try { await t.batch(batch25); return 'unexpected_ok'; } catch (e) { return { code: e.code, nothingSent: e.nothingSent }; }",
    )
    .await;
    assert_eq!(
        budget_out.frame["value"],
        json!({"code": "call_limit", "nothingSent": true}),
        "{}",
        budget_out.frame
    );

    // 3. Unknown failure inside tab.batch exposes PII-free batchSummary AND trips cell_halted_by for later clicks
    let halt_out = run_cell(
        &s,
        "turn-batch-halt",
        "c-halt",
        "const t = await screen.openTab({ url: 'https://example.com/' }); \
         let summary = null; \
         try { \
           await t.batch([ \
             { method: 'click', args: { selector: '#ok' } }, \
             { method: 'click', args: { selector: '#boom' } } \
           ]); \
         } catch (e) { summary = { code: e.code, batchSummary: e.batchSummary }; } \
         let afterCode = null; \
         try { await t.click('#after'); } catch (e) { afterCode = e.code; } \
         return { summary, afterCode };",
    )
    .await;
    assert_eq!(
        halt_out.frame["status"],
        json!("completed"),
        "{}",
        halt_out.frame
    );
    assert_eq!(
        halt_out.frame["value"]["summary"]["code"],
        json!("unknown_outcome")
    );
    assert_eq!(
        halt_out.frame["value"]["summary"]["batchSummary"]["effect"],
        json!("unknown")
    );
    assert_eq!(
        halt_out.frame["value"]["afterCode"],
        json!("not_run"),
        "Effect::Unknown in tab.batch must trip cell_halted_by for subsequent effecting calls"
    );
}

#[tokio::test]
async fn batch_with_multiple_observes_compacts_earlier_snapshots_instead_of_reply_too_large() {
    let r = relay();
    let elements: Vec<Value> = (1..=120)
        .map(|i| {
            json!({
                "frameId": "f",
                "backendNodeId": i,
                "parentBackendNodeId": null,
                "role": "listitem",
                "name": format!("Item {i:03} — 안세영 경기 분석 🚀 detail text block"),
            })
        })
        .collect();
    let payload = json!({
        "version": 1,
        "surfaceGeneration": 1,
        "url": "https://example.com/multi",
        "title": "Multi Observe",
        "frames": [{"frameId": "f", "parentFrameId": null, "url": "https://example.com/multi"}],
        "elements": elements,
        "omitted": {"total": 0, "byReason": {}},
        "truncated": false
    });
    let payload_for_desktop = payload.clone();
    let _desktop = FakeDesktop::attach(&r, move |req| match req {
        ScreenTabRequest::Observe { .. } => Some(ok(payload_for_desktop.clone())),
        other => default_desktop(other),
    });

    let (target_ref, bindings) = seed_bound_tab("https://example.com/multi");
    let images = Mutex::new(Vec::new());
    let policy = crate::screen::browser_policy::AllowAllBrowserPolicy;
    // Tight 20 KiB return budget with two observe steps + hover in one batch must compact cleanly.
    let ctx = direct_ctx(20_480, &policy, None);
    let frame = json!({
        "callId": 1,
        "method": "tab_batch",
        "targetRef": target_ref,
        "args": [{"targetRef": target_ref, "steps": [
            {"method": "observe", "args": {}},
            {"method": "hover", "args": {"selector": "#btn"}},
            {"method": "observe", "args": {}}
        ]}]
    });
    let (res, landed) = super::call(
        Some(r.as_ref()),
        &ctx,
        TabMethod::Batch,
        &frame,
        &bindings,
        &images,
    )
    .await;
    assert!(landed);
    assert!(
        res.get("error").is_none(),
        "must not fail with reply_too_large: {res}"
    );
    assert!(
        serde_json::to_vec(&res["result"]).unwrap().len() <= 20_480,
        "assembled batch result must fit within ctx.return_bytes"
    );
    let v = &res["result"]["v"];
    assert_eq!(v["halted"], json!(false));
    assert_eq!(v["completedSteps"], json!(3));
    let last_obs = &v["steps"][2]["value"];
    assert!(
        last_obs["indexedText"]
            .as_str()
            .is_none_or(|s| s.chars().count() <= observe_budget::COMPRESSED_SNAPSHOT_MAX_CHARS)
    );
}

#[tokio::test]
async fn batch_hard_return_bytes_backstop_and_site_note_raii_drop() {
    let r = relay();
    let _desktop = FakeDesktop::attach(&r, default_desktop);
    let (target_ref, bindings) = seed_bound_tab("https://example.com/tight");
    let images = Mutex::new(Vec::new());
    let policy = crate::screen::browser_policy::AllowAllBrowserPolicy;

    // 1. Tiny return_bytes (512 B) on a 10-step batch hits hard backstop (`reply_too_large`).
    let steps: Vec<Value> = (0..10)
        .map(|_| json!({"method": "click", "args": {"selector": "#ok"}}))
        .collect();
    let frame = json!({
        "callId": 1, "method": "tab_batch", "targetRef": target_ref,
        "args": [{"targetRef": target_ref, "steps": steps}]
    });
    let ctx = direct_ctx(512, &policy, None);
    let (res, landed) = super::call(
        Some(r.as_ref()),
        &ctx,
        TabMethod::Batch,
        &frame,
        &bindings,
        &images,
    )
    .await;
    assert!(landed);
    assert_eq!(res["error"]["code"], json!("reply_too_large"));
    assert_eq!(res["error"]["safety"]["possibleCommit"], json!(true));

    // 2. Dropping BatchSiteNotesGuard mid-batch (estop/cancel) releases reserved origins.
    let store = crate::screen::site_notes::SiteNotesStore::new();
    store.record_visit("t-author", "https://drop-test.example");
    store
        .write_agent("t-author", "https://drop-test.example", "note body")
        .unwrap();
    assert!(
        store
            .reserve_delivery("t-drop", "https://drop-test.example")
            .is_some()
    );
    {
        let mut guard_ctx = direct_ctx(64 * 1024, &policy, None);
        guard_ctx.thread = "t-drop";
        guard_ctx.site_notes = Some(&store);
        let mut guard = super::batch_compact::BatchSiteNotesGuard::new(&guard_ctx);
        guard.push(0, "https://drop-test.example".to_owned());
    }
    assert!(
        store
            .reserve_delivery("t-drop", "https://drop-test.example")
            .is_some(),
        "dropped BatchSiteNotesGuard must release reserved origin for future visits"
    );
}

#[tokio::test]
async fn prelude_tab_batch_rejects_stray_keys_getters_proto_method_and_normalizes_scroll() {
    let r = relay();
    let seen_deltas = Arc::new(Mutex::new(Vec::<(Option<i32>, Option<i32>)>::new()));
    let seen_clone = Arc::clone(&seen_deltas);
    let _desktop = FakeDesktop::attach(&r, move |req| match req {
        ScreenTabRequest::Scroll {
            delta_x, delta_y, ..
        } => {
            seen_clone.lock().unwrap().push((*delta_x, *delta_y));
            Some(ok(json!({"scrolled": true})))
        }
        other => default_desktop(other),
    });

    let s = test_supervisor(&r);
    let out = run_cell(
        &s,
        "turn-prelude-hardening",
        "c-prelude",
        "const tab = await screen.openTab({ url: 'https://example.com/' }); \
         const obs = await tab.observe(); \
         const codes = []; \
         for (const run of [ \
           () => tab.batch([{ method: 'click', target: '#ok', stray: obs.ref(1) }]), \
           () => tab.batch([{ method: 'click', target: '#ok', fn: () => {} }]), \
           () => tab.batch([{ method: 'click', target: '#ok', button: 'right' }]), \
           () => tab.batch([{ method: 'toString', args: {} }]), \
           () => { const a = []; Object.defineProperty(a, 0, { enumerable: true, get() { return { method: 'click', target: '#ok' }; } }); return tab.batch(a); }, \
         ]) { try { await run(); codes.push('UNEXPECTED_OK'); } catch (e) { codes.push(e.code); } } \
         const scrollRes = await tab.batch([{ method: 'scroll', direction: 'down', amount: 2 }]); \
         return { codes, completed: scrollRes.completedSteps, finalVerdict: scrollRes.finalVerdict };",
    )
    .await;
    let val = &out.frame["value"];
    assert_eq!(
        val["codes"],
        json!([
            "stale_reference",
            "invalid_argument",
            "invalid_argument",
            "invalid_argument",
            "invalid_argument",
        ]),
        "{}",
        out.frame
    );
    assert_eq!(val["completed"], json!(1));
    assert_eq!(*seen_deltas.lock().unwrap(), vec![(None, Some(200))]);
}

/// Review P3 (2026-12-16): the person's live-view ops are unreachable as `tab_batch` steps too.
#[test]
fn batch_steps_cannot_name_the_person_live_view_ops() {
    for name in [
        "live_frame",
        "tab_live_frame",
        "human_take_control",
        "human_release_control",
        "human_input",
        "human_navigate",
    ] {
        assert!(parse_allowed_step_method(name).is_none(), "{name}");
    }
}

/// `dom_settle` reaches the browser from a batch, under both names, and from nowhere else.
#[tokio::test]
async fn dom_settle_runs_only_as_a_batch_step_and_a_noisy_page_does_not_halt_the_batch() {
    let r = relay();
    let asked = Arc::new(Mutex::new(Vec::<Value>::new()));
    let seen = Arc::clone(&asked);
    let _desktop = FakeDesktop::attach(&r, move |req| match req {
        ScreenTabRequest::DomSettle { .. } => {
            let mut asked = seen.lock().unwrap();
            asked.push(serde_json::to_value(req).unwrap());
            Some(ok(if asked.len() == 1 {
                json!({"status": "noisy", "settled": false, "elapsedMs": 604, "mutations": 40})
            } else {
                json!({"status": "settled", "settled": true, "elapsedMs": 96, "mutations": 0})
            }))
        }
        other => default_desktop(other),
    });
    let s = test_supervisor(&r);
    let out = run_cell(
        &s,
        "turn-settle",
        "c-settle",
        "const t = await screen.openTab({ url: 'https://example.com/' }); \
         const res = await t.batch([ \
           { method: 'dom_settle' }, \
           { method: 'domSettle', args: { quietMs: 50, noisyCeilingMs: 200, timeoutMs: 900 } }, \
           { method: 'observe' } \
         ]); \
         const refused = []; \
         for (const args of [{ quietMs: 5 }, { quietMs: 700 }, { timeoutMs: 60 }, { selector: '#a' }]) { \
           try { await t.batch([{ method: 'dom_settle' }, { method: 'dom_settle', args }]); refused.push('sent'); } \
           catch (e) { refused.push([e.code, e.nothingSent]); } \
         } \
         return { halted: res.halted, values: res.steps.slice(0, 2).map((s) => s.value.status), direct: typeof t.domSettle, refused };",
    )
    .await;
    let refusal = json!(["invalid_argument", true]);
    assert_eq!(
        out.frame["value"],
        json!({"halted": false, "values": ["noisy", "settled"], "direct": "undefined", "refused": vec![refusal; 4]}),
        "{}",
        out.frame
    );
    let asked = asked.lock().unwrap();
    assert_eq!(asked.len(), 2, "a refused batch sends nothing: {asked:?}");
    assert!(asked[0].get("quietMs").is_none(), "{asked:?}");
    assert_eq!(
        json!([
            asked[1]["quietMs"],
            asked[1]["noisyCeilingMs"],
            asked[1]["timeoutMs"]
        ]),
        json!([50, 200, 900])
    );
    for name in ["dom_settle", "domSettle", "tab_dom_settle"] {
        assert!(
            TabMethod::route(name, true).is_none(),
            "{name} is not a call of its own"
        );
    }
    assert!(!TabMethod::DomSettle.effecting());
}

#[test]
fn a_compacted_batch_still_says_the_page_never_settled() {
    let settle = json!({"status": "noisy", "settled": false, "elapsedMs": 604, "mutations": 40});
    let mut payload = json!({"steps": [
        {"method": "wait_for", "value": {"status": "met", "title": "x".repeat(4_000)}},
        {"method": "dom_settle", "value": settle},
    ]});
    let policy = BlockedHostPolicy(Vec::new());
    let ctx = direct_ctx(1_000, &policy, None);
    let mut origins = super::batch_compact::BatchSiteNotesGuard::new(&ctx);
    super::batch_compact::compact_batch_payload(&mut payload, &mut origins, 1_000);
    assert_eq!(
        payload["steps"][0]["value"]["compacted"],
        json!(true),
        "{payload}"
    );
    assert_eq!(payload["steps"][1]["value"], settle);
}

/// A dialog stops the settle step, and the agent is told to answer it (never to open the desktop app).
#[tokio::test]
async fn a_settle_step_stopped_by_a_dialog_says_to_answer_it() {
    let r = relay();
    let _desktop = FakeDesktop::attach(&r, move |req| match req {
        ScreenTabRequest::DomSettle { .. } => Some(ScreenTabOutcome::Refused {
            reason: ScreenTabRefusalReason::Unavailable,
            receipt: None,
            diagnostic: None,
        }),
        other => default_desktop(other),
    });
    let out = run_cell(
        &test_supervisor(&r),
        "turn-settle-dialog",
        "c-settle-dialog",
        "const t = await screen.openTab({ url: 'https://example.com/' }); \
         return await t.batch([{ method: 'click', args: { selector: '#ok' } }, { method: 'dom_settle' }, { method: 'observe' }]);",
    )
    .await;
    let batch = &out.frame["value"];
    assert_eq!(batch["halted"], json!(true), "{}", out.frame);
    assert_eq!(batch["haltedAtStep"], json!(1), "{batch}");
    assert_eq!(
        batch["effect"],
        json!("started"),
        "the click before it went out: {batch}"
    );
    for told in [&batch["refusal"], &batch["steps"][1]] {
        assert_eq!(told["code"], json!("unavailable"), "{told}");
        let next = told["nextStep"].as_str().unwrap();
        assert!(
            next.contains("tab.dialog(") && !next.contains("desktop app"),
            "{next}"
        );
    }
}
