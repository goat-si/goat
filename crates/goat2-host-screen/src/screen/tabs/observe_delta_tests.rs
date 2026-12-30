//! Wave 3: what an observation after the first one costs on a long page, what a diff says when only a field's
//! filled state or the order changed, and rows and numbers when a child only repeats its parent's name.

use super::*;

const LONG_PAGE_ROWS: u64 = 300;

fn long_page(names: &dyn Fn(u64) -> Option<String>, extra: &[Value]) -> Value {
    let mut elements: Vec<Value> = (1..=LONG_PAGE_ROWS)
        .filter_map(|id| {
            Some(json!({"frameId": "F0", "backendNodeId": id, "role": "listitem", "name": names(id)?}))
        })
        .collect();
    elements.extend_from_slice(extra);
    json!({
        "version": 1, "surfaceGeneration": 3, "url": "https://app.example/list", "title": "List",
        "frames": [{"frameId": "F0", "parentFrameId": null, "url": "https://app.example/list"}],
        "elements": elements, "truncated": false, "omitted": {"total": 0, "byReason": {}},
    })
}

fn row_name(id: u64) -> String {
    format!("Row number {id:04} with padded description text alpha beta gamma delta")
}

fn plain_meta() -> super::super::observation::ObserveMeta {
    super::super::observation::ObserveMeta {
        interactive_only: false,
        full_page: true,
        scope: None,
        want_diff: false,
        base_observation_id: None,
        delta_capable: false,
    }
}

/// A page whose text is over the 14,000-character display cap is cut by the host, which still knows every row. The
/// next observations must be diffs, not the whole cut page again with resetReason base_truncated.
#[tokio::test]
async fn a_page_over_the_display_cap_is_followed_by_compact_diffs() {
    let step = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let step_c = step.clone();
    let clicked = Arc::new(std::sync::Mutex::new(Vec::<u64>::new()));
    let clicked_c = clicked.clone();
    let (s, _desktop) = tab_session(move |req| match req {
        ScreenTabRequest::Observe { .. } => {
            let n = step_c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let added = json!({"frameId": "F0", "backendNodeId": 900, "role": "button", "name": "Load more"});
            let page = match n {
                0 | 1 => long_page(&|id| Some(row_name(id)), &[]),
                // Row 2 is on display, row 150 is in the part left out; one row on display goes, one comes.
                _ => long_page(
                    &|id| match id {
                        2 => Some("Row two renamed".into()),
                        3 => None,
                        150 => Some("Hidden row renamed".into()),
                        151 => None,
                        _ => Some(row_name(id)),
                    },
                    &[added],
                ),
            };
            Some(ok(Some(page)))
        }
        ScreenTabRequest::Click { target, .. } => {
            let wire = serde_json::to_value(target).unwrap();
            if let Some(id) = wire["elementRef"]["backendNodeId"].as_u64() {
                clicked_c.lock().unwrap().push(id);
            }
            Some(ok(Some(json!({"pressed": true}))))
        }
        other => desktop(other),
    });
    let code = r#"
            const t = await screen.openTab({url: 'https://app.example/list'});
            const show = (o) => ({ mode: o.mode, reset: o.resetReason ?? null, truncated: o.truncated, complete: o.complete, omitted: o.omittedNodes, text: o.text });
            const has = (o, n) => { try { o.ref(n); return true; } catch { return false; } };
            const o1 = await t.observe();
            const o2 = await t.observe();
            const o3 = await t.observe();
            await t.click(1);
            await t.click(150);
            await t.click(301);
            const o4 = await t.observe();
            return {
                o1: show(o1), o2: show(o2), o3: show(o3), o4: show(o4),
                refs: { hiddenBefore: has(o2, 150), hiddenAfter: has(o3, 150), stillHidden: has(o3, 152), removed: has(o3, 3), kept: has(o3, 1), last: has(o3, 300) },
            };
        "#;
    let res = completed_cell(&s, "turn-long", "c-long", code).await;
    let v = &res.frame["value"];
    assert_eq!(v["o1"]["mode"], "full");
    assert_eq!(v["o1"]["truncated"], true);
    assert!(
        v["o1"]["text"]
            .as_str()
            .unwrap()
            .contains("rows left out here")
    );
    assert!(!v["o1"]["text"].as_str().unwrap().contains("[150] "));

    assert_eq!(v["o2"]["mode"], "diff", "{}", v["o2"]["reset"]);
    assert_eq!(v["o2"]["reset"], Value::Null);
    let quiet = v["o2"]["text"].as_str().unwrap();
    assert!(quiet.starts_with("no change since "), "{quiet}");
    // The agent still has not been shown the whole page, and the count of missing rows stays the same.
    assert_eq!(v["o2"]["truncated"], true);
    assert_eq!(v["o2"]["complete"], false);
    assert_eq!(v["o2"]["omitted"], v["o1"]["omitted"]);

    assert_eq!(v["o3"]["mode"], "diff", "{}", v["o3"]["reset"]);
    // Row 151 went too, but it was never on display, so naming it would only confuse.
    let expected = format!(
        "~ [2] listitem \"Row two renamed\"\n~ [150] listitem \"Hidden row renamed\"\n+ [301] button \"Load more\"\n- [3] listitem {:?}",
        row_name(3)
    );
    assert_eq!(v["o3"]["text"], json!(expected));
    assert_eq!(
        v["refs"],
        json!({"hiddenBefore": false, "hiddenAfter": true, "stillHidden": false, "removed": false, "kept": true, "last": true})
    );
    assert_eq!(*clicked.lock().unwrap(), vec![1, 150, 900]);

    assert_eq!(v["o4"]["mode"], "diff", "{}", v["o4"]["reset"]);
    assert!(
        v["o4"]["text"]
            .as_str()
            .unwrap()
            .starts_with("no change since ")
    );
}

