use crate::screen::app_port::{AppMethod, Effect, fake::FakeApp};
use crate::screen::child::CellRequest;
use crate::screen::relay::fake::{EPOCH, FakeDesktop, tab};
use crate::screen::relay::{TabPort, TabRelay};
use crate::screen::supervisor::Supervisor;
use base64::Engine as _;
use goat2_contracts::screen_relay::{
    ScreenRelayRequestId, ScreenRelayValue, ScreenTabOutcome, ScreenTabReceipt,
    ScreenTabReceiptKind, ScreenTabRequest, ScreenTabUnknownReason,
};
use serde_json::{Value, json};
use std::sync::Arc;

mod fill_steps;
mod wave_b3b_e2e;

fn relay() -> Arc<TabRelay> {
    let relay = Arc::new(TabRelay::with_credential(
        crate::screen::relay::new_credential(),
    ));
    relay.set_environment("env".into());
    relay
}

fn supervisor(relay: &Arc<TabRelay>, app: Option<Arc<FakeApp>>) -> Supervisor {
    Supervisor::with_app_engine(
        crate::screen::test_support::ensure_helper(),
        app.map(|a| a as Arc<dyn crate::screen::app_port::AppEngine>),
    )
    .with_tab_port(Some(relay.clone() as Arc<dyn TabPort>))
    .with_browser_policy(Arc::new(
        crate::screen::browser_policy::AllowAllBrowserPolicy,
    ))
}

async fn cell(
    s: &Supervisor,
    turn: &str,
    id: &str,
    code: &str,
) -> crate::screen::supervisor::CellResult {
    cell_with_limits(s, turn, id, code, json!({})).await
}

async fn cell_with_limits(
    s: &Supervisor,
    turn: &str,
    id: &str,
    code: &str,
    limits: Value,
) -> crate::screen::supervisor::CellResult {
    cell_with_options(s, turn, id, code, limits, &[]).await
}

async fn cell_with_upload_roots(
    s: &Supervisor,
    turn: &str,
    id: &str,
    code: &str,
    upload_roots: &[std::path::PathBuf],
) -> crate::screen::supervisor::CellResult {
    cell_with_options(s, turn, id, code, json!({}), upload_roots).await
}

async fn cell_with_options(
    s: &Supervisor,
    turn: &str,
    id: &str,
    code: &str,
    limits: Value,
    upload_roots: &[std::path::PathBuf],
) -> crate::screen::supervisor::CellResult {
    let request = CellRequest {
        brain_deadline: None,
        binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
        upload_roots,
        run_id: "run",
        turn_id: turn,
        cell_id: id,
        code,
        reset: false,
        limits,
        wall_ms: 30_000,
        mode: crate::screen::goat_port::CellMode::Screen,
        code_ctx: None,
    };
    s.run(s.admit("t").unwrap(), request).await.unwrap()
}

fn ok(value: Option<Value>) -> ScreenTabOutcome {
    ScreenTabOutcome::Ok {
        tab_ref: None,
        value: value.map(|v| ScreenRelayValue::new(v).unwrap()),
        truncated: false,
        receipt: None,
    }
}

#[test]
fn stale_generation_refusal_step_directs_observe_before_rebinding() {
    let step = super::refusal_step("stale_generation");
    assert!(
        step.contains("observe()"),
        "stale_generation nextStep must direct tab.observe() first, got: {step}"
    );
    assert!(
        step.contains("screen.tab("),
        "stale_generation nextStep should mention screen.tab(...) fallback if guest was replaced, got: {step}"
    );
    assert!(
        !step.contains("take the tab again"),
        "stale_generation nextStep must not tell agents to rebind in a loop, got: {step}"
    );
}

/// Minimal valid 1x1 PNG (67 bytes).
fn sample_png_bytes() -> Vec<u8> {
    vec![
        0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, // PNG signature
        0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, // IHDR length + type
        0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, // 1x1
        0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53, 0xDE, // depth/color/crc
        0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, // IDAT
        0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD, 0x8D,
        0xB4, // IDAT data + crc
        0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82, // IEND
    ]
}

fn sample_png_base64() -> String {
    base64::engine::general_purpose::STANDARD.encode(sample_png_bytes())
}

fn page() -> Value {
    json!({"version":1,"ref":{"threadId":"env:t","tabId":"tab-1","generation":1},"surfaceGeneration":2,
        "url":"http://localhost:3000/","title":"Home","frames":[],
        "elements":[
            {"frameId":"f","backendNodeId":5,"parentBackendNodeId":null,"role":"button","name":"Sign in"},
            {"frameId":"f","backendNodeId":6,"parentBackendNodeId":5,"role":"textbox","omitted":"sensitive"}],
        "truncated":false,"omitted":{"total":1,"byReason":{"sensitive":1}},"limits":{},"delivery":{}})
}

fn desktop(request: &ScreenTabRequest) -> Option<ScreenTabOutcome> {
    Some(match request {
        ScreenTabRequest::Open { .. } => ScreenTabOutcome::Ok {
            tab_ref: Some(tab("env:t", "tab-1", 1)),
            value: None,
            truncated: false,
            receipt: None,
        },
        ScreenTabRequest::SelectTab { .. } => ScreenTabOutcome::Ok {
            tab_ref: Some(tab("env:t", "tab-2", 1)),
            value: ScreenRelayValue::new(json!({"tabId":"tab-2","owner":"agent"})),
            truncated: false,
            receipt: None,
        },
        ScreenTabRequest::Observe { .. } => ok(Some(page())),
        ScreenTabRequest::Screenshot { .. } => ok(Some(json!({
            "base64": sample_png_base64(),
            "width": 1280, "pixelWidth": 1280,
            "height": 800, "pixelHeight": 800,
        }))),
        ScreenTabRequest::Logs { .. } => ok(Some(
            json!({"version":1,"entries":[{"seq":3,"timestamp":1,"kind":"console.log","text":"ready"}],
            "next":3,"truncated":false,"dropped":0,"omitted":0,"delivery":{"secret":"not for the cell"}}),
        )),
        ScreenTabRequest::WaitFor { .. } | ScreenTabRequest::VerifyState { .. } => {
            ok(Some(json!({"status": "met", "met": true})))
        }
        ScreenTabRequest::ListTabs {} => ok(Some(
            json!({"tabs":[{"tabId":"tab-1","url":"http://localhost:3000/"}]}),
        )),
        ScreenTabRequest::Status { .. } => ok(Some(
            json!({"url":"http://localhost:3000/","title":"Home","navPhase":"loaded"}),
        )),
        ScreenTabRequest::ReadPage { .. } => ok(Some(json!({"text":"Page body text"}))),
        ScreenTabRequest::Evaluate { .. } => ok(Some(json!({"result": 42}))),
        _ => ok(None),
    })
}

/// Dev S22's browser half against a fake desktop, mixed with app calls in one cell: open,
/// goto, back, observe, logs and close each reach the desktop as their own op, app calls
/// reach the app engine in order, and only the effecting tab calls count as possibly landed.
#[tokio::test]
async fn a_cell_drives_a_desktop_tab_and_an_app_through_the_relay() {
    let relay = relay();
    let desktop = FakeDesktop::attach(&relay, desktop);
    let app = Arc::new(FakeApp::new());
    app.reply(
        AppMethod::ListApps,
        json!({"apps":[{"pid":42}]}),
        Effect::NotSent,
    );
    let s = supervisor(&relay, Some(app.clone()));
    let result = cell(&s, "turn", "a", "const t = await screen.openTab({url:'http://localhost:3000'}); \
            const apps = await screen.list_apps(); \
            await t.goto('http://localhost:3000/b'); await t.back(); \
            const o = await t.observe(); const l = await t.logs({since: 0}); await t.close(); \
            return ({kind: t.kind, tabId: t.tabId, text: o.text, url: o.url, next: l.next, entries: l.entries.length, delivery: l.delivery, apps: apps.apps.length})").await;
    assert_eq!(
        result.frame["value"],
        json!({"kind":"tab","tabId":"tab-1","text":"[1] button \"Sign in\"\n[2] textbox (omitted: sensitive)",
            "url":"http://localhost:3000/","next":3,"entries":1,"apps":1}),
        "{}",
        result.frame
    );
    let ops: Vec<String> = desktop
        .requests()
        .into_iter()
        .map(|(_, key, request)| {
            assert_eq!(key, "env:t");
            serde_json::to_value(&request).unwrap()["op"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(
        ops,
        ["open", "navigate", "history", "observe", "logs", "close"]
    );
    assert_eq!(app.calls().len(), 1);
    // open 1, list_apps 2, goto 3, back 4, observe 5, logs 6, close 7
    assert_eq!(result.possibly_landed_call_ids, vec![1, 3, 4, 7]);
}

/// Golden single-cell E2E test: openTab -> observe -> typeText -> pressKey("Enter") -> waitFor -> screenshot()
/// (a no-arg screenshot is one screenshot call, no observe before it)
/// through Supervisor + TabRelay + FakeDesktop, asserting exact op sequence, confirmed receipts/verdicts,
/// and decoded PNG AppImage matching the returned imageRef.
#[tokio::test]
async fn golden_single_cell_e2e_open_observe_type_press_wait_screenshot() {
    let relay = relay();
    let sent: Arc<std::sync::Mutex<Vec<(String, String, ScreenTabRequest)>>> = Arc::default();
    let sent_log = sent.clone();
    let weak = Arc::downgrade(&relay);
    let seq_cell = Arc::new(std::sync::OnceLock::<u64>::new());
    let seq_for_sink = seq_cell.clone();
    let sink: crate::screen::relay::RelaySink = Arc::new(move |frame, gate| {
        let (log, weak, seq) = (sent_log.clone(), weak.clone(), seq_for_sink.clone());
        tokio::spawn(async move {
            let mut frame = frame;
            if gate.admit(&mut frame).is_none() {
                return;
            }
            let goat2_contracts::subscribe::HostFrame::ScreenTabRequest {
                id,
                thread_key,
                request,
                ..
            } = frame
            else {
                return;
            };
            log.lock().unwrap().push((
                id.as_str().to_owned(),
                thread_key.as_str().to_owned(),
                request.clone(),
            ));
            let dispatched = Some(ScreenTabReceipt {
                kind: ScreenTabReceiptKind::Dispatched,
                request_id: id.clone(),
            });
            let outcome = match &request {
                ScreenTabRequest::Open { .. } => ScreenTabOutcome::Ok {
                    tab_ref: Some(tab("env:t", "tab-1", 1)),
                    value: None,
                    truncated: false,
                    receipt: dispatched,
                },
                ScreenTabRequest::TypeText { .. } | ScreenTabRequest::PressKey { .. } => {
                    ScreenTabOutcome::Ok {
                        tab_ref: None,
                        value: None,
                        truncated: false,
                        receipt: dispatched,
                    }
                }
                other => desktop(other).unwrap(),
            };
            if let (Some(relay), Some(seq)) = (weak.upgrade(), seq.get()) {
                relay.reply(*seq, &id, outcome);
            }
        });
        true
    });
    let seq = relay.attach(
        goat2_contracts::screen_relay::ScreenRelayEpoch::new(EPOCH).unwrap(),
        sink,
    );
    seq_cell.set(seq).unwrap();

    let s = supervisor(&relay, None);
    let ticket = s.admit("t").unwrap();
    let ticket_images = ticket.images();
    let request = CellRequest {
        brain_deadline: None,
        binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
        upload_roots: &[],
        run_id: "run",
        turn_id: "turn",
        cell_id: "golden",
        code: "const t = await screen.openTab({url:'http://localhost:3000'}); \
                const o = await t.observe(); \
                const typed = await t.type('hello world', o.ref(2)); \
                const pressed = await t.press('Enter'); \
                const waited = await t.waitFor({text: 'Done'}, 2000); \
                const shot = await t.screenshot(); \
                return ({ typedVerdict: typed.verdict, pressedVerdict: pressed.verdict, met: waited.met, imageRef: shot.imageRef, mimeType: shot.mimeType, width: shot.width, height: shot.height })",
        reset: false,
        limits: json!({}),
        wall_ms: 30_000,
        mode: crate::screen::goat_port::CellMode::Screen,
        code_ctx: None,
    };
    let result = s.run(ticket, request).await.unwrap();
    let val = &result.frame["value"];
    // A dispatch receipt never proves observable page change, so input verdicts stay unverifiable.
    assert_eq!(val["typedVerdict"], "unverifiable", "{}", result.frame);
    assert_eq!(val["pressedVerdict"], "unverifiable", "{}", result.frame);
    assert_eq!(val["met"], true, "{}", result.frame);
    assert_eq!(val["mimeType"], "image/png", "{}", result.frame);
    assert_eq!(val["width"], 1280, "{}", result.frame);
    assert_eq!(val["height"], 800, "{}", result.frame);
    let image_ref = val["imageRef"].as_str().expect("imageRef string");
    assert!(image_ref.starts_with("img_"), "{image_ref}");

    let ops: Vec<String> = sent
        .lock()
        .unwrap()
        .iter()
        .map(|(_, key, req)| {
            assert_eq!(key, "env:t");
            serde_json::to_value(req).unwrap()["op"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(
        ops,
        [
            "open",
            "observe",
            "observe", // verify the handle before typing
            "type_text",
            // Typing may have submitted something: the press asks where the tab is first.
            "status",
            "press_key",
            "wait_for",
            "screenshot"
        ]
    );

    let held_images = ticket_images.lock().unwrap();
    assert_eq!(held_images.len(), 1);
    assert_eq!(held_images[0].image_ref, image_ref);
    assert_eq!(held_images[0].mime_type, "image/png");
    assert_eq!(held_images[0].bytes, sample_png_bytes());

    // Effecting calls: open (1), type_text (3), press_key (4); reads (observe 2, wait_for 5, observe+screenshot 6) are not.
    assert_eq!(result.possibly_landed_call_ids, vec![1, 3, 4]);
}

/// Review P1-4 + W2-C (updated by Browser 4.1): `verify({download: true})` is a short download check on the
/// host, while newly wired options (`waitFor({value})`, `click({checked})`,
/// `screen.tab({mentionId})`) forward cleanly to the desktop.
#[tokio::test]
async fn unsupported_prelude_options_are_refused_before_sending() {
    let relay = relay();
    let desktop = FakeDesktop::attach(&relay, desktop);
    let s = supervisor(&relay, None);
    let hints = crate::screen::ScreenBindingHints::from_context_records(&[
        goat2_contracts::ComposerContextRecord::Tab {
            mention_id: "m-1".into(),
            tab_id: "tab-1".into(),
            title: None,
            url: None,
            environment_id: None,
            browser_instance_id: None,
        },
    ]);
    let result = s
        .run(
            s.admit("t").unwrap(),
            CellRequest {
                brain_deadline: None,
                binding_hints: &hints,
                upload_roots: &[],
                run_id: "run",
                turn_id: "turn",
                cell_id: "unsupported-opts",
                code: "const t = await screen.openTab({url:'http://localhost:3000'}); \
                    const out = []; \
                    for (const step of [ \
                        () => t.verify({download: true}), \
                        () => t.waitFor({value: 'abc'}), \
                        () => t.click('#box', {checked: true}), \
                        () => screen.tab({mentionId: 'm-1'}) \
                    ]) { \
                        try { await step(); out.push(['ok', false]); } \
                        catch (e) { out.push([e.code, e.nothingSent]); } \
                    } \
                    return out",
                reset: false,
                limits: json!({}),
                wall_ms: 30_000,
                mode: crate::screen::goat_port::CellMode::Screen,
                code_ctx: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        result.frame["value"],
        json!([["ok", false], ["ok", false], ["ok", false], ["ok", false]]),
        "{}",
        result.frame
    );
    // Open + waitFor({value}) + click({checked}) + select_tab({mentionId}) reached desktop;
    // verify({download: true}) reached the desktop as a zero-timeout wait_for_download. The click first read the
    // tab's status: the desktop's open reply names no URL, so the page under the click was unknown (Part 4-2).
    assert_eq!(desktop.requests().len(), 6);
    assert!(matches!(
        desktop.requests()[1].2,
        ScreenTabRequest::WaitForDownload { .. }
    ));
    assert_eq!(result.possibly_landed_call_ids, vec![1, 4]);
}

/// Exercises all remaining wired tab ops across two cells (staying under the 16-call per-cell cap).
#[tokio::test]
async fn all_remaining_wired_tab_ops_reach_desktop_with_expected_shapes() {
    let relay = relay();
    let desktop = FakeDesktop::attach(&relay, desktop);
    let s = supervisor(&relay, None);

    // Cell 1: listTabs, selectTab, observe, click, rightClick, hover, scroll, setValue, drag, selectText, verifyState
    let r1 = cell(
        &s,
        "turn-all",
        "c1",
        "const listed = await screen.listTabs(); \
            const t = await screen.tab('tab-2'); \
            screen.state.t = t; \
            const o = await t.observe(); \
            await t.click(o.ref(1), {count: 2, modifiers: ['cmd', 'shift']}); \
            await t.click('#btn', {button: 'right'}); \
            await t.hover(o.ref(1)); \
            await t.scroll(o.ref(1), 'down', 3); \
            await t.setValue(o.ref(2), ''); \
            await t.drag(o.ref(1), o.ref(2)); \
            await t.selectText(o.ref(2), 'abc', {occurrence: 0, prefix: 'p', suffix: 's', selection: 'cursor_before'}); \
            const verified = await screen.verify_state({targetRef: t.targetRef, text: 'ok', loadState: 'loaded'}); \
            return ({ listedCount: listed.tabs.length, tabId: t.tabId, verified: verified.status })",
    )
    .await;
    assert_eq!(
        r1.frame["value"],
        json!({"listedCount": 1, "tabId": "tab-2", "verified": "met"}),
        "{}",
        r1.frame
    );

    // Cell 2: claim, keep, reload, status, read, select, evaluate, dialog, upload, direct screenshot
    let upload_dir = tempfile::tempdir().unwrap();
    let upload_file = upload_dir.path().join("demo.txt");
    std::fs::write(&upload_file, "demo upload").unwrap();
    let upload_file_json = serde_json::to_string(upload_file.to_str().unwrap()).unwrap();
    let c2_code = format!(
        "const t = screen.state.t; \
            await t.claim(); \
            await t.keep('deliverable'); \
            await t.reload(); \
            const st = await t.status(); \
            const rd = await t.read({{maxChars: 500}}); \
            await t.select({{selector: '#country', value: 'US'}}); \
            const ev = await t.evaluate('21 * 2'); \
            await t.dialog('accept', 'yes'); \
            await t.upload('#file', [{upload_file_json}]); \
            const directShot = await screen.screenshot({{targetRef: t.targetRef}}); \
            return ({{ title: st.title, body: rd.text, ev, shotMime: directShot.mimeType }})"
    );
    let r2 = cell_with_upload_roots(
        &s,
        "turn-all",
        "c2",
        &c2_code,
        &[upload_dir.path().to_path_buf()],
    )
    .await;
    assert_eq!(
        r2.frame["value"],
        json!({"title": "Home", "body": "Page body text", "ev": 42, "shotMime": "image/png"}),
        "{}",
        r2.frame
    );

    let ops: Vec<String> = desktop
        .requests()
        .into_iter()
        .map(|(_, _, req)| {
            serde_json::to_value(&req).unwrap()["op"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(
        ops,
        [
            "list_tabs",
            "select_tab",
            "observe",
            "observe", // each ref action verifies the observed page
            "click",
            // Part 4-2: after a call that may have moved the page without naming it, the next call that acts on
            // the page reads the tab's status first.
            "status",
            "click",
            "observe",
            "hover",
            "observe",
            "scroll",
            "status",
            "observe",
            "set_value",
            // The field may submit itself, so the next call that acts asks where the tab is.
            "status",
            "observe",
            "drag",
            "observe",
            "select_text",
            "verify_state",
            "claim",
            "keep",
            "reload",
            "status",
            "read_page",
            "select",
            "status",
            "evaluate",
            "status",
            "dialog",
            "status",
            "upload",
            "screenshot",
        ]
    );
}

#[tokio::test]
async fn validation_oversized_image_forged_and_cross_thread_refs_return_nothing_sent() {
    let relay = relay();
    let desktop = FakeDesktop::attach(&relay, |req| match req {
        // Return a tab belonging to a DIFFERENT thread on SelectTab!
        ScreenTabRequest::SelectTab { .. } => Some(ScreenTabOutcome::Ok {
            tab_ref: Some(tab("env:other-thread", "tab-evil", 1)),
            value: None,
            truncated: false,
            receipt: None,
        }),
        other => desktop(other),
    });
    let s = supervisor(&relay, None);

    // 1. Invalid args (empty upload files, bad dialog action, missing select value/label) never reach desktop.
    let r_invalid = cell(
        &s,
        "turn-sec",
        "sec1",
        "const t = await screen.openTab({url:'http://localhost:3000'}); \
            const errs = []; \
            for (const fn of [ \
                () => t.upload('#f', []), \
                () => t.dialog('maybe'), \
                () => t.select({selector: '#s'}), \
                () => screen.click({targetRef: {kind: 'tab', id: 'forged', environmentId: 't', runId: 'run', turnId: 'turn-sec', generation: 1}, selector: '#btn'}), \
                () => screen.tab('tab-evil') \
            ]) { try { await fn() } catch (e) { errs.push([e.code, e.nothingSent]) } } \
            return errs",
    )
    .await;
    assert_eq!(
        r_invalid.frame["value"],
        json!([
            ["invalid_argument", true],
            ["invalid_argument", true],
            ["invalid_argument", true],
            ["stale_reference", true],
            ["invalid_reply", true],
        ]),
        "{}",
        r_invalid.frame
    );
    // Also verify host-side tabs::call directly refuses a forged targetRef without reaching desktop.
    let forged_ref = json!({"kind":"tab","id":"forged","environmentId":"t","runId":"run","turnId":"turn-sec","generation":1});
    let forged_frame = json!({"method":"click","targetRef":forged_ref,"args":[{"targetRef":forged_ref,"selector":"#btn"}]});
    let ctx = super::TabCallCtx {
        binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
        upload_roots: &[],
        thread: "t",
        run_id: "run",
        turn_id: "turn-sec",
        cell_id: "cell-sec",
        call_id: 1,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        return_bytes: 65_536,
        image_bytes: 1_048_576,
        cursor_phases: None,
        secret_requests: None,
        site_notes: None,
        browser_policy: &crate::screen::browser_policy::AllowAllBrowserPolicy,
    };
    let mut b = crate::screen::child::Bindings::default();
    b.turn = "turn-sec".into();
    let bindings = std::sync::Mutex::new(b);
    let images = std::sync::Mutex::new(Vec::new());
    let (body, landed) = super::call(
        Some(relay.as_ref()),
        &ctx,
        super::TabMethod::Click,
        &forged_frame,
        &bindings,
        &images,
    )
    .await;
    assert_eq!(body["error"]["code"], "stale_reference");
    assert_eq!(body["error"]["effectStarted"], false);
    assert!(!landed);
    // Only openTab and select_tab reached desktop; none of the 4 invalid/forged calls did.
    let ops: Vec<String> = desktop
        .requests()
        .into_iter()
        .map(|(_, _, r)| {
            serde_json::to_value(&r).unwrap()["op"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(ops, ["open", "select_tab"]);

    // 2. Oversized image refused with image_too_large and nothingSent: true.
    let r_big = cell_with_limits(
        &s,
        "turn-sec",
        "sec2",
        "const t = await screen.openTab({url:'http://localhost:3000'}); \
            try { await t.screenshot(); return 'ok' } catch (e) { return [e.code, e.nothingSent] }",
        json!({"imageBytes": 10}),
    )
    .await;
    assert_eq!(
        r_big.frame["value"],
        json!(["image_too_large", true]),
        "{}",
        r_big.frame
    );
}

#[tokio::test]
async fn without_an_attached_desktop_tab_calls_say_how_to_attach_and_send_nothing() {
    let relay = relay();
    let s = supervisor(&relay, None);
    let result = cell(&s, "turn", "a", "try { return await screen.openTab({url:'http://localhost:3000'}) } catch (e) { return ({code: e.code, nothingSent: e.nothingSent, nextStep: e.nextStep}) }").await;
    assert_eq!(
        result.frame["value"]["code"], "browser_unavailable",
        "{}",
        result.frame
    );
    assert_eq!(result.frame["value"]["nothingSent"], true);
    assert!(
        result.frame["value"]["nextStep"]
            .as_str()
            .unwrap()
            .contains("GOAT desktop app")
    );
    assert!(result.possibly_landed_call_ids.is_empty());
}

/// A page that did not load leaves no tab and no doubt, so the cell goes on: it can wait for a development server.
#[tokio::test]
async fn an_open_that_did_not_load_is_an_error_the_cell_can_handle() {
    let relay = relay();
    let _desktop = FakeDesktop::attach(&relay, |request| match request {
        ScreenTabRequest::Open { url } if !url.as_str().contains(":3000") => {
            let blocked = url.as_str().contains("blocked");
            Some(ScreenTabOutcome::Unknown {
                reason: serde_json::from_value(json!(if blocked {
                    "navigation_blocked"
                } else {
                    "navigation_failed"
                }))
                .unwrap(),
            })
        }
        other => desktop(other),
    });
    let s = supervisor(&relay, None);
    let result = cell(&s, "turn", "a", "const out = []; \
        for (const url of ['http://localhost:3999', 'http://blocked.example']) { \
          try { await screen.openTab({url}); out.push('opened'); } \
          catch (e) { out.push({code: e.code, message: e.message, nextStep: e.nextStep, effectStarted: e.effectStarted, nothingSent: e.nothingSent}); } } \
        const t = await screen.openTab({url:'http://localhost:3000'}); out.push(t.tabId); return out").await;
    let out = &result.frame["value"];
    for (index, code) in [(0, "navigation_failed"), (1, "navigation_blocked")] {
        let told = &out[index];
        assert_eq!(told["code"], code, "{}", result.frame);
        assert_eq!(told["effectStarted"], true);
        assert_eq!(told["nothingSent"], false);
        let text = told.to_string();
        assert!(text.contains("closed the new tab"), "{text}");
        assert!(
            !text.contains("bserve"),
            "no tab is left to observe: {text}"
        );
    }
    assert!(out[1]["nextStep"].as_str().unwrap().contains("Do not"));
    assert_eq!(out[2], "tab-1", "the cell goes on: {}", result.frame);
}

/// No dialog is open: the browser is there, so nobody has to open the GOAT app.
#[tokio::test]
async fn a_missing_dialog_is_not_a_missing_browser() {
    let relay = relay();
    let _desktop = FakeDesktop::attach(&relay, |request| match request {
        ScreenTabRequest::Dialog { .. } => Some(ScreenTabOutcome::Refused {
            reason: serde_json::from_value(json!("no_open_dialog")).unwrap(),
            receipt: None,
            diagnostic: None,
        }),
        other => desktop(other),
    });
    let s = supervisor(&relay, None);
    let result = cell(&s, "turn", "a", "const t = await screen.openTab({url:'http://localhost:3000'}); \
        try { await t.dialog('accept') } catch (e) { return ({code: e.code, message: e.message, nextStep: e.nextStep, nothingSent: e.nothingSent}) }").await;
    let told = &result.frame["value"];
    assert_eq!(told["code"], "no_open_dialog", "{}", result.frame);
    assert_eq!(told["nothingSent"], true);
    let message = told["message"].as_str().unwrap();
    assert!(
        message.contains("No JavaScript dialog is open"),
        "{message}"
    );
    let step = told["nextStep"].as_str().unwrap();
    // Not every browser accepts an alert by itself, so the step asks what the page shows.
    assert!(step.starts_with("Observe the tab"), "{step}");
    assert!(step.contains("recentAlerts"), "{step}");
    assert!(!step.contains("GOAT desktop app"), "{step}");
    // A browser that is really away keeps its advice.
    assert!(super::refusal_step("unavailable").contains("GOAT desktop app"));
}

/// An unknown answer is possibly landed (never nothingSent) and halts later effecting calls in the
/// same cell (`not_run`, G-06 3-surface interlock), while a desktop refusal is nothingSent with the
/// desktop's reason and does not halt the cell.
#[tokio::test]
async fn unknown_is_possibly_landed_and_only_a_refusal_is_nothing_sent() {
    let relay = relay();
    let _desktop = FakeDesktop::attach(&relay, |request| match request {
        ScreenTabRequest::Navigate { .. } => Some(ScreenTabOutcome::Unknown {
            reason: ScreenTabUnknownReason::LostChannel,
        }),
        ScreenTabRequest::History { .. } => Some(ScreenTabOutcome::Refused {
            reason: goat2_contracts::screen_relay::ScreenTabRefusalReason::UserInControl,
            receipt: None,
            diagnostic: None,
        }),
        other => desktop(other),
    });
    let s = supervisor(&relay, None);
    let result = cell(&s, "turn", "a", "const t = await screen.openTab({url:'http://localhost:3000'}); const out = []; \
            for (const step of [() => t.back(), () => t.goto('http://x.test'), () => t.back()]) { try { await step() } catch (e) { out.push([e.code, e.nothingSent]) } } return out").await;
    assert_eq!(
        result.frame["value"],
        json!([
            ["user_in_control", true],
            ["unknown_outcome", false],
            ["not_run", true]
        ]),
        "{}",
        result.frame
    );
    assert_eq!(result.possibly_landed_call_ids, vec![1, 3]);
}

/// A tab kept in screen.state from an earlier turn is refused by the host before anything
/// is sent (its targetRef names the old turn).
#[tokio::test]
async fn a_tab_from_an_earlier_turn_is_refused_before_sending() {
    let relay = relay();
    let desktop = FakeDesktop::attach(&relay, desktop);
    let s = supervisor(&relay, None);
    cell(
        &s,
        "turn-1",
        "a",
        "screen.state.t = await screen.openTab({url:'http://localhost:3000'}); return 1",
    )
    .await;
    let result = cell(
        &s,
        "turn-2",
        "b",
        "try { return await screen.state.t.observe() } catch (e) { return [e.code, e.nothingSent] }",
    )
    .await;
    assert_eq!(
        result.frame["value"],
        json!(["stale_reference", true]),
        "{}",
        result.frame
    );
    assert_eq!(
        desktop.requests().len(),
        1,
        "only the first turn's open left the host"
    );
}

/// Answers open with a tab and every other request with one fixed outcome.
struct Fixed(ScreenTabOutcome);
#[async_trait::async_trait]
impl TabPort for Fixed {
    fn thread_key(
        &self,
        thread: &goat2_contracts::ThreadId,
    ) -> Option<goat2_contracts::screen_relay::ScreenRelayThreadKey> {
        goat2_contracts::screen_relay::ScreenRelayThreadKey::new(format!("env:{}", thread.as_str()))
    }
    async fn send(
        &self,
        _: &goat2_contracts::ThreadId,
        request: ScreenTabRequest,
        _: tokio::time::Instant,
    ) -> crate::screen::relay::TabSend {
        crate::screen::relay::TabSend::Answered(match request {
            ScreenTabRequest::Open { .. } => desktop(&request).unwrap(),
            _ => self.0.clone(),
        })
    }
}

/// Review P2 (9741043c): a refusal whose receipt says dispatched is not nothing-sent; the
/// effecting call stays possibly landed.
#[tokio::test]
async fn a_refusal_with_a_dispatched_receipt_is_possibly_landed() {
    let receipt = ScreenTabReceipt {
        kind: ScreenTabReceiptKind::Dispatched,
        request_id: ScreenRelayRequestId::new(format!("{}.host0123456789abcdef-1:2", EPOCH))
            .unwrap(),
    };
    let port = Arc::new(Fixed(ScreenTabOutcome::Refused {
        reason: goat2_contracts::screen_relay::ScreenTabRefusalReason::TabClosed,
        receipt: Some(receipt),
        diagnostic: None,
    }));
    let s = Supervisor::with_app_engine(crate::screen::test_support::ensure_helper(), None)
        .with_tab_port(Some(port as Arc<dyn TabPort>))
        .with_browser_policy(Arc::new(
            crate::screen::browser_policy::AllowAllBrowserPolicy,
        ));
    let result = cell(
        &s,
        "turn",
        "a",
        "const t = await screen.openTab({url:'http://localhost:3000'}); \
            try { return await t.back() } catch (e) { return [e.code, e.nothingSent] }",
    )
    .await;
    assert_eq!(
        result.frame["value"],
        json!(["unknown_outcome", false]),
        "{}",
        result.frame
    );
    assert_eq!(result.possibly_landed_call_ids, vec![1, 2]);
}

/// Helper that opens a tab directly through `super::call` and returns `(target_ref, bindings)`.
async fn open_tab_directly(
    relay: &Arc<TabRelay>,
    return_bytes: usize,
) -> (Value, std::sync::Mutex<crate::screen::child::Bindings>) {
    let mut b = crate::screen::child::Bindings::default();
    b.turn = "turn-direct".into();
    let bindings = std::sync::Mutex::new(b);
    let images = std::sync::Mutex::new(Vec::new());
    let ctx = super::TabCallCtx {
        binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
        upload_roots: &[],
        thread: "t",
        run_id: "run",
        turn_id: "turn-direct",
        cell_id: "cell-direct",
        call_id: 1,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        return_bytes,
        image_bytes: 1_048_576,
        cursor_phases: None,
        secret_requests: None,
        site_notes: None,
        browser_policy: &crate::screen::browser_policy::AllowAllBrowserPolicy,
    };
    let open_frame = json!({"method": "open_tab", "args": [{"url": "http://localhost:3000"}]});
    let (opened, _) = super::call(
        Some(relay.as_ref()),
        &ctx,
        super::TabMethod::Open,
        &open_frame,
        &bindings,
        &images,
    )
    .await;
    let target_ref = opened["result"]["v"]["targetRef"].clone();
    assert!(target_ref.is_object(), "open failed: {opened}");
    (target_ref, bindings)
}

fn large_page(elements: Value) -> Value {
    json!({
        "version": 1,
        "ref": {"threadId": "env:t", "tabId": "tab-1", "generation": 1},
        "surfaceGeneration": 2,
        "url": "https://portal.example.test/news/article?id=42",
        "title": "Large Portal Page",
        "frames": [],
        "elements": elements,
        "truncated": false,
        "omitted": {"total": 0, "byReason": {}},
        "limits": {},
        "delivery": {}
    })
}

#[tokio::test]
async fn observe_request_caps_limits_from_return_bytes_and_respects_smaller_caller_limits() {
    let relay = relay();
    let desktop = FakeDesktop::attach(&relay, desktop);
    let s = supervisor(&relay, None);

    // 1. Default 64 KiB cell return limit forwards a safe totalChars cap <= 24_000 and < return_bytes.
    let r_default = cell(
        &s,
        "turn-cap",
        "c1",
        "const t = await screen.openTab({url:'http://localhost:3000'}); \
            await t.observe(); \
            return true",
    )
    .await;
    assert_eq!(r_default.frame["value"], json!(true), "{}", r_default.frame);

    // 2. Lowered returnBytes scales the forwarded totalChars cap down proportionally.
    let r_lower = cell_with_limits(
        &s,
        "turn-cap",
        "c2",
        "const t = await screen.openTab({url:'http://localhost:3000'}); \
            await t.observe(); \
            return true",
        json!({"returnBytes": 12_000}),
    )
    .await;
    assert_eq!(r_lower.frame["value"], json!(true), "{}", r_lower.frame);

    // 3. Direct calls with explicit caller limits: smaller limits are preserved, larger ones clamped.
    let (target_ref, bindings) = open_tab_directly(&relay, 65_536).await;
    let images = std::sync::Mutex::new(Vec::new());
    let ctx = super::TabCallCtx {
        binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
        upload_roots: &[],
        thread: "t",
        run_id: "run",
        turn_id: "turn-direct",
        cell_id: "cell-direct",
        call_id: 1,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        return_bytes: 65_536,
        image_bytes: 1_048_576,
        cursor_phases: None,
        secret_requests: None,
        site_notes: None,
        browser_policy: &crate::screen::browser_policy::AllowAllBrowserPolicy,
    };
    let small_frame = json!({
        "method": "observe",
        "targetRef": target_ref,
        "args": [{"targetRef": target_ref, "limits": {"totalChars": 500, "elements": 12}}]
    });
    let (small_res, _) = super::call(
        Some(relay.as_ref()),
        &ctx,
        super::TabMethod::Observe,
        &small_frame,
        &bindings,
        &images,
    )
    .await;
    assert!(small_res.get("result").is_some(), "{small_res}");

    let huge_frame = json!({
        "method": "observe",
        "targetRef": target_ref,
        "args": [{"targetRef": target_ref, "limits": {"totalChars": 100_000, "elements": 4_096}}]
    });
    let (huge_res, _) = super::call(
        Some(relay.as_ref()),
        &ctx,
        super::TabMethod::Observe,
        &huge_frame,
        &bindings,
        &images,
    )
    .await;
    assert!(huge_res.get("result").is_some(), "{huge_res}");

    let observed_limits: Vec<_> = desktop
        .requests()
        .into_iter()
        .filter_map(|(_, _, req)| match req {
            ScreenTabRequest::Observe { limits, .. } => Some(limits),
            _ => None,
        })
        .collect();
    assert_eq!(observed_limits.len(), 4);

    let default_lim = observed_limits[0]
        .as_ref()
        .expect("default observe must forward limits");
    let default_chars = default_lim
        .total_chars
        .expect("default observe must cap totalChars");
    assert!(
        default_chars > 0 && default_chars <= 24_000 && (default_chars as usize) < 65_536,
        "unexpected default totalChars: {default_chars}"
    );

    let lower_lim = observed_limits[1]
        .as_ref()
        .expect("lowered observe must forward limits");
    let lower_chars = lower_lim
        .total_chars
        .expect("lowered observe must cap totalChars");
    assert!(
        lower_chars > 0 && lower_chars < default_chars && (lower_chars as usize) <= 12_000 / 3,
        "unexpected lowered totalChars: {lower_chars} vs default {default_chars}"
    );

    let small_lim = observed_limits[2]
        .as_ref()
        .expect("smaller caller limits must be forwarded");
    assert_eq!(small_lim.total_chars, Some(500));
    assert_eq!(small_lim.elements, Some(12));

    let huge_lim = observed_limits[3]
        .as_ref()
        .expect("oversized caller limits must be clamped");
    assert_eq!(huge_lim.total_chars, Some(default_chars));
    assert_eq!(huge_lim.elements, default_lim.elements);
}

#[tokio::test]
async fn observe_truncates_giant_ascii_page_to_fit_return_bytes() {
    let relay = relay();
    let giant_chunk =
        "<div>Article \"quoted\" line \\ path\nwith ASCII body text 0123456789</div>".repeat(1_500);
    assert!(giant_chunk.len() > 90_000);
    let page_payload = large_page(json!([
        {"frameId": "f", "backendNodeId": 1, "parentBackendNodeId": null, "role": "heading", "name": "Top Stories"},
        {"frameId": "f", "backendNodeId": 2, "parentBackendNodeId": null, "role": "article", "name": "Main", "text": giant_chunk},
        {"frameId": "f", "backendNodeId": 3, "parentBackendNodeId": null, "role": "button", "name": "Load More"},
    ]));
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Observe { .. } => Some(ok(Some(page_payload.clone()))),
        other => desktop(other),
    });

    let return_bytes = 65_536usize;
    let (target_ref, bindings) = open_tab_directly(&relay, return_bytes).await;
    let images = std::sync::Mutex::new(Vec::new());
    let ctx = super::TabCallCtx {
        binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
        upload_roots: &[],
        thread: "t",
        run_id: "run",
        turn_id: "turn-direct",
        cell_id: "cell-direct",
        call_id: 1,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        return_bytes,
        image_bytes: 1_048_576,
        cursor_phases: None,
        secret_requests: None,
        site_notes: None,
        browser_policy: &crate::screen::browser_policy::AllowAllBrowserPolicy,
    };
    let frame =
        json!({"method": "observe", "targetRef": target_ref, "args": [{"targetRef": target_ref}]});
    let (reply, landed) = super::call(
        Some(relay.as_ref()),
        &ctx,
        super::TabMethod::Observe,
        &frame,
        &bindings,
        &images,
    )
    .await;
    assert!(!landed);
    let v = &reply["result"]["v"];
    assert!(v.is_object(), "expected Ok observe reply, got: {reply}");
    assert_eq!(v["truncated"], json!(true));
    let serialized_len = serde_json::to_vec(v).unwrap().len();
    assert!(
        serialized_len <= return_bytes,
        "serialized len {serialized_len} exceeded {return_bytes}"
    );
    let text = v["indexedText"].as_str().expect("indexedText string");
    assert!(text.starts_with("[1] heading \"Top Stories\""));
    assert!(text.contains("…[truncated]"));
    assert!(v["elements"].as_array().is_some_and(|a| !a.is_empty()));

    // Also verify end-to-end through a real cell invocation.
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-ascii",
        "ascii",
        "const t = await screen.openTab({url:'http://localhost:3000'}); \
            const o = await t.observe(); \
            return ({ truncated: o.truncated, hasPrefix: o.text.startsWith('[1] heading'), len: o.text.length })",
    )
    .await;
    assert_eq!(
        res.frame["value"]["truncated"],
        json!(true),
        "{}",
        res.frame
    );
    assert_eq!(
        res.frame["value"]["hasPrefix"],
        json!(true),
        "{}",
        res.frame
    );
    assert!(res.frame["value"]["len"].as_u64().unwrap() > 1000);
}

#[tokio::test]
async fn observe_truncates_giant_cjk_and_emoji_page_on_utf8_boundaries() {
    let relay = relay();
    let cjk_chunk =
        "안세영 경기 결과 분석 東京ニュース速報 中文门户网站内容 🏸🔥🎉🚀 ".repeat(1_400);
    assert!(cjk_chunk.len() > 100_000);
    let page_payload = large_page(json!([
        {"frameId": "f", "backendNodeId": 1, "parentBackendNodeId": null, "role": "article", "name": "안세영 헤드라인 🏸", "text": cjk_chunk},
    ]));
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Observe { .. } => Some(ok(Some(page_payload.clone()))),
        other => desktop(other),
    });

    // Exercise 64 KiB plus adjacent byte offsets so 3-byte CJK and 4-byte emoji boundaries are all tested.
    for return_bytes in [65_536usize, 4_096, 4_097, 4_098, 4_099] {
        let (target_ref, bindings) = open_tab_directly(&relay, return_bytes).await;
        let images = std::sync::Mutex::new(Vec::new());
        let ctx = super::TabCallCtx {
            binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
            upload_roots: &[],
            thread: "t",
            run_id: "run",
            turn_id: "turn-direct",
            cell_id: "cell-direct",
            call_id: 1,
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
            return_bytes,
            image_bytes: 1_048_576,
            cursor_phases: None,
            secret_requests: None,
            site_notes: None,
            browser_policy: &crate::screen::browser_policy::AllowAllBrowserPolicy,
        };
        let frame = json!({"method": "observe", "targetRef": target_ref, "args": [{"targetRef": target_ref}]});
        let (reply, landed) = super::call(
            Some(relay.as_ref()),
            &ctx,
            super::TabMethod::Observe,
            &frame,
            &bindings,
            &images,
        )
        .await;
        assert!(!landed);
        let v = &reply["result"]["v"];
        assert!(
            v.is_object(),
            "expected Ok observe reply for return_bytes={return_bytes}, got: {reply}"
        );
        assert_eq!(v["truncated"], json!(true));
        let serialized = serde_json::to_vec(v).unwrap();
        assert!(
            serialized.len() <= return_bytes,
            "serialized len {} exceeded {} for CJK/emoji page",
            serialized.len(),
            return_bytes
        );
        let text = v["indexedText"].as_str().expect("valid UTF-8 indexedText");
        assert!(text.contains("안세영"));
        assert!(text.contains("東京ニュース速報"));
        assert!(text.contains("中文门户网站内容"));
        assert!(text.contains("🏸🔥🎉🚀"));
        assert!(text.ends_with("…[truncated]"));
        assert!(serde_json::to_vec(&reply["result"]).unwrap().len() <= return_bytes);
    }

    // End-to-end cell execution through Supervisor confirms screen-cell accepts the truncated CJK reply.
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-cjk",
        "cjk",
        "const t = await screen.openTab({url:'http://localhost:3000'}); \
            const o = await t.observe(); \
            return ({ truncated: o.truncated, hasHangul: o.text.includes('안세영'), hasEmoji: o.text.includes('🏸🔥🎉🚀') })",
    )
    .await;
    assert_eq!(
        res.frame["value"],
        json!({"truncated": true, "hasHangul": true, "hasEmoji": true}),
        "{}",
        res.frame
    );
}

#[tokio::test]
async fn observe_truncates_large_elements_array_to_fit_return_bytes() {
    let relay = relay();
    let elements: Vec<Value> = (1..=1_200)
        .map(|i| {
            json!({
                "frameId": "frame-main",
                "backendNodeId": i,
                "parentBackendNodeId": null,
                "role": "link",
                "name": format!("Item {i}"),
                "text": format!("Short {i}"),
            })
        })
        .collect();
    let page_payload = large_page(Value::Array(elements));
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Observe { .. } => Some(ok(Some(page_payload.clone()))),
        other => desktop(other),
    });

    let return_bytes = 65_536usize;
    let (target_ref, bindings) = open_tab_directly(&relay, return_bytes).await;
    let images = std::sync::Mutex::new(Vec::new());
    let ctx = super::TabCallCtx {
        binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
        upload_roots: &[],
        thread: "t",
        run_id: "run",
        turn_id: "turn-direct",
        cell_id: "cell-direct",
        call_id: 1,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        return_bytes,
        image_bytes: 1_048_576,
        cursor_phases: None,
        secret_requests: None,
        site_notes: None,
        browser_policy: &crate::screen::browser_policy::AllowAllBrowserPolicy,
    };
    let frame =
        json!({"method": "observe", "targetRef": target_ref, "args": [{"targetRef": target_ref}]});
    let (reply, landed) = super::call(
        Some(relay.as_ref()),
        &ctx,
        super::TabMethod::Observe,
        &frame,
        &bindings,
        &images,
    )
    .await;
    assert!(!landed);
    let v = &reply["result"]["v"];
    assert!(v.is_object(), "expected Ok observe reply, got: {reply}");
    assert_eq!(v["truncated"], json!(true));
    let serialized_len = serde_json::to_vec(v).unwrap().len();
    assert!(
        serialized_len <= return_bytes,
        "serialized len {serialized_len} exceeded {return_bytes}"
    );
    let kept = v["elements"].as_array().expect("elements array");
    assert!(
        !kept.is_empty() && kept.len() < 1_200,
        "expected trimmed elements, got {}",
        kept.len()
    );
    // The first and the last rows, in order, without a stretch in the middle.
    let numbers: Vec<u64> = kept.iter().filter_map(|e| e["index"].as_u64()).collect();
    assert_eq!(numbers.len(), kept.len());
    assert!(numbers.is_sorted_by(|a, b| a < b));
    assert_eq!((numbers[0], numbers[numbers.len() - 1]), (1, 1_200));
    let jumps = numbers.windows(2).filter(|w| w[1] != w[0] + 1).count();
    assert_eq!(jumps, 1);
    let text = v["indexedText"].as_str().expect("indexedText string");
    assert!(text.contains("[1] link \"Item 1\""));
    assert!(text.contains("[1200] link"));
    assert!(!text.contains("[600] link"));
    assert!(serde_json::to_vec(&reply["result"]).unwrap().len() <= return_bytes);

    // End-to-end cell execution confirms kept elements resolve via o.ref(1) and trimmed ones do not.
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-elems",
        "elems",
        "const t = await screen.openTab({url:'http://localhost:3000'}); \
            const o = await t.observe(); \
            const first = o.ref(1); \
            let missingCode = null; \
            try { o.ref(600); } catch (e) { missingCode = e.code; } \
            return ({ truncated: o.truncated, hasFirst: Boolean(first), missingCode })",
    )
    .await;
    assert_eq!(
        res.frame["value"],
        json!({"truncated": true, "hasFirst": true, "missingCode": "stale_reference"}),
        "{}",
        res.frame
    );
}

#[tokio::test]
async fn non_observe_methods_and_tiny_observe_envelope_still_refuse_with_reply_too_large() {
    let relay = relay();
    let oversized_text = "x".repeat(80_000);
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Evaluate { .. } => Some(ok(Some(json!({"result": oversized_text})))),
        other => desktop(other),
    });

    // 1. Non-observe method (evaluate) still refuses with reply_too_large when over return_bytes.
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-too-large",
        "eval-over",
        "const t = await screen.openTab({url:'http://localhost:3000'}); \
            try { await t.evaluate('1'); return ['ok', false] } catch (e) { return [e.code, e.nothingSent] }",
    )
    .await;
    assert_eq!(
        res.frame["value"],
        json!(["reply_too_large", false]),
        "{}",
        res.frame
    );

    // 2. Observe still refuses with reply_too_large if return_bytes cannot fit even the minimal envelope.
    let (target_ref, bindings) = open_tab_directly(&relay, 65_536).await;
    let images = std::sync::Mutex::new(Vec::new());
    let tiny_ctx = super::TabCallCtx {
        binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
        upload_roots: &[],
        thread: "t",
        run_id: "run",
        turn_id: "turn-direct",
        cell_id: "cell-direct",
        call_id: 1,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        return_bytes: 64,
        image_bytes: 1_048_576,
        cursor_phases: None,
        secret_requests: None,
        site_notes: None,
        browser_policy: &crate::screen::browser_policy::AllowAllBrowserPolicy,
    };
    let frame =
        json!({"method": "observe", "targetRef": target_ref, "args": [{"targetRef": target_ref}]});
    let (reply, landed) = super::call(
        Some(relay.as_ref()),
        &tiny_ctx,
        super::TabMethod::Observe,
        &frame,
        &bindings,
        &images,
    )
    .await;
    assert!(!landed);
    assert_eq!(reply["error"]["code"], json!("reply_too_large"), "{reply}");
    assert_eq!(reply["error"]["effectStarted"], json!(false));
}

#[test]
fn json_str_bytes_matches_serde_json_for_escapes_control_chars_cjk_and_emoji() {
    let mut all_controls = String::new();
    for b in 0u8..0x20 {
        all_controls.push(char::from(b));
    }
    let samples = [
        "",
        "plain ascii",
        "\"quoted\" \\ backslash / slash",
        all_controls.as_str(),
        "안세영 🏸🔥🎉🚀 東京 中文 \u{2028}\u{2029}",
        "mixed\n\"line\"\\tab\t\x00안😀",
    ];
    for sample in samples {
        assert_eq!(
            super::json_str_bytes(sample),
            serde_json::to_vec(sample).unwrap().len(),
            "mismatch for {sample:?}"
        );
    }
    // Exhaustively verify truncation across every byte budget for CJK + emoji + escapes.
    let tricky = "안\"세\\영\n🏸🔥\x01東京";
    for budget in 2..=super::json_str_bytes(tricky) + 4 {
        if let Some(cut) =
            super::truncate_str_to_json_bytes(tricky, budget, super::OBSERVATION_TRUNCATION_MARKER)
        {
            let encoded = serde_json::to_vec(&cut).unwrap();
            assert!(
                encoded.len() <= budget,
                "budget={budget}, encoded={} for {cut:?}",
                encoded.len()
            );
        }
    }
}

#[tokio::test]
async fn observe_with_screenshot_on_giant_page_keeps_image_and_fits_return_bytes() {
    let relay = relay();
    let huge_cjk = "안세영 경기 분석 🏸 ".repeat(5_000);
    let page_payload = large_page(json!([
        {"frameId": "f", "backendNodeId": 1, "parentBackendNodeId": null, "role": "article", "name": "News", "text": huge_cjk},
    ]));
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Observe { .. } => Some(ok(Some(page_payload.clone()))),
        other => desktop(other),
    });

    let return_bytes = 65_536usize;
    let (target_ref, bindings) = open_tab_directly(&relay, return_bytes).await;
    let images = std::sync::Mutex::new(Vec::new());
    let ctx = super::TabCallCtx {
        binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
        upload_roots: &[],
        thread: "t",
        run_id: "run",
        turn_id: "turn-direct",
        cell_id: "cell-direct",
        call_id: 1,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        return_bytes,
        image_bytes: 1_048_576,
        cursor_phases: None,
        secret_requests: None,
        site_notes: None,
        browser_policy: &crate::screen::browser_policy::AllowAllBrowserPolicy,
    };
    let frame = json!({
        "method": "observe",
        "targetRef": target_ref,
        "args": [{"targetRef": target_ref, "screenshot": true}]
    });
    let (reply, landed) = super::call(
        Some(relay.as_ref()),
        &ctx,
        super::TabMethod::Observe,
        &frame,
        &bindings,
        &images,
    )
    .await;
    assert!(!landed);
    let v = &reply["result"]["v"];
    assert!(v.is_object(), "{reply}");
    assert_eq!(v["truncated"], json!(true));
    assert_eq!(v["image"]["mimeType"], json!("image/png"));
    assert!(serde_json::to_vec(v).unwrap().len() <= return_bytes);
}

