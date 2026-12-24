//! The console that turns on at the first read, against a real browser.

use crate::direct_cdp::test_support::*;
use serde_json::{Value, json};

fn texts(logs: &Value) -> Vec<String> {
    let entries = logs["entries"].as_array().unwrap();
    entries
        .iter()
        .map(|e| e["text"].as_str().unwrap().to_owned())
        .collect()
}

async fn logs(port: &crate::direct_cdp::port::DirectCdpTabPort, tab: &Value) -> Value {
    ok_parts(send(port, json!({"op": "logs", "tabRef": tab})).await)
        .1
        .unwrap()
}

/// The first read of a page that ran for a while without anyone reading its console.
async fn first_read(body: &'static str) -> Option<Value> {
    let port = port_or_skip()?;
    let server = Server::start(html(body)).await;
    let tab = open(&port, &server.url("/")).await;
    assert!(read_until(&port, &tab, "page done").await);
    let read = logs(&port, &tab).await;
    port.shutdown().await;
    Some(read)
}

#[tokio::test]
async fn the_first_read_holds_what_the_page_logged_earlier_once() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(html(
        r#"<body><p id=p></p><script>console.log("early"); setTimeout(() => { p.textContent = "page done"; }, 600); // discipline-allow: test-fixed-sleep the page's own timer, the test waits for its result
        setTimeout(() => { throw new Error("late failure"); }, 100)</script>"#, // discipline-allow: test-fixed-sleep the page's own timer, the test waits for its result
    ))
    .await;
    let tab = open(&port, &server.url("/")).await;
    assert!(read_until(&port, &tab, "page done").await);
    let read_at = chrono::Utc::now().timestamp_millis();
    let first = logs(&port, &tab).await;
    assert_eq!(
        texts(&first),
        ["early", "Uncaught Error: late failure"]
            .map(|t| t.trim_start_matches("Uncaught Error: ").to_owned()),
        "{first}"
    );
    // A replayed line has the time the page logged it, which was before anyone asked.
    assert!(first["entries"][0]["timestamp"].as_i64().unwrap() < read_at - 300);
    assert_eq!(texts(&logs(&port, &tab).await), texts(&first));
    // Live from now on, in the next document too.
    ok_parts(send(&port, json!({"op": "reload", "tabRef": tab})).await);
    assert!(
        eventually(|| async {
            texts(&logs(&port, &tab).await)
                .iter()
                .filter(|t| *t == "early")
                .count()
                == 2
        })
        .await
    );
    port.shutdown().await;
}