/// The backend must be asked for more text than the host shows: a backend cut at the display cap would leave the host
/// without the rows it needs to compare.
#[tokio::test]
async fn the_backend_is_asked_for_more_text_than_the_display_cap() {
    let (s, desktop) = tab_session(desktop);
    let code = "const t = await screen.openTab({url: 'http://localhost:3000'}); await t.observe(); return true";
    let res = cell(&s, "turn-ask", "c-ask", code).await;
    assert_eq!(res.frame["value"], json!(true), "{}", res.frame);
    let asked = desktop
        .requests()
        .into_iter()
        .find_map(|(_, _, req)| match req {
            ScreenTabRequest::Observe { limits, .. } => limits.and_then(|l| l.total_chars),
            _ => None,
        })
        .expect("a text limit");
    assert!(
        asked as usize > super::super::observe_budget::COMPRESSED_SNAPSHOT_MAX_CHARS
            && asked <= 24_000,
        "{asked}"
    );
}

/// The backend observes the whole page unless told otherwise, so leaving fullPage out and passing true are the same
/// filter, and false is another one.
#[tokio::test]
async fn full_page_true_and_left_out_share_a_diff_base_and_false_does_not() {
    let sent = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sent_c = sent.clone();
    let (s, _desktop) = tab_session(move |req| match req {
        ScreenTabRequest::Observe {
            full_page,
            interactive_only,
            ..
        } => {
            sent_c.lock().unwrap().push((*interactive_only, *full_page));
            Some(ok(Some(long_page(
                &|id| (id < 4).then(|| row_name(id)),
                &[],
            ))))
        }
        other => desktop(other),
    });
    let code = r#"
            const t = await screen.openTab({url: 'https://app.example/list'});
            const out = [];
            for (const options of [{}, { fullPage: true }, { fullPage: false }, { fullPage: false }, {},
                { compact: true }, { interactiveOnly: true, fullPage: false }, { compact: true, interactiveOnly: false, fullPage: true }]) {
                const o = await t.observe(options);
                out.push([o.mode, o.resetReason ?? null]);
            }
            return out;
        "#;
    let res = completed_cell(&s, "turn-full", "c-full", code).await;
    assert_eq!(
        res.frame["value"],
        json!([
            ["full", null],
            ["diff", null],
            ["full", "filter_changed"],
            ["diff", null],
            ["full", "filter_changed"],
            ["full", "filter_changed"],
            ["diff", null],
            ["full", "filter_changed"]
        ])
    );
    let (yes, no) = (Some(true), Some(false));
    let page = [
        (None, None),
        (None, yes),
        (None, no),
        (None, no),
        (None, None),
    ];
    assert_eq!(sent.lock().unwrap()[..5], page);
    assert_eq!(sent.lock().unwrap()[5..], [(yes, no), (yes, no), (no, yes)]);
}