#[tokio::test]
async fn read_page_on_giant_cjk_page_truncates_utf8_safely_within_return_bytes() {
    let relay = relay();
    let seen_max_chars = std::sync::Arc::new(std::sync::Mutex::new(None::<Option<u32>>));
    let seen_clone = seen_max_chars.clone();
    // ~24,000 3-byte Hangul chars = ~72 KiB UTF-8, exceeding the 64 KiB cell return limit.
    let huge_cjk = "안세영배드민턴".repeat(3_500);
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::ReadPage { max_chars, .. } => {
            *seen_clone.lock().unwrap() = Some(*max_chars);
            Some(ok(Some(
                json!({"text": huge_cjk, "title": "네이버 스포츠"}),
            )))
        }
        other => desktop(other),
    });

    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-read-cjk",
        "read-cjk",
        "const t = await screen.openTab({url:'https://sports.naver.com'}); \
            const r = await t.read(); \
            return { truncated: r.truncated, len: r.text.length, startsWith: r.text.startsWith('안세영'), gap: r.text.includes('left out ...]') }",
    )
    .await;
    assert_eq!(res.frame["status"], json!("completed"), "{}", res.frame);
    assert_eq!(
        res.frame["value"]["truncated"],
        json!(true),
        "{}",
        res.frame
    );
    assert_eq!(
        res.frame["value"]["startsWith"],
        json!(true),
        "{}",
        res.frame
    );
    // The middle is what goes: both ends of the page are there.
    assert_eq!(res.frame["value"]["gap"], json!(true), "{}", res.frame);
    assert!(res.frame["value"]["len"].as_u64().unwrap_or(0) > 1_000);
    let forwarded = seen_max_chars
        .lock()
        .unwrap()
        .flatten()
        .expect("forwarded max_chars");
    assert!(forwarded <= (65_536 - 512) / 4, "forwarded={forwarded}");
}

#[tokio::test]
async fn browser_actions_emit_cursor_phases_points_and_hide_on_close() {
    use crate::cursor::{CursorPhaseEvent, ScreenCursorPhases};
    use goat2_contracts::AgentCursorPhase;

    let relay = relay();
    let _desktop = FakeDesktop::attach(&relay, |req| match req {
        ScreenTabRequest::Observe { .. } => Some(ok(Some(json!({
            "url": "http://localhost:3000",
            "title": "Demo",
            "viewport": {"width": 1000, "height": 500},
            "surfaceGeneration": 1,
            "truncated": false,
            "omitted": {"byReason": {}},
            "elements": [{
                "frameId": "main",
                "backendNodeId": 10,
                "role": "button",
                "name": "Submit",
                "bounds": {"x": 200, "y": 100, "width": 100, "height": 50}
            }, {
                "frameId": "main",
                "backendNodeId": 11,
                "role": "region",
                "name": "Feed",
                "bounds": {"x": 450, "y": 225, "width": 100, "height": 50}
            }]
        })))),
        other => desktop(other),
    });

    let events: Arc<std::sync::Mutex<Vec<CursorPhaseEvent>>> = Arc::default();
    let sink = events.clone();
    let phases = ScreenCursorPhases::new(move |e| sink.lock().unwrap().push(e));
    let s = supervisor(&relay, None).with_cursor_phases(Some(phases));

    let res = cell(
        &s,
        "turn-cursor",
        "cell-cursor",
        "const t = await screen.openTab({url:'http://localhost:3000'}); \
             const obs = await t.observe(); \
             await t.hover(obs.ref(1)); \
             await t.click(obs.ref(1)); \
             await t.type('hello'); \
             await t.scroll(obs.ref(2), 'down', 3); \
             await t.close(); \
             return true;",
    )
    .await;
    assert_eq!(res.frame["status"], json!("completed"), "{}", res.frame);

    let recorded = events.lock().unwrap().clone();
    assert!(
        recorded
            .iter()
            .all(|e| e.snapshot.identity.target_id == "tab-1"),
        "all events must target the runtime tab id: {recorded:?}"
    );
    let phases_seen: Vec<_> = recorded.iter().map(|e| e.snapshot.phase.clone()).collect();
    assert!(phases_seen.contains(&AgentCursorPhase::Thinking));
    assert!(phases_seen.contains(&AgentCursorPhase::Moving));
    assert!(phases_seen.contains(&AgentCursorPhase::Acting));
    assert!(phases_seen.contains(&AgentCursorPhase::Resting));
    assert_eq!(
        recorded.last().map(|e| &e.snapshot.phase),
        Some(&AgentCursorPhase::Hidden),
        "closing the tab must hide the cursor"
    );
    // Element bounds (200..300, 100..150) on 1000x500 viewport -> center (250, 125) -> (0.25, 0.25).
    let moved = recorded
        .iter()
        .find(|e| e.snapshot.phase == AgentCursorPhase::Moving)
        .and_then(|e| e.snapshot.point)
        .expect("hover emits moving point");
    assert!(
        (moved.fx - 0.25).abs() < 1e-6 && (moved.fy - 0.25).abs() < 1e-6,
        "{moved:?}"
    );
    // Scroll at (500, 250) on 1000x500 viewport -> (0.5, 0.5).
    assert!(
        recorded.iter().any(|e| {
            e.snapshot.phase == AgentCursorPhase::Acting
                && e.snapshot
                    .point
                    .is_some_and(|p| (p.fx - 0.5).abs() < 1e-6 && (p.fy - 0.5).abs() < 1e-6)
        }),
        "scroll should emit acting cursor at normalized point"
    );
}

#[tokio::test]
async fn browser_cursor_yields_on_takeover_settles_on_error_and_hides_on_cancel() {
    use crate::cursor::{CursorPhaseEvent, ScreenCursorPhases};
    use goat2_contracts::AgentCursorPhase;
    use goat2_contracts::screen_relay::ScreenTabRefusalReason;

    let relay = relay();
    let mode = Arc::new(std::sync::Mutex::new("ok"));
    let mode_ref = mode.clone();
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Click { .. } => {
            let current = *mode_ref.lock().unwrap();
            match current {
                "takeover" => Some(ScreenTabOutcome::Refused {
                    reason: ScreenTabRefusalReason::UserInControl,
                    receipt: None,
                    diagnostic: None,
                }),
                "error" => Some(ScreenTabOutcome::Refused {
                    reason: ScreenTabRefusalReason::Unavailable,
                    receipt: None,
                    diagnostic: None,
                }),
                _ => Some(ok(Some(json!({"sent": true})))),
            }
        }
        other => desktop(other),
    });

    let events: Arc<std::sync::Mutex<Vec<CursorPhaseEvent>>> = Arc::default();
    let sink = events.clone();
    let phases = ScreenCursorPhases::new(move |e| sink.lock().unwrap().push(e));
    let s = supervisor(&relay, None).with_cursor_phases(Some(phases));

    // 1. Open and trigger a transient refusal -> cursor settles back to Resting (never stuck in Thinking/Acting).
    *mode.lock().unwrap() = "error";
    let res = cell(
        &s,
        "turn-err",
        "cell-err",
        "const t = await screen.openTab({url:'http://localhost:3000'}); \
             try { await t.click('#btn'); } catch (_) {} \
             return true;",
    )
    .await;
    assert_eq!(res.frame["status"], json!("completed"), "{}", res.frame);
    assert_eq!(
        events.lock().unwrap().last().map(|e| &e.snapshot.phase),
        Some(&AgentCursorPhase::Resting)
    );

    // 2. Cancelling the thread hides its active cursor.
    s.cancel("t");
    assert_eq!(
        events.lock().unwrap().last().map(|e| &e.snapshot.phase),
        Some(&AgentCursorPhase::Hidden)
    );

    // 3. Human takeover emits Yielded on a new turn.
    *mode.lock().unwrap() = "takeover";
    let res = cell(
        &s,
        "turn-takeover",
        "cell-takeover",
        "const t = await screen.openTab({url:'http://localhost:3000'}); \
             try { await t.click('#btn'); } catch (_) {} \
             return true;",
    )
    .await;
    assert_eq!(res.frame["status"], json!("completed"), "{}", res.frame);
    assert_eq!(
        events.lock().unwrap().last().map(|e| &e.snapshot.phase),
        Some(&AgentCursorPhase::Yielded)
    );
}

#[tokio::test]
async fn browser_cursor_high_dpi_normalizes_point_by_screenshot_and_ref_by_css_and_ignores_region_crops()
 {
    use crate::cursor::{CursorPhaseEvent, ScreenCursorPhases};
    use goat2_contracts::AgentCursorPhase;

    let relay = relay();
    let _desktop = FakeDesktop::attach(&relay, |req| match req {
        ScreenTabRequest::Observe { .. } => Some(ok(Some(json!({
            "url": "http://localhost:3000",
            "title": "Retina Demo",
            "surfaceGeneration": 1,
            "truncated": false,
            "omitted": {"byReason": {}},
            "elements": [{
                "frameId": "main",
                "backendNodeId": 10,
                "role": "button",
                "name": "Quarter",
                "bounds": {"x": 270, "y": 175, "width": 100, "height": 50}
            }]
        })))),
        ScreenTabRequest::Screenshot { region, .. } => {
            if region.is_some() {
                // Region crop carries cropped dimensions and must NOT clobber full-tab geometry.
                Some(ok(Some(json!({
                    "base64": sample_png_base64(),
                    "width": 400,
                    "height": 200,
                    "pixelWidth": 400,
                    "pixelHeight": 200,
                    "cssWidth": 200,
                    "cssHeight": 100,
                    "scale": 2
                }))))
            } else {
                // Full-tab 2x Retina screenshot: encoded image 2560x1600, CSS viewport 1280x800.
                Some(ok(Some(json!({
                    "base64": sample_png_base64(),
                    "width": 2560,
                    "height": 1600,
                    "pixelWidth": 2560,
                    "pixelHeight": 1600,
                    "cssWidth": 1280,
                    "cssHeight": 800,
                    "scale": 2
                }))))
            }
        }
        other => desktop(other),
    });

    let events: Arc<std::sync::Mutex<Vec<CursorPhaseEvent>>> = Arc::default();
    let sink = events.clone();
    let phases = ScreenCursorPhases::new(move |e| sink.lock().unwrap().push(e));
    let s = supervisor(&relay, None).with_cursor_phases(Some(phases));

    let res = cell(
        &s,
        "turn-dpi",
        "cell-dpi",
        "const t = await screen.openTab({url:'http://localhost:3000'}); \
             const obs = await t.observe({ screenshot: true }); \
             await t.click({ x: 1280, y: 800, coordinateSpace: 'screenshot' }); \
             await t.screenshot({ region: { x: 100, y: 100, width: 200, height: 100 } }); \
             const whole = { observationId: obs.image.observationId, regionId: obs.image.regionId }; \
             await t.click({ x: 1280, y: 800, coordinateSpace: 'screenshot', ...whole }); \
             await t.click({ x: 200, y: 100, coordinateSpace: 'screenshot' }); \
             const obs2 = await t.observe({ diff: false }); \
             await t.hover(obs2.ref(1)); \
             const obs3 = await t.observe({ diff: false }); \
             await t.hover(obs3.ref(1)); \
             await t.screenshot(); \
             await t.navigate('http://localhost:3000/next'); \
             try { await t.click({ x: 640, y: 400, coordinateSpace: 'screenshot' }); return 'clicked'; } \
             catch (e) { return [e.code, e.nothingSent]; }",
    )
    .await;
    assert_eq!(res.frame["status"], json!("completed"), "{}", res.frame);
    // Pixels of the page before the navigation name nothing on the new one.
    assert_eq!(res.frame["value"], json!(["stale_reference", true]));

    let recorded = events.lock().unwrap().clone();
    let acting_points: Vec<_> = recorded
        .iter()
        .filter(|e| e.snapshot.phase == AgentCursorPhase::Acting)
        .filter_map(|e| e.snapshot.point)
        .collect();
    assert_eq!(
        acting_points.len(),
        3,
        "expected three click acting points: {acting_points:?}"
    );
    // Click 1: (1280, 800) in 2560x1600 Retina image -> (0.5, 0.5), NOT clamped (1.0, 1.0).
    assert!(
        (acting_points[0].fx - 0.5).abs() < 1e-6 && (acting_points[0].fy - 0.5).abs() < 1e-6,
        "full-tab Retina point click must divide by encoded screenshot pixels: {:?}",
        acting_points[0]
    );
    // Click 2 (after region crop): region crop did NOT overwrite full-tab screenshot box -> still (0.5, 0.5).
    assert!(
        (acting_points[1].fx - 0.5).abs() < 1e-6 && (acting_points[1].fy - 0.5).abs() < 1e-6,
        "region crop must not clobber full-tab screenshot viewport: {:?}",
        acting_points[1]
    );
    // Click 3: the middle of the crop (CSS 100..300 by 100..200) -> (200/1280, 150/800).
    assert!(
        (acting_points[2].fx - 0.15625).abs() < 1e-6 && (acting_points[2].fy - 0.1875).abs() < 1e-6,
        "a pixel of the crop must count from the crop's place on the page: {:?}",
        acting_points[2]
    );

    let moving_points: Vec<_> = recorded
        .iter()
        .filter(|e| e.snapshot.phase == AgentCursorPhase::Moving)
        .filter_map(|e| e.snapshot.point)
        .collect();
    assert_eq!(
        moving_points.len(),
        2,
        "expected two ref hover moving points: {moving_points:?}"
    );
    // Both Ref hovers: CSS center (320, 200) on 1280x800 CSS viewport -> (0.25, 0.25).
    for pt in &moving_points {
        assert!(
            (pt.fx - 0.25).abs() < 1e-6 && (pt.fy - 0.25).abs() < 1e-6,
            "ref hover must normalize against CSS viewport even after Retina & region shots: {pt:?}"
        );
    }

    // Generation bump must invalidate old screenshot_viewport so Point falls back to CSS viewport.
    let stale_tab = super::StoredTab {
        minted: json!({}),
        tab: goat2_contracts::screen_relay::ScreenTabRef {
            thread_id: goat2_contracts::ThreadId::new("env:t"),
            tab_id: goat2_contracts::screen_relay::ScreenRelayTabId::new("tab-gen").unwrap(),
            generation: 2,
        },
        last_url: None,
        url_stale: false,
        viewport: Some((1280.0, 800.0)),
        screenshot_viewport: Some((1, 2560.0, 1600.0)),
        shots: std::collections::VecDeque::new(),
        element_centers: std::collections::HashMap::new(),
        element_bounds: std::collections::HashMap::new(),
        last_point: None,
        last_observation: None,
        staged_uploads: Vec::new(),
    };
    let pt = super::resolve_target_cursor_point(
        Some(&goat2_contracts::screen_relay::ScreenTabTarget::Point {
            point: goat2_contracts::screen_relay::ScreenTabPoint {
                x: 640,
                y: 400,
                coordinate_space: None,
            },
        }),
        Some(&stale_tab),
        true,
    )
    .expect("point resolves");
    assert!(
        (pt.fx - 0.5).abs() < 1e-6 && (pt.fy - 0.5).abs() < 1e-6,
        "stale generation screenshot_viewport must fall back to CSS viewport: {pt:?}"
    );
}