#[tokio::test]
async fn a_value_logged_and_cleared_before_the_first_read_stays_masked() {
    for page in [
        // A password typed by the page's own markup, cleared later.
        r#"<body><p id=p></p><input id=f type=password value="hunter2secret"><script>console.log("got:" + f.value);
        setTimeout(() => { f.value = ""; }, 500); setTimeout(() => { p.textContent = "page done"; }, 900)</script>"#, // discipline-allow: test-fixed-sleep the page's own timer, the test waits for its result
        // A field only its name marks as sensitive, set by a script without any event, then removed.
        r#"<body><p id=p></p><input id=f name=api_key><script>setTimeout(() => { f.value = "hunter2secret"; console.log("got:" + f.value); }, 100); // discipline-allow: test-fixed-sleep the page's own timer, the test waits for its result
        setTimeout(() => { f.remove(); }, 600); setTimeout(() => { p.textContent = "page done"; }, 900)</script>"#, // discipline-allow: test-fixed-sleep the page's own timer, the test waits for its result
        // Cleared in the same turn as the event that filled it.
        r#"<body><p id=p></p><input id=f type=password><script>f.addEventListener("input", () => { console.log("got:" + f.value); f.value = ""; });
        setTimeout(() => { f.value = "hunter2secret"; f.dispatchEvent(new Event("input", {bubbles: true})); }, 100); // discipline-allow: test-fixed-sleep the page's own timer, the test waits for its result
        setTimeout(() => { p.textContent = "page done"; }, 600)</script>"#, // discipline-allow: test-fixed-sleep the page's own timer, the test waits for its result
        // In a frame the page can read, which is gone again in the same turn: only the history can know it.
        r#"<body><p id=p></p><script>const i = document.createElement("iframe"); i.srcdoc = '<input id=f type=password value="hunter2secret">';
        i.onload = () => { console.log("got:" + i.contentDocument.getElementById("f").value); i.remove(); }; // discipline-allow: test-fixed-sleep the page's own timer, the test waits for its result
        document.body.append(i); setTimeout(() => { p.textContent = "page done"; }, 1200)</script>"#, // discipline-allow: test-fixed-sleep the page's own timer, the test waits for its result
        // In an editable element, cleared in the same turn as the event that filled it.
        r#"<body><p id=p></p><div id=f contenteditable aria-label="API key"></div><script>f.addEventListener("input", () => { console.log("got:" + f.textContent); f.textContent = ""; });
        setTimeout(() => { f.textContent = "hunter2secret"; f.dispatchEvent(new Event("input", {bubbles: true})); }, 100); // discipline-allow: test-fixed-sleep the page's own timer, the test waits for its result
        setTimeout(() => { p.textContent = "page done"; }, 600)</script>"#, // discipline-allow: test-fixed-sleep the page's own timer, the test waits for its result
        // In an open shadow root.
        r#"<body><p id=p></p><div id=h></div><script>const r = h.attachShadow({mode: "open"}); r.innerHTML = '<input type=password>';
        const f = r.firstChild; setTimeout(() => { f.value = "hunter2secret"; f.dispatchEvent(new Event("input", {bubbles: true, composed: true})); console.log("got:" + f.value); f.value = ""; }, 100); // discipline-allow: test-fixed-sleep the page's own timer, the test waits for its result
        setTimeout(() => { p.textContent = "page done"; }, 700)</script>"#, // discipline-allow: test-fixed-sleep the page's own timer, the test waits for its result
        // Cleared by the inline script right after the markup.
        r#"<body><p id=p></p><input id=f type=password value="hunter2secret"><script>console.log("got:" + f.value); f.value = "";
        setTimeout(() => { p.textContent = "page done"; }, 100)</script>"#, // discipline-allow: test-fixed-sleep the page's own timer, the test waits for its result
    ] {
        let Some(read) = first_read(page).await else {
            return;
        };
        let line = texts(&read).into_iter().find(|t| t.starts_with("got:"));
        let line = line.unwrap_or_else(|| panic!("no line for {page}: {read}"));
        assert!(!line.contains("hunter2secret"), "{page}: {line}");
        assert!(line.len() > 4, "the page did log a value: {page}: {line}");
    }
}

/// The history of a heavy page that changes its field all the time may not take all the page's time. It then
/// misses values, and the lines from before it caught up are withheld.
#[tokio::test]
async fn a_history_that_cannot_keep_up_withholds_what_it_missed() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(html(
        r#"<body><p id=p></p><input id=f type=password><div id=d></div><script>
        d.innerHTML = "<div contenteditable>text</div>".repeat(20000); let n = 0;
        const t = setInterval(() => { f.value = "hunter2secret" + n; console.log("got:" + f.value); f.dispatchEvent(new Event("input", {bubbles: true}));
          f.value = ""; if (++n === 60) { clearInterval(t); p.textContent = "page done"; } }, 5)</script>"#,
    ))
    .await;
    let tab = open(&port, &server.url("/")).await;
    assert!(read_until(&port, &tab, "page done").await);
    let read = logs(&port, &tab).await;
    let shown = texts(&read);
    assert!(!shown.iter().any(|t| t.contains("hunter2secret")), "{read}");
    let dropped = read["dropped"].as_u64().unwrap();
    assert!(dropped > 0, "{read}");
    assert_eq!(shown.len() as u64 + dropped, 60);
    port.shutdown().await;
}

