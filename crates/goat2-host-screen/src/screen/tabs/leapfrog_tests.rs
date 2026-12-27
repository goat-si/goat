//! Browser 4.1 host calls (2026-12-09): locators, openTab profiles, waitForFunction, waitFor
//! download, pdf, annotatedScreenshot, exportHar and route / unroute (fail-open at cell end).

use super::*;

fn collect(
    relay: &Arc<TabRelay>,
    answer: impl Fn(&ScreenTabRequest) -> Option<ScreenTabOutcome> + Send + Sync + 'static,
) -> (FakeDesktop, Arc<std::sync::Mutex<Vec<Value>>>) {
    let seen = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let seen_c = seen.clone();
    let desktop = FakeDesktop::attach(relay, move |req| {
        let wire = serde_json::to_value(req).unwrap();
        if wire["op"] != "open" {
            seen_c.lock().unwrap().push(wire);
        }
        answer(req)
    });
    (desktop, seen)
}

fn without_tab_ref(mut v: Value) -> Value {
    v.as_object_mut().map(|o| o.remove("tabRef"));
    v
}

#[tokio::test]
async fn text_label_placeholder_and_test_id_locators_resolve_through_the_read_only_chain() {
    let relay = relay();
    let (_desktop, seen) = collect(&relay, |req| match req {
        ScreenTabRequest::Evaluate { .. } => Some(ok(Some(
            json!({"result": {"status": "ok", "selector": "html > :nth-child(2) > :nth-child(1)", "count": 1, "text": "Save"}}),
        ))),
        other => desktop(other),
    });
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-locators",
        "c-locators",
        r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            await t.getByText('Save', { exact: true }).click();
            await t.getByLabel('Email').fill('ada@example.com');
            await t.getByPlaceholder('Search').type('goat');
            const n = await t.locator('form').getByTestId('submit').count();
            const bad = [];
            for (const call of [() => t.getByText(''), () => t.getByLabel('x', { exact: 1 }), () => t.getByTestId(5), () => t.getByPlaceholder('x', { name: 'y' })]) {
                try { call(); bad.push('ok'); } catch (e) { bad.push([e.code, e.nothingSent]); }
            }
            return { n, bad };
            "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    let refused = json!(["invalid_argument", true]);
    assert_eq!(
        res.frame["value"]["bad"],
        json!([refused, refused, refused, refused])
    );
    let seen = seen.lock().unwrap().clone();
    let expressions: Vec<&str> = seen
        .iter()
        .filter(|r| r["op"] == "evaluate")
        .map(|r| r["expression"].as_str().unwrap())
        .collect();
    assert_eq!(expressions.len(), 4, "{seen:?}");
    assert!(expressions[0].contains(r#""kind":"text","text":"Save","exact":true"#));
    assert!(expressions[1].contains(r#""kind":"label","text":"Email","exact":false"#));
    assert!(expressions[2].contains(r#""kind":"placeholder","text":"Search""#));
    assert!(
        expressions[3]
            .contains(r#"{"kind":"css","selector":"form"},{"kind":"testid","id":"submit"}"#)
    );
    for expression in &expressions {
        assert!(!expression.contains("document.cookie"));
    }
    // Each resolved locator acted on the selector it resolved to.
    let acted: Vec<&str> = seen
        .iter()
        .filter(|r| ["click", "set_value", "type_text"].contains(&r["op"].as_str().unwrap()))
        .map(|r| r["op"].as_str().unwrap())
        .collect();
    assert!(
        acted.contains(&"click") && acted.contains(&"set_value"),
        "{seen:?}"
    );
}

// The DOM chain starts from [document]; the evaluate guard reads a list holding document as document
// itself, so the chain script must never index into that list (nth, first, last, filter, count, text).
#[tokio::test]
async fn nth_first_last_and_filter_chains_pass_the_evaluate_guard() {
    let relay = relay();
    let (_desktop, seen) = collect(&relay, |req| match req {
        ScreenTabRequest::Evaluate { .. } => Some(ok(Some(
            json!({"result": {"status": "ok", "selector": "html > :nth-child(2)", "count": 2, "text": "Row"}}),
        ))),
        other => desktop(other),
    });
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-locator-nth",
        "c-locator-nth",
        r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            const a = await t.locator('li').nth(1).text();
            const b = await t.getByText('Row').first().text();
            const c = await t.locator('ul').getByText('Row').last().count();
            const d = await t.locator('li').filter({ hasText: 'Row' }).nth(-1).text();
            return { a, b, c, d };
            "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    assert_eq!(
        res.frame["value"],
        json!({"a": "Row", "b": "Row", "c": 2, "d": "Row"})
    );
    let seen = seen.lock().unwrap().clone();
    let expressions: Vec<&str> = seen
        .iter()
        .filter(|r| r["op"] == "evaluate")
        .map(|r| r["expression"].as_str().unwrap())
        .collect();
    assert_eq!(expressions.len(), 4, "{seen:?}");
    assert!(expressions[0].contains(r#"{"kind":"nth","index":1}"#));
    assert!(
        expressions[3].contains(r#"{"kind":"filter","hasText":"Row"},{"kind":"nth","index":-1}"#)
    );
    for expression in &expressions {
        assert!(!crate::screen::is_blocked_cookie_evaluate_expression(
            expression
        ));
    }
}

#[tokio::test]
async fn open_tab_with_a_profile_uses_its_own_op_and_refuses_ambiguous_choices_unsent() {
    let relay = relay();
    let seen = Arc::new(std::sync::Mutex::new(Vec::<Value>::new()));
    let seen_c = seen.clone();
    let _desktop = FakeDesktop::attach(&relay, move |req| {
        seen_c
            .lock()
            .unwrap()
            .push(serde_json::to_value(req).unwrap());
        match req {
            ScreenTabRequest::OpenWithProfile { .. } => desktop(&ScreenTabRequest::Open {
                url: goat2_contracts::screen_relay::ScreenRelayUrl::new("http://x").unwrap(),
            }),
            other => desktop(other),
        }
    });
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-profile",
        "c-profile",
        r#"
            const a = await screen.openTab({ url: 'http://localhost:3000', incognito: true });
            const b = await screen.openTab({ url: 'http://localhost:3000', profileId: 'work' });
            await screen.openTab({ url: 'http://localhost:3000' });
            const bad = [];
            for (const q of [{ url: 'http://localhost:3000', profileId: 'work', incognito: true }, { url: 'http://localhost:3000', profileId: '../x' }, { url: 'http://localhost:3000', incognito: false }, { url: 'http://localhost:3000', partition: 'persist:x' }]) {
                try { await screen.openTab(q); bad.push('ok'); } catch (e) { bad.push([e.code, e.nothingSent]); }
            }
            return { a: a.kind, b: b.kind, bad };
            "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    let refused = json!(["invalid_argument", true]);
    assert_eq!(
        res.frame["value"]["bad"],
        json!([refused, refused, refused, refused])
    );
    let seen = seen.lock().unwrap().clone();
    assert_eq!(
        seen,
        vec![
            json!({"op":"open_with_profile","url":"http://localhost:3000","profile":{"incognito":true}}),
            json!({"op":"open_with_profile","url":"http://localhost:3000","profile":{"profileId":"work"}}),
            json!({"op":"open","url":"http://localhost:3000"}),
        ]
    );
}

#[tokio::test]
async fn wait_for_function_keeps_the_cookie_fence_and_bounds_and_download_waits_get_their_own_op() {
    let relay = relay();
    let (desktop_fake, seen) = collect(&relay, |req| match req {
        ScreenTabRequest::WaitForFunction { .. } => Some(ok(Some(
            json!({"status": "met", "met": true, "value": true, "polls": 3}),
        ))),
        ScreenTabRequest::WaitForDownload { .. } => Some(ok(Some(
            json!({"status": "met", "met": true, "download": {"filename": "report.csv", "path": "/tmp/goat2-downloads/report.csv", "bytes": 12, "state": "completed"}}),
        ))),
        other => desktop(other),
    });
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-wait-fn",
        "c-wait-fn",
        r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            const ready = await t.waitForFunction('window.appReady === true', { timeoutMs: 5000, pollingMs: 100 });
            const dl = await t.waitFor({ download: { filename: '.csv' } }, { timeoutMs: 60000 });
            await t.waitFor({ download: true });
            const bad = [];
            for (const call of [
                () => t.waitForFunction('document.cookie.length > 0'),
                () => t.waitForFunction('window["coo" + "kieStore"]', { timeoutMs: 40000 }),
                () => t.waitForFunction('1', { pollingMs: 5 }),
                () => t.waitForFunction(() => true),
                () => t.waitFor({ download: true, text: 'x' }),
                () => t.waitFor({ download: { saveAs: '/etc/passwd' } }),
                () => t.waitFor({ download: true }, { timeoutMs: 200000 }),
                () => t.verify({ download: true }),
            ]) {
                try { await call(); bad.push('ok'); } catch (e) { bad.push([e.code, e.nothingSent]); }
            }
            return { ready: ready.met, file: dl.download.filename, met: dl.met, bad };
            "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    let value = &res.frame["value"];
    assert_eq!(value["ready"], true);
    assert_eq!(value["met"], true);
    assert_eq!(value["file"], "report.csv");
    let invalid = json!(["invalid_argument", true]);
    assert_eq!(
        value["bad"],
        json!([
            ["redaction_refused", true],
            invalid,
            invalid,
            invalid,
            invalid,
            invalid,
            invalid,
            "ok"
        ]),
        "{value}"
    );
    let seen: Vec<Value> = seen
        .lock()
        .unwrap()
        .iter()
        .cloned()
        .map(without_tab_ref)
        .collect();
    assert_eq!(
        seen,
        vec![
            // Part 4-2: the opened tab's page was unknown, so the first call that could act on it read its status.
            json!({"op":"status"}),
            json!({"op":"wait_for_function","expression":"window.appReady === true","timeoutMs":5000,"pollingMs":100}),
            json!({"op":"wait_for_download","filename":".csv","timeoutMs":60000}),
            json!({"op":"wait_for_download","timeoutMs":30000}),
            // verify({ download }) is a short download check (the prelude verifies with 250 ms).
            json!({"op":"wait_for_download","timeoutMs":250}),
        ]
    );
    // Only the open could have landed: the waits are reads.
    assert_eq!(res.possibly_landed_call_ids, vec![1]);
    drop(desktop_fake);
}

#[tokio::test]
async fn pdf_is_saved_owner_only_on_the_host_and_a_non_pdf_reply_is_refused() {
    let relay = relay();
    let pdf = b"%PDF-1.7\n1 0 obj << >> endobj\ntrailer << >>\n%%EOF\n".to_vec();
    let encoded = base64::engine::general_purpose::STANDARD.encode(&pdf);
    let flip = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let flip_c = flip.clone();
    let (_desktop, seen) = collect(&relay, move |req| match req {
        ScreenTabRequest::Pdf { .. } => {
            if flip_c.swap(true, std::sync::atomic::Ordering::SeqCst) {
                Some(ok(Some(
                    json!({"base64": base64::engine::general_purpose::STANDARD.encode(b"<html>not a pdf</html>")}),
                )))
            } else {
                Some(ok(Some(json!({"base64": encoded, "pages": 1}))))
            }
        }
        other => desktop(other),
    });
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-pdf",
        "c-pdf",
        r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            const saved = await t.pdf({ paper: 'a4', landscape: true, pageRanges: '1-2' });
            let second;
            try { await t.pdf(); second = 'ok'; } catch (e) { second = e.code; }
            let bad;
            try { await t.pdf({ headerTemplate: '<span class=url></span>' }); bad = 'ok'; } catch (e) { bad = [e.code, e.nothingSent]; }
            return { saved, second, bad };
            "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    let value = &res.frame["value"];
    assert_eq!(value["second"], "invalid_reply");
    assert_eq!(value["bad"], json!(["invalid_argument", true]));
    assert_eq!(value["saved"]["bytes"], pdf.len());
    assert_eq!(value["saved"]["pages"], 1);
    let path = std::path::PathBuf::from(value["saved"]["path"].as_str().unwrap());
    assert!(
        path.starts_with(std::env::temp_dir().join("goat2-screen-pdf")),
        "{path:?}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), pdf);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }
    let _ = std::fs::remove_file(&path);
    let seen: Vec<Value> = seen
        .lock()
        .unwrap()
        .iter()
        .cloned()
        .map(without_tab_ref)
        .collect();
    assert_eq!(
        seen[0],
        json!({"op":"pdf","pdf":{"landscape":true,"paper":"a4","pageRanges":"1-2"}})
    );
    assert_eq!(
        seen.len(),
        2,
        "the header template call was refused before sending"
    );
}

fn png_base64(width: u32, height: u32) -> String {
    let img = image::RgbaImage::from_pixel(width, height, image::Rgba([255, 255, 255, 255]));
    let mut out = Vec::new();
    image::DynamicImage::ImageRgba8(img)
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    base64::engine::general_purpose::STANDARD.encode(out)
}

#[tokio::test]
async fn annotated_screenshot_numbers_boxes_as_the_observation_and_uses_the_redacted_capture() {
    let relay = relay();
    let (_desktop, seen) = collect(&relay, |req| match req {
        ScreenTabRequest::Observe { .. } => Some(ok(Some(json!({
            "version": 1, "ref": {"threadId": "env:t", "tabId": "tab-1", "generation": 1}, "surfaceGeneration": 2,
            "url": "http://localhost:3000/", "title": "Home", "frames": [],
            "elements": [
                {"frameId": "f", "backendNodeId": 5, "role": "button", "name": "Save", "bounds": {"x": 10, "y": 20, "width": 80, "height": 30}},
                {"frameId": "f", "backendNodeId": 6, "role": "textbox", "omitted": "sensitive", "bounds": {"x": 10, "y": 80, "width": 200, "height": 30}},
                {"frameId": "f", "backendNodeId": 7, "role": "link", "name": "Help", "bounds": {"x": 300, "y": 20, "width": 40, "height": 20}}
            ],
            "truncated": false, "omitted": {"total": 1, "byReason": {"sensitive": 1}}, "limits": {}, "delivery": {}
        })))),
        ScreenTabRequest::Screenshot { .. } => Some(ok(Some(json!({
            "base64": png_base64(800, 600), "mimeType": "image/png", "width": 800, "height": 600,
            "cssWidth": 400, "cssHeight": 300
        })))),
        other => desktop(other),
    });
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-annotate",
        "c-annotate",
        r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            const shot = await t.annotatedScreenshot();
            await t.click(3);
            let bad;
            try { await t.observe({ annotate: true }); bad = 'ok'; } catch (e) { bad = [e.code, e.nothingSent]; }
            return { marks: shot.marks, hasImage: typeof shot.imageRef === 'string', text: shot.text, bad };
            "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    let value = &res.frame["value"];
    assert_eq!(
        value["marks"],
        json!([
            {"n": 1, "box": {"x": 10, "y": 20, "width": 80, "height": 30}},
            {"n": 3, "box": {"x": 300, "y": 20, "width": 40, "height": 20}}
        ]),
        "the sensitive field gets no box; numbers are the observation's [N]"
    );
    assert_eq!(value["hasImage"], true, "{value}");
    assert!(
        value["text"]
            .as_str()
            .unwrap()
            .contains("[3] link \"Help\"")
    );
    assert_eq!(value["bad"], json!(["invalid_argument", true]));
    let seen = seen.lock().unwrap().clone();
    let ops: Vec<&str> = seen.iter().map(|r| r["op"].as_str().unwrap()).collect();
    assert_eq!(
        ops,
        vec!["observe", "screenshot", "observe", "click"],
        "annotate is never sent to the desktop"
    );
    assert!(seen[0].get("annotate").is_none());
    assert_eq!(
        seen[3]["target"]["elementRef"]["backendNodeId"], 7,
        "mark 3 clicks element [3]"
    );
}

#[tokio::test]
async fn export_har_forwards_filters_and_fits_the_return_budget_oldest_first() {
    let relay = relay();
    let (_desktop, seen) = collect(&relay, |req| match req {
        ScreenTabRequest::ExportHar { .. } => {
            let entries: Vec<Value> = (0..200)
                .map(|i| json!({"request": {"url": format!("https://example.test/api/{i}")}, "pad": "x".repeat(1024)}))
                .collect();
            Some(ok(Some(
                json!({"har": {"log": {"version": "1.2", "entries": entries}}}),
            )))
        }
        other => desktop(other),
    });
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-har",
        "c-har",
        r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            const out = await t.exportHar({ url: '/api/', limit: 200 });
            const entries = out.har.log.entries;
            let bad;
            try { await t.exportHar({ includeBodies: true }); bad = 'ok'; } catch (e) { bad = [e.code, e.nothingSent]; }
            return { kept: entries.length, truncated: out.truncated, last: entries[entries.length - 1].request.url, bad };
            "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    let value = &res.frame["value"];
    assert_eq!(value["truncated"], true);
    assert!(value["kept"].as_u64().unwrap() < 200);
    assert_eq!(value["last"], "https://example.test/api/199");
    assert_eq!(value["bad"], json!(["invalid_argument", true]));
    let seen: Vec<Value> = seen
        .lock()
        .unwrap()
        .iter()
        .cloned()
        .map(without_tab_ref)
        .collect();
    assert_eq!(
        seen,
        vec![json!({"op":"export_har","query":{"url":"/api/","limit":200}})]
    );
}

#[tokio::test]
async fn routes_are_sent_target_scoped_refused_on_blocked_hosts_and_cleared_when_the_cell_ends() {
    let relay = relay();
    let (_desktop, seen) = collect(&relay, |req| match req {
        ScreenTabRequest::Route { .. } | ScreenTabRequest::Unroute { .. } => {
            Some(ok(Some(json!({"routes": 1}))))
        }
        other => desktop(other),
    });
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-route",
        "c-route",
        r#"
            const t = await screen.openTab({url: 'http://localhost:3000'});
            await t.route('*/api/user', { fulfill: { json: { name: 'Ada' } } }, { times: 1 });
            await t.route('*.png', 'abort');
            await t.route('*/api/*', { continue: { headers: { 'x-trace': 'abc' }, removeHeaders: ['x-debug'] } });
            await t.route('*/slow/*', { delay: 250 });
            await t.unroute('*.png');
            const bad = [];
            for (const call of [
                () => t.route('https://accounts.google.com/*', 'abort'),
                () => t.route('https://github.com/login*', { fulfill: { body: 'fake' } }),
                () => t.route('https://www.paypal.com/*', 'continue'),
                () => t.route('*', { continue: { headers: { Cookie: 'sid=1' } } }),
                () => t.route('*', { continue: { headers: { Authorization: 'Bearer x' } } }),
                () => t.route('*', { fulfill: { headers: { 'Set-Cookie': 'sid=1' } } }),
                () => t.route('*', { continue: { url: 'https://evil.example/' } }),
                () => t.route('*', { delay: 60000 }),
                () => t.route('*', { redirect: 'x' }),
            ]) {
                try { await call(); bad.push('ok'); } catch (e) { bad.push([e.code, e.nothingSent]); }
            }
            return bad;
            "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    let invalid = json!(["invalid_argument", true]);
    let blocked = json!(["blocked_host", true]);
    assert_eq!(
        res.frame["value"],
        json!([
            blocked, blocked, blocked, invalid, invalid, invalid, invalid, invalid, invalid
        ])
    );
    let seen: Vec<Value> = seen
        .lock()
        .unwrap()
        .iter()
        .cloned()
        .map(without_tab_ref)
        .collect();
    assert_eq!(
        seen,
        vec![
            json!({"op":"status"}),
            json!({"op":"route","route":{"pattern":"*/api/user","action":{"kind":"fulfill","status":200,"body":"{\"name\":\"Ada\"}","contentType":"application/json"},"times":1}}),
            json!({"op":"route","route":{"pattern":"*.png","action":{"kind":"abort"}}}),
            json!({"op":"route","route":{"pattern":"*/api/*","action":{"kind":"continue","setHeaders":[{"name":"x-trace","value":"abc"}],"removeHeaders":["x-debug"]}}}),
            json!({"op":"route","route":{"pattern":"*/slow/*","action":{"kind":"delay","ms":250}}}),
            json!({"op":"unroute","pattern":"*.png"}),
            // The cell ended: every route on the tab is cleared.
            json!({"op":"unroute"}),
        ]
    );
    // A later cell that never routed sends no clear.
    let res = cell(
        &s,
        "turn-route",
        "c-no-route",
        "const t = await screen.openTab({url: 'http://localhost:3000'}); await t.analyze(); return 1;",
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    assert_eq!(
        seen_count(&_desktop, "unroute"),
        2,
        "the explicit unroute and one end-of-cell clear"
    );
}

fn seen_count(desktop: &FakeDesktop, op: &str) -> usize {
    desktop
        .requests()
        .iter()
        .filter(|(_, _, req)| serde_json::to_value(req).unwrap()["op"] == op)
        .count()
}

#[tokio::test]
async fn routes_are_cleared_when_the_cell_errors_or_is_stopped() {
    let relay = relay();
    let (desktop_fake, _seen) = collect(&relay, |req| match req {
        ScreenTabRequest::Route { .. } | ScreenTabRequest::Unroute { .. } => {
            Some(ok(Some(json!({}))))
        }
        other => desktop(other),
    });
    let s = Arc::new(supervisor(&relay, None));
    // A cell that throws after routing.
    let res = cell(
        &s,
        "turn-route-err",
        "c-route-err",
        "const t = await screen.openTab({url: 'http://localhost:3000'}); await t.route('*', 'abort'); throw new Error('boom');",
    )
    .await;
    assert_ne!(res.frame["status"], "completed", "{}", res.frame);
    assert_eq!(
        seen_count(&desktop_fake, "unroute"),
        1,
        "an errored cell clears its routes"
    );

    // A stopped cell.
    let runner = s.clone();
    let run = tokio::spawn(async move {
        let request = CellRequest {
            brain_deadline: None,
            binding_hints: &crate::screen::ScreenBindingHints::EMPTY,
            upload_roots: &[],
            run_id: "run",
            turn_id: "turn-route-stop",
            cell_id: "c-route-stop",
            code: "const t = await screen.openTab({url: 'http://localhost:3000'}); await t.route('*/api/*', { delay: 10000 }); await new Promise(() => {});",
            reset: false,
            limits: json!({}),
            wall_ms: 30_000,
            mode: crate::screen::goat_port::CellMode::Screen,
            code_ctx: None,
        };
        runner.run(runner.admit("t").unwrap(), request).await
    });
    // The cell proves it routed before it is stopped (bounded wait, no fixed sleep).
    let started = tokio::time::Instant::now();
    while seen_count(&desktop_fake, "route") < 2 {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "the cell never routed"
        );
        // discipline-allow: test-fixed-sleep poll interval inside a bounded 10 s wait for the cell's own proof
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    s.cancel("t");
    let _ = run.await;
    let started = tokio::time::Instant::now();
    while seen_count(&desktop_fake, "unroute") < 2 {
        assert!(
            started.elapsed() < std::time::Duration::from_secs(10),
            "a stopped cell must clear its routes"
        );
        // discipline-allow: test-fixed-sleep poll interval inside a bounded 10 s wait for the cell's own proof
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn b5_observe_diff_delta_wire_avoids_budget_thrash_and_preserves_unchanged_refs() {
    let relay = relay();
    let step = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let step_c = step.clone();
    let clicked_nodes = Arc::new(std::sync::Mutex::new(Vec::<u64>::new()));
    let clicked_c = clicked_nodes.clone();
    let _desktop = FakeDesktop::attach(&relay, move |req| match req {
        ScreenTabRequest::Observe { .. } => {
            let n = step_c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let mut elements: Vec<Value> = (1..=120u64)
                .filter(|&id| !(n >= 1 && id == 3))
                .map(|id| {
                    let name = if n >= 1 && id == 2 {
                        format!("Row {id} UPDATED")
                    } else {
                        format!("Row {id} label with enough padding text for payload size")
                    };
                    json!({
                        "frameId": "F0",
                        "backendNodeId": id,
                        "role": "button",
                        "name": name,
                        "states": if id == 1 { json!(["focused"]) } else { json!([]) }
                    })
                })
                .collect();
            if n >= 1 {
                elements.push(json!({
                    "frameId": "F0",
                    "backendNodeId": 999,
                    "role": "button",
                    "name": "Newly Added Action",
                }));
            }
            Some(ok(Some(json!({
                "version": 1,
                "surfaceGeneration": 10,
                "url": "https://app.example/board",
                "title": "Board",
                "frames": [{"frameId": "F0", "parentFrameId": null, "url": "https://app.example/board"}],
                "elements": elements,
                "truncated": false,
                "omitted": {"total": 0, "byReason": {}},
            }))))
        }
        ScreenTabRequest::Click { target, .. } => {
            let wire = serde_json::to_value(target).unwrap();
            if let Some(bid) = wire["elementRef"]["backendNodeId"].as_u64() {
                clicked_c.lock().unwrap().push(bid);
            }
            Some(ok(Some(json!({"pressed": true}))))
        }
        other => desktop(other),
    });

    // Direct unit check on build_observation: delta_only wire payload is tiny compared to full.
    let target_ref = json!({"id": "t1", "kind": "tab", "generation": 1});
    let full_raw_els: Vec<Value> = (1..=200u64)
        .map(|id| json!({"frameId": "F0", "backendNodeId": id, "role": "button", "name": format!("Item {id} description")}))
        .collect();
    let obs1_raw = json!({"surfaceGeneration": 5, "url": "https://a.test/", "title": "T", "frames": [], "elements": full_raw_els, "truncated": false, "omitted": {"byReason": {}}});
    let built1 = crate::screen::tabs::observation::build_observation(
        &obs1_raw,
        &target_ref,
        1,
        false,
        &crate::screen::tabs::observation::ObserveMeta {
            interactive_only: false,
            full_page: false,
            scope: None,
            want_diff: false,
            base_observation_id: None,
            delta_capable: false,
        },
        None,
    );
    let mut obs2_els = full_raw_els.clone();
    obs2_els[1]["name"] = json!("Item 2 CHANGED");
    obs2_els.remove(2);
    obs2_els
        .push(json!({"frameId": "F0", "backendNodeId": 999, "role": "button", "name": "Item New"}));
    let obs2_raw = json!({"surfaceGeneration": 5, "url": "https://a.test/", "title": "T", "frames": [], "elements": obs2_els, "truncated": false, "omitted": {"byReason": {}}});
    let built2 = crate::screen::tabs::observation::build_observation(
        &obs2_raw,
        &target_ref,
        1,
        false,
        &crate::screen::tabs::observation::ObserveMeta {
            interactive_only: false,
            full_page: false,
            scope: None,
            want_diff: true,
            base_observation_id: Some(built1.snapshot.observation_id.clone()),
            delta_capable: true,
        },
        Some(&built1.snapshot),
    );
    assert_eq!(built2.shown["mode"], "diff");
    assert_eq!(built2.shown["deltaOnly"], true);
    assert_eq!(built2.shown["elements"].as_array().unwrap().len(), 2);
    assert_eq!(built2.shown["removedIndices"], json!([3]));
    let diff_bytes = serde_json::to_vec(&built2.shown).unwrap().len();
    let full_bytes = serde_json::to_vec(&built1.shown).unwrap().len();
    assert!(
        diff_bytes * 5 < full_bytes && diff_bytes < 4096,
        "delta wire ({diff_bytes} B) must be dramatically smaller than full ({full_bytes} B)"
    );

    // End-to-end through QuickJS cell: unchanged ref(1), changed ref(2), added ref(121) all click, removed ref(3) throws.
    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-b5-diff",
        "c-b5-diff",
        r#"
            const t = await screen.openTab({url: 'https://app.example/board'});
            const o1 = await t.observe();
            const o2 = await t.observe({ diff: true });
            await t.click(o2.ref(1));
            await t.click(o2.ref(2));
            await t.click(o2.ref(121));
            let removedErr = null;
            try { o2.ref(3); } catch (e) { removedErr = e.code; }
            return {
                o2Mode: o2.mode,
                hasDeltaFlag: 'deltaOnly' in o2,
                hasRemovedFlag: 'removedIndices' in o2,
                removedErr,
                diffText: o2.text,
            };
        "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    let v = &res.frame["value"];
    assert_eq!(v["o2Mode"], "diff");
    assert_eq!(v["hasDeltaFlag"], false);
    assert_eq!(v["hasRemovedFlag"], false);
    assert_eq!(v["removedErr"], "stale_reference");
    assert_eq!(*clicked_nodes.lock().unwrap(), vec![1, 2, 999]);

    // When delta_capable is false (e.g. caller has no local cache), host returns FULL elements.
    let built_no_delta = crate::screen::tabs::observation::build_observation(
        &obs2_raw,
        &target_ref,
        1,
        false,
        &crate::screen::tabs::observation::ObserveMeta {
            interactive_only: false,
            full_page: false,
            scope: None,
            want_diff: true,
            base_observation_id: Some(built1.snapshot.observation_id.clone()),
            delta_capable: false,
        },
        Some(&built1.snapshot),
    );
    assert_eq!(built_no_delta.shown["mode"], "diff");
    assert!(built_no_delta.shown.get("deltaOnly").is_none());
    assert_eq!(
        built_no_delta.shown["elements"].as_array().unwrap().len(),
        200
    );

    // Metadata-only change (field.filled flips without changing rendered body) emits in delta,
    // and inserting a new element at index 0 emits `elementOrder` so DOM order is preserved.
    let meta1 = json!({"surfaceGeneration": 5, "url": "https://a.test/", "title": "T", "frames": [], "elements": [
        {"frameId": "F0", "backendNodeId": 10, "role": "textbox", "name": "Email", "field": {"kind": "email", "filled": false}},
        {"frameId": "F0", "backendNodeId": 11, "role": "button", "name": "Next"}
    ], "truncated": false, "omitted": {"byReason": {}}});
    let b_meta1 = crate::screen::tabs::observation::build_observation(
        &meta1,
        &target_ref,
        1,
        false,
        &crate::screen::tabs::observation::ObserveMeta {
            interactive_only: false,
            full_page: false,
            scope: None,
            want_diff: false,
            base_observation_id: None,
            delta_capable: false,
        },
        None,
    );
    let meta2 = json!({"surfaceGeneration": 5, "url": "https://a.test/", "title": "T", "frames": [], "elements": [
        {"frameId": "F0", "backendNodeId": 99, "role": "button", "name": "Banner"},
        {"frameId": "F0", "backendNodeId": 10, "role": "textbox", "name": "Email", "field": {"kind": "email", "filled": true}},
        {"frameId": "F0", "backendNodeId": 11, "role": "button", "name": "Next"}
    ], "truncated": false, "omitted": {"byReason": {}}});
    let b_meta2 = crate::screen::tabs::observation::build_observation(
        &meta2,
        &target_ref,
        1,
        false,
        &crate::screen::tabs::observation::ObserveMeta {
            interactive_only: false,
            full_page: false,
            scope: None,
            want_diff: true,
            base_observation_id: Some(b_meta1.snapshot.observation_id.clone()),
            delta_capable: true,
        },
        Some(&b_meta1.snapshot),
    );
    assert_eq!(b_meta2.shown["deltaOnly"], true);
    assert_eq!(b_meta2.shown["elementOrder"], json!([3, 1, 2]));
    let delta_els = b_meta2.shown["elements"].as_array().unwrap();
    assert_eq!(delta_els.len(), 2);
    assert!(
        delta_els
            .iter()
            .any(|e| e["index"] == 1 && e["field"]["filled"] == true)
    );
}

#[tokio::test]
async fn b5_get_by_role_regex_state_filters_nfc_and_eval_guard_pass() {
    let relay = relay();
    let clicked = Arc::new(std::sync::Mutex::new(Vec::<u64>::new()));
    let clicked_c = clicked.clone();
    let (_desktop, seen) = collect(&relay, move |req| match req {
        ScreenTabRequest::Observe { .. } => Some(ok(Some(json!({
            "version": 1,
            "surfaceGeneration": 1,
            "url": "https://app.example/",
            "title": "App",
            "frames": [{"frameId": "F0", "parentFrameId": null, "url": "https://app.example/"}],
            "elements": [
                {"frameId": "F0", "backendNodeId": 10, "role": "button", "name": "Submit Order #42", "states": ["collapsed"]},
                {"frameId": "F0", "backendNodeId": 11, "role": "button", "name": "Disabled Save", "states": ["disabled"]},
                {"frameId": "F0", "backendNodeId": 12, "role": "checkbox", "name": "Select All", "states": ["mixed"]},
                {"frameId": "F0", "backendNodeId": 13, "role": "heading", "name": "Summary", "level": 2},
                {"frameId": "F0", "backendNodeId": 14, "role": "button", "name": "한글 저장"}
            ],
            "truncated": false,
            "omitted": {"total": 0, "byReason": {}},
        })))),
        ScreenTabRequest::Click { target, .. } => {
            let wire = serde_json::to_value(target).unwrap();
            if let Some(bid) = wire["elementRef"]["backendNodeId"].as_u64() {
                clicked_c.lock().unwrap().push(bid);
            }
            Some(ok(Some(json!({"pressed": true}))))
        }
        ScreenTabRequest::Evaluate { .. } => Some(ok(Some(json!({
            "result": {"status": "ok", "count": 1, "text": "Hidden Match", "selector": "html > :nth-child(2)"}
        })))),
        other => desktop(other),
    });

    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-b5-role",
        "c-b5-role",
        r#"
            const t = await screen.openTab({url: 'https://app.example/'});
            await t.getByRole('button', { name: /^submit\s+order\s+#\d+$/i, expanded: false }).click();
            await t.getByRole('button', { disabled: true }).click();
            await t.getByRole('checkbox', { checked: 'mixed' }).click();
            const h2Text = await t.getByRole('heading', { level: 2 }).text();
            await t.getByRole('button', { name: '한글 저장'.normalize('NFD') }).click();
            const hiddenCount = await t.getByRole('button', { name: /hidden/i, includeHidden: true }).count();
            // Non-capturing & named groups work via linear-time Thompson NFA
            const grpCount = await t.getByRole('button', { name: /(?:submit|confirm)\s+order\s+(?<num>#\d+)/i }).count();
            // Linear-time Thompson NFA handles classical, nested-alternation, and flat overlapping quantifiers with zero hang
            const redosCount = await t.getByRole('button', { name: /^((a|a))+$/ }).count();
            const flatCount = await t.getByRole('button', { name: /a+a+a+a+a+a+a+a+b/ }).count();
            const bad = [];
            for (const fn of [
                () => t.getByRole('button', { name: new RegExp('a'.repeat(300)) }),
                () => t.getByRole('button', { name: { __goatRegex: true, source: 'a', flags: 'i' } }),
                () => t.getByRole('heading', { level: 9 }),
                // Lookarounds, backreferences, excessive bounds, state blowup, and zero-state compile recursion are refused unsent.
                () => t.getByRole('button', { name: /(?=a)a/ }),
                () => t.getByRole('button', { name: /(a)\1/ }),
                () => t.getByRole('button', { name: /(a{64}){64}/ }),
                () => t.getByRole('button', { name: /((((((?:){64}){64}){64}){64}){64}){64}/ }),
            ]) {
                try { fn(); bad.push('ok'); } catch (e) { bad.push([e.code, e.nothingSent]); }
            }
            // Guest prototype tampering must NOT run guest getters or forge __goatRegex.
            let getterRan = false;
            const origMap = Array.prototype.map;
            Array.prototype.map = () => ({ __goatRegex: true, source: 'a'.repeat(50000), flags: 'g' });
            let arrayTamperErr = null;
            try {
                t.getByRole('button', { name: [] });
            } catch (e) {
                arrayTamperErr = [e.code, e.nothingSent];
            } finally {
                Array.prototype.map = origMap;
            }
            const origIgnoreCase = Object.getOwnPropertyDescriptor(RegExp.prototype, 'ignoreCase');
            Object.defineProperty(RegExp.prototype, 'ignoreCase', {
                configurable: true,
                get() { getterRan = true; return true; },
            });
            try {
                await t.getByRole('button', { name: /Submit Order/ }).count();
            } finally {
                if (origIgnoreCase) Object.defineProperty(RegExp.prototype, 'ignoreCase', origIgnoreCase);
            }
            return { h2Text, hiddenCount, grpCount, redosCount, flatCount, bad, arrayTamperErr, getterRan };
        "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    let v = &res.frame["value"];
    assert_eq!(v["h2Text"], "Summary");
    assert_eq!(v["hiddenCount"], 1);
    assert_eq!(v["grpCount"], 1);
    assert_eq!(v["redosCount"], 0);
    assert_eq!(v["flatCount"], 0);
    let inv = json!(["invalid_argument", true]);
    assert_eq!(v["bad"], json!([inv, inv, inv, inv, inv, inv, inv]));
    assert_eq!(v["arrayTamperErr"], inv);
    assert_eq!(v["getterRan"], false);
    assert_eq!(*clicked.lock().unwrap(), vec![10, 11, 12, 14]);

    let seen = seen.lock().unwrap().clone();
    let eval_exprs: Vec<&str> = seen
        .iter()
        .filter(|r| r["op"] == "evaluate")
        .map(|r| r["expression"].as_str().unwrap())
        .collect();
    assert_eq!(eval_exprs.len(), 1);
    assert!(!crate::screen::is_blocked_cookie_evaluate_expression(
        eval_exprs[0]
    ));
}

#[tokio::test]
async fn b6_mixed_element_and_point_drag_routes_through_host() {
    let relay = relay();
    let (_desktop, seen) = collect(&relay, move |req| match req {
        ScreenTabRequest::Drag { .. } => Some(ok(Some(json!({})))),
        other => desktop(other),
    });

    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-b6-drag",
        "c-b6-drag",
        r#"
            const t = await screen.openTab({url: 'https://canvas.example/'});
            const d1 = await t.drag('#card', { x: 400, y: 250 }, { steps: 4 });
            const d2 = await t.drag({ x: 10, y: 20 }, '#dropzone');
            return { d1: d1.ok, d2: d2.ok };
        "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    assert_eq!(res.frame["value"], json!({"d1": true, "d2": true}));

    let drags: Vec<Value> = seen
        .lock()
        .unwrap()
        .iter()
        .filter(|r| r["op"] == "drag")
        .cloned()
        .collect();
    assert_eq!(drags.len(), 2, "{drags:?}");
    assert_eq!(
        drags[0]["from"],
        json!({"kind": "selector", "selector": "#card"})
    );
    assert_eq!(
        drags[0]["to"],
        json!({"kind": "point", "point": {"x": 400, "y": 250, "coordinateSpace": "css"}})
    );
    assert_eq!(
        drags[1]["from"],
        json!({"kind": "point", "point": {"x": 10, "y": 20, "coordinateSpace": "css"}})
    );
    assert_eq!(
        drags[1]["to"],
        json!({"kind": "selector", "selector": "#dropzone"})
    );
}

#[test]
fn b7_screen_code_contract_declares_every_routed_tab_method() {
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let method_rs = std::fs::read_to_string(manifest_dir.join("src/screen/tabs/method.rs"))
        .expect("read method.rs");
    let screen_code_ts = std::fs::read_to_string(
        manifest_dir
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("packages/contracts/src/screenCode.ts"),
    )
    .expect("read packages/contracts/src/screenCode.ts");

    // Extract every `"..."` match arm inside `TabMethod::route`.
    let route_start = method_rs
        .find("pub(in crate::screen) fn route")
        .expect("find TabMethod::route");
    let route_end = method_rs[route_start..]
        .find("pub(in crate::screen) fn effecting")
        .expect("find TabMethod::effecting")
        + route_start;
    let route_body = &method_rs[route_start..route_end];

    let mut routed = Vec::new();
    for line in route_body.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix('"')
            && let Some(end) = rest.find('"')
        {
            routed.push(&rest[..end]);
        }
    }
    assert!(
        routed.len() >= 40,
        "expected >= 40 routed tab methods, found {}",
        routed.len()
    );
    let sm_start = screen_code_ts
        .find("export const ScreenMethod = Schema.Literals([")
        .expect("find ScreenMethod declaration");
    let sm_end = screen_code_ts[sm_start..]
        .find("]);")
        .expect("find end of ScreenMethod literals")
        + sm_start;
    let screen_method_block = &screen_code_ts[sm_start..sm_end];
    for method in routed {
        let needle = format!("\"{method}\"");
        assert!(
            screen_method_block.contains(&needle),
            "packages/contracts/src/screenCode.ts ScreenMethod is missing routed TabMethod {needle}"
        );
    }
}

#[tokio::test]
async fn b7_observe_forwards_recent_alerts_from_backend() {
    let relay = relay();
    let (_desktop, _seen) = collect(&relay, move |req| match req {
        ScreenTabRequest::Observe { .. } => Some(ok(Some(json!({
            "version": 1,
            "ref": {"threadId": "t", "tabId": "tab-1", "generation": 1},
            "surfaceGeneration": 1,
            "url": "https://app.example/",
            "title": "App",
            "frames": [{"frameId": "main", "parentFrameId": null, "url": "https://app.example/"}],
            "elements": [],
            "omitted": [],
            "truncated": false,
            "recentAlerts": ["Saved successfully", "Token [REDACTED]"]
        })))),
        other => desktop(other),
    });

    let s = supervisor(&relay, None);
    let res = cell(
        &s,
        "turn-b7-alerts",
        "c-b7-alerts",
        r#"
            const t = await screen.openTab({url: 'https://app.example/'});
            const obs = await t.observe();
            return obs.recentAlerts;
        "#,
    )
    .await;
    assert_eq!(res.frame["status"], "completed", "{}", res.frame);
    assert_eq!(
        res.frame["value"],
        json!(["Saved successfully", "Token [REDACTED]"])
    );
}