#[tokio::test]
async fn screen_binding_select_tab_by_mention_id_resolves_authoritative_tab_id_and_ignores_url() {
    let relay = relay();
    type SeenSelect = (Option<String>, Option<String>);
    let seen: Arc<std::sync::Mutex<Vec<SeenSelect>>> = Arc::default();
    let seen_ref = seen.clone();
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::SelectTab { tab_id, url, .. } => {
            seen_ref.lock().unwrap().push((
                tab_id.as_ref().map(|t| t.as_str().to_owned()),
                url.as_ref().map(|u| u.as_str().to_owned()),
            ));
            Some(ScreenTabOutcome::Ok {
                tab_ref: Some(goat2_contracts::screen_relay::ScreenTabRef {
                    thread_id: goat2_contracts::ThreadId::new("env:t"),
                    tab_id: tab_id.clone().unwrap_or_else(|| {
                        goat2_contracts::screen_relay::ScreenRelayTabId::new("tab-auth-42").unwrap()
                    }),
                    generation: 1,
                }),
                value: Some(
                    ScreenRelayValue::new(json!({"url": "https://navigated.example.com/new"}))
                        .unwrap(),
                ),
                truncated: false,
                receipt: None,
            })
        }
        other => desktop(other),
    });

    let hints = crate::screen::ScreenBindingHints::from_context_records(&[
        goat2_contracts::ComposerContextRecord::Tab {
            mention_id: "tab_ctx_1".into(),
            tab_id: "tab-auth-42".into(),
            title: Some("Old Title".into()),
            url: Some("https://old.example.com".into()),
            environment_id: None,
            browser_instance_id: None,
        },
    ]);
    let mut b = crate::screen::child::Bindings::default();
    b.turn = "turn-mention".into();
    let bindings = std::sync::Mutex::new(b);
    let images = std::sync::Mutex::new(Vec::new());
    let ctx = super::TabCallCtx {
        thread: "t",
        run_id: "run",
        turn_id: "turn-mention",
        cell_id: "cell-mention",
        call_id: 1,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        return_bytes: 65_536,
        image_bytes: 1_048_576,
        cursor_phases: None,
        secret_requests: None,
        binding_hints: &hints,
        upload_roots: &[],
        site_notes: None,
        browser_policy: &crate::screen::browser_policy::AllowAllBrowserPolicy,
    };

    // Selecting by mentionId (even if caller also passed a url) resolves strictly by
    // authoritative tabId with url: None.
    let frame = json!({
        "method": "select_tab",
        "args": [{"mentionId": "tab_ctx_1", "url": "https://spoofed.example.com"}]
    });
    let (reply, may_have_landed) = super::call(
        Some(relay.as_ref()),
        &ctx,
        super::TabMethod::SelectTab,
        &frame,
        &bindings,
        &images,
    )
    .await;
    assert!(!may_have_landed);
    assert!(reply["result"]["v"]["targetRef"].is_object(), "{reply}");
    assert_eq!(
        seen.lock().unwrap().as_slice(),
        &[(Some("tab-auth-42".to_owned()), None)]
    );

    // Matching mentionId + tabId also succeeds.
    let frame_match = json!({
        "method": "select_tab",
        "args": [{"mentionId": "tab_ctx_1", "tabId": "tab-auth-42"}]
    });
    let (reply_match, _) = super::call(
        Some(relay.as_ref()),
        &ctx,
        super::TabMethod::SelectTab,
        &frame_match,
        &bindings,
        &images,
    )
    .await;
    assert!(
        reply_match["result"]["v"]["targetRef"].is_object(),
        "{reply_match}"
    );
}

#[tokio::test]
async fn screen_binding_select_tab_by_mention_id_refuses_unknown_and_mismatched_tab_id() {
    let relay = relay();
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let calls_ref = calls.clone();
    let _desktop = FakeDesktop::attach(&relay, move |req| {
        calls_ref.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        desktop(req)
    });

    let hints = crate::screen::ScreenBindingHints::from_context_records(&[
        goat2_contracts::ComposerContextRecord::Tab {
            mention_id: "tab_ctx_1".into(),
            tab_id: "tab-auth-42".into(),
            title: None,
            url: None,
            environment_id: None,
            browser_instance_id: None,
        },
    ]);
    let mut b = crate::screen::child::Bindings::default();
    b.turn = "turn-mention".into();
    let bindings = std::sync::Mutex::new(b);
    let images = std::sync::Mutex::new(Vec::new());
    let ctx = super::TabCallCtx {
        thread: "t",
        run_id: "run",
        turn_id: "turn-mention",
        cell_id: "cell-mention",
        call_id: 1,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        return_bytes: 65_536,
        image_bytes: 1_048_576,
        cursor_phases: None,
        secret_requests: None,
        binding_hints: &hints,
        upload_roots: &[],
        site_notes: None,
        browser_policy: &crate::screen::browser_policy::AllowAllBrowserPolicy,
    };

    // 1. Unknown mentionId is refused with unsupported.
    let (unknown_reply, landed) = super::call(
        Some(relay.as_ref()),
        &ctx,
        super::TabMethod::SelectTab,
        &json!({"method": "select_tab", "args": [{"mentionId": "tab_unknown"}]}),
        &bindings,
        &images,
    )
    .await;
    assert!(!landed);
    assert_eq!(unknown_reply["error"]["code"], json!("unsupported"));
    assert_eq!(unknown_reply["error"]["effectStarted"], json!(false));

    // 2. Mismatched mentionId + tabId fails closed with invalid_argument.
    let (mismatch_reply, landed) = super::call(
        Some(relay.as_ref()),
        &ctx,
        super::TabMethod::SelectTab,
        &json!({"method": "select_tab", "args": [{"mentionId": "tab_ctx_1", "tabId": "tab-other"}]}),
        &bindings,
        &images,
    )
    .await;
    assert!(!landed);
    assert_eq!(mismatch_reply["error"]["code"], json!("invalid_argument"));
    assert_eq!(mismatch_reply["error"]["effectStarted"], json!(false));

    // 3. Invalid mentionId (control character) fails closed with invalid_argument.
    let (bad_id_reply, _) = super::call(
        Some(relay.as_ref()),
        &ctx,
        super::TabMethod::SelectTab,
        &json!({"method": "select_tab", "args": [{"mentionId": "bad\nid"}]}),
        &bindings,
        &images,
    )
    .await;
    assert_eq!(bad_id_reply["error"]["code"], json!("invalid_argument"));

    // Zero calls ever reached the browser relay.
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 0);
}

#[tokio::test]
async fn tab_screenshot_preserves_diagnostic_refusal_reasons_with_actionable_next_steps() {
    use goat2_contracts::screen_relay::ScreenTabRefusalReason;

    for (reason, expected_code, expected_hint) in [
        (
            ScreenTabRefusalReason::CaptureTimeout,
            "capture_timeout",
            "painted frame",
        ),
        (
            ScreenTabRefusalReason::CaptureSurfaceUnavailable,
            "capture_surface_unavailable",
            "display surface",
        ),
        (
            ScreenTabRefusalReason::ImageTooLarge,
            "image_too_large",
            "image transfer limit",
        ),
    ] {
        let reason_clone = reason.clone();
        let relay = relay();
        let _desk = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::Screenshot { .. } => Some(ScreenTabOutcome::Refused {
                reason: reason_clone.clone(),
                receipt: None,
                diagnostic: None,
            }),
            other => desktop(other),
        });
        let s = supervisor(&relay, None);
        let res = cell(
            &s,
            "turn-diag",
            &format!("cell-{expected_code}"),
            "const t = await screen.openTab({url:'http://localhost:3000'}); \
                 try { await t.screenshot(); return { ok: true }; } \
                 catch (e) { return { code: e.code, nothingSent: e.nothingSent, nextStep: e.nextStep }; }",
        )
        .await;
        assert_eq!(res.frame["status"], json!("completed"), "{}", res.frame);
        assert_eq!(
            res.frame["value"]["code"],
            json!(expected_code),
            "{}",
            res.frame
        );
        assert_eq!(
            res.frame["value"]["nothingSent"],
            json!(true),
            "{}",
            res.frame
        );
        let next_step = res.frame["value"]["nextStep"].as_str().unwrap_or("");
        assert!(
            next_step.contains(expected_hint),
            "expected nextStep for {expected_code} to contain {expected_hint:?}, got {next_step:?}"
        );
    }
}

fn sample_jpeg_bytes() -> Vec<u8> {
    // Minimal JPEG header with SOF0 declaring width=32 (0x0020), height=16 (0x0010).
    vec![
        0xFF, 0xD8, // SOI
        0xFF, 0xC0, 0x00, 0x0B, 0x08, // SOF0, len=11, precision=8
        0x00, 0x10, // height = 16
        0x00, 0x20, // width = 32
        0x01, 0x01, 0x11, 0x00, // 1 component
        0xFF, 0xD9, // EOI
    ]
}

#[tokio::test]
async fn tab_fetch_validates_scheme_forwards_options_and_truncates() {
    use goat2_contracts::screen_relay::ScreenTabReadFormat;
    let relay = relay();
    let seen_fetch = Arc::new(std::sync::Mutex::new(None));
    let seen_clone = seen_fetch.clone();
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Fetch {
            url,
            format,
            max_chars,
            ..
        } => {
            *seen_clone.lock().unwrap() = Some((url.as_str().to_owned(), *format, *max_chars));
            Some(ok(Some(json!({
                "status": 200,
                "text": "x".repeat(4000),
                "format": "markdown"
            }))))
        }
        other => desktop(other),
    });
    let s = supervisor(&relay, None);

    let res = cell_with_limits(
        &s,
        "turn-fetch",
        "c-fetch",
        r#"
            const t = await screen.openTab({url: 'https://app.example'});
            const blocked = [];
            for (const bad of ['file:///etc/passwd', 'javascript:alert(1)', 'data:text/plain,hi']) {
                try { await t.fetch(bad); blocked.push('ok'); }
                catch (e) { blocked.push([e.code, e.nothingSent]); }
            }
            const fetched = await t.fetch('https://app.example/docs', { format: 'markdown', maxChars: 1000 });
            return { blocked, status: fetched.status, truncated: fetched.truncated, textLen: fetched.text.length };
            "#,
        json!({"returnBytes": 1024}),
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    assert_eq!(
        res.frame["value"]["blocked"],
        json!([
            ["blocked_url", true],
            ["blocked_url", true],
            ["blocked_url", true]
        ])
    );
    assert_eq!(res.frame["value"]["status"], 200);
    assert_eq!(res.frame["value"]["truncated"], true);
    assert!(res.frame["value"]["textLen"].as_u64().unwrap() < 1024);
    let captured = seen_fetch
        .lock()
        .unwrap()
        .clone()
        .expect("fetch reached desktop");
    assert_eq!(captured.0, "https://app.example/docs");
    assert_eq!(captured.1, Some(ScreenTabReadFormat::Markdown));
    assert!(captured.2.unwrap() <= 1000);
    // Only open_tab is effecting; fetch is read-only.
    assert_eq!(res.possibly_landed_call_ids, vec![1]);
}

#[tokio::test]
async fn vault_policy_refuses_all_secret_fill_methods_before_dispatch() {
    let relay = relay();
    let _desktop = FakeDesktop::attach(&relay, desktop);
    let s = supervisor(&relay, None);
    s.set_vault_policy(Arc::new(|_| crate::screen::supervisor::VaultAccess::Denied));
    let res = cell(
        &s,
        "turn-denied",
        "c-denied",
        r#"
            const t = await screen.openTab({url: 'https://app.example/login'});
            const out = [];
            for (const step of [
                () => t.fillSecret('#pw', 'secret-ref:0123456789abcdef0123456789abcdef'),
                () => t.fillLogin('secret-ref:0123456789abcdef0123456789abcdef'),
                () => t.fillCard('secret-ref:0123456789abcdef0123456789abcdef'),
                () => t.fillOneTimeCode('secret-ref:0123456789abcdef0123456789abcdef'),
            ]) {
                try { await step(); out.push('ok'); } catch (e) { out.push(e.code); }
            }
            return out;
        "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    assert_eq!(
        res.frame["value"],
        json!([
            "capability_denied",
            "capability_denied",
            "capability_denied",
            "capability_denied"
        ])
    );
    assert_eq!(res.possibly_landed_call_ids, vec![1]);
    s.set_vault_policy(Arc::new(|_| crate::screen::supervisor::VaultAccess::Busy));
    let busy = cell(
        &s,
        "turn-busy",
        "c-busy",
        r#"
            const t = await screen.openTab({url: 'https://app.example/login'});
            try { await t.fillSecret('#pw', 'secret-ref:0123456789abcdef0123456789abcdef'); }
            catch (e) { return {code:e.code, nothingSent:e.nothingSent}; }
        "#,
    )
    .await;
    assert_eq!(
        busy.frame["value"],
        json!({"code":"policy_busy", "nothingSent":true})
    );
}

#[tokio::test]
async fn tab_secret_fills_without_store_return_credential_unavailable() {
    let relay = relay();
    let desktop = FakeDesktop::attach(&relay, desktop);
    let s = supervisor(&relay, None);

    let res = cell(
        &s,
        "turn-nosec",
        "c-nosec",
        r#"
            const t = await screen.openTab({url: 'https://app.example/login'});
            const out = [];
            for (const step of [
                () => t.fillSecret('#pw', 'secret-ref:0123456789abcdef0123456789abcdef'),
                () => t.fillLogin('secret-ref:0123456789abcdef0123456789abcdef'),
                () => t.fillCard('secret-ref:0123456789abcdef0123456789abcdef'),
                () => t.fillOneTimeCode('secret-ref:0123456789abcdef0123456789abcdef'),
            ]) {
                try { await step(); out.push(['ok', false]); }
                catch (e) { out.push([e.code, e.nothingSent]); }
            }
            return out;
            "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    assert_eq!(
        res.frame["value"],
        json!([
            ["credential_unavailable", true],
            ["credential_unavailable", true],
            ["credential_unavailable", true],
            ["credential_unavailable", true]
        ]),
        "{}",
        res.frame
    );
    // Only open_tab reached desktop; none of the fills were dispatched.
    assert_eq!(desktop.requests().len(), 1);
}

#[tokio::test]
async fn tab_secret_fills_resolve_live_origin_never_leak_values_and_block_idp() {
    use crate::secrets::{
        FileSecretStore, LedgerError, LedgerRequest, SecretRequestLedger, SecretRequests,
        system_clock,
    };
    use goat2_contracts::screen_relay::ScreenTabSecretFillKind;
    use goat2_contracts::{
        RequestId, SecretRequest, SecretRequestAnswer, SecretRequestAnswerInput, SecretRequestKind,
        SecretRequestStatus, ThreadId,
    };

    struct MemLedger(std::sync::Mutex<std::collections::HashMap<String, SecretRequest>>);
    #[async_trait::async_trait]
    impl SecretRequestLedger for MemLedger {
        async fn load(
            &self,
            _thread_id: &ThreadId,
            request_id: &RequestId,
        ) -> Result<Option<LedgerRequest>, LedgerError> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .get(request_id.as_str())
                .cloned()
                .map(|request| LedgerRequest {
                    request,
                    asker_active: true,
                }))
        }
        async fn scope(&self, _thread_id: &ThreadId) -> Result<String, LedgerError> {
            Ok("proj-1".into())
        }
        async fn record(
            &self,
            _thread_id: &ThreadId,
            request: &SecretRequest,
        ) -> Result<(), LedgerError> {
            self.0
                .lock()
                .unwrap()
                .insert(request.request_id.as_str().to_owned(), request.clone());
            Ok(())
        }
    }

    let scratch = std::env::home_dir()
        .expect("home dir")
        .join(".cache/goat2/scratch/w2c");
    std::fs::create_dir_all(&scratch).unwrap();
    let dir = tempfile::tempdir_in(&scratch).unwrap();
    let store = Arc::new(FileSecretStore::open(dir.path()).unwrap());
    let ledger = Arc::new(MemLedger(std::sync::Mutex::new(
        std::collections::HashMap::new(),
    )));
    let secrets =
        Arc::new(SecretRequests::new(store, ledger.clone(), None, system_clock()).unwrap());

    let tid = ThreadId::new("t");
    let add_req = |id: &str, kind: SecretRequestKind, origin: &str| {
        ledger.0.lock().unwrap().insert(
            id.to_owned(),
            SecretRequest {
                request_id: RequestId::from(id),
                kind,
                label: "cred".into(),
                reason: "login".into(),
                placeholder: None,
                delivery: None,
                status: SecretRequestStatus::Pending,
                site_origin: Some(origin.into()),
                requested_by: tid.clone(),
                device: None,
            },
        );
    };

    add_req(
        "req-secret",
        SecretRequestKind::Secret,
        "https://app.example",
    );
    secrets
        .answer(SecretRequestAnswerInput {
            thread_id: tid.clone(),
            request_id: RequestId::from("req-secret"),
            answer: SecretRequestAnswer::Save {
                secret: "CANARY-SECRET-VALUE-999".into(),
            },
        })
        .await
        .unwrap();
    let secret_ref = secrets
        .saved_ref(&tid, &RequestId::from("req-secret"))
        .unwrap();

    add_req("req-login", SecretRequestKind::Login, "https://app.example");
    secrets
        .answer(SecretRequestAnswerInput {
            thread_id: tid.clone(),
            request_id: RequestId::from("req-login"),
            answer: SecretRequestAnswer::SaveLogin {
                username: "canary-user".into(),
                password: "CANARY-PASSWORD-888".into(),
                authenticator_setup_key: Some("JBSWY3DPEHPK3PXP".into()),
            },
        })
        .await
        .unwrap();
    let login_ref = secrets
        .saved_ref(&tid, &RequestId::from("req-login"))
        .unwrap();

    add_req("req-card", SecretRequestKind::Card, "https://app.example");
    secrets
        .answer(SecretRequestAnswerInput {
            thread_id: tid.clone(),
            request_id: RequestId::from("req-card"),
            answer: SecretRequestAnswer::SaveCard {
                number: "4111111111111111".into(),
                expiry_month: "12".into(),
                expiry_year: "2030".into(),
                cvc: "777".into(),
                name: "Canary Holder".into(),
            },
        })
        .await
        .unwrap();
    let card_ref = secrets
        .saved_ref(&tid, &RequestId::from("req-card"))
        .unwrap();

    let live_url = Arc::new(std::sync::Mutex::new(
        "https://app.example/login".to_owned(),
    ));
    let live_url_for_desktop = live_url.clone();
    let received_fills = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let fills_for_desktop = received_fills.clone();

    let relay = relay();
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Status { .. } => {
            let u = live_url_for_desktop.lock().unwrap().clone();
            Some(ok(Some(
                json!({"url": u, "title": "Sign in", "phase": "loaded"}),
            )))
        }
        ScreenTabRequest::FillSecret {
            origin,
            kind,
            value,
            ..
        } => {
            assert_eq!(origin.as_str(), "https://app.example");
            match kind {
                ScreenTabSecretFillKind::Secret => {
                    assert_eq!(value.as_str(), "CANARY-SECRET-VALUE-999");
                    fills_for_desktop.lock().unwrap().push("secret".into());
                }
                ScreenTabSecretFillKind::OneTimeCode => {
                    assert_eq!(value.as_str().len(), 6);
                    assert!(value.as_str().bytes().all(|b| b.is_ascii_digit()));
                    fills_for_desktop.lock().unwrap().push("totp".into());
                }
            }
            Some(ok(Some(json!({"filled": true, "delivery": "complete"}))))
        }
        ScreenTabRequest::FillLogin {
            origin,
            username,
            password,
            ..
        } => {
            assert_eq!(origin.as_str(), "https://app.example");
            assert_eq!(username.as_str(), "canary-user");
            assert_eq!(password.as_str(), "CANARY-PASSWORD-888");
            fills_for_desktop.lock().unwrap().push("login".into());
            Some(ok(Some(json!({"filled": true, "delivery": "complete"}))))
        }
        ScreenTabRequest::FillCard {
            origin,
            number,
            cvc,
            ..
        } => {
            assert_eq!(origin.as_str(), "https://app.example");
            assert_eq!(number.as_str(), "4111111111111111");
            assert_eq!(cvc.as_str(), "777");
            fills_for_desktop.lock().unwrap().push("card".into());
            Some(ok(Some(json!({"filled": true, "delivery": "complete"}))))
        }
        other => desktop(other),
    });
    let s = supervisor(&relay, None).with_secret_requests(Some(secrets.clone()));

    // 1. Origin mismatch refused without consuming secret or sending Fill*.
    *live_url.lock().unwrap() = "https://evil.example/phish".into();
    let mismatch = cell(
        &s,
        "turn-sec",
        "c-mismatch",
        &format!(
            "const t = await screen.openTab({{url:'https://evil.example/phish'}}); \
                 try {{ await t.fillSecret('#pw', '{}'); return 'ok'; }} \
                 catch (e) {{ return [e.code, e.nothingSent]; }}",
            secret_ref.as_str()
        ),
    )
    .await;
    assert_eq!(
        mismatch.frame["value"],
        json!(["origin_mismatch", true]),
        "{}",
        mismatch.frame
    );
    assert!(received_fills.lock().unwrap().is_empty());

    // 2. Blocked IdP host refused before touching secret store.
    *live_url.lock().unwrap() = "https://accounts.google.com/signin".into();
    let blocked = cell(
        &s,
        "turn-sec",
        "c-blocked",
        &format!(
            "const t = await screen.openTab({{url:'https://accounts.google.com/signin'}}); \
                 try {{ await t.fillLogin('{}'); return 'ok'; }} \
                 catch (e) {{ return [e.code, e.nothingSent]; }}",
            login_ref.as_str()
        ),
    )
    .await;
    assert_eq!(
        blocked.frame["value"],
        json!(["blocked_host", true]),
        "{}",
        blocked.frame
    );
    assert!(received_fills.lock().unwrap().is_empty());

    // 3. Matching origin fills secret, login, one-time code, and card cleanly with zero value leak.
    *live_url.lock().unwrap() = "https://app.example/login".into();
    let filled = cell(
        &s,
        "turn-sec",
        "c-fill",
        &format!(
            "const t = await screen.openTab({{url:'https://app.example/login'}}); \
                 const r1 = await t.fillSecret('#pw', '{}'); \
                 const r2 = await t.fillLogin('{}'); \
                 const r3 = await t.fillOneTimeCode('{}'); \
                 const r4 = await t.fillCard('{}'); \
                 return [r1, r2, r3, r4];",
            secret_ref.as_str(),
            login_ref.as_str(),
            login_ref.as_str(),
            card_ref.as_str()
        ),
    )
    .await;
    assert_eq!(filled.frame["status"], "completed", "{}", filled.frame);
    let receipts = filled.frame["value"]
        .as_array()
        .expect("four fill receipts");
    assert_eq!(receipts.len(), 4);
    for r in receipts {
        assert_eq!(r["filled"], true, "{r}");
        assert_eq!(r["delivery"], "complete", "{r}");
        assert_eq!(r["submission_diagnostics"]["schema_version"], 1, "{r}");
    }
    let serialized_frame = filled.frame.to_string();
    for canary in [
        "CANARY-SECRET-VALUE-999",
        "CANARY-PASSWORD-888",
        "canary-user",
        "JBSWY3DPEHPK3PXP",
        "4111111111111111",
        "Canary Holder",
    ] {
        assert!(
            !serialized_frame.contains(canary),
            "canary secret {canary} leaked to cell frame: {serialized_frame}"
        );
    }
    assert_eq!(
        *received_fills.lock().unwrap(),
        vec!["secret", "login", "totp", "card"]
    );
}

#[tokio::test]
async fn tab_logs_supports_seq_epoch_ms_and_iso8601_since() {
    let relay = relay();
    let seen = Arc::new(std::sync::Mutex::new(
        Vec::<(Option<u64>, Option<u64>)>::new(),
    ));
    let seen_c = seen.clone();
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Logs {
            since,
            since_timestamp_ms,
            ..
        } => {
            seen_c.lock().unwrap().push((*since, *since_timestamp_ms));
            Some(ok(Some(json!({"entries": [], "next": 5, "dropped": 0}))))
        }
        other => desktop(other),
    });
    let s = supervisor(&relay, None);

    let res = cell(
        &s,
        "turn-logs",
        "c-logs",
        r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            await t.logs({ since: 42 });
            await t.logs({ since: 1700000000000 });
            await t.logs({ since: '2026-12-01T00:00:00Z' });
            const bad = [];
            for (const v of ['not-a-date', '1969-12-31T23:59:59Z', -5]) {
                try { await t.logs({ since: v }); bad.push('ok'); }
                catch (e) { bad.push([e.code, e.nothingSent]); }
            }
            return bad;
            "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    assert_eq!(
        res.frame["value"],
        json!([
            ["invalid_argument", true],
            ["invalid_argument", true],
            ["invalid_argument", true]
        ])
    );
    let expected_iso_ms = chrono::DateTime::parse_from_rfc3339("2026-12-01T00:00:00Z")
        .unwrap()
        .timestamp_millis() as u64;
    assert_eq!(
        *seen.lock().unwrap(),
        vec![
            (Some(42), None),
            (None, Some(1_700_000_000_000)),
            (None, Some(expected_iso_ms)),
        ]
    );
}

#[tokio::test]
async fn tab_select_supports_two_arg_handle_string_array_and_legacy_forms() {
    let relay = relay();
    let seen = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let seen_c = seen.clone();
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Select {
            target,
            value,
            label,
            values,
            ..
        } => {
            seen_c.lock().unwrap().push(json!({
                "target": target,
                "value": value.as_ref().map(|v| v.as_str()),
                "label": label.as_ref().map(|v| v.as_str()),
                "values": values.as_ref().map(|vs| vs.iter().map(|v| v.as_str()).collect::<Vec<_>>()),
            }));
            Some(ok(Some(json!({"sent": true}))))
        }
        other => desktop(other),
    });
    let s = supervisor(&relay, None);

    let res = cell(
        &s,
        "turn-sel",
        "c-sel",
        r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            const o = await t.observe();
            await t.select(o.ref(1), 'US');
            await t.select('#tags', ['a', 'b']);
            await t.select('#country', { label: 'Canada' });
            await t.select({ selector: '#multi', values: ['x', 'y'] });
            return true;
            "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    let recorded = seen.lock().unwrap();
    assert_eq!(recorded.len(), 4, "{recorded:?}");
    assert_eq!(recorded[0]["target"]["kind"], "ref");
    assert_eq!(recorded[0]["value"], "US");
    assert_eq!(recorded[1]["target"]["selector"], "#tags");
    assert_eq!(recorded[1]["values"], json!(["a", "b"]));
    assert_eq!(recorded[2]["label"], "Canada");
    assert_eq!(recorded[3]["target"]["selector"], "#multi");
    assert_eq!(recorded[3]["values"], json!(["x", "y"]));
}

#[tokio::test]
async fn tab_observe_forwards_filters_computes_diffs_and_resets_when_unsafe() {
    let relay = relay();
    let step = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let step_c = step.clone();
    let seen_opts = Arc::new(std::sync::Mutex::new(Vec::<(
        Option<bool>,
        Option<bool>,
        Option<String>,
    )>::new()));
    let opts_c = seen_opts.clone();
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Observe {
            interactive_only,
            full_page,
            scope,
            ..
        } => {
            opts_c.lock().unwrap().push((
                *interactive_only,
                *full_page,
                scope.as_ref().map(|s| s.as_str().to_owned()),
            ));
            let n = step_c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let payload = match n {
                0 => json!({
                    "version": 1, "surfaceGeneration": 10, "url": "https://app.example/", "title": "App", "frames": [],
                    "elements": [
                        {"frameId": "f", "backendNodeId": 10, "role": "button", "name": "Keep"},
                        {"frameId": "f", "backendNodeId": 20, "role": "button", "name": "Before"},
                        {"frameId": "f", "backendNodeId": 30, "role": "link", "name": "Gone"}
                    ],
                    "truncated": false, "omitted": {"total": 0, "byReason": {}}
                }),
                1 | 2 => json!({ // the diff and the pre-click verification see the same page
                    "version": 1, "surfaceGeneration": 10, "url": "https://app.example/", "title": "App", "frames": [],
                    "elements": [
                        {"frameId": "f", "backendNodeId": 10, "role": "button", "name": "Keep"},
                        {"frameId": "f", "backendNodeId": 20, "role": "button", "name": "After"},
                        {"frameId": "f", "backendNodeId": 40, "role": "button", "name": "Added"}
                    ],
                    "truncated": false, "omitted": {"total": 0, "byReason": {}}
                }),
                _ => json!({
                    "version": 1, "surfaceGeneration": 11, "url": "https://app.example/", "title": "App", "frames": [],
                    "elements": [
                        {"frameId": "f", "backendNodeId": 10, "role": "button", "name": "Keep"}
                    ],
                    "truncated": false, "omitted": {"total": 0, "byReason": {}}
                }),
            };
            Some(ok(Some(payload)))
        }
        other => desktop(other),
    });
    let s = supervisor(&relay, None);

    let res = cell(
        &s,
        "turn-diff",
        "c-diff",
        r#"
            const t = await screen.openTab({url: 'https://app.example/'});
            const o1 = await t.observe({ interactiveOnly: true, fullPage: true, scope: '#app' });
            const o2 = await t.observe({ interactiveOnly: true, fullPage: true, scope: '#app', baseObservationId: o1.observationId });
            await t.click(o2.ref(1));
            const o3 = await t.observe({ interactiveOnly: true, fullPage: true, scope: '#app' });
            return {
                o1: { mode: o1.mode, scope: o1.scope, complete: o1.complete, loading: o1.loading },
                o2: { mode: o2.mode, baseMatches: o2.baseObservationId === o1.observationId, text: o2.text },
                o3: { mode: o3.mode, resetReason: o3.resetReason }
            };
            "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    let v = &res.frame["value"];
    assert_eq!(
        v["o1"],
        json!({"mode": "full", "scope": "#app", "complete": true, "loading": false})
    );
    assert_eq!(v["o2"]["mode"], "diff");
    assert_eq!(v["o2"]["baseMatches"], true);
    let diff_text = v["o2"]["text"].as_str().unwrap();
    assert!(diff_text.contains("~ [2] button \"After\""), "{diff_text}");
    assert!(diff_text.contains("+ [4] button \"Added\""), "{diff_text}");
    assert!(diff_text.contains("- [3] link \"Gone\""), "{diff_text}");
    assert_eq!(v["o3"]["mode"], "full");
    assert_eq!(v["o3"]["resetReason"], "surface_generation_changed");
    assert_eq!(
        seen_opts.lock().unwrap()[0],
        (Some(true), Some(true), Some("#app".to_owned()))
    );
}