/// V8 forgets which script context a message came from once that context is gone.
#[tokio::test]
async fn what_a_closed_frame_logged_stays_closed_after_the_frame_is_gone() {
    let Some(port) = port_or_skip() else { return };
    // Another port is another origin of the same site, so the frame runs in the page's process.
    let frame = Server::start(html(
        r#"<body><script>console.log("closed line"); setTimeout(() => { parent.postMessage("threw", "*"); throw new Error("closed words"); }, 50)</script>"#, // discipline-allow: test-fixed-sleep the page's own timer, the test waits for its result
    ))
    .await;
    let address = frame.url("/signin");
    for leave in ["f.remove()", "f.src = 'about:blank'"] {
        let body = format!(
            r#"<body><p id=p></p><script>console.log("own line"); const f = document.createElement("iframe"); f.src = "{address}";
            onmessage = () => {{ f.onload = () => {{ p.textContent = "page done"; }}; {leave}; if (!f.isConnected) p.textContent = "page done"; }};
            document.body.append(f)</script>"#
        );
        let page = Server::start(std::sync::Arc::new(move |_: &str| {
            ("text/html".to_owned(), Vec::new(), body.clone())
        }))
        .await;
        let tab = open(&port, &page.url("/")).await;
        assert!(read_until(&port, &tab, "page done").await);
        let read = logs(&port, &tab).await;
        assert_eq!(texts(&read), ["own line"], "{leave}: {read}");
        assert_eq!(read["dropped"], 2, "{leave}: both are counted");
        // The same when the page's clock is ahead, or the frame goes while the console is turned on.
        let browser = port.running_browser().await.unwrap();
        let session = browser
            .with_tab(tab["tabId"].as_str().unwrap(), |t| t.session_id.clone())
            .unwrap();
        let ahead = chrono::Utc::now().timestamp_millis() + 60_000;
        for (method, params) in [
            (
                "Runtime.exceptionThrown",
                json!({"timestamp": ahead, "exceptionDetails": {"text": "Uncaught closed words"}}),
            ),
            (
                "Runtime.consoleAPICalled",
                json!({"timestamp": ahead, "type": "log", "executionContextId": 0,
                    "args": [{"type": "string", "value": "closed line"}]}),
            ),
        ] {
            let event = crate::direct_cdp::transport::CdpEvent {
                session_id: Some(session.clone()),
                method: method.into(),
                params,
            };
            crate::direct_cdp::events::handle_with_target(&browser, event, None);
        }
        let read = logs(&port, &tab).await;
        assert_eq!(texts(&read), ["own line"], "{leave}: {read}");
        assert_eq!(read["dropped"], 4, "{leave}: {read}");
        // A new session replays them once more, and they are neither shown nor counted again.
        reattach(&port, &tab).await;
        let read = logs(&port, &tab).await;
        assert_eq!(texts(&read), ["own line"], "{leave}: {read}");
        assert_eq!(read["dropped"], 4, "{leave}: {read}");
    }
    port.shutdown().await;
}

#[tokio::test]
async fn analyze_counts_errors_from_before_it_was_asked() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(html(
        r#"<body><p>page done</p><script>console.error("one"); console.error("two")</script>"#,
    ))
    .await;
    let tab = open(&port, &server.url("/")).await;
    assert!(read_until(&port, &tab, "page done").await);
    let analysis = ok_parts(send(&port, json!({"op": "analyze", "tabRef": tab})).await);
    let analysis = analysis.1.unwrap();
    assert!(
        analysis.to_string().contains(r#""consoleErrors":2"#),
        "{analysis}"
    );
    port.shutdown().await;
}