/// Where the backend says how far it read, its cut costs no diff: rows it did not reach are not called gone, and each
/// comes back under its number once it is read whole.
#[tokio::test]
async fn a_page_the_backend_cut_is_still_followed_by_diffs() {
    let row = |id: u64| (id <= 5).then(|| format!("Row {id}"));
    let whole = long_page(&row, &[]);
    let mut cut = long_page(&|id| (id <= 3).then(|| format!("Row {}", id % 3)), &[]);
    cut["elements"][0]["name"] = json!("Row 1");
    cut["elements"][1]["name"] = json!("Row 2");
    cut["wholeElements"] = json!(2);
    cut["truncated"] = json!(true);
    cut["omitted"] = json!({"total": 2, "byReason": {"cap": 2}});
    let mut ticked = cut.clone();
    ticked["elements"][2]["states"] = json!(["checked"]);
    // A field is found again only from a page that was read to its end. The page stays known either way.
    let mut capped = whole.clone();
    capped["wholeElements"] = json!(5);
    capped["truncated"] = json!(true);
    capped["omitted"] = json!({"total": 9, "byReason": {"cap": 9}});
    let mut unsaid = whole.clone();
    unsaid["elements"][0]["name"] = json!("Payment failed");
    unsaid["truncated"] = json!(true);
    for (page, known) in [(&whole, 5), (&cut, 0), (&capped, 0), (&unsaid, 0)] {
        let meta = plain_meta();
        let target = json!({"id": "tab-1"});
        let built =
            super::super::observation::build_observation(page, &target, 1, false, &meta, None);
        let host = super::super::HostTabSnapshot::of(&built.snapshot);
        assert_eq!(host.rows.len(), known);
        assert_eq!(host.observation_id, built.snapshot.observation_id);
    }
    let shorter = long_page(&|id| row(id).filter(|_| id != 5), &[]);
    let pages = [
        whole.clone(),
        unsaid,
        whole.clone(),
        capped,
        cut.clone(),
        whole.clone(),
        cut.clone(),
        ticked,
        shorter,
        cut,
        whole,
    ];
    let step = std::sync::atomic::AtomicUsize::new(0);
    let (s, _desktop) = tab_session(move |req| match req {
        ScreenTabRequest::Observe { .. } => {
            // Each click repeats the last read to check its ref.
            let n = step.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Some(ok(Some(pages[n.min(pages.len() - 1)].clone())))
        }
        ScreenTabRequest::Click { target, .. } => {
            let id = serde_json::to_value(target).unwrap()["elementRef"]["backendNodeId"].clone();
            Some(ok(Some(json!({"pressed": id == 5}))))
        }
        other => desktop(other),
    });
    let code = r#"
            const t = await screen.openTab({url: 'https://app.example/list'});
            const out = [];
            for (let i = 0; i < 11; i += 1) {
                const o = await t.observe();
                out.push([o.resetReason ?? o.mode, o.text.replace(/ since .*/, '')]);
            }
            await t.click(6);
            return out;
        "#;
    let res = completed_cell(&s, "turn-cut", "c-cut", code).await;
    let line = |mark: &str, n: u64, name: u64| format!("{mark}[{n}] listitem \"Row {name}\"");
    let back = format!("{}\n{}", line("~ ", 3, 3), line("~ ", 4, 4));
    let all: Vec<String> = (1..=5).map(|n| line("", n, n)).collect();
    let quiet = json!(["diff", "no change in the rows read whole"]);
    let expected = json!([
        ["full", all.join("\n")],
        [
            "page_truncated",
            all.join("\n").replace("Row 1", "Payment failed")
        ],
        ["base_truncated", all.join("\n")],
        quiet,
        quiet,
        ["diff", format!("{back}\n{}", line("~ ", 5, 5))],
        quiet,
        ["diff", "~ [3] listitem [checked] \"Row 0\""],
        ["diff", format!("{back}\n- [5]")],
        quiet,
        ["diff", format!("{back}\n{}", line("+ ", 6, 5))]
    ]);
    assert_eq!(res.frame["value"], expected, "{}", res.frame);
}