#[tokio::test]
async fn tab_wait_verify_click_hover_forward_new_options_and_defaults() {
    use goat2_contracts::screen_relay::ScreenTabLoadState;
    let relay = relay();
    let captured = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let cap_c = captured.clone();
    let _desktop = FakeDesktop::attach(&relay, move |req| {
        match req {
            ScreenTabRequest::WaitFor {
                condition,
                timeout_ms,
                ..
            } => {
                cap_c.lock().unwrap().push(json!({
                    "op": "wait_for",
                    "loadState": condition.load_state,
                    "value": condition.value.as_ref().map(|v| v.as_str()),
                    "timeoutMs": timeout_ms,
                }));
            }
            ScreenTabRequest::Click {
                checked,
                timeout_ms,
                ..
            } => {
                cap_c.lock().unwrap().push(json!({
                    "op": "click",
                    "checked": checked,
                    "timeoutMs": timeout_ms,
                }));
            }
            ScreenTabRequest::Hover { timeout_ms, .. } => {
                cap_c.lock().unwrap().push(json!({
                    "op": "hover",
                    "timeoutMs": timeout_ms,
                }));
            }
            _ => {}
        }
        desktop(req)
    });
    let s = supervisor(&relay, None);

    let res = cell(
        &s,
        "turn-w5",
        "c-w5",
        r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            await t.waitFor({ text: 'Ready' });
            await t.waitFor({ load: 'networkIdle', value: 'hello' }, 4000);
            await t.verify({ load: 'domContentLoaded' });
            await t.click('#cb', { checked: true, timeoutMs: 3500 });
            await t.hover('#tip', { timeoutMs: 2500 });
            let badLoad = null;
            try { await t.waitFor({ load: 'bogus' }); }
            catch (e) { badLoad = [e.code, e.nothingSent]; }
            return badLoad;
            "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    assert_eq!(res.frame["value"], json!(["invalid_argument", true]));
    let caps = captured.lock().unwrap();
    assert_eq!(caps.len(), 5, "{caps:?}");
    assert_eq!(caps[0]["timeoutMs"], 15_000);
    assert_eq!(caps[1]["loadState"], json!(ScreenTabLoadState::NetworkIdle));
    assert_eq!(caps[1]["value"], "hello");
    assert_eq!(caps[1]["timeoutMs"], 4000);
    assert_eq!(
        caps[2]["loadState"],
        json!(ScreenTabLoadState::DomContentLoaded)
    );
    assert_eq!(
        caps[3],
        json!({"op": "click", "checked": true, "timeoutMs": 3500})
    );
    assert_eq!(caps[4], json!({"op": "hover", "timeoutMs": 2500}));
}

#[tokio::test]
async fn tab_select_forwards_mention_id_and_resolves_turn_identity() {
    let relay = relay();
    let captured = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let cap_c = captured.clone();
    let _desktop = FakeDesktop::attach(&relay, move |req| {
        if let ScreenTabRequest::SelectTab {
            tab_id,
            url,
            mention_id,
            identity,
        } = req
        {
            cap_c.lock().unwrap().push(json!({
                "tabId": tab_id.as_ref().map(|v| v.as_str()),
                "url": url.as_ref().map(|v| v.as_str()),
                "mentionId": mention_id.as_ref().map(|v| v.as_str()),
                "identity": identity.as_ref().map(|v| v.as_str()),
            }));
        }
        desktop(req)
    });
    let s = supervisor(&relay, None);

    let hints = crate::screen::ScreenBindingHints::from_context_records(&[
        goat2_contracts::ComposerContextRecord::Tab {
            mention_id: "m-42".into(),
            tab_id: "tab-1".into(),
            title: None,
            url: None,
            environment_id: None,
            browser_instance_id: None,
        },
    ])
    .from_person();
    let res = s
        .run(
            s.admit("t").unwrap(),
            CellRequest {
                brain_deadline: None,
                binding_hints: &hints,
                upload_roots: &[],
                run_id: "run",
                turn_id: "turn-s6",
                cell_id: "c-s6",
                code: r#"
                    const t = await screen.openTab({url: 'http://localhost:3000'});
                    await screen.tab({ mentionId: 'm-42' });
                    await screen.tab({ identity: t.identity });
                    return t.identity;
                    "#,
                reset: false,
                limits: json!({}),
                wall_ms: 30_000,
                mode: crate::screen::goat_port::CellMode::Screen,
                code_ctx: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    let identity = res.frame["value"].as_str().unwrap();
    let caps = captured.lock().unwrap();
    assert_eq!(caps.len(), 2, "{caps:?}");
    assert_eq!(caps[0]["mentionId"], "m-42");
    assert_eq!(caps[1]["identity"], identity);
    assert_eq!(
        caps[1]["tabId"], "tab-1",
        "identity matching an open turn tab must resolve its tabId"
    );
}

#[tokio::test]
async fn tab_read_validates_and_forwards_all_options_and_preserves_pagination() {
    let relay = relay();
    let seen = Arc::new(std::sync::Mutex::new(None::<Value>));
    let seen_c = seen.clone();
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::ReadPage {
            max_chars,
            format,
            offset,
            revision,
            max_bytes,
            settle_ms,
            timeout_ms,
            scope,
            ..
        } => {
            *seen_c.lock().unwrap() = Some(json!({
                "maxChars": max_chars,
                "format": format,
                "offset": offset,
                "revision": revision.as_ref().map(|r| r.as_str()),
                "maxBytes": max_bytes,
                "settleMs": settle_ms,
                "timeoutMs": timeout_ms,
                "scope": scope.as_ref().map(|s| s.as_str()),
            }));
            Some(ok(Some(json!({
                "text": "# Heading\nBody",
                "format": "markdown",
                "offset": 128,
                "nextOffset": 256,
                "hasMore": true,
                "revision": "rev-2"
            }))))
        }
        other => desktop(other),
    });
    let s = supervisor(&relay, None);

    let res = cell(
        &s,
        "turn-read",
        "c-read",
        r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            const bad = [];
            for (const opts of [{ settleMs: 20000 }, { timeoutMs: 60000 }, { format: 'html' }, { bogus: 1 }]) {
                try { await t.read(opts); bad.push('ok'); }
                catch (e) { bad.push([e.code, e.nothingSent]); }
            }
            const page = await t.read({
                format: 'markdown', offset: 128, revision: 'rev-2',
                maxBytes: 4096, maxChars: 2000, settleMs: 500, timeoutMs: 10000, scope: 'main'
            });
            return { bad, page };
            "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    assert_eq!(
        res.frame["value"]["bad"],
        json!([
            ["invalid_argument", true],
            ["invalid_argument", true],
            ["invalid_argument", true],
            ["invalid_argument", true]
        ])
    );
    assert_eq!(res.frame["value"]["page"]["nextOffset"], 256);
    assert_eq!(res.frame["value"]["page"]["hasMore"], true);
    assert_eq!(res.frame["value"]["page"]["revision"], "rev-2");
    let forwarded = seen.lock().unwrap().clone().expect("read_page forwarded");
    assert_eq!(
        forwarded,
        json!({
            "maxChars": 2000,
            "format": "markdown",
            "offset": 128,
            "revision": "rev-2",
            "maxBytes": 4096,
            "settleMs": 500,
            "timeoutMs": 10000,
            "scope": "main"
        })
    );
}

#[tokio::test]
async fn tab_screenshot_supports_region_jpeg_quality_and_dimensions() {
    let relay = relay();
    let seen_ops = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let seen_c = seen_ops.clone();
    let jpeg_b64 = base64::engine::general_purpose::STANDARD.encode(sample_jpeg_bytes());
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Observe { .. } => {
            seen_c.lock().unwrap().push(json!("observe"));
            desktop(req)
        }
        ScreenTabRequest::Screenshot {
            region,
            format,
            quality,
            ..
        } => {
            seen_c.lock().unwrap().push(json!({
                "op": "screenshot",
                "region": region,
                "format": format,
                "quality": quality,
            }));
            Some(ok(Some(json!({
                "base64": jpeg_b64,
                "width": 16,
                "height": 8
            }))))
        }
        other => desktop(other),
    });
    let s = supervisor(&relay, None);

    let ticket = s.admit("t").unwrap();
    let held_images = ticket.images();
    let res = s
        .run(
            ticket,
            CellRequest {
                brain_deadline: None,
                run_id: "run",
                turn_id: "turn-shot",
                cell_id: "c-shot",
                code: r#"
                        const t = await screen.openTab({url: 'http://localhost:3000'});
                        const bad = [];
                        for (const opts of [
                            { region: { x: -1, y: 0, width: 10, height: 10 } },
                            { region: { x: 0, y: -5, width: 10, height: 10 } },
                            { region: { x: 0, y: 0, width: 0, height: 10 } },
                            { quality: 0 },
                            { quality: 101 },
                            { bogus: true }
                        ]) {
                            try { await t.screenshot(opts); bad.push('ok'); }
                            catch (e) { bad.push([e.code, e.nothingSent]); }
                        }
                        const shot = await t.screenshot({
                            region: { x: 10, y: 20, width: 300, height: 200 },
                            format: 'jpeg',
                            quality: 80
                        });
                        return { bad, shot };
                    "#,
                reset: false,
                limits: json!({}),
                wall_ms: 30_000,
                mode: crate::screen::goat_port::CellMode::Screen,
                code_ctx: None,
                binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
                upload_roots: &[],
            },
        )
        .await
        .unwrap();
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    assert_eq!(
        res.frame["value"]["bad"],
        json!([
            ["invalid_argument", true],
            ["invalid_argument", true],
            ["invalid_argument", true],
            ["invalid_argument", true],
            ["invalid_argument", true],
            ["invalid_argument", true]
        ])
    );
    let shot = &res.frame["value"]["shot"];
    assert_eq!(shot["mimeType"], "image/jpeg");
    assert_eq!(shot["pixelWidth"], 32);
    assert_eq!(shot["pixelHeight"], 16);
    // width and height count the delivered picture's pixels, as [x, y] does.
    assert_eq!(shot["width"], 32);
    assert_eq!(shot["height"], 16);
    assert_eq!(shot["scale"], 2.0);
    assert_eq!(shot["pointsPerPixel"], json!({"x": 0.5, "y": 0.5}));
    // Must have called screenshot directly without an extra observe.
    let ops = seen_ops.lock().unwrap();
    assert_eq!(ops.len(), 1, "{ops:?}");
    assert_eq!(
        ops[0],
        json!({
            "op": "screenshot",
            "region": {"x": 10, "y": 20, "width": 300, "height": 200},
            "format": "jpeg",
            "quality": 80
        })
    );
    let images = held_images.lock().unwrap();
    assert_eq!(images.len(), 1);
    assert_eq!(images[0].mime_type, "image/jpeg");
}

#[tokio::test]
async fn browser_action_verification_confirms_only_observed_evidence_and_fails_closed() {
    let relay = relay();
    let click_n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let click_c = click_n.clone();
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Click { .. } => {
            let n = click_c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let reply = match n {
                0 => json!({
                    "sent": true,
                    "_verification": {
                        "verdict": "confirmed",
                        "evidence": ["observed:dom_mutated", "observed:url_changed"]
                    }
                }),
                1 => json!({
                    "sent": true,
                    "_verification": {
                        "verdict": "confirmed",
                        "evidence": ["unobserved:guess"]
                    }
                }),
                2 => json!({
                    "sent": true,
                    "_verification": {
                        "verdict": "confirmed",
                        "evidence": []
                    }
                }),
                _ => json!({"sent": true}),
            };
            Some(ok(Some(reply)))
        }
        other => desktop(other),
    });
    let s = supervisor(&relay, None);

    let res = cell(
        &s,
        "turn-ver",
        "c-ver",
        r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            const r0 = await t.click('#a', { verify: true });
            const r1 = await t.click('#b', { verify: true });
            const r2 = await t.click('#c', { verify: true });
            const r3 = await t.click('#d', { verify: true });
            return {
                verdicts: [r0.verdict, r1.verdict, r2.verdict, r3.verdict],
                r0Evidence: r0.result.debug.evidence,
                r0HasRawVerification: '_verification' in r0.result.debug.value,
                r1HasRawVerification: '_verification' in r1.result.debug.value
            };
            "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    assert_eq!(
        res.frame["value"],
        json!({
            "verdicts": ["confirmed", "unverifiable", "unverifiable", "unverifiable"],
            "r0Evidence": ["observed:dom_mutated", "observed:url_changed"],
            "r0HasRawVerification": false,
            "r1HasRawVerification": false
        }),
        "{}",
        res.frame
    );
}

/// Live retro 2026-12-11: a checked click whose checkbox read back unchanged (the page cancelled the toggle) reaches
/// the cell as suspected_noop with the state read back; the same verdict without observed evidence stays unverifiable.
#[tokio::test]
async fn checked_click_read_back_unchanged_reaches_the_cell_as_suspected_noop() {
    let relay = relay();
    let click_n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let click_c = click_n.clone();
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Click { .. } => {
            let n = click_c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let evidence = if n == 0 {
                json!(["observed:checked_unchanged"])
            } else {
                json!(["guess"])
            };
            Some(ok(Some(json!({
                "pressed": true,
                "checked": false,
                "_verification": {"verdict": "suspected_noop", "evidence": evidence}
            }))))
        }
        ScreenTabRequest::Drag { .. } => Some(ok(Some(json!({
            "_verification": {"verdict": "suspected_noop", "evidence": ["observed:no_drag_target"]}
        })))),
        other => desktop(other),
    });
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-checked",
        "c-checked",
        r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            const r0 = await t.click('#terms', { checked: true, verify: true });
            const r1 = await t.click('#terms', { checked: true, verify: true });
            const dragged = await t.drag({ x: 10, y: 10 }, { x: 50, y: 10 });
            return { verdicts: [r0.verdict, r1.verdict, dragged.verdict], checked: r0.result.debug.value.checked, evidence: r0.result.debug.evidence };
            "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    assert_eq!(
        res.frame["value"],
        json!({
            "verdicts": ["suspected_noop", "unverifiable", "suspected_noop"],
            "checked": false,
            "evidence": ["observed:checked_unchanged"]
        }),
        "{}",
        res.frame
    );
}

/// R1-P2-2: an observation the desktop truncated must not be used as a diff base; the next
/// `observe({ diff: true })` returns `"mode": "full"` with `"resetReason": "base_truncated"`. The host still knows
/// every row of one it cut itself, so that one is a base.
#[tokio::test]
async fn tab_observe_resets_after_desktop_truncation_and_diffs_after_a_host_cut() {
    // Case A: desktop-reported truncation (`truncated: true` in payload).
    {
        let relay = relay();
        let step = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let step_c = step.clone();
        let _desktop = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::Observe { .. } => {
                let n = step_c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let truncated = n == 0;
                Some(ok(Some(json!({
                    "version": 1,
                    "surfaceGeneration": 10,
                    "url": "https://app.example/",
                    "title": "App",
                    "frames": [],
                    "elements": [
                        {"frameId": "f", "backendNodeId": 10, "role": "button", "name": "Keep"}
                    ],
                    "truncated": truncated,
                    "omitted": {"total": 0, "byReason": {}}
                }))))
            }
            other => desktop(other),
        });
        let s = supervisor(&relay, None);
        let res = cell(
            &s,
            "turn-trunc-desk",
            "c-trunc-desk",
            r#"
                const t = await screen.openTab({url: 'https://app.example/'});
                const o1 = await t.observe();
                const o2 = await t.observe({ diff: true });
                return {
                    o1Truncated: o1.truncated,
                    o2Mode: o2.mode,
                    o2ResetReason: o2.resetReason
                };
                "#,
        )
        .await;
        assert_eq!(res.frame["status"], "completed", "{}", res.frame);
        assert_eq!(
            res.frame["value"],
            json!({
                "o1Truncated": true,
                "o2Mode": "full",
                "o2ResetReason": "base_truncated"
            }),
            "{}",
            res.frame
        );
    }

    // Case B: host-side truncation (`truncate_observation_to_fit` cuts payload to fit returnBytes).
    {
        let relay = relay();
        let step = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let step_c = step.clone();
        let _desktop = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::Observe { .. } => {
                let n = step_c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let elements = if n == 0 {
                    json!([
                        {"frameId": "f", "backendNodeId": 10, "role": "button", "name": "Keep"},
                        {"frameId": "f", "backendNodeId": 20, "role": "article", "name": "Huge", "text": "x".repeat(4000)}
                    ])
                } else {
                    json!([
                        {"frameId": "f", "backendNodeId": 10, "role": "button", "name": "Keep"}
                    ])
                };
                Some(ok(Some(json!({
                    "version": 1,
                    "surfaceGeneration": 10,
                    "url": "https://app.example/",
                    "title": "App",
                    "frames": [],
                    "elements": elements,
                    "truncated": false,
                    "omitted": {"total": 0, "byReason": {}}
                }))))
            }
            other => desktop(other),
        });
        let s = supervisor(&relay, None);
        let res = cell_with_limits(
            &s,
            "turn-trunc-host",
            "c-trunc-host",
            r#"
                const t = await screen.openTab({url: 'https://app.example/'});
                const o1 = await t.observe();
                const o2 = await t.observe({ diff: true });
                return {
                    o1Truncated: o1.truncated,
                    o2Mode: o2.mode,
                    o2ResetReason: o2.resetReason ?? null,
                    o2Truncated: o2.truncated,
                    o2Text: o2.text.slice(0, 26)
                };
                "#,
            json!({"returnBytes": 1024}),
        )
        .await;
        assert_eq!(res.frame["status"], "completed", "{}", res.frame);
        assert_eq!(
            res.frame["value"],
            json!({
                "o1Truncated": true,
                "o2Mode": "diff",
                "o2ResetReason": null,
                "o2Truncated": false,
                "o2Text": "no change in the rows show"
            }),
            "{}",
            res.frame
        );
    }
}

/// R1-P3-2: invalid `ScreenRelaySecretValue` (>8192 chars or disallowed control characters)
/// must fail with `invalid_argument` and `effectStarted: false` WITHOUT consuming the one-use
/// secret ref.
#[tokio::test]
async fn tab_fill_secret_validation_failure_does_not_burn_one_use_ref() {
    use crate::secrets::{
        FileSecretStore, LedgerError, LedgerRequest, SecretRequestLedger, SecretRequests,
        system_clock,
    };
    use goat2_contracts::{
        RequestId, SecretRequest, SecretRequestAnswer, SecretRequestAnswerInput, SecretRequestKind,
        SecretRequestStatus, ThreadId,
    };

    struct MemLedger(std::sync::Mutex<std::collections::HashMap<String, SecretRequest>>);
    #[async_trait::async_trait]
    impl SecretRequestLedger for MemLedger {
        async fn load(
            &self,
            _thread_id: &ThreadId,
            request_id: &RequestId,
        ) -> Result<Option<LedgerRequest>, LedgerError> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .get(request_id.as_str())
                .cloned()
                .map(|request| LedgerRequest {
                    request,
                    asker_active: true,
                }))
        }
        async fn scope(&self, _thread_id: &ThreadId) -> Result<String, LedgerError> {
            Ok("proj-1".into())
        }
        async fn record(
            &self,
            _thread_id: &ThreadId,
            request: &SecretRequest,
        ) -> Result<(), LedgerError> {
            self.0
                .lock()
                .unwrap()
                .insert(request.request_id.as_str().to_owned(), request.clone());
            Ok(())
        }
    }

    let scratch = std::env::home_dir()
        .expect("home dir")
        .join(".cache/goat2/scratch/w2c");
    std::fs::create_dir_all(&scratch).unwrap();
    let dir = tempfile::tempdir_in(&scratch).unwrap();
    let store = Arc::new(FileSecretStore::open(dir.path()).unwrap());
    let ledger = Arc::new(MemLedger(std::sync::Mutex::new(
        std::collections::HashMap::new(),
    )));
    let secrets =
        Arc::new(SecretRequests::new(store, ledger.clone(), None, system_clock()).unwrap());
    let tid = ThreadId::new("t");

    let save_bad = async |id: &str, secret: String| {
        ledger.0.lock().unwrap().insert(
            id.to_owned(),
            SecretRequest {
                request_id: RequestId::from(id),
                kind: SecretRequestKind::Secret,
                label: "cred".into(),
                reason: "login".into(),
                placeholder: None,
                delivery: None,
                status: SecretRequestStatus::Pending,
                site_origin: Some("https://app.example".into()),
                requested_by: tid.clone(),
                device: None,
            },
        );
        secrets
            .answer(SecretRequestAnswerInput {
                thread_id: tid.clone(),
                request_id: RequestId::from(id),
                answer: SecretRequestAnswer::Save { secret },
            })
            .await
            .unwrap();
        secrets.saved_ref(&tid, &RequestId::from(id)).unwrap()
    };

    let oversized_ref = save_bad("req-oversized", "x".repeat(8193)).await;
    let ctrl_ref = save_bad("req-ctrl", "bad\x00secret".into()).await;

    let fill_sent = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let fill_sent_c = fill_sent.clone();
    let relay = relay();
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Status { .. } => Some(ok(Some(
            json!({"url": "https://app.example/login", "title": "Login", "phase": "loaded"}),
        ))),
        ScreenTabRequest::FillSecret { .. } => {
            fill_sent_c.store(true, std::sync::atomic::Ordering::SeqCst);
            Some(ok(Some(json!({"filled": true, "delivery": "complete"}))))
        }
        other => desktop(other),
    });
    let s = supervisor(&relay, None).with_secret_requests(Some(secrets.clone()));

    let res = cell(
        &s,
        "turn-bad-sec",
        "c-bad-sec",
        &format!(
            r#"
                const t = await screen.openTab({{url: 'https://app.example/login'}});
                const out = [];
                for (const ref of ['{}', '{}']) {{
                    try {{ await t.fillSecret('#pw', ref); out.push('ok'); }}
                    catch (e) {{ out.push([e.code, e.nothingSent, e.effectStarted]); }}
                }}
                return out;
                "#,
            oversized_ref.as_str(),
            ctrl_ref.as_str(),
        ),
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    assert_eq!(
        res.frame["value"],
        json!([
            ["invalid_argument", true, false],
            ["invalid_argument", true, false]
        ]),
        "{}",
        res.frame
    );
    assert!(
        !fill_sent.load(std::sync::atomic::Ordering::SeqCst),
        "invalid secret must never be dispatched to desktop"
    );
    // Both one-use refs must remain intact in the store.
    assert!(
        secrets
            .saved_ref(&tid, &RequestId::from("req-oversized"))
            .is_some(),
        "oversized secret ref must not be burned on validation failure"
    );
    assert!(
        secrets
            .saved_ref(&tid, &RequestId::from("req-ctrl"))
            .is_some(),
        "control-char secret ref must not be burned on validation failure"
    );
}

/// Three plain `fillSecret` calls of one ref, the first refused by the desktop with `reason`;
/// returns the cell's outcomes.
async fn fill_secret_thrice_first_refused(
    reason: goat2_contracts::screen_relay::ScreenTabRefusalReason,
) -> Value {
    fill_secret_thrice(None, Some(reason)).await
}

/// Three `fillSecret` calls with one one-use ref. `first_status_url` is the tab's live URL on the
/// first status read only (a host pre-flight refusal); `first_refusal` refuses the first fill that
/// reaches the browser. Every later status reads `https://app.example/login` and every later fill lands.
async fn fill_secret_thrice(
    first_status_url: Option<&'static str>,
    first_refusal: Option<goat2_contracts::screen_relay::ScreenTabRefusalReason>,
) -> Value {
    use crate::secrets::{
        FileSecretStore, LedgerError, LedgerRequest, SecretRequestLedger, SecretRequests,
        system_clock,
    };
    use goat2_contracts::{
        RequestId, SecretRequest, SecretRequestAnswer, SecretRequestAnswerInput, SecretRequestKind,
        SecretRequestStatus, ThreadId,
    };

    struct MemLedger(std::sync::Mutex<std::collections::HashMap<String, SecretRequest>>);
    #[async_trait::async_trait]
    impl SecretRequestLedger for MemLedger {
        async fn load(
            &self,
            _thread_id: &ThreadId,
            request_id: &RequestId,
        ) -> Result<Option<LedgerRequest>, LedgerError> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .get(request_id.as_str())
                .cloned()
                .map(|request| LedgerRequest {
                    request,
                    asker_active: true,
                }))
        }
        async fn scope(&self, _thread_id: &ThreadId) -> Result<String, LedgerError> {
            Ok("proj-1".into())
        }
        async fn record(
            &self,
            _thread_id: &ThreadId,
            request: &SecretRequest,
        ) -> Result<(), LedgerError> {
            self.0
                .lock()
                .unwrap()
                .insert(request.request_id.as_str().to_owned(), request.clone());
            Ok(())
        }
    }

    let scratch = std::env::home_dir()
        .expect("home dir")
        .join(".cache/goat2/scratch/w2c");
    std::fs::create_dir_all(&scratch).unwrap();
    let dir = tempfile::tempdir_in(&scratch).unwrap();
    let store = Arc::new(FileSecretStore::open(dir.path()).unwrap());
    let ledger = Arc::new(MemLedger(std::sync::Mutex::new(
        std::collections::HashMap::new(),
    )));
    let secrets =
        Arc::new(SecretRequests::new(store, ledger.clone(), None, system_clock()).unwrap());
    let tid = ThreadId::new("t");
    ledger.0.lock().unwrap().insert(
        "req-pw".to_owned(),
        SecretRequest {
            request_id: RequestId::from("req-pw"),
            kind: SecretRequestKind::Secret,
            label: "cred".into(),
            reason: "login".into(),
            placeholder: None,
            delivery: None,
            status: SecretRequestStatus::Pending,
            site_origin: Some("https://app.example".into()),
            requested_by: tid.clone(),
            device: None,
        },
    );
    secrets
        .answer(SecretRequestAnswerInput {
            thread_id: tid.clone(),
            request_id: RequestId::from("req-pw"),
            answer: SecretRequestAnswer::Save {
                secret: "CANARY-REFUSED-PW-555".into(),
            },
        })
        .await
        .unwrap();
    let secret_ref = secrets.saved_ref(&tid, &RequestId::from("req-pw")).unwrap();

    let fills = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let fills_c = fills.clone();
    let statuses = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let relay = relay();
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Status { .. } => {
            let first = statuses.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0;
            let url = match first_status_url {
                Some(url) if first => url,
                _ => "https://app.example/login",
            };
            Some(ok(Some(
                json!({"url": url, "title": "Login", "phase": "loaded"}),
            )))
        }
        ScreenTabRequest::FillSecret { value, .. } => {
            assert_eq!(value.as_str(), "CANARY-REFUSED-PW-555");
            // The first fill is refused before anything is typed; later ones land.
            if fills_c.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0
                && let Some(reason) = first_refusal.clone()
            {
                Some(ScreenTabOutcome::Refused {
                    reason,
                    receipt: None,
                    diagnostic: None,
                })
            } else {
                Some(ok(Some(json!({"filled": true, "delivery": "complete"}))))
            }
        }
        other => desktop(other),
    });
    let s = supervisor(&relay, None).with_secret_requests(Some(secrets.clone()));

    let res = cell(
        &s,
        "turn-refused-sec",
        "c-refused-sec",
        &format!(
            r#"
                const t = await screen.openTab({{url: 'https://app.example/login'}});
                const out = [];
                for (let i = 0; i < 3; i++) {{
                    try {{ out.push(await t.fillSecret('#pw', '{}')); }}
                    catch (e) {{ out.push([e.code, e.nothingSent]); }}
                }}
                return out;
                "#,
            secret_ref.as_str(),
        ),
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    assert!(fills.load(std::sync::atomic::Ordering::SeqCst) <= 2);
    assert!(!res.frame.to_string().contains("CANARY-REFUSED-PW-555"));
    res.frame["value"].clone()
}

/// A desktop refusal that always comes before the page is touched (the person took the tab, the
/// live or frame origin changed) leaves the one-use ref usable, as for a login; once a fill is
/// sent, the ref is spent.
#[tokio::test]
async fn tab_fill_secret_refused_before_typing_keeps_one_use_ref() {
    use goat2_contracts::screen_relay::ScreenTabRefusalReason as R;
    for (reason, code) in [
        (R::UserInControl, "user_in_control"),
        (R::Unknown("origin_mismatch".into()), "origin_mismatch"),
    ] {
        let out = fill_secret_thrice_first_refused(reason).await;
        assert_eq!(out[0], json!([code, true]), "{code}: {out}");
        assert_eq!(out[1]["filled"], true, "{code}: {out}");
        assert_eq!(out[1]["delivery"], "complete", "{code}: {out}");
        assert_eq!(
            out[1]["submission_diagnostics"]["schema_version"], 1,
            "{code}: {out}"
        );
        assert_eq!(
            out[2],
            json!(["credential_unavailable", true]),
            "{code}: {out}"
        );
    }
}

/// The host's own checks refuse before the vault is read (a tab off http(s), a blocked sign-in
/// host), so the one-use ref stays usable for the next fill on the right page.
#[tokio::test]
async fn tab_fill_secret_host_preflight_refusals_keep_one_use_ref() {
    for (url, code) in [
        ("about:blank", "origin_required"),
        ("https://accounts.google.com/signin", "blocked_host"),
    ] {
        let out = fill_secret_thrice(Some(url), None).await;
        assert_eq!(out[0], json!([code, true]), "{url}: {out}");
        assert_eq!(out[1]["filled"], true, "{url}: {out}");
        assert_eq!(out[1]["delivery"], "complete", "{url}: {out}");
        assert_eq!(
            out[1]["submission_diagnostics"]["schema_version"], 1,
            "{url}: {out}"
        );
        assert_eq!(
            out[2],
            json!(["credential_unavailable", true]),
            "{url}: {out}"
        );
    }
}

/// The refusals the headless browser helper gives before it touches the page (`unsupported_op`
/// from the host's helper gate, and the helper's own taint, masking-memory, deadline and parameter
/// checks) leave the one-use ref usable.
#[tokio::test]
async fn tab_fill_secret_helper_refusals_before_typing_keep_one_use_ref() {
    use goat2_contracts::screen_relay::ScreenTabRefusalReason as R;
    for reason in [
        R::UnsupportedOp,
        R::RedactionRefused,
        R::RedactionHistoryLost,
        R::Expired,
        R::ParamsNotAllowed,
    ] {
        let label = format!("{reason:?}");
        let out = fill_secret_thrice(None, Some(reason)).await;
        assert_eq!(out[0][1], json!(true), "{label}: {out}");
        assert_eq!(out[1]["filled"], true, "{label}: {out}");
        assert_eq!(out[1]["delivery"], "complete", "{label}: {out}");
        assert_eq!(
            out[1]["submission_diagnostics"]["schema_version"], 1,
            "{label}: {out}"
        );
        assert_eq!(
            out[2],
            json!(["credential_unavailable", true]),
            "{label}: {out}"
        );
    }
}

/// A desktop refusal that can follow the value being set in the page (a throwing input listener
/// reads as a field mismatch; DevTools, a closed page or a lost session after the call) spends the
/// ref: the page may already hold the value.
#[tokio::test]
async fn tab_fill_secret_refused_after_the_page_may_hold_the_value_spends_the_ref() {
    use goat2_contracts::screen_relay::ScreenTabRefusalReason as R;
    for (reason, code) in [
        (R::Unknown("field_mismatch".into()), "field_mismatch"),
        (R::DevtoolsOpen, "devtools_open"),
        (R::TabClosed, "tab_closed"),
        (R::Unavailable, "unavailable"),
    ] {
        let out = fill_secret_thrice_first_refused(reason).await;
        assert_eq!(out[0][0], json!(code), "{out}");
        assert_eq!(
            out[1],
            json!(["credential_unavailable", true]),
            "{code}: {out}"
        );
        assert_eq!(
            out[2],
            json!(["credential_unavailable", true]),
            "{code}: {out}"
        );
    }
}