#[tokio::test]
async fn a_frame_added_after_the_first_read_logs_too() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(std::sync::Arc::new(|path: &str| {
        let body = if path == "/frame" {
            r#"<script>console.log("frame line")</script>"#
        } else {
            r#"<body><button id=b onclick="const i = document.createElement('iframe'); i.src = location.href.replace('127.0.0.1', 'localhost') + 'frame'; document.body.append(i)">add</button>"#
        };
        ("text/html".to_owned(), Vec::new(), body.to_owned())
    }))
    .await;
    let tab = open(&port, &server.url("/")).await;
    assert!(texts(&logs(&port, &tab).await).is_empty());
    ok_parts(
        send(
            &port,
            json!({"op": "click", "tabRef": tab, "target": {"kind": "selector", "selector": "#b"}}),
        )
        .await,
    );
    assert!(
        eventually(|| async { texts(&logs(&port, &tab).await).contains(&"frame line".to_owned()) })
            .await
    );
    port.shutdown().await;
}

#[test]
fn opening_a_page_asks_for_no_console() {
    let setup = crate::direct_cdp::browser::page_setup();
    assert!(setup.iter().all(|(method, ..)| *method != "Runtime.enable"));
}

/// Gives the tab a new CDP session, as after the browser dropped the old one.
async fn reattach(port: &crate::direct_cdp::port::DirectCdpTabPort, tab: &Value) {
    let browser = port.running_browser().await.unwrap();
    let id = tab["tabId"].as_str().unwrap();
    let old = browser.with_tab(id, |t| t.session_id.clone()).unwrap();
    crate::direct_cdp::stability::reattach_session_once(&browser, id, &old, soon())
        .await
        .unwrap();
}

#[tokio::test]
async fn a_reattached_session_repeats_nothing_and_keeps_listening() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(html(
        r#"<body><button id=b onclick="console.log('clicked')">page done</button><script>console.log("early")</script>"#,
    ))
    .await;
    let tab = open(&port, &server.url("/")).await;
    assert!(read_until(&port, &tab, "page done").await);
    assert_eq!(texts(&logs(&port, &tab).await), ["early"]);
    reattach(&port, &tab).await;
    ok_parts(send(&port, json!({"op": "observe", "tabRef": tab})).await);
    ok_parts(
        send(
            &port,
            json!({"op": "click", "tabRef": tab, "target": {"kind": "selector", "selector": "#b"}}),
        )
        .await,
    );
    assert!(eventually(|| async { texts(&logs(&port, &tab).await) == ["early", "clicked"] }).await);
    port.shutdown().await;
}

#[tokio::test]
async fn lines_older_than_the_history_are_withheld_and_counted() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(html(
        r#"<body><input type=password><p>page done</p><script>console.log("unknown secret"); setTimeout(() => console.error("later"), 1500)</script>"#, // discipline-allow: test-fixed-sleep the page's own timer, the test waits for its result
    ))
    .await;
    let tab = open(&port, &server.url("/")).await;
    assert!(read_until(&port, &tab, "page done").await);
    // A document whose history did not start with it, as when the script could not be registered.
    let browser = port.running_browser().await.unwrap();
    let id = tab["tabId"].as_str().unwrap().to_owned();
    let handle = crate::direct_cdp::tab::TabHandle {
        session_id: browser.with_tab(&id, |t| t.session_id.clone()).unwrap(),
        browser,
        tab_id: id,
        external_tab_id: None,
        request_id: String::new(),
        deadline: soon(),
        frame: None,
    };
    let forget = "(function () { delete globalThis.__goat2_sensitive_history__; return true; })";
    assert_eq!(handle.call_world(forget, &[]).await.unwrap(), true);
    let read = logs(&port, &tab).await;
    assert!(texts(&read).is_empty(), "{read}");
    assert_eq!(read["dropped"], 1);
    // What it logs from now on is shown.
    assert!(eventually(|| async { texts(&logs(&port, &tab).await) == ["later"] }).await);
    port.shutdown().await;
}