/// A diff too large to show goes back to a full read. Rows left out are counted once, the scroll line stays on top,
/// and the read that replaced the diff is a base again.
#[tokio::test]
async fn a_diff_over_the_cap_becomes_a_full_read_that_the_next_diff_builds_on() {
    let step = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let step_c = step.clone();
    let (s, _desktop) = tab_session(move |req| match req {
        ScreenTabRequest::Observe { .. } => {
            let n = step_c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let mut page = long_page(
                &|id| {
                    let name = row_name(id);
                    Some(if n == 0 {
                        name
                    } else {
                        format!("{name} again")
                    })
                },
                &[],
            );
            page["scroll"] = json!({"x": 0, "y": 600 * n.min(1), "maxY": 9000});
            Some(ok(Some(page)))
        }
        other => desktop(other),
    });
    let code = r#"
            const t = await screen.openTab({url: 'https://app.example/list'});
            const out = [];
            for (let i = 0; i < 3; i++) {
                const o = await t.observe();
                const lines = o.text.split('\n');
                out.push({
                    mode: o.mode, reset: o.resetReason ?? null, omitted: o.omittedNodes, chars: o.text.length,
                    first: lines[0], rows: lines.filter((line) => /^\[\d+\] .*(delta|again)"$/.test(line)).length,
                });
            }
            return out;
        "#;
    let res = completed_cell(&s, "turn-big-diff", "c-big-diff", code).await;
    let v = &res.frame["value"];
    for (n, reset, first) in [
        (0, Value::Null, "scroll: y=0/9000"),
        (1, json!("budget"), "scroll: y=600/9000"),
    ] {
        assert_eq!(v[n]["mode"], "full", "{v}");
        assert_eq!(v[n]["reset"], reset, "{v}");
        assert_eq!(v[n]["first"], first, "{v}");
        assert!(v[n]["chars"].as_u64().unwrap() <= 14_000, "{v}");
        // One more row may be shown in part.
        let left_out = LONG_PAGE_ROWS - v[n]["rows"].as_u64().unwrap();
        let omitted = v[n]["omitted"].as_u64().unwrap();
        assert!(omitted == left_out || omitted + 1 == left_out, "{v}");
    }
    assert_eq!(v[2]["mode"], "diff", "{v}");
    assert_eq!(v[2]["omitted"], v[1]["omitted"], "{v}");
    assert!(
        v[2]["first"]
            .as_str()
            .unwrap()
            .starts_with("no change since "),
        "{v}"
    );
}

fn white_png(width: u32, height: u32) -> String {
    use base64::Engine as _;
    let mut out = Vec::new();
    image::DynamicImage::new_rgb8(width, height)
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .unwrap();
    base64::engine::general_purpose::STANDARD.encode(out)
}

/// On a long page scrolled to its middle, the rows on the picture are the ones an ordinary read leaves out. Every
/// number drawn must have a row and click its own element.
#[tokio::test]
async fn every_mark_on_a_long_scrolled_page_has_a_row_and_clicks_its_element() {
    let clicked = Arc::new(std::sync::Mutex::new(Vec::<u64>::new()));
    let clicked_c = clicked.clone();
    let inserted = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let inserted_c = inserted.clone();
    let (s, _desktop) = tab_session(move |req| match req {
        ScreenTabRequest::Observe { .. } => {
            let mut page = long_page(&|id| Some(row_name(id)), &[]);
            for element in page["elements"].as_array_mut().unwrap() {
                let id = element["backendNodeId"].as_u64().unwrap();
                element["bounds"] = json!({"x": 20, "y": id * 40, "width": 200, "height": 30});
            }
            // From the second read on, a banner is first, so every element's place in the page moves by one.
            if inserted_c.swap(true, std::sync::atomic::Ordering::SeqCst) {
                page["elements"].as_array_mut().unwrap().insert(
                    0,
                    json!({"frameId": "F0", "backendNodeId": 900, "role": "button", "name": "Banner"}),
                );
            }
            page["scroll"] = json!({"x": 0, "y": 6000, "maxY": 11700});
            Some(ok(Some(page)))
        }
        ScreenTabRequest::Screenshot { .. } => Some(ok(Some(json!({
            "base64": white_png(400, 300), "mimeType": "image/png", "width": 400, "height": 300,
            "cssWidth": 400, "cssHeight": 300
        })))),
        ScreenTabRequest::Click { target, .. } => {
            let wire = serde_json::to_value(target).unwrap();
            if let Some(id) = wire["elementRef"]["backendNodeId"].as_u64() {
                clicked_c.lock().unwrap().push(id);
            }
            Some(ok(Some(json!({"pressed": true}))))
        }
        other => desktop(other),
    });
    let code = r#"
            const t = await screen.openTab({url: 'https://app.example/list'});
            await t.observe();
            // Marks are numbered as a fresh read numbers them, so they never go on a diff.
            let onDiff;
            try { await t.observe({ screenshot: true, annotate: true }); onDiff = 'taken'; }
            catch (e) { onDiff = [e.code, e.nothingSent]; }
            const shot = await t.annotatedScreenshot();
            for (const mark of shot.marks) await t.click(mark.n);
            const after = await t.observe();
            return { onDiff, marks: shot.marks, text: shot.text, after: [after.mode, after.resetReason ?? null, after.text] };
        "#;
    let res = completed_cell(&s, "turn-marks", "c-marks", code).await;
    let v = &res.frame["value"];
    assert_eq!(v["onDiff"], json!(["invalid_argument", true]));
    // Rows 150 to 157 are on the picture; their numbers are one higher because of the banner.
    let marks = v["marks"].as_array().unwrap();
    let numbers: Vec<u64> = marks.iter().map(|m| m["n"].as_u64().unwrap()).collect();
    assert_eq!(numbers, (151..=158).collect::<Vec<u64>>());
    assert_eq!(
        marks[0]["box"],
        json!({"x": 20, "y": 0, "width": 200, "height": 30})
    );
    assert_eq!(*clicked.lock().unwrap(), (150..=157).collect::<Vec<u64>>());
    let text = v["text"].as_str().unwrap();
    assert!(text.starts_with("scroll: y=6000/11700\n[151] "), "{text}");
    for n in &numbers {
        assert!(text.contains(&format!("[{n}] ")), "{n}: {text}");
    }
    assert_eq!(v["after"][0], "diff", "{}", v["after"]);
    assert!(
        v["after"][2]
            .as_str()
            .unwrap()
            .starts_with("no change since "),
        "{}",
        v["after"]
    );
}

/// Rows for an annotated picture are chosen before it is drawn, so nothing that joins the reply later may cut one: every
/// size leaves room for the picture's metadata and the marks, and the final fit changes nothing.
#[test]
fn rows_chosen_for_an_annotated_picture_are_never_cut_afterwards() {
    use super::super::{observation, observe_budget};
    let marked: std::collections::HashSet<usize> = (100..=180).collect();
    for (max_bytes, some) in [
        (1_000, false),
        (6_000, false),
        (16_000, true),
        (24_000, true),
        (65_536, true),
    ] {
        let page = long_page(&|id| Some(format!("{} \"quoted\" 한글", row_name(id))), &[]);
        let meta = plain_meta();
        let target = json!({"id": "tab-1"});
        let mut built = observation::build_observation(&page, &target, 1, false, &meta, None);
        let mut obs = built.shown.take();
        obs["siteNote"] = json!("\u{1}".repeat(1_024));
        let numbers = observe_budget::rows_for_marks(&mut obs, &mut built, &marked, max_bytes);
        assert_eq!(!numbers.is_empty(), some, "{max_bytes}");
        assert!(numbers.is_subset(&marked));
        if numbers.is_empty() {
            continue;
        }
        let later = 2_048 + 96 * numbers.len();
        assert!(
            observe_budget::json_byte_len(&obs) + later <= max_bytes,
            "{max_bytes}"
        );
        let shown = |obs: &Value| -> std::collections::HashSet<usize> {
            let entries = obs["elements"].as_array().unwrap();
            entries
                .iter()
                .map(|entry| entry["index"].as_u64().unwrap() as usize)
                .collect()
        };
        assert_eq!(shown(&obs), numbers, "{max_bytes}");
        assert_eq!(
            obs["omittedNodes"],
            json!(LONG_PAGE_ROWS - numbers.len() as u64)
        );
        obs["image"] = json!("m".repeat(1_900));
        let text = obs["indexedText"].clone();
        observe_budget::fit_built_observation(&mut obs, &mut built, max_bytes);
        assert_eq!(shown(&obs), numbers, "{max_bytes}");
        assert_eq!(obs["indexedText"], text);
        let lines: Vec<&str> = text.as_str().unwrap().lines().collect();
        assert_eq!(lines.len(), numbers.len());
        for (line, entry) in lines.iter().zip(obs["elements"].as_array().unwrap()) {
            assert!(
                line.starts_with(&format!("[{}] ", entry["index"])),
                "{line}"
            );
            assert!(
                line.contains(&format!("{:04}", entry["index"].as_u64().unwrap())),
                "{line}"
            );
        }
    }
}