/// A login or card fill the desktop answers with `delivery: "none"` spends the ref: the desktop
/// reports that same reply when a page listener threw after a field was already set, so the page
/// may hold the value. The receipt still says what the desktop reported.
#[tokio::test]
async fn tab_fill_login_answered_none_spends_the_ref() {
    use crate::secrets::{
        FileSecretStore, LedgerError, LedgerRequest, SecretRequestLedger, SecretRequests,
        system_clock,
    };
    use goat2_contracts::{
        RequestId, SecretRequest, SecretRequestAnswer, SecretRequestAnswerInput, SecretRequestKind,
        SecretRequestStatus, ThreadId,
    };

    struct MemLedger(std::sync::Mutex<std::collections::HashMap<String, SecretRequest>>);
    #[async_trait::async_trait]
    impl SecretRequestLedger for MemLedger {
        async fn load(
            &self,
            _thread_id: &ThreadId,
            request_id: &RequestId,
        ) -> Result<Option<LedgerRequest>, LedgerError> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .get(request_id.as_str())
                .cloned()
                .map(|request| LedgerRequest {
                    request,
                    asker_active: true,
                }))
        }
        async fn scope(&self, _thread_id: &ThreadId) -> Result<String, LedgerError> {
            Ok("proj-1".into())
        }
        async fn record(
            &self,
            _thread_id: &ThreadId,
            request: &SecretRequest,
        ) -> Result<(), LedgerError> {
            self.0
                .lock()
                .unwrap()
                .insert(request.request_id.as_str().to_owned(), request.clone());
            Ok(())
        }
    }

    let scratch = std::env::home_dir()
        .expect("home dir")
        .join(".cache/goat2/scratch/w2c");
    std::fs::create_dir_all(&scratch).unwrap();
    let dir = tempfile::tempdir_in(&scratch).unwrap();
    let store = Arc::new(FileSecretStore::open(dir.path()).unwrap());
    let ledger = Arc::new(MemLedger(std::sync::Mutex::new(
        std::collections::HashMap::new(),
    )));
    let secrets =
        Arc::new(SecretRequests::new(store, ledger.clone(), None, system_clock()).unwrap());
    let tid = ThreadId::new("t");
    ledger.0.lock().unwrap().insert(
        "req-login".to_owned(),
        SecretRequest {
            request_id: RequestId::from("req-login"),
            kind: SecretRequestKind::Login,
            label: "cred".into(),
            reason: "login".into(),
            placeholder: None,
            delivery: None,
            status: SecretRequestStatus::Pending,
            site_origin: Some("https://app.example".into()),
            requested_by: tid.clone(),
            device: None,
        },
    );
    secrets
        .answer(SecretRequestAnswerInput {
            thread_id: tid.clone(),
            request_id: RequestId::from("req-login"),
            answer: SecretRequestAnswer::SaveLogin {
                username: "canary-user".into(),
                password: "CANARY-NONE-PW-444".into(),
                authenticator_setup_key: None,
            },
        })
        .await
        .unwrap();
    let login_ref = secrets
        .saved_ref(&tid, &RequestId::from("req-login"))
        .unwrap();

    let relay = relay();
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Status { .. } => Some(ok(Some(
            json!({"url": "https://app.example/login", "title": "Login", "phase": "loaded"}),
        ))),
        ScreenTabRequest::FillLogin { .. } => {
            Some(ok(Some(json!({"filled": false, "delivery": "none"}))))
        }
        other => desktop(other),
    });
    let s = supervisor(&relay, None).with_secret_requests(Some(secrets.clone()));

    let res = cell(
        &s,
        "turn-none-login",
        "c-none-login",
        &format!(
            r#"
                const t = await screen.openTab({{url: 'https://app.example/login'}});
                const out = [];
                for (let i = 0; i < 2; i++) {{
                    try {{ out.push(await t.fillLogin('{}')); }}
                    catch (e) {{ out.push([e.code, e.nothingSent]); }}
                }}
                return out;
                "#,
            login_ref.as_str(),
        ),
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    let out = &res.frame["value"];
    assert_eq!(out[0]["filled"], false, "{}", res.frame);
    assert_eq!(out[0]["delivery"], "none", "{}", res.frame);
    assert_eq!(
        out[0]["submission_diagnostics"]["schema_version"], 1,
        "{}",
        res.frame
    );
    assert_eq!(
        out[1],
        json!(["credential_unavailable", true]),
        "{}",
        res.frame
    );
    assert!(!res.frame.to_string().contains("CANARY-NONE-PW-444"));
}

#[tokio::test]
async fn tab_upload_enforces_authorized_roots_and_o_nofollow_before_dispatch() {
    let workspace = tempfile::TempDir::new().unwrap();
    let outside = tempfile::TempDir::new().unwrap();
    let good_file = workspace.path().join("doc.txt");
    let outside_file = outside.path().join("secret.txt");
    std::fs::write(&good_file, "ok").unwrap();
    std::fs::write(&outside_file, "secret").unwrap();
    #[cfg(unix)]
    let symlink_escape = {
        let link = workspace.path().join("escape.txt");
        std::os::unix::fs::symlink(&outside_file, &link).unwrap();
        link
    };

    let uploaded_seen = Arc::new(std::sync::Mutex::new(Vec::<Vec<String>>::new()));
    let uploaded_seen_c = uploaded_seen.clone();
    let relay = relay();
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Upload { files, .. } => {
            uploaded_seen_c
                .lock()
                .unwrap()
                .push(files.iter().map(|f| f.as_str().to_owned()).collect());
            Some(ok(None))
        }
        other => desktop(other),
    });

    let mut initial_bindings = super::super::child::Bindings::default();
    initial_bindings.turn = "turn".to_owned();
    let bindings = std::sync::Mutex::new(initial_bindings);
    let images = std::sync::Mutex::new(Vec::new());
    let open_ctx = super::TabCallCtx {
        thread: "t",
        run_id: "run",
        turn_id: "turn",
        cell_id: "c",
        call_id: 1,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        return_bytes: 65_536,
        image_bytes: 2 * 1024 * 1024,
        cursor_phases: None,
        secret_requests: None,
        binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
        upload_roots: &[],
        site_notes: None,
        browser_policy: &crate::screen::browser_policy::AllowAllBrowserPolicy,
    };
    let (opened, _) = super::call(
        Some(relay.as_ref()),
        &open_ctx,
        super::TabMethod::Open,
        &json!({"method":"open_tab","args":[{"url":"https://example.test"}]}),
        &bindings,
        &images,
    )
    .await;
    let tab_ref = opened["result"]["v"]["targetRef"].clone();
    assert_eq!(tab_ref["kind"], "tab");

    // 1. Empty upload_roots fails closed even for a valid regular file
    let (denied_no_root, landed) = super::call(
        Some(relay.as_ref()),
        &open_ctx,
        super::TabMethod::Upload,
        &json!({"method":"tab_upload","targetRef":tab_ref,"args":[{"targetRef":tab_ref,"selector":"#f","files":[good_file.to_str().unwrap()]}]}),
        &bindings,
        &images,
    )
    .await;
    assert!(!landed);
    assert_eq!(denied_no_root["error"]["code"], "upload_path_not_allowed");

    let allowed_roots = vec![workspace.path().to_path_buf()];
    let scoped_ctx = super::TabCallCtx {
        upload_roots: &allowed_roots,
        ..open_ctx
    };

    // 2. Outside-root file is refused before touching TabPort
    let (denied_outside, landed) = super::call(
        Some(relay.as_ref()),
        &scoped_ctx,
        super::TabMethod::Upload,
        &json!({"method":"tab_upload","targetRef":tab_ref,"args":[{"targetRef":tab_ref,"selector":"#f","files":[outside_file.to_str().unwrap()]}]}),
        &bindings,
        &images,
    )
    .await;
    assert!(!landed);
    let told = &denied_outside["error"];
    assert_eq!(told["code"], "upload_path_not_allowed");
    assert_eq!(told["effectStarted"], false);
    let text = told.to_string();
    for part in [
        "home folder",
        "project folder",
        "ask the person",
        "real path",
    ] {
        assert!(text.contains(part), "{part:?} is missing from {text}");
    }
    // It names no folder of this computer and offers no way around the rule.
    for part in [
        workspace.path().to_str().unwrap(),
        outside.path().to_str().unwrap(),
        "copy",
        "Copy",
    ] {
        assert!(!text.contains(part), "{part:?} must not be in {text}");
    }
    // Neither answer tells whether a file exists.
    for (path, code) in [
        (
            outside.path().join("missing.txt"),
            "upload_path_not_allowed",
        ),
        (outside.path().join("id_rsa"), "invalid_argument"),
        (workspace.path().join("missing.txt"), "invalid_argument"),
        (workspace.path().join("../doc.txt"), "invalid_argument"),
        ("doc.txt".into(), "invalid_argument"),
    ] {
        let (denied, landed) = super::call(
            Some(relay.as_ref()),
            &scoped_ctx,
            super::TabMethod::Upload,
            &json!({"method":"tab_upload","targetRef":tab_ref,"args":[{"targetRef":tab_ref,"selector":"#f","files":[path.to_str().unwrap()]}]}),
            &bindings,
            &images,
        )
        .await;
        assert!(!landed);
        assert_eq!(denied["error"]["code"], code, "{path:?}");
    }

    // 3. Symlink escape inside root is refused via O_NOFOLLOW before touching TabPort
    #[cfg(unix)]
    {
        let (denied_symlink, landed) = super::call(
            Some(relay.as_ref()),
            &scoped_ctx,
            super::TabMethod::Upload,
            &json!({"method":"tab_upload","targetRef":tab_ref,"args":[{"targetRef":tab_ref,"selector":"#f","files":[symlink_escape.to_str().unwrap()]}]}),
            &bindings,
            &images,
        )
        .await;
        assert!(!landed);
        assert_eq!(denied_symlink["error"]["code"], "invalid_argument");
    }

    assert!(
        uploaded_seen.lock().unwrap().is_empty(),
        "refused upload paths must never reach TabPort"
    );

    // 4. Valid regular file strictly inside upload_roots succeeds and sends an immutable staged
    // copy (immune to subsequent workspace TOCTOU swaps) preserving filename and bytes.
    let (allowed, _) = super::call(
        Some(relay.as_ref()),
        &scoped_ctx,
        super::TabMethod::Upload,
        &json!({"method":"tab_upload","targetRef":tab_ref,"args":[{"targetRef":tab_ref,"selector":"#f","files":[good_file.to_str().unwrap()]}]}),
        &bindings,
        &images,
    )
    .await;
    assert!(
        allowed.get("error").is_none(),
        "unexpected error: {allowed}"
    );
    // Swap the workspace file to a symlink to outside_file right after upload dispatch;
    // the staged path passed to TabPort must still contain the original authorized bytes.
    std::fs::remove_file(&good_file).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside_file, &good_file).unwrap();
    let seen = uploaded_seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].len(), 1);
    let staged_path = std::path::Path::new(&seen[0][0]);
    assert_eq!(
        staged_path.file_name().and_then(|s| s.to_str()),
        Some("doc.txt")
    );
    assert_eq!(std::fs::read_to_string(staged_path).unwrap(), "ok");
    assert_ne!(staged_path, std::fs::canonicalize(&outside_file).unwrap());
}

#[tokio::test]
async fn site_notes_deliver_once_on_tab_bind_observe_read_status_and_keep_desktop_note() {
    use crate::screen::site_notes::SiteNotesStore;

    let relay = relay();
    let store = Arc::new(SiteNotesStore::new());
    for (origin, text) in [
        ("https://next.example", "next origin procedure"),
        ("https://read.example", "read origin procedure"),
        ("https://status.example", "status origin procedure"),
    ] {
        store.record_visit("seed-thread", origin);
        store.write_agent("seed-thread", origin, text).unwrap();
    }

    let _desktop = FakeDesktop::attach(&relay, |req| match req {
        ScreenTabRequest::Open { url } => Some(ScreenTabOutcome::Ok {
            tab_ref: Some(tab("env:t", "tab-1", 1)),
            value: ScreenRelayValue::new(json!({ "url": url.as_str() })),
            truncated: false,
            receipt: None,
        }),
        ScreenTabRequest::SelectTab { tab_id, .. } => {
            let id = tab_id.as_ref().map(|t| t.as_str()).unwrap_or("tab-2");
            if id == "tab-desktop-note" {
                Some(ScreenTabOutcome::Ok {
                    tab_ref: Some(tab("env:t", "tab-desktop-note", 1)),
                    value: ScreenRelayValue::new(json!({
                        "tab": {"tabId": "tab-desktop-note", "url": "https://github.com/custom"},
                        "siteNote": "explicit desktop site note"
                    })),
                    truncated: false,
                    receipt: None,
                })
            } else {
                Some(ScreenTabOutcome::Ok {
                    tab_ref: Some(tab("env:t", "tab-2", 1)),
                    value: ScreenRelayValue::new(json!({
                        "owner": "agent",
                        "url": "https://github.com/selected"
                    })),
                    truncated: false,
                    receipt: None,
                })
            }
        }
        ScreenTabRequest::Navigate { .. } => Some(ok(Some(json!({
            "url": "https://next.example/page"
        })))),
        ScreenTabRequest::Observe { .. } => Some(ok(Some(json!({
            "version": 1,
            "url": "https://next.example/page",
            "title": "Next",
            "surfaceGeneration": 2,
            "elements": [],
            "truncated": false,
            "omitted": {"total": 0, "byReason": {}}
        })))),
        ScreenTabRequest::ReadPage { .. } => Some(ok(Some(json!({
            "url": "https://read.example/article",
            "text": "body"
        })))),
        ScreenTabRequest::Status { .. } => Some(ok(Some(json!({
            "url": "https://status.example/home",
            "title": "Status",
            "navPhase": "loaded"
        })))),
        other => desktop(other),
    });

    let s = supervisor(&relay, None).with_site_notes(Some(store.clone()));

    // 1. openTab delivers the GitHub seed note once; second select_tab on same origin gets none;
    //    explicit desktop-supplied siteNote is never clobbered.
    //    goto + observe / read / status each deliver their new origin's note into tab.note once.
    let r1 = cell(
        &s,
        "turn-notes",
        "n1",
        "const t1 = await screen.openTab({url: 'https://github.com/org/repo'}); \
             const openNote = t1.note ?? null; \
             const t2 = await screen.tab('tab-2'); \
             const secondSameOrigin = t2.note ?? null; \
             const t3 = await screen.tab('tab-desktop-note'); \
             const desktopNote = t3.note ?? null; \
             await t1.goto('https://next.example/page'); \
             await t1.observe(); \
             const afterObserve = t1.note ?? null; \
             await t1.read(); \
             const afterRead = t1.note ?? null; \
             await t1.status(); \
             const afterStatus = t1.note ?? null; \
             return { openNote, secondSameOrigin, desktopNote, afterObserve, afterRead, afterStatus };",
    )
    .await;
    assert_eq!(r1.frame["status"], json!("completed"), "{}", r1.frame);
    let val = &r1.frame["value"];
    assert!(
        val["openNote"]
            .as_str()
            .is_some_and(|s| s.contains("Site notes for https://github.com")
                && s.contains("Search repositories")),
        "openNote={}",
        val["openNote"]
    );
    assert!(
        val["secondSameOrigin"].is_null(),
        "same origin must deliver once: {}",
        val["secondSameOrigin"]
    );
    assert_eq!(val["desktopNote"], json!("explicit desktop site note"));
    assert!(
        val["afterObserve"]
            .as_str()
            .is_some_and(|s| s.contains("next origin procedure")),
        "afterObserve={}",
        val["afterObserve"]
    );
    assert!(
        val["afterRead"]
            .as_str()
            .is_some_and(|s| s.contains("read origin procedure")),
        "afterRead={}",
        val["afterRead"]
    );
    assert!(
        val["afterStatus"]
            .as_str()
            .is_some_and(|s| s.contains("status origin procedure")),
        "afterStatus={}",
        val["afterStatus"]
    );

    // Thread "t" touched all visited origins, allowing write_agent.
    assert!(store.has_touched("t", "https://github.com"));
    assert!(store.has_touched("t", "https://next.example"));
    assert!(store.has_touched("t", "https://read.example"));
    assert!(store.has_touched("t", "https://status.example"));
    store
        .write_agent("t", "https://next.example", "updated by agent")
        .unwrap();

    // A second cell on the same thread gets no repeat delivery for https://next.example.
    let r2 = cell(
        &s,
        "turn-notes",
        "n2",
        "const t = await screen.openTab({url: 'https://next.example/other'}); return t.note ?? null;",
    )
    .await;
    assert_eq!(r2.frame["value"], Value::Null, "{}", r2.frame);
}

#[tokio::test]
async fn site_notes_omitted_when_return_budget_too_small_and_delivered_later() {
    use crate::screen::site_notes::SiteNotesStore;

    let store = Arc::new(SiteNotesStore::new());
    store.record_visit("seed-thread", "https://tight.example");
    store
        .write_agent("seed-thread", "https://tight.example", &"x".repeat(400))
        .unwrap();

    let relay = relay();
    let _desktop = FakeDesktop::attach(&relay, |req| match req {
        ScreenTabRequest::Open { url } => Some(ScreenTabOutcome::Ok {
            tab_ref: Some(tab("env:t", "tab-tight", 1)),
            value: ScreenRelayValue::new(json!({ "url": url.as_str() })),
            truncated: false,
            receipt: None,
        }),
        ScreenTabRequest::Status { .. } => Some(ok(Some(json!({
            "url": "https://tight.example/page",
            "title": "Tight",
            "navPhase": "loaded"
        })))),
        other => desktop(other),
    });

    let mut bindings_inner = crate::screen::child::Bindings::default();
    bindings_inner.turn = "turn-tight".to_owned();
    let tabs = std::sync::Mutex::new(bindings_inner);
    let images = std::sync::Mutex::new(Vec::new());
    // Budget large enough for open_tab's {targetRef, tab} (~220 bytes), too small for the 400+ byte siteNote.
    let open_ctx = super::TabCallCtx {
        thread: "t",
        run_id: "r",
        turn_id: "turn-tight",
        cell_id: "c1",
        call_id: 1,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        return_bytes: 320,
        image_bytes: 1_048_576,
        cursor_phases: None,
        secret_requests: None,
        binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
        upload_roots: &[],
        site_notes: Some(store.as_ref()),
        browser_policy: &crate::screen::browser_policy::AllowAllBrowserPolicy,
    };
    let open_frame = json!({
        "method": "open_tab",
        "args": [{"url": "https://tight.example/page"}]
    });
    let (open_body, _effecting) = super::call(
        Some(relay.as_ref()),
        &open_ctx,
        super::TabMethod::Open,
        &open_frame,
        &tabs,
        &images,
    )
    .await;
    assert!(
        open_body.get("result").is_some(),
        "open_tab must succeed by omitting oversized siteNote: {open_body}"
    );
    assert!(
        open_body["result"]["v"].get("siteNote").is_none(),
        "siteNote must be stripped when over return_bytes: {open_body}"
    );
    let target_ref = open_body["result"]["v"]["targetRef"].clone();

    // A later status() with generous return_bytes must still receive the undelivered siteNote.
    let status_ctx = super::TabCallCtx {
        thread: "t",
        run_id: "r",
        turn_id: "turn-tight",
        cell_id: "c2",
        call_id: 2,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        return_bytes: 4_096,
        image_bytes: 1_048_576,
        cursor_phases: None,
        secret_requests: None,
        binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
        upload_roots: &[],
        site_notes: Some(store.as_ref()),
        browser_policy: &crate::screen::browser_policy::AllowAllBrowserPolicy,
    };
    let status_frame = json!({
        "method": "tab_status",
        "targetRef": target_ref,
        "args": [{"targetRef": target_ref}]
    });
    let (status_body, _) = super::call(
        Some(relay.as_ref()),
        &status_ctx,
        super::TabMethod::Status,
        &status_frame,
        &tabs,
        &images,
    )
    .await;
    assert!(
        status_body["result"]["v"]["siteNote"]
            .as_str()
            .is_some_and(|s| s.contains("Site notes for https://tight.example")),
        "siteNote must still deliver on later call: {status_body}"
    );
}

#[tokio::test]
async fn site_notes_unverified_open_does_not_touch_while_desktop_sitenote_with_verified_url_does() {
    use crate::screen::site_notes::SiteNotesStore;

    let store = Arc::new(SiteNotesStore::new());
    let relay = relay();
    let _desktop = FakeDesktop::attach(&relay, |req| match req {
        // Unverified open: desktop omits tab.url completely and status is unavailable.
        ScreenTabRequest::Open { .. } => Some(ScreenTabOutcome::Ok {
            tab_ref: Some(tab("env:t", "tab-no-url", 1)),
            value: None,
            truncated: false,
            receipt: None,
        }),
        ScreenTabRequest::Status { .. } => Some(ScreenTabOutcome::Refused {
            reason: goat2_contracts::screen_relay::ScreenTabRefusalReason::Unavailable,
            receipt: None,
            diagnostic: None,
        }),
        // Desktop supplies explicit siteNote AND verified tab.url.
        ScreenTabRequest::SelectTab { .. } => Some(ScreenTabOutcome::Ok {
            tab_ref: Some(tab("env:t", "tab-desktop-verified", 1)),
            value: ScreenRelayValue::new(json!({
                "tab": {"tabId": "tab-desktop-verified", "url": "https://verified-desktop.example/home"},
                "siteNote": "explicit desktop note"
            })),
            truncated: false,
            receipt: None,
        }),
        other => desktop(other),
    });

    let s = supervisor(&relay, None).with_site_notes(Some(store.clone()));
    let r = cell(
        &s,
        "turn-verified",
        "v1",
        "const t1 = await screen.openTab({url: 'https://github.com/org/repo'}); \
             const t2 = await screen.tab('tab-desktop-verified'); \
             return { openNote: t1.note ?? null, desktopNote: t2.note ?? null };",
    )
    .await;
    assert_eq!(r.frame["status"], json!("completed"), "{}", r.frame);
    assert!(
        r.frame["value"]["openNote"].is_null(),
        "open without verified desktop url must not deliver siteNote: {}",
        r.frame["value"]
    );
    assert!(
        !store.has_touched("t", "https://github.com"),
        "open without verified desktop url must not mark requested origin as touched"
    );
    assert_eq!(
        r.frame["value"]["desktopNote"],
        json!("explicit desktop note")
    );
    assert!(
        store.has_touched("t", "https://verified-desktop.example"),
        "desktop-supplied siteNote with verified url must still record origin touch"
    );
}

#[tokio::test]
async fn site_notes_read_and_write_via_tab_methods_enforce_touch_secrets_and_unavailable() {
    use crate::screen::site_notes::SiteNotesStore;

    let store = Arc::new(SiteNotesStore::new());
    let relay = relay();
    let _desktop = FakeDesktop::attach(&relay, |req| match req {
        ScreenTabRequest::Open { url } => Some(ScreenTabOutcome::Ok {
            tab_ref: Some(tab("env:t", "tab-rw", 1)),
            value: ScreenRelayValue::new(json!({ "url": url.as_str() })),
            truncated: false,
            receipt: None,
        }),
        ScreenTabRequest::Navigate { url, .. } => Some(ok(Some(json!({
            "url": url.as_str()
        })))),
        other => desktop(other),
    });

    let s = supervisor(&relay, None).with_site_notes(Some(store.clone()));
    let r = cell(
        &s,
        "turn-rw",
        "rw1",
        "const t = await screen.openTab({url: 'https://github.com/org/repo'}); \
             const seedRead = await t.readSiteNote(); \
             await t.goto('https://alpha.example/docs'); \
             const emptyRead = await t.readSiteNote(); \
             const writeRes = await t.writeSiteNote('Use search filters.'); \
             const updatedNote = t.note ?? null; \
             const afterRead = await t.readSiteNote(); \
             const ghRead = await t.readSiteNote('https://github.com/other'); \
             let untouchedReadErr = null; \
             try { await t.readSiteNote('https://never-opened.example'); } catch (e) { untouchedReadErr = { code: e.code, message: e.message }; } \
             let untouchedWriteErr = null; \
             try { await t.writeSiteNote('guide', 'https://never-opened.example'); } catch (e) { untouchedWriteErr = { code: e.code, message: e.message }; } \
             let secretErr = null; \
             try { await t.writeSiteNote('password is hunter2'); } catch (e) { secretErr = { code: e.code, message: e.message }; } \
             await t.writeSiteNote('Cross-origin github note', 'https://github.com'); \
             const noteAfterCrossWrite = t.note ?? null; \
             return { seedRead, emptyRead, writeRes, updatedNote, afterRead, ghRead, untouchedReadErr, untouchedWriteErr, secretErr, noteAfterCrossWrite };",
    )
    .await;
    assert_eq!(r.frame["status"], json!("completed"), "{}", r.frame);
    let v = &r.frame["value"];
    assert_eq!(v["seedRead"]["note"]["author"], json!("seed"));
    assert!(v["emptyRead"]["note"].is_null(), "{}", v["emptyRead"]);
    assert_eq!(v["writeRes"]["ok"], json!(true));
    assert!(
        v["updatedNote"]
            .as_str()
            .is_some_and(|s| s.contains("Use search filters.")),
        "{}",
        v["updatedNote"]
    );
    assert_eq!(v["afterRead"]["note"]["text"], json!("Use search filters."));
    assert_eq!(v["afterRead"]["note"]["author"], json!("agent"));
    assert_eq!(v["ghRead"]["note"]["author"], json!("seed"));
    assert_eq!(v["untouchedReadErr"]["code"], json!("invalid_argument"));
    assert_eq!(v["untouchedWriteErr"]["code"], json!("invalid_argument"));
    assert_eq!(v["secretErr"]["code"], json!("invalid_argument"));
    assert!(
        v["secretErr"]["message"]
            .as_str()
            .is_some_and(|m| m.contains("fillSecret") && m.contains("handoff.create")),
        "{}",
        v["secretErr"]
    );
    assert_eq!(v["noteAfterCrossWrite"], v["updatedNote"]);

    // Read-only degraded store still passively delivers static seeds on open, but fails
    // closed on BOTH explicit readSiteNote() and writeSiteNote() with storage_unavailable.
    let degraded = Arc::new(SiteNotesStore::unavailable("sqlite open denied"));
    let s_degraded = supervisor(&relay, None).with_site_notes(Some(degraded));
    let r_degraded = cell(
        &s_degraded,
        "turn-degraded",
        "d1",
        "const t = await screen.openTab({url: 'https://github.com/org/repo'}); \
             let readErr = null; \
             try { await t.readSiteNote(); } catch (e) { readErr = e.code; } \
             let err = null; \
             try { await t.writeSiteNote('cannot persist'); } catch (e) { err = e.code; } \
             return { passiveNote: t.note ?? null, readErr, err };",
    )
    .await;
    assert_eq!(
        r_degraded.frame["status"],
        json!("completed"),
        "{}",
        r_degraded.frame
    );
    assert!(
        r_degraded.frame["value"]["passiveNote"]
            .as_str()
            .is_some_and(|s| s.contains("Search repositories")),
        "{}",
        r_degraded.frame["value"]
    );
    assert_eq!(
        r_degraded.frame["value"]["readErr"],
        json!("storage_unavailable")
    );
    assert_eq!(
        r_degraded.frame["value"]["err"],
        json!("storage_unavailable")
    );
}

#[tokio::test]
async fn site_notes_open_without_url_queries_verified_status_and_tracks_redirect_origin() {
    use crate::screen::site_notes::SiteNotesStore;

    let store = Arc::new(SiteNotesStore::new());
    let relay = relay();
    let _desktop = FakeDesktop::attach(&relay, |req| match req {
        // Matches real desktop ScreenRelay.ts:191: open returns { kind: "ok", tabRef } without url.
        ScreenTabRequest::Open { .. } => Some(ScreenTabOutcome::Ok {
            tab_ref: Some(tab("env:t", "tab-redirect", 1)),
            value: None,
            truncated: false,
            receipt: None,
        }),
        ScreenTabRequest::Status { .. } => Some(ok(Some(json!({
            "url": "https://github.com/org/repo",
            "title": "GitHub",
            "navPhase": "loaded"
        })))),
        other => desktop(other),
    });

    let s = supervisor(&relay, None).with_site_notes(Some(store.clone()));
    let r = cell(
        &s,
        "turn-redirect",
        "rd1",
        "const t = await screen.openTab({url: 'http://example.test/start'}); \
             const openNote = t.note ?? null; \
             const readRes = await t.readSiteNote(); \
             const writeRes = await t.writeSiteNote('Redirected origin guide'); \
             const updatedNote = t.note ?? null; \
             return { openNote, readRes, writeRes, updatedNote };",
    )
    .await;
    assert_eq!(r.frame["status"], json!("completed"), "{}", r.frame);
    let v = &r.frame["value"];
    assert!(
        v["openNote"]
            .as_str()
            .is_some_and(|s| s.contains("Site notes for https://github.com")
                && s.contains("Search repositories")),
        "expected redirected github seed on openTab: {}",
        v["openNote"]
    );
    assert_eq!(v["readRes"]["note"]["origin"], json!("https://github.com"));
    assert_eq!(v["readRes"]["note"]["author"], json!("seed"));
    assert_eq!(v["writeRes"]["ok"], json!(true));
    assert_eq!(v["writeRes"]["origin"], json!("https://github.com"));
    assert!(
        v["updatedNote"]
            .as_str()
            .is_some_and(|s| s.contains("Redirected origin guide")),
        "{}",
        v["updatedNote"]
    );
    assert!(store.has_touched("t", "https://github.com"));
    assert!(
        !store.has_touched("t", "http://example.test"),
        "requested URL before redirect must never be marked touched"
    );

    // If `status` returns a non-http(s) URL (e.g. `about:blank`), keep the opened tab cleanly
    // without forging an unverified URL or marking any origin touched.
    let relay_blank = self::relay();
    let _desktop_blank = FakeDesktop::attach(&relay_blank, |req| match req {
        ScreenTabRequest::Open { .. } => Some(ScreenTabOutcome::Ok {
            tab_ref: Some(tab("env:t", "tab-blank", 1)),
            value: None,
            truncated: false,
            receipt: None,
        }),
        ScreenTabRequest::Status { .. } => Some(ok(Some(json!({
            "url": "about:blank",
            "navPhase": "loaded"
        })))),
        other => desktop(other),
    });
    let store_blank = Arc::new(SiteNotesStore::new());
    let s_blank = supervisor(&relay_blank, None).with_site_notes(Some(store_blank.clone()));
    let r_blank = cell(
        &s_blank,
        "turn-blank",
        "b1",
        "const t = await screen.openTab({url: 'https://github.com/org/repo'}); \
             let readErr = null; \
             try { await t.readSiteNote(); } catch (e) { readErr = e.code; } \
             return { tabId: t.tabId, note: t.note ?? null, readErr };",
    )
    .await;
    assert_eq!(
        r_blank.frame["status"],
        json!("completed"),
        "{}",
        r_blank.frame
    );
    assert_eq!(r_blank.frame["value"]["tabId"], json!("tab-blank"));
    assert!(r_blank.frame["value"]["note"].is_null());
    assert_eq!(r_blank.frame["value"]["readErr"], json!("invalid_argument"));
    assert!(!store_blank.has_touched("t", "https://github.com"));
}

#[tokio::test]
async fn site_notes_write_marks_landed_and_preserves_possible_commit_on_small_budget() {
    use crate::screen::site_notes::SiteNotesStore;

    let store = Arc::new(SiteNotesStore::new());
    let relay = relay();
    let _desktop = FakeDesktop::attach(&relay, |req| match req {
        ScreenTabRequest::Open { url } => Some(ScreenTabOutcome::Ok {
            tab_ref: Some(tab("env:t", "tab-landed", 1)),
            value: ScreenRelayValue::new(json!({ "url": url.as_str() })),
            truncated: false,
            receipt: None,
        }),
        other => desktop(other),
    });

    let s = supervisor(&relay, None).with_site_notes(Some(store.clone()));
    let r = cell(
        &s,
        "turn-landed",
        "l1",
        "const t = await screen.openTab({url: 'https://landed.example/home'}); \
             await t.writeSiteNote('persisted guidance'); \
             let errCode = null; \
             let errEffectStarted = null; \
             try { await t.writeSiteNote('password is hunter2'); } catch (e) { errCode = e.code; errEffectStarted = e.effectStarted; } \
             return { errCode, errEffectStarted };",
    )
    .await;
    assert_eq!(r.frame["status"], json!("completed"), "{}", r.frame);
    assert_eq!(r.frame["value"]["errCode"], json!("invalid_argument"));
    assert_eq!(r.frame["value"]["errEffectStarted"], json!(false));
    // open_tab (call 1) and committed write_site_note (call 2) are both landed;
    // refused secret write (call 3) is NOT landed.
    assert_eq!(r.possibly_landed_call_ids, vec![1, 2]);

    // Tiny return_bytes after commit must return possibly_landed (effectStarted = true) and may_have_landed = true.
    let mut bindings_inner = crate::screen::child::Bindings::default();
    bindings_inner.turn = "turn-tight-write".to_owned();
    let tabs = std::sync::Mutex::new(bindings_inner);
    let images = std::sync::Mutex::new(Vec::new());
    let open_ctx = super::TabCallCtx {
        thread: "t",
        run_id: "r",
        turn_id: "turn-tight-write",
        cell_id: "cw1",
        call_id: 1,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        return_bytes: 4_096,
        image_bytes: 1_048_576,
        cursor_phases: None,
        secret_requests: None,
        binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
        upload_roots: &[],
        site_notes: Some(store.as_ref()),
        browser_policy: &crate::screen::browser_policy::AllowAllBrowserPolicy,
    };
    let open_reply = super::call_with_delivery(
        Some(relay.as_ref()),
        &open_ctx,
        super::TabMethod::Open,
        &json!({"method": "open_tab", "args": [{"url": "https://tiny-reply.example/page"}]}),
        &tabs,
        &images,
        super::TabClipboardPaste::NotPaste,
    )
    .await;
    let target_ref = open_reply.body["result"]["v"]["targetRef"].clone();

    let tiny_write_ctx = super::TabCallCtx {
        return_bytes: 16,
        call_id: 2,
        cell_id: "cw2",
        ..open_ctx
    };
    let write_reply = super::call_with_delivery(
        Some(relay.as_ref()),
        &tiny_write_ctx,
        super::TabMethod::WriteSiteNote,
        &json!({
            "method": "write_site_note",
            "targetRef": target_ref,
            "args": [{"targetRef": target_ref, "text": "saved despite tiny reply cap"}]
        }),
        &tabs,
        &images,
        super::TabClipboardPaste::NotPaste,
    )
    .await;
    assert!(
        write_reply.may_have_landed,
        "committed write with oversized reply must keep may_have_landed=true: {}",
        write_reply.body
    );
    assert_eq!(write_reply.body["error"]["code"], json!("reply_too_large"));
    assert_eq!(write_reply.body["error"]["effectStarted"], json!(true));
    assert_eq!(
        write_reply.body["error"]["safety"]["possibleCommit"],
        json!(true)
    );
    assert_eq!(
        store.note_for("https://tiny-reply.example").map(|n| n.text),
        Some("saved despite tiny reply cap".to_owned())
    );
}

#[tokio::test]
async fn df804_list_tabs_fast_fails_within_bounded_timeout_instead_of_hanging_30s() {
    tokio::time::pause();
    let relay = relay();
    // Fake desktop that accepts list_tabs frames (written = true) but never answers.
    let _desktop = FakeDesktop::attach(&relay, |_request| None);
    let mut bindings_inner = crate::screen::child::Bindings::default();
    bindings_inner.turn = "turn-df804".to_owned();
    let tabs = std::sync::Mutex::new(bindings_inner);
    let images = std::sync::Mutex::new(Vec::new());
    let start = tokio::time::Instant::now();
    let ctx = super::TabCallCtx {
        thread: "t",
        run_id: "r1",
        turn_id: "turn-df804",
        cell_id: "c1",
        call_id: 1,
        deadline: start + std::time::Duration::from_secs(30),
        return_bytes: 16_384,
        image_bytes: 1_048_576,
        cursor_phases: None,
        secret_requests: None,
        binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
        upload_roots: &[],
        site_notes: None,
        browser_policy: &crate::screen::browser_policy::AllowAllBrowserPolicy,
    };
    let (body, may_have_landed) = super::call(
        Some(relay.as_ref()),
        &ctx,
        super::TabMethod::ListTabs,
        &json!({"method": "list_tabs", "args": [{}]}),
        &tabs,
        &images,
    )
    .await;
    let elapsed = start.elapsed();
    assert!(!may_have_landed);
    assert_eq!(body["error"]["code"], json!("no_answer"));
    assert_eq!(body["error"]["effectStarted"], json!(false));
    assert!(
        elapsed < std::time::Duration::from_secs(15),
        "list_tabs must fast-fail well before 30s outer deadline, took {elapsed:?}"
    );
}

#[tokio::test]
async fn df804_list_tabs_recovers_on_retry_after_transient_relay_stall() {
    tokio::time::pause();
    let relay = relay();
    let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let attempts_cb = attempts.clone();
    // First list_tabs attempt hangs (returns None -> times out at bounded attempt timeout);
    // second attempt succeeds cleanly and returns the tab list.
    let _desktop = FakeDesktop::attach(&relay, move |request| match request {
        ScreenTabRequest::ListTabs {} => {
            if attempts_cb.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                None
            } else {
                Some(ok(Some(
                    json!({"tabs": [{"tabId": "tab-recovered", "url": "https://example.test/"}]}),
                )))
            }
        }
        _ => None,
    });
    let mut bindings_inner = crate::screen::child::Bindings::default();
    bindings_inner.turn = "turn-df804-retry".to_owned();
    let tabs = std::sync::Mutex::new(bindings_inner);
    let images = std::sync::Mutex::new(Vec::new());
    let start = tokio::time::Instant::now();
    let ctx = super::TabCallCtx {
        thread: "t",
        run_id: "r1",
        turn_id: "turn-df804-retry",
        cell_id: "c1",
        call_id: 1,
        deadline: start + std::time::Duration::from_secs(30),
        return_bytes: 16_384,
        image_bytes: 1_048_576,
        cursor_phases: None,
        secret_requests: None,
        binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
        upload_roots: &[],
        site_notes: None,
        browser_policy: &crate::screen::browser_policy::AllowAllBrowserPolicy,
    };
    let (body, may_have_landed) = super::call(
        Some(relay.as_ref()),
        &ctx,
        super::TabMethod::ListTabs,
        &json!({"method": "list_tabs", "args": [{}]}),
        &tabs,
        &images,
    )
    .await;
    assert!(!may_have_landed);
    assert_eq!(
        body["result"]["v"]["tabs"][0]["tabId"],
        json!("tab-recovered"),
        "list_tabs should recover on retry: {body}"
    );
    assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert!(start.elapsed() < std::time::Duration::from_secs(15));
}

#[tokio::test]
async fn redaction_refusal_next_steps_never_loop_back_to_observe() {
    use goat2_contracts::screen_relay::ScreenTabRefusalReason;

    for (reason, expected_code) in [
        (
            ScreenTabRefusalReason::RedactionRefused,
            "redaction_refused",
        ),
        (
            ScreenTabRefusalReason::RedactionHistoryLost,
            "redaction_history_lost",
        ),
    ] {
        let reason_clone = reason.clone();
        let relay = relay();
        let _desk = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::Observe { .. } => Some(ScreenTabOutcome::Refused {
                reason: reason_clone.clone(),
                receipt: None,
                diagnostic: None,
            }),
            other => desktop(other),
        });
        let s = supervisor(&relay, None);
        let res = cell(
            &s,
            "turn-redact-step",
            &format!("cell-{expected_code}"),
            "const t = await screen.openTab({url:'https://example.test/'}); \
                 try { await t.observe(); return { ok: true }; } \
                 catch (e) { return { code: e.code, nothingSent: e.nothingSent, nextStep: e.nextStep }; }",
        )
        .await;
        assert_eq!(res.frame["status"], json!("completed"), "{}", res.frame);
        assert_eq!(res.frame["value"]["code"], json!(expected_code));
        assert_eq!(res.frame["value"]["nothingSent"], json!(true));
        let next_step = res.frame["value"]["nextStep"]
            .as_str()
            .expect("nextStep string");
        assert!(
            !next_step.contains("observe()"),
            "{expected_code} nextStep must never loop back to observe(): {next_step}"
        );
        assert!(
            next_step.to_ascii_lowercase().contains("sensitive")
                || next_step.to_ascii_lowercase().contains("redaction"),
            "{expected_code} nextStep should explain redaction/sensitive recovery: {next_step}"
        );
    }
}

/// The cell that asked for a screenshot can read why it was refused, and earlier screenshots of a cell that then
/// fails are kept for its answer.
#[tokio::test]
async fn a_refused_screenshot_tells_the_cell_why_in_fixed_words() {
    use goat2_contracts::screen_relay::{ScreenTabRefusalDiagnostic, ScreenTabRefusalReason};

    let told = json!({"rule": "mask_moved", "category": "sensitive_field", "phase": "verify", "elementRole": "field", "frameKind": "top"});
    let diagnostic: ScreenTabRefusalDiagnostic = serde_json::from_value(told.clone()).unwrap();
    let relay = relay();
    let _desk = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Screenshot { .. } => Some(ScreenTabOutcome::Refused {
            reason: ScreenTabRefusalReason::RedactionRefused,
            receipt: None,
            diagnostic: Some(diagnostic),
        }),
        other => desktop(other),
    });
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-refused-why",
        "cell-refused-why",
        "const t = await screen.openTab({url:'https://example.test/'}); \
             try { await t.screenshot(); return { ok: true }; } \
             catch (e) { return { code: e.code, nothingSent: e.nothingSent, why: e.detail?.diagnostic, nextStep: e.nextStep }; }",
    )
    .await;
    let value = &res.frame["value"];
    assert_eq!(value["code"], json!("redaction_refused"), "{}", res.frame);
    assert_eq!(value["nothingSent"], json!(true));
    assert_eq!(value["why"], told);
    assert!(
        value["nextStep"].as_str().unwrap().contains("settles"),
        "{value}"
    );
}

#[tokio::test]
async fn post_evaluate_unknown_preserves_evaluation_failed_and_redaction_codes_with_possible_commit()
 {
    use goat2_contracts::screen_relay::{ScreenTabRefusalReason, ScreenTabUnknownReason};

    // 1. Parse-time SyntaxError refusal keeps nothingSent = true (may_have_landed = false).
    {
        let relay = relay();
        let syntax_reason: ScreenTabRefusalReason =
            serde_json::from_value(json!("evaluation_failed")).expect("open enum");
        let _desk = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::Evaluate { .. } => Some(ScreenTabOutcome::Refused {
                reason: syntax_reason.clone(),
                receipt: None,
                diagnostic: None,
            }),
            other => desktop(other),
        });
        let s = supervisor(&relay, None);
        let res = cell(
            &s,
            "turn-eval-p1",
            "cell-eval-syntax",
            "const t = await screen.openTab({url:'https://example.test/'}); \
                 try { await t.evaluate('const x = ;'); return { ok: true }; } \
                 catch (e) { return { code: e.code, nothingSent: e.nothingSent }; }",
        )
        .await;
        assert_eq!(res.frame["status"], json!("completed"), "{}", res.frame);
        assert_eq!(res.frame["value"]["code"], json!("evaluation_failed"));
        assert_eq!(res.frame["value"]["nothingSent"], json!(true));
    }

    // 2. Post-execution unknown reasons preserve exact code AND nothingSent = false (effectStarted / possibleCommit = true).
    for reason_str in [
        "evaluation_failed",
        "redaction_refused",
        "redaction_history_lost",
    ] {
        let relay = relay();
        let reason: ScreenTabUnknownReason =
            serde_json::from_value(json!(reason_str)).expect("open enum");
        let _desk = FakeDesktop::attach(&relay, move |req| match req {
            ScreenTabRequest::Evaluate { .. } => Some(ScreenTabOutcome::Unknown {
                reason: reason.clone(),
            }),
            other => desktop(other),
        });
        let s = supervisor(&relay, None);
        let res = cell(
            &s,
            "turn-eval-p1",
            &format!("cell-eval-unknown-{reason_str}"),
            "const t = await screen.openTab({url:'https://example.test/'}); \
                 try { await t.evaluate('submitOrder(); return x;'); return { ok: true }; } \
                 catch (e) { return { code: e.code, nothingSent: e.nothingSent, nextStep: e.nextStep }; }",
        )
        .await;
        assert_eq!(res.frame["status"], json!("completed"), "{}", res.frame);
        assert_eq!(
            res.frame["value"]["code"],
            json!(reason_str),
            "{}",
            res.frame
        );
        assert_eq!(
            res.frame["value"]["nothingSent"],
            json!(false),
            "{reason_str} after evaluate must NOT claim nothingSent: {}",
            res.frame
        );
    }
}

#[tokio::test]
async fn tab_observe_selector_diff_scroll_coords_drag_path_and_over_16_calls_in_one_cell() {
    use goat2_contracts::screen_relay::{
        ScreenTabCoordinateSpace, ScreenTabPoint, ScreenTabTarget,
    };
    let relay = relay();
    let captured_observe = Arc::new(std::sync::Mutex::new(Vec::<Option<String>>::new()));
    let captured_scroll = Arc::new(std::sync::Mutex::new(Vec::<(
        Option<ScreenTabTarget>,
        Option<i32>,
        Option<i32>,
    )>::new()));
    let captured_drag = Arc::new(std::sync::Mutex::new(Vec::<(
        ScreenTabTarget,
        ScreenTabTarget,
    )>::new()));
    let obs_step = Arc::new(std::sync::atomic::AtomicUsize::new(0));

    let obs_c = captured_observe.clone();
    let scr_c = captured_scroll.clone();
    let drg_c = captured_drag.clone();
    let step_c = obs_step.clone();

    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Observe { scope, .. } => {
            obs_c
                .lock()
                .unwrap()
                .push(scope.as_ref().map(|s| s.as_str().to_owned()));
            let n = step_c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let payload = if n == 0 {
                json!({
                    "version": 1, "surfaceGeneration": 1, "url": "https://grid.example/", "title": "Grid", "frames": [],
                    "elements": [
                        {"frameId": "f", "backendNodeId": 10, "role": "button", "name": "Add to cart"},
                        {"frameId": "f", "backendNodeId": 20, "role": "button", "name": "Add to cart"}
                    ],
                    "truncated": false, "omitted": {"total": 0, "byReason": {}}
                })
            } else {
                json!({
                    "version": 1, "surfaceGeneration": 1, "url": "https://grid.example/", "title": "Grid", "frames": [],
                    "elements": [
                        {"frameId": "f", "backendNodeId": 10, "role": "button", "name": "Add to cart"},
                        {"frameId": "f", "backendNodeId": 20, "role": "button", "name": "Remove"}
                    ],
                    "truncated": false, "omitted": {"total": 0, "byReason": {}}
                })
            };
            Some(ok(Some(payload)))
        }
        ScreenTabRequest::Scroll {
            target,
            delta_x,
            delta_y,
            ..
        } => {
            scr_c
                .lock()
                .unwrap()
                .push((target.clone(), *delta_x, *delta_y));
            Some(ok(Some(json!({}))))
        }
        ScreenTabRequest::Drag { from, to, .. } => {
            drg_c.lock().unwrap().push((from.clone(), to.clone()));
            Some(ok(Some(json!({}))))
        }
        other => desktop(other),
    });
    let s = supervisor(&relay, None);

    // Single cell executes > 20 host calls (well above the old 16-call cap) including
    // observe({ selector, diff: true }), coordinate-targeted scroll, multi-point drag,
    // and semantic locators.
    let res = cell(
        &s,
        "turn-w5",
        "cell-w5-e2e",
        r#"
            const t = await screen.openTab({ url: 'https://grid.example/' });
            const o1 = await t.observe({ selector: '.ag-header' });
            const o2 = await t.observe({ selector: '.ag-header', diff: true });
            await t.scroll({ x: 450, y: 770, deltaY: 1260, deltaX: 0 });
            await t.drag({
              path: [
                { x: 311, y: 263 }, { x: 364, y: 263 }, { x: 407, y: 263 },
                { x: 449, y: 263 }, { x: 492, y: 263 }, { x: 524, y: 263 }
              ],
              steps: 12,
            });
            await t.getByRole('button', { name: 'Remove', exact: true }).click();
            await t.locator('#user-name').fill('standard_user');
            // Perform 16 more status calls to prove > 20 calls succeed in one cell.
            for (let i = 0; i < 16; i++) {
              await t.status();
            }
            return {
              o1Scope: o1.scope,
              o2Mode: o2.mode,
              o2Text: o2.text,
            };
            "#,
    )
    .await;
    assert_eq!(res.frame["status"], json!("completed"), "{}", res.frame);
    assert_eq!(res.frame["value"]["o1Scope"], json!(".ag-header"));
    assert_eq!(res.frame["value"]["o2Mode"], json!("diff"));
    assert!(
        res.frame["value"]["o2Text"]
            .as_str()
            .unwrap()
            .contains("~ [2] button \"Remove\""),
        "{}",
        res.frame
    );
    assert_eq!(
        &captured_observe.lock().unwrap()[..2],
        &[Some(".ag-header".to_owned()), Some(".ag-header".to_owned())]
    );
    assert_eq!(
        *captured_scroll.lock().unwrap(),
        vec![(
            Some(ScreenTabTarget::Point {
                point: ScreenTabPoint {
                    x: 450,
                    y: 770,
                    coordinate_space: None,
                },
            }),
            Some(0),
            Some(1260),
        )]
    );
    assert_eq!(
        *captured_drag.lock().unwrap(),
        vec![(
            ScreenTabTarget::Point {
                point: ScreenTabPoint {
                    x: 311,
                    y: 263,
                    coordinate_space: Some(ScreenTabCoordinateSpace::Css),
                },
            },
            ScreenTabTarget::Point {
                point: ScreenTabPoint {
                    x: 524,
                    y: 263,
                    coordinate_space: Some(ScreenTabCoordinateSpace::Css),
                },
            },
        )]
    );
}

#[tokio::test]
async fn prelude_to_host_preserves_screenshot_coordinate_space_and_keeps_css_xy_unmarked() {
    use goat2_contracts::screen_relay::{
        ScreenTabCoordinateSpace, ScreenTabPoint, ScreenTabTarget,
    };
    let relay = relay();
    let captured_clicks = Arc::new(std::sync::Mutex::new(Vec::<ScreenTabTarget>::new()));
    let captured_scrolls = Arc::new(std::sync::Mutex::new(Vec::<Option<ScreenTabTarget>>::new()));
    let clicks_cb = Arc::clone(&captured_clicks);
    let scrolls_cb = Arc::clone(&captured_scrolls);
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Click { target, .. } => {
            clicks_cb.lock().unwrap().push(target.clone());
            Some(ok(Some(json!({"ok": true}))))
        }
        ScreenTabRequest::Scroll { target, .. } => {
            scrolls_cb.lock().unwrap().push(target.clone());
            Some(ok(Some(json!({"ok": true}))))
        }
        other => desktop(other),
    });
    let s = supervisor(&relay, None);

    let res = cell(
        &s,
        "turn-coord",
        "cell-coord",
        r#"
            const t = await screen.openTab({ url: 'https://retina.example/' });
            await t.screenshot();
            await t.click([140, 100]);
            await t.screenshot();
            await t.scroll({ target: [140, 100], deltaY: 120 });
            await t.scroll({ x: 140, y: 100, deltaY: 120 });
            return { ok: true };
        "#,
    )
    .await;
    assert_eq!(res.frame["status"], json!("completed"), "{}", res.frame);
    assert_eq!(
        *captured_clicks.lock().unwrap(),
        vec![ScreenTabTarget::Point {
            point: ScreenTabPoint {
                x: 140,
                y: 100,
                coordinate_space: Some(ScreenTabCoordinateSpace::Screenshot),
            },
        }]
    );
    assert_eq!(
        *captured_scrolls.lock().unwrap(),
        vec![
            Some(ScreenTabTarget::Point {
                point: ScreenTabPoint {
                    x: 140,
                    y: 100,
                    coordinate_space: Some(ScreenTabCoordinateSpace::Screenshot),
                },
            }),
            Some(ScreenTabTarget::Point {
                point: ScreenTabPoint {
                    x: 140,
                    y: 100,
                    coordinate_space: None,
                },
            }),
        ]
    );
    // Wire serialization check: screenshot point emits coordinateSpace="screenshot", CSS point omits it.
    let shot_json = serde_json::to_value(&captured_clicks.lock().unwrap()[0]).unwrap();
    assert_eq!(
        shot_json,
        json!({"kind": "point", "point": {"x": 140, "y": 100, "coordinateSpace": "screenshot"}})
    );
    let css_json =
        serde_json::to_value(captured_scrolls.lock().unwrap()[1].as_ref().unwrap()).unwrap();
    assert_eq!(
        css_json,
        json!({"kind": "point", "point": {"x": 140, "y": 100}})
    );
}

#[tokio::test]
async fn host_tabs_validates_drag_path_steps_observe_selector_and_scroll_conflicts() {
    let relay = relay();
    let _desktop = FakeDesktop::attach(&relay, desktop);
    let tabs = std::sync::Mutex::new(crate::screen::child::Bindings::default());
    let images = std::sync::Mutex::new(Vec::new());
    let tab_ref = goat2_contracts::screen_relay::ScreenTabRef {
        thread_id: goat2_contracts::ThreadId::new("t"),
        tab_id: goat2_contracts::screen_relay::ScreenRelayTabId::new("tab-val").unwrap(),
        generation: 1,
    };
    let target_ref = super::seed_tab_for_child_test(
        &tabs,
        "t",
        "r1",
        "turn-val",
        "target-val",
        tab_ref,
        Some("https://example.test/"),
    );
    let ctx = super::TabCallCtx {
        thread: "t",
        run_id: "r1",
        turn_id: "turn-val",
        cell_id: "c1",
        call_id: 1,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(10),
        return_bytes: 16_384,
        image_bytes: 1_048_576,
        cursor_phases: None,
        secret_requests: None,
        binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
        upload_roots: &[],
        site_notes: None,
        browser_policy: &crate::screen::browser_policy::AllowAllBrowserPolicy,
    };

    for (method, arg) in [
        (
            super::TabMethod::Drag,
            json!({"targetRef": target_ref, "path": [{"x": 1, "y": 2}]}),
        ),
        (
            super::TabMethod::Drag,
            json!({"targetRef": target_ref, "path": [{"x": 1, "y": 2}, {"x": 3, "y": 4}], "steps": 0}),
        ),
        (
            super::TabMethod::Drag,
            json!({"targetRef": target_ref, "path": [{"x": 1, "y": 2}, {"x": 3, "y": 4}], "steps": 65}),
        ),
        (
            super::TabMethod::Observe,
            json!({"targetRef": target_ref, "scope": "#a", "selector": "#b"}),
        ),
        (
            super::TabMethod::Observe,
            json!({"targetRef": target_ref, "diff": "yes"}),
        ),
        (
            super::TabMethod::Scroll,
            json!({"targetRef": target_ref, "selector": ".grid", "x": 10, "y": 20, "deltaY": 100}),
        ),
        (
            super::TabMethod::Scroll,
            json!({"targetRef": target_ref, "deltaY": 100, "scrollY": 200}),
        ),
    ] {
        let frame = json!({"targetRef": target_ref, "args": [arg]});
        let (body, landed) =
            super::call(Some(relay.as_ref()), &ctx, method, &frame, &tabs, &images).await;
        assert!(!landed, "invalid {method:?} must not land: {body}");
        assert_eq!(body["error"]["code"], json!("invalid_argument"), "{body}");
        assert_eq!(body["error"]["effectStarted"], json!(false), "{body}");
    }
}

fn rendered_row(element: &Value) -> String {
    let mut row = String::new();
    super::render_element_body(&mut row, element);
    row
}

#[test]
fn b4_render_element_body_annotates_file_inputs_without_changing_non_file_elements() {
    let file_el = json!({
        "role": "button",
        "name": "Choose File",
        "field": { "kind": "file", "filled": false }
    });
    assert_eq!(rendered_row(&file_el), "button (type=file) \"Choose File\"");

    let normal_button = json!({
        "role": "button",
        "name": "Submit"
    });
    assert_eq!(rendered_row(&normal_button), "button \"Submit\"");

    let text_field = json!({
        "role": "textbox",
        "name": "Email",
        "field": { "kind": "email", "filled": false }
    });
    assert_eq!(rendered_row(&text_field), "textbox \"Email\"");
}

#[test]
fn render_element_body_shows_an_empty_fields_placeholder_after_its_name() {
    let hinted = json!({
        "role": "textbox",
        "name": "Email",
        "field": { "kind": "email", "filled": false, "placeholder": "name@example.com" }
    });
    assert_eq!(
        rendered_row(&hinted),
        "textbox \"Email\" placeholder=\"name@example.com\""
    );
    let unnamed = json!({
        "role": "searchbox",
        "field": { "kind": "search", "filled": false, "placeholder": "Search docs" }
    });
    assert_eq!(
        rendered_row(&unnamed),
        "searchbox placeholder=\"Search docs\""
    );
}

#[test]
fn render_element_body_places_state_tokens_before_element_label_for_truncation_safety() {
    let disabled_btn = json!({
        "role": "button",
        "name": "Submit Order",
        "states": ["disabled"]
    });
    let rendered = rendered_row(&disabled_btn);
    assert_eq!(rendered, "button [disabled] \"Submit Order\"");

    let checked_box = json!({
        "role": "checkbox",
        "name": "A very long label that could be truncated under tight observation budgets",
        "states": ["checked", "disabled"],
        "field": {"required": true}
    });
    let rendered_box = rendered_row(&checked_box);
    assert!(
        rendered_box.starts_with("checkbox [checked, disabled, required] \"A very long label"),
        "state tokens must precede the label so truncation never hides control state; got: {rendered_box}"
    );

    // Part 4-2 2.7 compact prefix: one fixed order and no repeats, whatever order the source gave.
    let messy = json!({
        "role": "checkbox",
        "name": "Terms",
        "states": ["focused", "required", "disabled", "checked", "disabled", "busy"],
        "field": {"required": true}
    });
    assert_eq!(
        rendered_row(&messy),
        "checkbox [checked, disabled, required, focused, busy] \"Terms\""
    );
}

/// Part 4-2 2.1-2.3 through a cell: an obfuscated, foreign-scheme or tier A address and page input on a sign-in page
/// are refused before anything reaches the desktop; observing the sign-in page carries the authWall note.
#[tokio::test]
async fn agent_url_and_auth_wall_refusals_send_nothing_and_observe_notes_the_wall() {
    let relay = relay();
    let sent = Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let sent_by_desktop = sent.clone();
    let _desktop = FakeDesktop::attach(&relay, move |req| {
        let op = format!("{req:?}");
        sent_by_desktop
            .lock()
            .unwrap()
            .push(op.split([' ', '{']).next().unwrap_or("").to_owned());
        match req {
            ScreenTabRequest::Observe { .. } => {
                let mut sign_in = page();
                sign_in["url"] = json!("https://accounts.google.com/v3/signin/identifier");
                Some(ok(Some(sign_in)))
            }
            other => desktop(other),
        }
    });
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-wall",
        "c-wall",
        r#"
            const out = [];
            for (const url of ['http://0x7f.0.0.1/', 'https://user:pw@example.com/', 'javascript:alert(1)',
                               'http://%6c%6f%63%61%6c%68%6f%73%74/', 'https://chromewebstore.google.com/detail/x']) {
                try { await screen.openTab({url}); out.push('opened'); }
                catch (e) { out.push([e.code, e.nothingSent]); }
            }
            const t = await screen.openTab({url: 'http://localhost:3000'});
            const o = await t.observe();
            out.push(o.authWall && o.authWall.kind);
            for (const act of [() => t.click(o.ref(1)), () => t.type('me@example.com'), () => t.press('Enter')]) {
                try { await act(); out.push('acted'); }
                catch (e) { out.push([e.code, e.nothingSent]); }
            }
            return out;
        "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    let restricted = json!(["restricted_url", true]);
    let wall = json!(["auth_wall", true]);
    assert_eq!(
        res.frame["value"],
        json!([
            restricted, restricted, restricted, restricted, restricted, "sign_in", wall, wall, wall
        ]),
        "{}",
        res.frame
    );
    assert_eq!(
        *sent.lock().unwrap(),
        vec!["Open".to_owned(), "Observe".to_owned()],
        "only the plain open and the observe reached the desktop"
    );
}

/// Part 4-2 (C-Gate round 1): the desktop's navigate and click replies name no URL, so a call that could act on the
/// page after one first reads the tab's status; typing on a sign-in page reached by goto or by a click is refused.
#[tokio::test]
async fn auth_wall_sees_pages_reached_by_goto_or_click_without_a_reply_url() {
    let relay = relay();
    let page_now = Arc::new(std::sync::Mutex::new("http://localhost:3000/".to_owned()));
    let page = page_now.clone();
    let desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Navigate { url, .. } => {
            *page.lock().unwrap() = url.as_str().to_owned();
            Some(ok(None))
        }
        ScreenTabRequest::Click { .. } => {
            *page.lock().unwrap() = "https://accounts.google.com/v3/signin/identifier".to_owned();
            Some(ok(None))
        }
        ScreenTabRequest::Status { .. } => {
            Some(ok(Some(json!({"url": page.lock().unwrap().clone()}))))
        }
        other => desktop(other),
    });
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-moved",
        "c-moved",
        r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            const out = [];
            const typeOnce = async () => {
                try { await t.type('me@example.com'); out.push('typed'); } catch (e) { out.push(e.code); }
            };
            await t.goto('https://accounts.google.com/signin');
            await typeOnce();
            await t.goto('http://localhost:3000/app');
            await t.click('#sign-in');
            await typeOnce();
            await t.goto('http://localhost:3000/home');
            await typeOnce();
            return out;
        "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    assert_eq!(
        res.frame["value"],
        json!(["auth_wall", "auth_wall", "typed"]),
        "{}",
        res.frame
    );
    let ops: Vec<String> = desktop
        .requests()
        .into_iter()
        .map(|(_, _, req)| {
            serde_json::to_value(&req).unwrap()["op"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(
        ops,
        [
            "open",
            "navigate",
            "status",
            "navigate",
            "status",
            "click",
            "status",
            "navigate",
            "status",
            "type_text"
        ]
    );
}

#[tokio::test]
async fn b3_host_evaluate_refuses_cookie_expressions_before_relay_and_allows_benign() {
    let relay = relay();
    let _desktop = FakeDesktop::attach(&relay, desktop);
    let tabs = std::sync::Mutex::new(crate::screen::child::Bindings::default());
    let images = std::sync::Mutex::new(Vec::new());
    let tab_ref = goat2_contracts::screen_relay::ScreenTabRef {
        thread_id: goat2_contracts::ThreadId::new("t"),
        tab_id: goat2_contracts::screen_relay::ScreenRelayTabId::new("tab-b3").unwrap(),
        generation: 1,
    };
    let target_ref = super::seed_tab_for_child_test(
        &tabs,
        "t",
        "r1",
        "turn-b3",
        "target-b3",
        tab_ref,
        Some("https://example.test/"),
    );
    let ctx = super::TabCallCtx {
        thread: "t",
        run_id: "r1",
        turn_id: "turn-b3",
        cell_id: "c1",
        call_id: 1,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(10),
        return_bytes: 16_384,
        image_bytes: 1_048_576,
        cursor_phases: None,
        secret_requests: None,
        binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
        upload_roots: &[],
        site_notes: None,
        browser_policy: &crate::screen::browser_policy::AllowAllBrowserPolicy,
    };

    for expr in [
        "document.cookie",
        "document?.cookie",
        "document['coo' + 'kie']",
        "document./*x*/\\u0063ookie",
        "Reflect.get(document, 'cookie')",
        "Object.getOwnPropertyDescriptor(Document.prototype, 'cookie')",
        "cookieStore.getAll()",
        "`${Object.getOwnPropertyDescriptor(Object.getPrototypeOf(document), 'cookie').get.call(document)}`",
        "`prefix ${document.cookie} suffix`",
        "`outer ${`inner ${document['coo' + 'kie']}`}`",
        "Reflect.get(Object.getPrototypeOf(document), 'cookie')",
        "Object.getOwnPropertyDescriptors(Object.getPrototypeOf(document))",
        "Object.getPrototypeOf(document).cookie",
        "const { ['cookie']: c } = document; c",
        "const { ['coo' + 'kie']: c } = document; c",
        "const { ['cookie']: c } = Object.getPrototypeOf(document); c",
        "Object['getPrototypeOf'](document).cookie",
        "document[`${'coo'}kie`]",
        "document[`coo${'kie'}`]",
        "document[`${`c${'oo'}`}kie`]",
        "Reflect.get(document, `${'coo'}kie`)",
        "const { [`${'coo'}kie`]: c } = document; c",
        "const p = 'coo'; document[`${p}kie`]",
        "document[String.fromCharCode(99,111,111,107,105,101)]",
        "document[atob('Y29va2ll')]",
        "localStorage.getItem('token')",
        "window.localStorage.getItem('token')",
        "globalThis['local' + 'Storage'].getItem('token')",
        "window[`${'local'}Storage`].getItem('token')",
        "sessionStorage.getItem('token')",
        "const { localStorage: ls } = window; ls.getItem('token')",
        "Storage.prototype.getItem.call(localStorage, 'k')",
        "indexedDB.open('auth')",
        "caches.open('v1')",
        "navigator.credentials.get({ password: true })",
        "performance.getEntries()",
    ] {
        let frame = json!({"targetRef": target_ref, "args": [{"targetRef": target_ref, "expression": expr}]});
        let (body, landed) = super::call(
            Some(relay.as_ref()),
            &ctx,
            super::TabMethod::Evaluate,
            &frame,
            &tabs,
            &images,
        )
        .await;
        assert!(
            !landed,
            "blocked expression must not land: {expr} -> {body}"
        );
        assert_eq!(
            body["error"]["code"],
            json!("redaction_refused"),
            "expected redaction_refused for {expr}: {body}"
        );
        assert_eq!(
            body["error"]["effectStarted"],
            json!(false),
            "expected effectStarted=false for {expr}: {body}"
        );
    }

    // Benign expressions must NOT be refused by the cookie guard.
    for expr in [
        "document.title",
        "document.querySelector('.cookie-banner')",
        "JSON.stringify({ cookieBanner: true })",
        "`Title: ${document.title}`",
        "`${Object.getOwnPropertyDescriptor(window, 'innerWidth')?.value}`",
    ] {
        let frame = json!({"targetRef": target_ref, "args": [{"targetRef": target_ref, "expression": expr}]});
        let (body, _landed) = super::call(
            Some(relay.as_ref()),
            &ctx,
            super::TabMethod::Evaluate,
            &frame,
            &tabs,
            &images,
        )
        .await;
        assert_ne!(
            body["error"]["code"],
            json!("redaction_refused"),
            "benign expression must not be blocked: {expr} -> {body}"
        );
    }
}

#[tokio::test]
async fn transient_frame_navigation_refusal_is_retryable_and_distinct_from_redaction_refused() {
    use goat2_contracts::screen_relay::ScreenTabRefusalReason;

    let Err((err, landed)) = super::relay_send::unwrap_tab_outcome(
        ScreenTabOutcome::Refused {
            reason: ScreenTabRefusalReason::TransientFrameNavigation,
            receipt: None,
            diagnostic: None,
        },
        false,
    ) else {
        panic!("expected refusal");
    };
    assert!(!landed);
    assert_eq!(err["error"]["code"], json!("transient_frame_navigation"));
    assert_eq!(err["error"]["effectStarted"], json!(false));
    assert_eq!(err["error"]["retryable"], json!(true));
    assert_eq!(err["error"]["retryAfterMs"], json!(300));
    assert_ne!(err["error"]["code"], json!("redaction_refused"));
}

#[test]
fn chrome_access_refusal_says_nothing_was_sent() {
    use goat2_contracts::screen_relay::ScreenTabRefusalReason;
    let outcome = ScreenTabOutcome::Refused {
        reason: ScreenTabRefusalReason::Unknown("chrome_access_refused".into()),
        receipt: None,
        diagnostic: None,
    };
    let Err((body, landed)) = super::relay_send::unwrap_tab_outcome(outcome, true) else {
        panic!("expected refusal");
    };
    assert!(!landed);
    assert_eq!(body["error"]["code"], "chrome_access_refused");
    assert_eq!(body["error"]["effectStarted"], false);
    assert_eq!(body["error"]["nothingSent"], true);
    assert!(body["error"]["nextStep"].as_str().is_some());
}

/// Some supported browsers (GOAT's pinned headless one among them) refuse document.getElementById in
/// waitForFunction as a side effect, so the step names a read that they accept.
#[test]
fn evaluation_failed_step_names_a_replacement_for_get_element_by_id() {
    let step = super::refusal_step("evaluation_failed");
    assert!(
        step.contains("waitForFunction")
            && step.contains("document.getElementById")
            && step.contains("document.querySelector"),
        "expected the replacement, got: {step}"
    );
}

#[test]
fn emergency_stop_refusal_step_directs_explicit_resume() {
    let step = super::refusal_step("computer_use_emergency_stopped");
    assert!(
        step.contains("Resume computer use explicitly"),
        "expected resume guidance, got: {step}"
    );
}

#[tokio::test]
async fn emergency_stop_cancels_inflight_screen_cell_with_tab_cancel_and_spares_code_cell() {
    use crate::screen::goat_port::{
        CellMode, CodeCellCallMeta, CodeCellRunContext, GoatCallOutcome, GoatCallPort,
    };
    use crate::screen::journal::CellJournalStore;
    use crate::screen::supervisor::SupervisorError;
    use goat2_contracts::ComputerUseControlState;
    use goat2_contracts::screen_relay::ScreenRelayEpoch;
    use goat2_contracts::subscribe::HostFrame;
    use std::sync::atomic::AtomicU32;
    use std::time::Duration;

    struct BlockingGoatPort {
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
    }

    #[async_trait::async_trait]
    impl GoatCallPort for BlockingGoatPort {
        fn is_read_only(&self, _path: &str) -> Option<bool> {
            Some(true)
        }

        async fn call(
            &self,
            _path: &str,
            _args: Value,
            _idempotency_key: Option<String>,
            _meta: CodeCellCallMeta,
        ) -> GoatCallOutcome {
            self.entered.notify_waiters();
            self.release.notified().await;
            GoatCallOutcome::Ok {
                value: json!({"ok": true}),
            }
        }

        fn redact_text(&self, text: &str) -> String {
            text.to_owned()
        }
    }

    let relay = relay();
    let tab_request_arrived = Arc::new(tokio::sync::Notify::new());
    let tab_cancel_received = Arc::new(tokio::sync::Notify::new());
    let req_notify = tab_request_arrived.clone();
    let cancel_notify = tab_cancel_received.clone();
    let sink: crate::screen::relay::RelaySink = Arc::new(move |frame, gate| {
        let req_notify = req_notify.clone();
        let cancel_notify = cancel_notify.clone();
        tokio::spawn(async move {
            let mut frame = frame;
            if gate.admit(&mut frame).is_none() {
                return;
            }
            match frame {
                HostFrame::ScreenTabRequest {
                    request: ScreenTabRequest::ListTabs {},
                    ..
                } => req_notify.notify_waiters(),
                HostFrame::ScreenTabCancel { .. } => cancel_notify.notify_waiters(),
                _ => {}
            }
        });
        true
    });
    let seq = relay.attach(ScreenRelayEpoch::new(EPOCH).unwrap(), sink);

    let (estop_tx, estop_rx) = tokio::sync::watch::channel(ComputerUseControlState::default());
    let s = Arc::new(supervisor(&relay, None).with_emergency_stop(Some(estop_rx)));

    let dir = tempfile::tempdir().unwrap();
    let journal = Arc::new(CellJournalStore::open(&dir.path().join("journal.sqlite")).unwrap());
    let code_entered = Arc::new(tokio::sync::Notify::new());
    let code_release = Arc::new(tokio::sync::Notify::new());
    let goat_port = Arc::new(BlockingGoatPort {
        entered: code_entered.clone(),
        release: code_release.clone(),
    });

    let tab_wait = tab_request_arrived.notified();
    tokio::pin!(tab_wait);
    tab_wait.as_mut().enable();

    let code_wait = code_entered.notified();
    tokio::pin!(code_wait);
    code_wait.as_mut().enable();

    let s_screen = s.clone();
    let screen_handle = tokio::spawn(async move {
        let req = CellRequest {
            brain_deadline: None,
            binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
            upload_roots: &[],
            run_id: "run-screen",
            turn_id: "turn-screen",
            cell_id: "cell-screen",
            code: "return await screen.listTabs()",
            reset: false,
            limits: json!({}),
            wall_ms: 30_000,
            mode: CellMode::Screen,
            code_ctx: None,
        };
        s_screen.run(s_screen.admit("screen-t").unwrap(), req).await
    });

    let s_code = s.clone();
    let code_handle = tokio::spawn(async move {
        let req = CellRequest {
            brain_deadline: None,
            binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
            upload_roots: &[],
            run_id: "run-code",
            turn_id: "turn-code",
            cell_id: "cell-code",
            code: "return await goat.call('test.hold', {})",
            reset: false,
            limits: json!({}),
            wall_ms: 30_000,
            mode: CellMode::Code,
            code_ctx: Some(CodeCellRunContext {
                lineage_id: "lin-code".to_owned(),
                port: goat_port,
                journal,
                turn_task_count: Arc::new(AtomicU32::new(0)),
            }),
        };
        s_code.run(s_code.admit("code-t").unwrap(), req).await
    });

    tokio::time::timeout(Duration::from_secs(10), tab_wait)
        .await
        .expect("screen tab request did not reach relay");
    tokio::time::timeout(Duration::from_secs(10), code_wait)
        .await
        .expect("code cell did not enter BlockingGoatPort");

    let cancel_wait = tab_cancel_received.notified();
    tokio::pin!(cancel_wait);
    cancel_wait.as_mut().enable();

    let _ = estop_tx.send_replace(ComputerUseControlState {
        emergency_stopped: true,
        reason: Some("Esc pressed".to_owned()),
        stopped_at: Some(1),
    });
    let cancelled = s.cancel_screen_cells();
    assert!(
        cancelled.iter().any(|id| id == "screen-t"),
        "expected screen-t to be cancelled, got {cancelled:?}"
    );
    assert!(
        !cancelled.iter().any(|id| id == "code-t"),
        "CellMode::Code cell must not be cancelled by cancel_screen_cells: {cancelled:?}"
    );

    tokio::time::timeout(Duration::from_secs(5), cancel_wait)
        .await
        .expect("TabRelay must receive HostFrame::ScreenTabCancel");

    let screen_res = tokio::time::timeout(Duration::from_secs(10), screen_handle)
        .await
        .expect("screen cell did not unwind")
        .unwrap();
    assert!(
        matches!(screen_res, Err(SupervisorError::EmergencyStopped)),
        "expected Err(SupervisorError::EmergencyStopped), got {:?}",
        screen_res.err()
    );

    // Concurrent CellMode::Code cell is still alive and finishes cleanly once released.
    code_release.notify_waiters();
    let code_res = tokio::time::timeout(Duration::from_secs(10), code_handle)
        .await
        .expect("code cell did not finish")
        .unwrap()
        .expect("code cell should complete cleanly despite emergency stop");
    assert_eq!(code_res.frame["status"], "completed", "{}", code_res.frame);
    assert_eq!(code_res.frame["value"], json!({"ok": true}));

    relay.detach(seq);
}

#[tokio::test]
async fn emergency_stop_refuses_screen_cell_admission_until_resumed() {
    use crate::screen::goat_port::CellMode;
    use crate::screen::supervisor::SupervisorError;
    use goat2_contracts::ComputerUseControlState;

    let relay = relay();
    let desktop = FakeDesktop::attach(&relay, desktop);
    let (estop_tx, estop_rx) = tokio::sync::watch::channel(ComputerUseControlState {
        emergency_stopped: true,
        reason: Some("Esc pressed".to_owned()),
        stopped_at: Some(1),
    });
    let s = supervisor(&relay, None).with_emergency_stop(Some(estop_rx));

    let blocked = s
        .run(
            s.admit("t").unwrap(),
            CellRequest {
                brain_deadline: None,
                binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
                upload_roots: &[],
                run_id: "run",
                turn_id: "turn",
                cell_id: "blocked",
                code: "return await screen.listTabs()",
                reset: false,
                limits: json!({}),
                wall_ms: 30_000,
                mode: CellMode::Screen,
                code_ctx: None,
            },
        )
        .await;
    assert!(
        matches!(blocked, Err(SupervisorError::EmergencyStopped)),
        "expected EmergencyStopped while estop active"
    );
    assert!(
        desktop.requests().is_empty(),
        "no tab request may be sent when admission is refused"
    );

    // Resume emergency stop and confirm admission succeeds again.
    let _ = estop_tx.send_replace(ComputerUseControlState::default());
    let resumed = cell(&s, "turn", "resumed", "return await screen.listTabs()").await;
    assert_eq!(resumed.frame["status"], "completed", "{}", resumed.frame);
    assert_eq!(
        resumed.frame["value"],
        json!({"tabs": [{"tabId": "tab-1", "url": "http://localhost:3000/"}]})
    );
    assert_eq!(desktop.requests().len(), 1);
}

#[tokio::test]
async fn emergency_stop_refuses_live_tab_calls_inside_running_cell_without_sending_or_landing_then_resumes()
 {
    use crate::screen::goat_port::{
        CellMode, CodeCellCallMeta, CodeCellRunContext, GoatCallOutcome, GoatCallPort,
    };
    use crate::screen::journal::CellJournalStore;
    use goat2_contracts::ComputerUseControlState;
    use std::sync::atomic::AtomicU32;

    struct ToggleEstopPort {
        estop_tx: tokio::sync::watch::Sender<ComputerUseControlState>,
    }

    #[async_trait::async_trait]
    impl GoatCallPort for ToggleEstopPort {
        fn is_read_only(&self, _path: &str) -> Option<bool> {
            Some(true)
        }

        async fn call(
            &self,
            path: &str,
            _args: Value,
            _idempotency_key: Option<String>,
            _meta: CodeCellCallMeta,
        ) -> GoatCallOutcome {
            match path {
                "test.estop" => {
                    let _ = self.estop_tx.send_replace(ComputerUseControlState {
                        emergency_stopped: true,
                        reason: Some("Esc pressed".to_owned()),
                        stopped_at: Some(1),
                    });
                }
                "test.resume" => {
                    let _ = self
                        .estop_tx
                        .send_replace(ComputerUseControlState::default());
                }
                _ => {}
            }
            GoatCallOutcome::Ok {
                value: json!({"ok": true}),
            }
        }

        fn redact_text(&self, text: &str) -> String {
            text.to_owned()
        }
    }

    let relay = relay();
    let desktop = FakeDesktop::attach(&relay, desktop);
    let (estop_tx, estop_rx) = tokio::sync::watch::channel(ComputerUseControlState::default());
    let s = supervisor(&relay, None).with_emergency_stop(Some(estop_rx));

    let dir = tempfile::tempdir().unwrap();
    let journal = Arc::new(CellJournalStore::open(&dir.path().join("journal.sqlite")).unwrap());
    let goat_port = Arc::new(ToggleEstopPort { estop_tx });

    let code = r#"
        await goat.call('test.estop', {});
        let openErr = null;
        try {
            await screen.openTab({ url: 'http://localhost:3000/' });
        } catch (e) {
            openErr = {
                code: e.code,
                effectStarted: e.effectStarted,
                nothingSent: e.nothingSent,
                nextStep: e.nextStep,
            };
        }
        let listErr = null;
        try {
            await screen.listTabs();
        } catch (e) {
            listErr = {
                code: e.code,
                effectStarted: e.effectStarted,
                nothingSent: e.nothingSent,
                nextStep: e.nextStep,
            };
        }
        await goat.call('test.resume', {});
        const tabsAfter = await screen.listTabs();
        return { openErr, listErr, tabsAfter };
    "#;

    let result = s
        .run(
            s.admit("code-t").unwrap(),
            CellRequest {
                brain_deadline: None,
                binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
                upload_roots: &[],
                run_id: "run",
                turn_id: "turn",
                cell_id: "live-estop",
                code,
                reset: false,
                limits: json!({}),
                wall_ms: 30_000,
                mode: CellMode::Code,
                code_ctx: Some(CodeCellRunContext {
                    lineage_id: "lin-live-estop".to_owned(),
                    port: goat_port,
                    journal,
                    turn_task_count: Arc::new(AtomicU32::new(0)),
                }),
            },
        )
        .await
        .expect("code cell should complete");

    assert_eq!(result.frame["status"], "completed", "{}", result.frame);
    let val = &result.frame["value"];
    assert_eq!(
        val["openErr"]["code"], "computer_use_emergency_stopped",
        "{val}"
    );
    assert_eq!(val["openErr"]["effectStarted"], false, "{val}");
    assert_eq!(val["openErr"]["nothingSent"], true, "{val}");
    assert!(
        val["openErr"]["nextStep"]
            .as_str()
            .is_some_and(|s| s.contains("Resume computer use explicitly")),
        "{val}"
    );
    assert_eq!(
        val["listErr"]["code"], "computer_use_emergency_stopped",
        "{val}"
    );
    assert_eq!(val["listErr"]["effectStarted"], false, "{val}");
    assert_eq!(val["listErr"]["nothingSent"], true, "{val}");
    assert_eq!(
        val["tabsAfter"],
        json!({"tabs": [{"tabId": "tab-1", "url": "http://localhost:3000/"}]}),
        "{val}"
    );
    assert!(
        result.possibly_landed_call_ids.is_empty(),
        "refused openTab must never be recorded as possibly landed: {:?}",
        result.possibly_landed_call_ids
    );
    assert_eq!(
        desktop.requests().len(),
        1,
        "only the post-resume listTabs call may reach TabPort::send"
    );
}

#[tokio::test]
async fn emergency_stop_aborts_already_dispatched_tab_call_inside_code_cell_and_sends_cancel() {
    use crate::screen::goat_port::{
        CellMode, CodeCellCallMeta, CodeCellRunContext, GoatCallOutcome, GoatCallPort,
    };
    use crate::screen::journal::CellJournalStore;
    use goat2_contracts::ComputerUseControlState;
    use goat2_contracts::screen_relay::ScreenRelayEpoch;
    use goat2_contracts::subscribe::HostFrame;
    use std::sync::atomic::AtomicU32;
    use std::time::Duration;
    use tokio::sync::watch;

    struct NoopPort;
    #[async_trait::async_trait]
    impl GoatCallPort for NoopPort {
        fn is_read_only(&self, _path: &str) -> Option<bool> {
            Some(true)
        }

        async fn call(
            &self,
            _path: &str,
            _args: Value,
            _idempotency_key: Option<String>,
            _meta: CodeCellCallMeta,
        ) -> GoatCallOutcome {
            GoatCallOutcome::Ok {
                value: json!({ "ok": true }),
            }
        }

        fn redact_text(&self, text: &str) -> String {
            text.to_owned()
        }
    }

    let relay = relay();
    let request_arrived = Arc::new(tokio::sync::Notify::new());
    let cancel_received = Arc::new(tokio::sync::Notify::new());
    let req_notify = request_arrived.clone();
    let cancel_notify = cancel_received.clone();
    let sink: crate::screen::relay::RelaySink = Arc::new(move |frame, gate| {
        let req_notify = req_notify.clone();
        let cancel_notify = cancel_notify.clone();
        tokio::spawn(async move {
            let mut frame = frame;
            if gate.admit(&mut frame).is_none() {
                return;
            }
            match frame {
                HostFrame::ScreenTabRequest { .. } => req_notify.notify_waiters(),
                HostFrame::ScreenTabCancel { .. } => cancel_notify.notify_waiters(),
                _ => {}
            }
        });
        true
    });
    let seq = relay.attach(
        ScreenRelayEpoch::new(crate::screen::relay::fake::EPOCH).unwrap(),
        sink,
    );

    let (estop_tx, estop_rx) = watch::channel(ComputerUseControlState::default());
    let s = Arc::new(supervisor(&relay, None).with_emergency_stop(Some(estop_rx)));
    let dir = tempfile::tempdir().unwrap();
    let journal = Arc::new(CellJournalStore::open(&dir.path().join("journal.sqlite")).unwrap());
    let goat_port: Arc<dyn GoatCallPort> = Arc::new(NoopPort);

    let s_code = s.clone();
    let code_task = tokio::spawn(async move {
        s_code
            .run(
                s_code.admit("code-inflight-tab").unwrap(),
                CellRequest {
                    brain_deadline: None,
                    binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
                    upload_roots: &[],
                    run_id: "run",
                    turn_id: "turn",
                    cell_id: "code-inflight-tab",
                    code: r#"
                        let openErr = null;
                        try {
                            await screen.openTab({ url: 'http://localhost:3000/' });
                        } catch (e) {
                            openErr = {
                                code: e.code,
                                effectStarted: e.effectStarted,
                                nothingSent: e.nothingSent,
                            };
                        }
                        const afterTool = await goat.call('test.noop', {});
                        return { openErr, afterTool };
                    "#,
                    reset: false,
                    limits: json!({}),
                    wall_ms: 30_000,
                    mode: CellMode::Code,
                    code_ctx: Some(CodeCellRunContext {
                        lineage_id: "lin-code-inflight".to_owned(),
                        port: goat_port,
                        journal,
                        turn_task_count: Arc::new(AtomicU32::new(0)),
                    }),
                },
            )
            .await
    });

    tokio::time::timeout(Duration::from_secs(10), request_arrived.notified())
        .await
        .expect("in-flight openTab from Code cell did not reach relay");

    let cancel_wait = cancel_received.notified();
    tokio::pin!(cancel_wait);
    cancel_wait.as_mut().enable();

    // Trigger emergency stop without killing the Code cell itself.
    let _ = estop_tx.send_replace(ComputerUseControlState {
        emergency_stopped: true,
        reason: Some("Esc pressed".to_owned()),
        stopped_at: Some(99),
    });
    let _ = s.cancel_screen_cells();

    tokio::time::timeout(Duration::from_secs(5), cancel_wait)
        .await
        .expect("emergency stop must cancel already-dispatched tab call inside Code cell");

    let result = tokio::time::timeout(Duration::from_secs(10), code_task)
        .await
        .expect("Code cell did not settle after emergency stop aborted its tab call")
        .unwrap()
        .expect("Code cell should stay alive and finish its non-screen call");

    assert_eq!(result.frame["status"], "completed", "{}", result.frame);
    let val = &result.frame["value"];
    assert_eq!(
        val["openErr"]["code"], "computer_use_emergency_stopped",
        "{val}"
    );
    assert_eq!(val["openErr"]["effectStarted"], true, "{val}");
    assert_eq!(val["openErr"]["nothingSent"], false, "{val}");
    assert_eq!(val["afterTool"], json!({"ok": true}), "{val}");
    assert!(
        !result.possibly_landed_call_ids.is_empty(),
        "interrupted in-flight effecting openTab must remain marked as possibly landed"
    );

    relay.detach(seq);
}

#[tokio::test]
async fn stop_then_resume_before_poll_still_aborts_inflight_code_cell_tab_call() {
    use crate::screen::goat_port::{
        CellMode, CodeCellCallMeta, CodeCellRunContext, GoatCallOutcome, GoatCallPort,
    };
    use crate::screen::journal::CellJournalStore;
    use goat2_contracts::ComputerUseControlState;
    use goat2_contracts::screen_relay::ScreenRelayEpoch;
    use goat2_contracts::subscribe::HostFrame;
    use std::sync::atomic::AtomicU32;
    use std::time::Duration;
    use tokio::sync::watch;

    struct NoopPort;
    #[async_trait::async_trait]
    impl GoatCallPort for NoopPort {
        fn is_read_only(&self, _path: &str) -> Option<bool> {
            Some(true)
        }

        async fn call(
            &self,
            _path: &str,
            _args: Value,
            _idempotency_key: Option<String>,
            _meta: CodeCellCallMeta,
        ) -> GoatCallOutcome {
            GoatCallOutcome::Ok {
                value: json!({ "ok": true }),
            }
        }

        fn redact_text(&self, text: &str) -> String {
            text.to_owned()
        }
    }

    let relay = relay();
    let request_arrived = Arc::new(tokio::sync::Notify::new());
    let cancel_received = Arc::new(tokio::sync::Notify::new());
    let req_notify = request_arrived.clone();
    let cancel_notify = cancel_received.clone();
    let sink: crate::screen::relay::RelaySink = Arc::new(move |frame, gate| {
        let req_notify = req_notify.clone();
        let cancel_notify = cancel_notify.clone();
        tokio::spawn(async move {
            let mut frame = frame;
            if gate.admit(&mut frame).is_none() {
                return;
            }
            match frame {
                HostFrame::ScreenTabRequest { .. } => req_notify.notify_waiters(),
                HostFrame::ScreenTabCancel { .. } => cancel_notify.notify_waiters(),
                _ => {}
            }
        });
        true
    });
    let seq = relay.attach(
        ScreenRelayEpoch::new(crate::screen::relay::fake::EPOCH).unwrap(),
        sink,
    );

    let (estop_tx, estop_rx) = watch::channel(ComputerUseControlState::default());
    let s = Arc::new(supervisor(&relay, None).with_emergency_stop(Some(estop_rx)));
    let dir = tempfile::tempdir().unwrap();
    let journal = Arc::new(CellJournalStore::open(&dir.path().join("journal.sqlite")).unwrap());
    let goat_port: Arc<dyn GoatCallPort> = Arc::new(NoopPort);

    let s_code = s.clone();
    let code_task = tokio::spawn(async move {
        s_code
            .run(
                s_code.admit("code-stop-resume-coalesce").unwrap(),
                CellRequest {
                    brain_deadline: None,
                    binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
                    upload_roots: &[],
                    run_id: "run",
                    turn_id: "turn",
                    cell_id: "code-stop-resume-coalesce",
                    code: r#"
                        let openErr = null;
                        try {
                            await screen.openTab({ url: 'http://localhost:3000/' });
                        } catch (e) {
                            openErr = {
                                code: e.code,
                                effectStarted: e.effectStarted,
                                nothingSent: e.nothingSent,
                            };
                        }
                        return { openErr };
                    "#,
                    reset: false,
                    limits: json!({}),
                    wall_ms: 30_000,
                    mode: CellMode::Code,
                    code_ctx: Some(CodeCellRunContext {
                        lineage_id: "lin-code-coalesce".to_owned(),
                        port: goat_port,
                        journal,
                        turn_task_count: Arc::new(AtomicU32::new(0)),
                    }),
                },
            )
            .await
    });

    tokio::time::timeout(Duration::from_secs(10), request_arrived.notified())
        .await
        .expect("in-flight openTab from Code cell did not reach relay");

    let cancel_wait = cancel_received.notified();
    tokio::pin!(cancel_wait);
    cancel_wait.as_mut().enable();

    // Stop AND immediately resume without yielding so a bool-only watch channel would coalesce
    // `true` away before `ScreenChild` polls; the monotonic stop generation must still abort it.
    let _ = estop_tx.send_replace(ComputerUseControlState {
        emergency_stopped: true,
        reason: Some("Esc pressed".to_owned()),
        stopped_at: Some(100),
    });
    let _ = s.cancel_screen_cells();
    let _ = estop_tx.send_replace(ComputerUseControlState::default());

    tokio::time::timeout(Duration::from_secs(5), cancel_wait)
        .await
        .expect("stop+resume before poll must still cancel in-flight Code cell tab call");

    let result = tokio::time::timeout(Duration::from_secs(10), code_task)
        .await
        .expect("Code cell did not settle after stop+resume")
        .unwrap()
        .expect("Code cell should finish cleanly after catching aborted tab call");

    assert_eq!(result.frame["status"], "completed", "{}", result.frame);
    assert_eq!(
        result.frame["value"]["openErr"]["code"], "computer_use_emergency_stopped",
        "{}",
        result.frame
    );
    assert!(
        !result.possibly_landed_call_ids.is_empty(),
        "interrupted in-flight effecting openTab must remain marked as possibly landed"
    );

    relay.detach(seq);
}

// ---- Part 6A-4: agent browser policy gate and structured unavailability ----

/// Counts every send and answers Unavailable with a configurable structured reason.
struct CountingPort {
    sends: std::sync::atomic::AtomicUsize,
    reason: Option<crate::screen::relay::TabUnavailableReason>,
}

impl CountingPort {
    fn new(reason: Option<crate::screen::relay::TabUnavailableReason>) -> Arc<Self> {
        Arc::new(Self {
            sends: std::sync::atomic::AtomicUsize::new(0),
            reason,
        })
    }
    fn sends(&self) -> usize {
        self.sends.load(std::sync::atomic::Ordering::SeqCst)
    }
}

#[async_trait::async_trait]
impl TabPort for CountingPort {
    fn unavailable_reason(&self) -> Option<crate::screen::relay::TabUnavailableReason> {
        self.reason
    }
    fn thread_key(
        &self,
        thread: &goat2_contracts::ThreadId,
    ) -> Option<goat2_contracts::screen_relay::ScreenRelayThreadKey> {
        goat2_contracts::screen_relay::ScreenRelayThreadKey::new(format!("env:{}", thread.as_str()))
    }
    async fn send(
        &self,
        _: &goat2_contracts::ThreadId,
        _: ScreenTabRequest,
        _: tokio::time::Instant,
    ) -> crate::screen::relay::TabSend {
        self.sends.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        crate::screen::relay::TabSend::Unavailable
    }
}

/// A policy whose answer the test flips between calls (a person toggling the switch mid-cell).
struct Switch(std::sync::atomic::AtomicBool);

impl crate::screen::browser_policy::BrowserPolicySource for Switch {
    fn browser_policy(&self) -> crate::screen::browser_policy::BrowserPolicy {
        crate::screen::browser_policy::BrowserPolicy {
            agent_access: self.0.load(std::sync::atomic::Ordering::SeqCst),
            skill_disabled: false,
            blocked_hosts: Vec::new(),
            capture_redaction: Default::default(),
        }
    }
}

const OPEN_AND_REPORT: &str = "try { await screen.openTab({url:'http://localhost:3000'}); return 'opened' } \
    catch (e) { return [e.code, e.nothingSent === true, e.effectStarted === true] }";

/// A supervisor whose host never installed a browser policy refuses agent tab calls (deny-all
/// default) and never reaches the tab port.
#[tokio::test]
async fn supervisor_without_browser_policy_refuses_tab_calls_and_sends_nothing() {
    let port = CountingPort::new(None);
    let s = Supervisor::with_app_engine(crate::screen::test_support::ensure_helper(), None)
        .with_tab_port(Some(port.clone() as Arc<dyn TabPort>));
    let result = cell(&s, "turn", "deny-default", OPEN_AND_REPORT).await;
    assert_eq!(
        result.frame["value"],
        json!(["browser_disabled", true, false]),
        "{}",
        result.frame
    );
    assert_eq!(port.sends(), 0, "nothing may reach a browser");
}

/// Agent browser access switched off refuses with browser_disabled before the port; switched
/// back on (read live, no restart) the very next call reaches the port again.
#[tokio::test]
async fn agent_browser_access_switch_is_enforced_live_per_call() {
    let port = CountingPort::new(None);
    let switch = Arc::new(Switch(std::sync::atomic::AtomicBool::new(false)));
    let s = Supervisor::with_app_engine(crate::screen::test_support::ensure_helper(), None)
        .with_tab_port(Some(port.clone() as Arc<dyn TabPort>))
        .with_browser_policy(switch.clone());
    let off = cell(&s, "turn", "off", OPEN_AND_REPORT).await;
    assert_eq!(
        off.frame["value"],
        json!(["browser_disabled", true, false]),
        "{}",
        off.frame
    );
    assert_eq!(port.sends(), 0);

    switch.0.store(true, std::sync::atomic::Ordering::SeqCst);
    let on = cell(&s, "turn", "on", OPEN_AND_REPORT).await;
    assert_eq!(on.frame["value"][0], "browser_unavailable", "{}", on.frame);
    assert_eq!(port.sends(), 1, "the switch is read at each call");
}

/// The disabled built-in browser skill blocks screen.tab() at runtime, not only in instructions.
#[tokio::test]
async fn disabled_browser_skill_refuses_tab_calls_at_runtime() {
    let (tx, rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings {
        disabled_built_in_skills: vec!["browser".to_owned()],
        ..Default::default()
    });
    let port = CountingPort::new(None);
    let s = Supervisor::with_app_engine(crate::screen::test_support::ensure_helper(), None)
        .with_tab_port(Some(port.clone() as Arc<dyn TabPort>))
        .with_browser_policy(Arc::new(
            crate::screen::browser_policy::SettingsBrowserPolicy::new(rx),
        ));
    let result = cell(&s, "turn", "skill-off", OPEN_AND_REPORT).await;
    assert_eq!(
        result.frame["value"],
        json!(["browser_disabled", true, false]),
        "{}",
        result.frame
    );
    assert_eq!(port.sends(), 0);
    drop(tx);
}

/// No desktop browser and a headless helper without an installed browser answers a structured
/// browser_not_installed (and helper_unavailable while the helper is down), never the generic
/// "open the GOAT desktop app" refusal.
#[tokio::test]
async fn unavailable_tab_port_reports_structured_reason() {
    use crate::screen::relay::TabUnavailableReason;
    for (reason, code) in [
        (
            Some(TabUnavailableReason::BrowserNotInstalled),
            "browser_not_installed",
        ),
        (
            Some(TabUnavailableReason::HelperUnavailable),
            "helper_unavailable",
        ),
        (None, "browser_unavailable"),
    ] {
        let port = CountingPort::new(reason);
        let s = Supervisor::with_app_engine(crate::screen::test_support::ensure_helper(), None)
            .with_tab_port(Some(port.clone() as Arc<dyn TabPort>))
            .with_browser_policy(Arc::new(
                crate::screen::browser_policy::AllowAllBrowserPolicy,
            ));
        let result = cell(&s, "turn", code, OPEN_AND_REPORT).await;
        assert_eq!(result.frame["value"][0], json!(code), "{}", result.frame);
        assert_eq!(
            result.frame["value"][2],
            json!(false),
            "nothing started: {}",
            result.frame
        );
    }
}

#[tokio::test]
async fn tab_emulate_sends_checked_options_and_the_cell_end_resets_the_tab() {
    let relay = relay();
    let seen = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let seen_c = seen.clone();
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Emulate { tab_ref, emulation } => {
            seen_c
                .lock()
                .unwrap()
                .push(json!({"tab": tab_ref.tab_id.as_str(), "emulation": emulation}));
            Some(ok(Some(json!({"emulation": emulation}))))
        }
        other => desktop(other),
    });
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-emulate",
        "c-emulate",
        r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            await t.emulate({ viewport: { width: 390, height: 844, isMobile: true, hasTouch: true }, colorScheme: 'dark' });
            await t.emulate({ reducedMotion: 'reduce', offline: true, latencyMs: 300 });
            const bad = [];
            for (const o of [{}, { reset: true, offline: true }, { viewport: { width: 50, height: 800 } }, { latencyMs: 20000 }, { reset: false }]) {
                try { await t.emulate(o); bad.push('ok'); }
                catch (e) { bad.push([e.code, e.nothingSent]); }
            }
            try { await t.emulate({ geolocation: {} }); bad.push('ok'); } catch (e) { bad.push(e.code); }
            return bad;
            "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    let refused = json!(["invalid_argument", true]);
    assert_eq!(
        res.frame["value"],
        json!([
            refused,
            refused,
            refused,
            refused,
            refused,
            "invalid_argument"
        ])
    );
    let seen = seen.lock().unwrap().clone();
    assert_eq!(
        seen.len(),
        3,
        "two emulate calls and one end-of-cell reset: {seen:?}"
    );
    assert_eq!(
        seen[0]["emulation"],
        json!({"viewport":{"width":390,"height":844,"isMobile":true,"hasTouch":true},"colorScheme":"dark"})
    );
    assert_eq!(
        seen[1]["emulation"],
        json!({"reducedMotion":"reduce","offline":true,"latencyMs":300})
    );
    assert_eq!(seen[2]["emulation"], json!({"reset": true}));
    assert_eq!(seen[2]["tab"], seen[0]["tab"]);
}

/// The agent sees a picture only after its cell, when the emulated layout is gone.
#[tokio::test]
async fn a_picture_of_an_emulated_layout_is_not_clickable_in_the_next_cell() {
    let relay = relay();
    let clicks = Arc::new(std::sync::Mutex::new(0usize));
    let clicks_c = clicks.clone();
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Emulate { .. } => Some(ok(Some(json!({})))),
        ScreenTabRequest::Click { .. } => {
            *clicks_c.lock().unwrap() += 1;
            desktop(req)
        }
        other => desktop(other),
    });
    let s = supervisor(&relay, None);
    let click = "try { await t.click([1, 1]); return 'sent'; } catch (e) { return [e.code, e.nothingSent]; }";
    let stale = json!(["stale_reference", true]);
    for (n, (look, then, wanted)) in [
        ("await t.setViewport(390, 844); await t.screenshot();", click, stale.clone()),
        // Network options leave the page, and a picture of it, where it is.
        ("await t.emulate({ latencyMs: 5 }); await t.screenshot();", click, json!("sent")),
        ("await t.emulate({ colorScheme: 'dark' }); await t.emulate({ offline: true }); await t.screenshot();", click, stale.clone()),
        // Another binding of the same tab is laid out again too.
        ("globalThis.t = await screen.tab({ tabId: 'tab-2' }); globalThis.u = await screen.tab({ tabId: 'tab-2' }); await t.screenshot(); await u.setViewport(390, 844);", click, stale),
    ]
    .into_iter()
    .enumerate()
    {
        let before = *clicks.lock().unwrap();
        let turn = format!("turn-layout-{n}");
        let first = format!(
            "globalThis.t = await screen.openTab({{url: 'http://localhost:3000'}}); {look} return 1"
        );
        let res = cell(&s, &turn, &format!("look-{n}"), &first).await;
        assert_eq!(res.frame["status"], "completed", "{}", res.frame);
        let res = cell(&s, &turn, &format!("act-{n}"), then).await;
        assert_eq!(res.frame["value"], wanted, "{look}: {}", res.frame);
        let sent = usize::from(wanted == "sent");
        assert_eq!(*clicks.lock().unwrap() - before, sent, "{look}");
    }
}

#[tokio::test]
async fn script_reset_refusals_are_retried_before_the_next_cell() {
    let relay = relay();
    let resets = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = resets.clone();
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Emulate { emulation, .. } => {
            if emulation.is_reset()
                && observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst) < 2
            {
                return Some(ScreenTabOutcome::Refused {
                    reason: goat2_contracts::screen_relay::ScreenTabRefusalReason::Unavailable,
                    receipt: None,
                    diagnostic: None,
                });
            }
            Some(ok(Some(json!({}))))
        }
        other => desktop(other),
    });
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-script",
        "override",
        r#"
        const t = await screen.openTab({url:'http://localhost:3000'});
        await t.emulate({javaScriptEnabled:false});
        try { await t.emulate({reset:true}); } catch (error) { return error.code; }
        return 'unexpected';
    "#,
    )
    .await;
    assert_ne!(res.frame["value"], "unexpected");
    assert_eq!(resets.load(std::sync::atomic::Ordering::SeqCst), 2);
    let res = cell(&s, "turn-script", "recover", "return 42;").await;
    assert_eq!(res.frame["value"], 42);
    assert_eq!(resets.load(std::sync::atomic::Ordering::SeqCst), 3);
}

#[tokio::test]
async fn tab_emulate_reset_inside_the_cell_needs_no_second_reset_and_reads_send_none() {
    let relay = relay();
    let emulations = Arc::new(std::sync::Mutex::new(0usize));
    let emulations_c = emulations.clone();
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Emulate { .. } => {
            *emulations_c.lock().unwrap() += 1;
            Some(ok(Some(json!({}))))
        }
        other => desktop(other),
    });
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-emulate-reset",
        "c-emulate-reset",
        r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            await t.emulate({ colorScheme: 'light' });
            await t.emulate({ reset: true });
            return 'done';
            "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    assert_eq!(*emulations.lock().unwrap(), 2);

    let res = cell(
        &s,
        "turn-emulate-reset",
        "c-reads-only",
        r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            await t.analyze();
            return 'done';
            "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    assert_eq!(
        *emulations.lock().unwrap(),
        2,
        "a cell that never emulated sends no reset"
    );
}

#[tokio::test]
async fn tab_network_ws_frames_and_analyze_route_filters_and_fit_the_return_budget() {
    let relay = relay();
    let seen = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let seen_c = seen.clone();
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Network { query, .. } => {
            seen_c.lock().unwrap().push(json!({"network": query}));
            let entries: Vec<Value> = (0..200)
                .map(|i| json!({"url": format!("https://example.test/api/{i}"), "pad": "x".repeat(1024)}))
                .collect();
            Some(ok(Some(json!({"entries": entries, "dropped": 0}))))
        }
        ScreenTabRequest::WsFrames { query, .. } => {
            seen_c.lock().unwrap().push(json!({"ws": query}));
            Some(ok(Some(
                json!({"entries": [{"direction": "received", "size": 12}]}),
            )))
        }
        ScreenTabRequest::Analyze { .. } => {
            seen_c.lock().unwrap().push(json!("analyze"));
            Some(ok(Some(
                json!({"page": {"origin": "https://example.test"}}),
            )))
        }
        other => desktop(other),
    });
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-inspect",
        "c-inspect",
        r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            const net = await t.network({ url: '/api/', method: 'GET', status: 200, resourceType: 'fetch', failedOnly: false, limit: 200 });
            const ws = await t.wsFrames({ direction: 'received', limit: 5 });
            const site = await t.analyze();
            const bad = [];
            for (const call of [() => t.network({ limit: 0 }), () => t.network({ status: 42 }), () => t.wsFrames({ direction: 'both' })]) {
                try { await call(); bad.push('ok'); } catch (e) { bad.push([e.code, e.nothingSent]); }
            }
            try { await t.network({ includeBody: true }); bad.push('ok'); } catch (e) { bad.push(e.code); }
            return { kept: net.entries.length, truncated: net.truncated, lastUrl: net.entries[net.entries.length - 1].url, ws: ws.entries.length, origin: site.page.origin, bad };
            "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    let value = &res.frame["value"];
    assert_eq!(value["truncated"], true, "{value}");
    assert!(value["kept"].as_u64().unwrap() < 200, "{value}");
    assert_eq!(
        value["lastUrl"], "https://example.test/api/199",
        "newest entries are kept"
    );
    assert_eq!(value["ws"], 1);
    assert_eq!(value["origin"], "https://example.test");
    let refused = json!(["invalid_argument", true]);
    assert_eq!(
        value["bad"],
        json!([refused, refused, refused, "invalid_argument"])
    );
    assert_eq!(
        *seen.lock().unwrap(),
        vec![
            json!({"network": {"url": "/api/", "method": "GET", "status": 200, "resourceType": "fetch", "failedOnly": false, "limit": 200}}),
            json!({"ws": {"direction": "received", "limit": 5}}),
            json!("analyze"),
        ]
    );
}

#[tokio::test]
async fn tab_emulate_is_reset_when_the_cell_is_stopped() {
    let relay = relay();
    let emulations = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let emulations_c = emulations.clone();
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Emulate { emulation, .. } => {
            emulations_c.lock().unwrap().push(json!(emulation));
            Some(ok(Some(json!({}))))
        }
        other => desktop(other),
    });
    let s = Arc::new(supervisor(&relay, None));
    let runner = s.clone();
    let run = tokio::spawn(async move {
        let request = CellRequest {
            brain_deadline: None,
            binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
            upload_roots: &[],
            run_id: "run",
            turn_id: "turn-stop",
            cell_id: "c-stop",
            code: "const t = await screen.openTab({url: 'http://localhost:3000'}); await t.emulate({ offline: true }); await new Promise(() => {});",
            reset: false,
            limits: json!({}),
            wall_ms: 30_000,
            mode: crate::screen::goat_port::CellMode::Screen,
            code_ctx: None,
        };
        runner.run(runner.admit("t").unwrap(), request).await
    });
    // The cell proves it emulated before it is stopped (bounded wait, no fixed sleep).
    let started = tokio::time::Instant::now();
    while emulations.lock().unwrap().is_empty() {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "the cell never emulated"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    s.cancel("t");
    let _ = run.await;
    let stopped = tokio::time::Instant::now();
    while emulations.lock().unwrap().len() < 2 {
        assert!(
            stopped.elapsed() < std::time::Duration::from_secs(10),
            "no reset after the stop: {:?}",
            emulations.lock().unwrap()
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(
        *emulations.lock().unwrap(),
        vec![json!({"offline": true}), json!({"reset": true})]
    );
}

#[path = "leapfrog_tests.rs"]
mod leapfrog;

#[path = "lean_wait_tests.rs"]
mod lean_wait;

#[path = "observe_delta_tests.rs"]
mod observe_delta;

// ---- Track 6A-2: blocked browser hosts at the tab dispatcher ----

/// A blocked host (or its subdomain) is refused blocked_host before the port, nothing sent; the list is read live, so
/// a person's change applies to the very next call, and an unlisted host still reaches the port.
#[tokio::test]
async fn blocked_browser_host_is_refused_before_the_port_and_read_live() {
    let (tx, rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings {
        blocked_browser_hosts: vec!["localhost".to_owned()],
        ..Default::default()
    });
    let port = CountingPort::new(None);
    let s = Supervisor::with_app_engine(crate::screen::test_support::ensure_helper(), None)
        .with_tab_port(Some(port.clone() as Arc<dyn TabPort>))
        .with_browser_policy(Arc::new(
            crate::screen::browser_policy::SettingsBrowserPolicy::new(rx),
        ));
    let blocked = cell(&s, "turn", "blocked", OPEN_AND_REPORT).await;
    assert_eq!(
        blocked.frame["value"],
        json!(["blocked_host", true, false]),
        "{}",
        blocked.frame
    );
    assert_eq!(port.sends(), 0, "nothing may reach a browser");

    tx.send_modify(|settings| settings.blocked_browser_hosts = vec!["example.com".to_owned()]);
    let allowed = cell(&s, "turn", "allowed", OPEN_AND_REPORT).await;
    assert_eq!(
        allowed.frame["value"][0], "browser_unavailable",
        "{}",
        allowed.frame
    );
    assert_eq!(port.sends(), 1, "the list is read at each call");
}

/// Browser-Lean-B: the prelude and host carry observe queries, CSS points, drag steps and paths,
/// setViewport and clearStorage to the desktop as checked requests, and refuse bad input unsent.
fn sent_ops(desktop: &FakeDesktop, op: &str) -> Vec<Value> {
    desktop
        .requests()
        .into_iter()
        .map(|(_, _, request)| serde_json::to_value(&request).unwrap())
        .filter(|v| v["op"] == op)
        .collect()
}

#[tokio::test]
async fn tab_observe_query_reaches_the_desktop_as_a_fresh_filtered_read() {
    let relay = relay();
    let desktop = FakeDesktop::attach(&relay, desktop);
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-query",
        "c-query",
        r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            await t.observe();
            await t.observe({ query: 'Sign in' });
            await t.observe({ query: { role: 'button', name: 'Go' } });
            const bad = [];
            for (const o of [{ query: {} }, { query: { text: '' } }, { query: { label: 'x' } }, { query: 'x', diff: true }]) {
                try { await t.observe(o); bad.push('sent'); } catch (e) { bad.push([e.code, e.nothingSent]); }
            }
            return bad;
        "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    let refused = json!(["invalid_argument", true]);
    assert_eq!(
        res.frame["value"],
        json!([refused, refused, refused, refused])
    );
    let observes = sent_ops(&desktop, "observe");
    assert_eq!(observes.len(), 3, "{observes:?}");
    assert!(observes[0].get("query").is_none());
    assert_eq!(observes[1]["query"], json!({"text": "Sign in"}));
    assert_eq!(
        observes[2]["query"],
        json!({"role": "button", "name": "Go"})
    );
    for read in &observes[1..] {
        assert!(
            read.get("mode").is_none() && read.get("diff").is_none(),
            "a query read is fresh: {read}"
        );
    }
}

#[tokio::test]
async fn tab_points_survive_an_observe_and_css_points_need_no_screenshot() {
    let relay = relay();
    let desktop = FakeDesktop::attach(&relay, desktop);
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-points",
        "c-points",
        r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            await t.click({ x: 10, y: 20 });
            await t.click({ x: 11, y: 21 }, { count: 2 });
            await t.screenshot();
            await t.observe();
            await t.click([5, 6]);
            await t.drag({ x: 1, y: 2 }, { x: 30, y: 40 }, { steps: 8 });
            await t.drag({ path: [{ x: 1, y: 1 }, { x: 5, y: 9 }, { x: 9, y: 1 }], steps: 3 });
            let typed;
            try { await t.type('hi', { x: 1, y: 1 }); typed = 'sent'; } catch (e) { typed = e.code; }
            return typed;
        "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    assert_eq!(res.frame["value"], "invalid_argument");
    let clicks = sent_ops(&desktop, "click");
    assert_eq!(clicks.len(), 3, "{clicks:?}");
    assert_eq!(
        clicks[0]["target"],
        json!({"kind":"point","point":{"x":10,"y":20,"coordinateSpace":"css"}})
    );
    assert_eq!(clicks[1]["count"], 2);
    assert_eq!(
        clicks[2]["target"]["point"]["coordinateSpace"], "screenshot",
        "the screenshot point is still valid after a read"
    );
    let drags = sent_ops(&desktop, "drag");
    assert_eq!(drags.len(), 2, "{drags:?}");
    assert_eq!(
        drags[0]["from"],
        json!({"kind":"point","point":{"x":1,"y":2,"coordinateSpace":"css"}})
    );
    assert_eq!(
        drags[0]["to"],
        json!({"kind":"point","point":{"x":30,"y":40,"coordinateSpace":"css"}})
    );
    assert_eq!(drags[0]["steps"], 8);
    assert_eq!(drags[1]["steps"], 3);
    assert_eq!(
        drags[1]["path"],
        json!([{"x":1,"y":1,"coordinateSpace":"css"},{"x":5,"y":9,"coordinateSpace":"css"},{"x":9,"y":1,"coordinateSpace":"css"}])
    );
}

#[tokio::test]
async fn tab_set_viewport_and_clear_storage_send_checked_requests() {
    let relay = relay();
    let desktop = FakeDesktop::attach(&relay, desktop);
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-viewport",
        "c-viewport",
        r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            await t.setViewport(390, 844, { isMobile: true, hasTouch: true });
            await t.clearStorage();
            await t.clearStorage({ storages: ['cookies', 'session_storage'] });
            const bad = [];
            for (const o of [{ storages: [] }, { storages: ['cookies', 'cookies'] }, { storages: ['passwords'] }, { origin: 'https://x.test' }]) {
                try { await t.clearStorage(o); bad.push('sent'); } catch (e) { bad.push([e.code, e.nothingSent]); }
            }
            try { await t.setViewport(50, 50); bad.push('sent'); } catch (e) { bad.push(e.code); }
            try { await t.setViewport(390, 844, { zoom: 2 }); bad.push('sent'); } catch (e) { bad.push(e.code); }
            return bad;
        "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    let refused = json!(["invalid_argument", true]);
    assert_eq!(
        res.frame["value"],
        json!([
            refused,
            refused,
            refused,
            refused,
            "invalid_argument",
            "invalid_argument"
        ])
    );
    let emulates = sent_ops(&desktop, "emulate");
    assert_eq!(
        emulates[0]["emulation"],
        json!({"viewport":{"width":390,"height":844,"isMobile":true,"hasTouch":true}})
    );
    assert_eq!(
        emulates.last().unwrap()["emulation"],
        json!({"reset": true}),
        "the cell end resets it"
    );
    let clears = sent_ops(&desktop, "clear_storage");
    assert_eq!(clears.len(), 2, "{clears:?}");
    assert!(clears[0].get("storages").is_none());
    assert_eq!(clears[1]["storages"], json!(["cookies", "session_storage"]));
}

/// clearStorage never reaches an identity-provider sign-in or payment origin (or a parent domain of one): wiping its
/// cookies would sign the person out. The host refuses with an educational reason before the desktop sees it.
#[tokio::test]
async fn clear_storage_on_identity_provider_or_payment_page_is_refused_before_the_desktop() {
    let relay = relay();
    // The open reply names the page, as the desktop's does, so the host knows where the tab is.
    let desktop = FakeDesktop::attach(&relay, |request| match request {
        ScreenTabRequest::Open { url } => Some(ScreenTabOutcome::Ok {
            tab_ref: Some(tab("env:t", "tab-1", 1)),
            value: ScreenRelayValue::new(json!({"url": url.as_str()})),
            truncated: false,
            receipt: None,
        }),
        other => desktop(other),
    });
    let s = supervisor(&relay, None);
    for (n, url) in [
        "https://accounts.google.com/signin",
        "https://google.com/",
        "https://checkout.stripe.com/pay",
    ]
    .into_iter()
    .enumerate()
    {
        let res = cell(
            &s,
            "turn-protected-clear",
            &format!("c-protected-clear-{n}"),
            &format!(
                "const t = await screen.openTab({{url: '{url}'}}); \
                 try {{ await t.clearStorage({{ storages: ['cookies'] }}); return 'sent'; }} \
                 catch (e) {{ return [e.code, e.nothingSent, e.effectStarted, typeof e.nextStep === 'string' && e.nextStep.length > 0]; }}"
            ),
        )
        .await;
        assert_eq!(
            res.frame["value"],
            json!(["blocked_host", true, false, true]),
            "{url}: {}",
            res.frame
        );
    }
    assert!(sent_ops(&desktop, "clear_storage").is_empty());
    // The app's own origin still clears.
    let res = cell(
        &s,
        "turn-protected-clear",
        "c-protected-clear-app",
        "const t = await screen.openTab({url: 'https://app.example/home'}); await t.clearStorage(); return 'sent';",
    )
    .await;
    assert_eq!(res.frame["value"], json!("sent"), "{}", res.frame);
    assert_eq!(sent_ops(&desktop, "clear_storage").len(), 1);
}

/// tab.evaluate() resolves to the raw value when nothing was cut, and to an explicit envelope (truncated, the
/// partial value, the character counts and a next step) when the browser cut the result, so a partial JSON or HTML
/// string is never mistaken for the whole.
#[tokio::test]
async fn evaluate_surfaces_truncation_metadata_and_keeps_raw_value_when_whole() {
    let relay = relay();
    let partial = "0123456789".repeat(410);
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Evaluate { expression, .. } if expression.as_str() == "cut()" => {
            Some(ok(Some(json!({
                "result": partial,
                "truncated": true,
                "totalChars": 10_000,
                "returnedChars": 4_096,
            }))))
        }
        ScreenTabRequest::Evaluate { .. } => Some(ok(Some(json!({"result": "whole"})))),
        other => desktop(other),
    });
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-eval-cut",
        "eval-cut",
        "const t = await screen.openTab({url:'http://localhost:3000'}); \
            const whole = await t.evaluate('ok()'); \
            const cut = await t.evaluate('cut()'); \
            return { whole, truncated: cut.truncated, len: cut.value.length, totalChars: cut.totalChars, \
              returnedChars: cut.returnedChars, step: typeof cut.nextStep }",
    )
    .await;
    assert_eq!(
        res.frame["value"],
        json!({"whole": "whole", "truncated": true, "len": 4_100, "totalChars": 10_000, "returnedChars": 4_096, "step": "string"}),
        "{}",
        res.frame
    );
}

/// The owner's live frame is unredacted (direct_cdp/ops_live.rs), so no cell method, on a tab
/// target or not, may name it or the person's take-control ops (`tab_batch` steps: batch_tests.rs).
#[test]
fn agent_cells_cannot_reach_the_person_live_view_ops() {
    for name in [
        "live_frame",
        "tab_live_frame",
        "liveFrame",
        "human_take_control",
        "human_release_control",
        "human_input",
        "human_navigate",
        "tab_human_input",
    ] {
        for tab_target in [true, false] {
            assert_eq!(
                super::TabMethod::route(name, tab_target),
                None,
                "{name} (tab target: {tab_target})"
            );
        }
    }
}

/// #7090: when the desktop refuses `openTab` with `unavailable` (zero windows & hidden bootstrap
/// unavailable), the host surfaces a definite refusal (`code: "unavailable"`, `nothingSent: true`,
/// never `unknown_outcome`) and does not poison subsequent calls in the same cell.
#[tokio::test]
async fn open_tab_unavailable_refusal_is_definite_nothing_sent_never_unknown_outcome() {
    use goat2_contracts::screen_relay::ScreenTabRefusalReason;
    let relay = relay();
    let open_attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let attempts_ref = open_attempts.clone();
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Open { .. } => {
            if attempts_ref.fetch_add(1, std::sync::atomic::Ordering::SeqCst) == 0 {
                Some(ScreenTabOutcome::Refused {
                    reason: ScreenTabRefusalReason::Unavailable,
                    receipt: None,
                    diagnostic: None,
                })
            } else {
                desktop(req)
            }
        }
        other => desktop(other),
    });
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-7090",
        "cell-7090",
        "let first; \
         try { await screen.openTab({ url: 'http://localhost:3000' }); first = 'unexpected_ok'; } \
         catch (e) { first = { code: e.code, nothingSent: e.nothingSent, nextStep: e.nextStep }; } \
         const second = await screen.openTab({ url: 'http://localhost:3000' }); \
         return { first, secondOpened: Boolean(second) };",
    )
    .await;
    assert_eq!(res.frame["status"], json!("completed"), "{}", res.frame);
    assert_eq!(res.frame["value"]["first"]["code"], json!("unavailable"));
    assert_eq!(res.frame["value"]["first"]["nothingSent"], json!(true));
    assert!(
        res.frame["value"]["first"]["nextStep"]
            .as_str()
            .is_some_and(
                |step| step.contains("desktop browser window") && !step.contains("observe()")
            ),
        "unavailable nextStep should not tell openTab caller to observe(): {}",
        res.frame["value"]["first"]["nextStep"]
    );
    assert_eq!(res.frame["value"]["secondOpened"], json!(true));
    assert_eq!(open_attempts.load(std::sync::atomic::Ordering::SeqCst), 2);
}

/// What reaches the browser for one select or claim, given the turn's mentions.
async fn tab_request_for(
    hints: &crate::screen::ScreenBindingHints,
    method: super::TabMethod,
    args: Value,
) -> Result<ScreenTabRequest, Value> {
    let relay = relay();
    let desktop = FakeDesktop::attach(&relay, desktop);
    let mut b = crate::screen::child::Bindings::default();
    b.turn = "turn".into();
    let bindings = std::sync::Mutex::new(b);
    let images = std::sync::Mutex::new(Vec::new());
    let ctx = super::TabCallCtx {
        thread: "t",
        run_id: "run",
        turn_id: "turn",
        cell_id: "cell",
        call_id: 1,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        return_bytes: 65_536,
        image_bytes: 1_048_576,
        cursor_phases: None,
        secret_requests: None,
        binding_hints: hints,
        upload_roots: &[],
        site_notes: None,
        browser_policy: &crate::screen::browser_policy::AllowAllBrowserPolicy,
    };
    let frame = json!({ "args": [args] });
    let call = super::call(
        Some(relay.as_ref()),
        &ctx,
        method,
        &frame,
        &bindings,
        &images,
    );
    let (reply, _) = crate::screen::claim_run::scope("run", call).await;
    match desktop.requests().into_iter().next() {
        Some((_, _, request)) => Ok(request),
        None => Err(reply),
    }
}

fn mention(id: &str, tab_id: &str) -> crate::screen::ScreenBindingHints {
    crate::screen::ScreenBindingHints::from_context_records(&[
        goat2_contracts::ComposerContextRecord::Tab {
            mention_id: id.into(),
            tab_id: tab_id.into(),
            title: None,
            url: None,
            environment_id: None,
            browser_instance_id: None,
        },
    ])
}

/// The browser hears of a mention only when the person wrote it, however the agent then names the tab.
#[tokio::test]
async fn only_the_persons_own_mention_is_passed_on_as_consent() {
    use super::TabMethod::{ClaimExternalTab, SelectTab};
    let mentioned = |request: Result<ScreenTabRequest, Value>| match request.unwrap() {
        ScreenTabRequest::SelectTab { mention_id, .. }
        | ScreenTabRequest::ClaimExternalTab { mention_id, .. } => {
            mention_id.map(|id| id.as_str().to_owned())
        }
        other => panic!("{other:?}"),
    };
    let person = mention("tab_1", "mine").from_person();
    let agent = mention("tab_1", "mine");
    for (method, args) in [
        (SelectTab, json!({"mentionId": "tab_1"})),
        (SelectTab, json!({"tabId": "mine"})),
        (ClaimExternalTab, json!({"tabId": "mine"})),
        (
            ClaimExternalTab,
            json!({"tabId": "mine", "engine": "builtin"}),
        ),
    ] {
        let got = tab_request_for(&person, method, args.clone()).await;
        assert_eq!(mentioned(got).as_deref(), Some("tab_1"), "{args}");
        let got = tab_request_for(&agent, method, args.clone()).await;
        assert_eq!(mentioned(got), None, "{args}");
    }
    // Another tab, or a mention id the agent adds to a claim, is no consent.
    let got = tab_request_for(&person, SelectTab, json!({"tabId": "other"})).await;
    assert_eq!(mentioned(got), None);
    let forged = json!({"tabId": "other", "mentionId": "tab_1"});
    let got = tab_request_for(&person, ClaimExternalTab, forged).await;
    assert_eq!(mentioned(got), None);
}

#[tokio::test]
async fn a_mention_id_two_messages_share_is_refused_and_the_tab_id_still_works() {
    use super::TabMethod::SelectTab;
    let mut hints = mention("tab_1", "first").from_person();
    hints.merge(mention("tab_1", "second").from_person());
    let reply = tab_request_for(&hints, SelectTab, json!({"mentionId": "tab_1"}))
        .await
        .unwrap_err();
    assert_eq!(reply["error"]["code"], "unsupported", "{reply}");
    let got = tab_request_for(&hints, SelectTab, json!({"tabId": "second"})).await;
    assert!(
        matches!(
            got,
            Ok(ScreenTabRequest::SelectTab {
                mention_id: Some(_),
                ..
            })
        ),
        "{got:?}"
    );
}

/// Without an engine the id says where the tab is.
#[tokio::test]
async fn a_claim_without_an_engine_follows_the_tab_id() {
    use goat2_contracts::BrowserEngine::{Builtin, Chrome};
    let hints = crate::screen::ScreenBindingHints::default();
    for (id, engine) in [
        ("chrome:12", Chrome),
        ("42", Chrome),
        ("0f0e-tab", Builtin),
        (r#"["goat2-local","t",null,"x"]"#, Builtin),
    ] {
        let got = tab_request_for(
            &hints,
            super::TabMethod::ClaimExternalTab,
            json!({ "tabId": id }),
        )
        .await
        .unwrap();
        assert!(
            matches!(&got, ScreenTabRequest::ClaimExternalTab { engine: e, .. } if *e == engine),
            "{id}: {got:?}"
        );
    }
}

#[tokio::test]
async fn unsupported_script_emulation_does_not_block_following_cells() {
    let relay = relay();
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Emulate { .. } => Some(ScreenTabOutcome::Refused {
            reason: goat2_contracts::screen_relay::ScreenTabRefusalReason::UnsupportedOp,
            receipt: None,
            diagnostic: None,
        }),
        other => desktop(other),
    });
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-script",
        "unsupported",
        r#"
        const t = await screen.openTab({url:'http://localhost:3000'});
        try { await t.emulate({javaScriptEnabled:false}); } catch (error) { return error.code; }
    "#,
    )
    .await;
    assert_eq!(res.frame["value"], "unsupported_op");
    let res = cell(&s, "turn-script", "next", "return 42;").await;
    assert_eq!(res.frame["value"], 42);
}

#[tokio::test]
async fn desktop_takeover_leaves_the_next_cell_free_to_reclaim() {
    let relay = relay();
    let resets = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = resets.clone();
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Emulate { emulation, .. } if emulation.is_reset() => {
            observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Some(ScreenTabOutcome::Refused {
                reason: goat2_contracts::screen_relay::ScreenTabRefusalReason::UserInControl,
                receipt: None,
                diagnostic: None,
            })
        }
        ScreenTabRequest::Emulate { .. } => Some(ok(Some(json!({})))),
        other => desktop(other),
    });
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "takeover",
        "emulate",
        r#"
        const t = await screen.openTab({url:'http://localhost:3000'});
        screen.state.t = t;
        await t.emulate({javaScriptEnabled:false});
    "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    let res = cell(
        &s,
        "takeover",
        "claim",
        "await screen.state.t.claim(); return 'claimed';",
    )
    .await;
    assert_eq!(res.frame["value"], "claimed", "{}", res.frame);
    assert_eq!(resets.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[path = "ref_guard_tests.rs"]
mod ref_guard_tests;
