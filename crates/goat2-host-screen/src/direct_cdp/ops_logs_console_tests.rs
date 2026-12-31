//! The console that turns on at the first read, against a real browser.

use super::{LogBuffer, MAX_STORED_TEXT_BYTES};
use crate::direct_cdp::{tab::TabHandle, test_support::*};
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

/// A page that has done what it does.
async fn opened(
    body: &'static str,
) -> Option<(crate::direct_cdp::port::DirectCdpTabPort, Server, Value)> {
    let port = port_or_skip()?;
    let server = Server::start(html(body)).await;
    let tab = open(&port, &server.url("/")).await;
    assert!(read_until(&port, &tab, "page done").await);
    Some((port, server, tab))
}

/// The lines shown of a page that logged this many. The others are withheld and counted, and no secret is shown.
fn shown_of(all: u64, read: &Value, what: &str) -> Vec<String> {
    assert!(
        !read.to_string().contains("hunter2secret"),
        "{what}: {read}"
    );
    let shown = texts(read);
    let withheld = read["dropped"].as_u64().unwrap();
    assert_eq!(shown.len() as u64 + withheld, all, "{what}: {read}");
    shown
}

async fn handle_of(port: &crate::direct_cdp::port::DirectCdpTabPort, tab: &Value) -> TabHandle {
    let browser = port.running_browser().await.unwrap();
    let id = tab["tabId"].as_str().unwrap().to_owned();
    TabHandle {
        session_id: browser.with_tab(&id, |t| t.session_id.clone()).unwrap(),
        browser,
        tab_id: id,
        external_tab_id: None,
        request_id: String::new(),
        deadline: soon(),
        frame: None,
    }
}

async fn click(port: &crate::direct_cdp::port::DirectCdpTabPort, tab: &Value) {
    let target = json!({"kind": "selector", "selector": "#b"});
    let request = json!({"op": "click", "tabRef": tab, "target": target});
    ok_parts(send(port, request).await);
}

/// The first read of a page that ran for a while without anyone reading its console.
async fn first_read(body: &'static str) -> Option<Value> {
    let (port, _server, tab) = opened(body).await?;
    let read = logs(&port, &tab).await;
    port.shutdown().await;
    Some(read)
}

#[tokio::test]
async fn the_first_read_holds_what_the_page_logged_earlier_once() {
    let Some((port, _server, tab)) = opened(
        r#"<body><p id=p></p><script>console.log("early"); setTimeout(() => { p.textContent = "page done"; }, 600); // discipline-allow: test-fixed-sleep the page's own timer, the test waits for its result
        setTimeout(() => { throw new Error("late failure"); }, 100)</script>"#, // discipline-allow: test-fixed-sleep the page's own timer, the test waits for its result
    )
    .await
    else {
        return;
    };
    let read_at = chrono::Utc::now().timestamp_millis();
    let first = logs(&port, &tab).await;
    assert_eq!(texts(&first), ["early", "late failure"], "{first}");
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

/// Reads the console of a page that logs "before", adds the frame `f`, and logs "after" when the frame is done.
async fn read_around_frame(frame: &str, set_up: &str) -> Option<Value> {
    let port = port_or_skip()?;
    let body = format!(
        r#"<body><p id=p></p><script>console.log("before"); const f = document.createElement("iframe"); {frame};
        setTimeout(() => {{ document.body.append(f); {set_up} }}, 100); // discipline-allow: test-fixed-sleep the page's own timer, the test waits for its result
        const end = () => {{ if (globalThis.busy) return void setTimeout(end, 50); console.log("after"); p.textContent = "page done"; }};
        setTimeout(end, 900)</script>"# // discipline-allow: test-fixed-sleep the page's own timer, the test waits for its result
    );
    let emptied = format!("{CLEARS}<script>document.documentElement.remove()</script>");
    let server = Server::start(std::sync::Arc::new(move |path: &str| {
        let body = match path {
            "/frame" => CLEARS,
            "/emptied" => &emptied,
            "/plain" => "<p>plain</p>",
            _ => &body,
        };
        ("text/html".to_owned(), Vec::new(), body.to_owned())
    }))
    .await;
    let tab = open(&port, &server.url("/")).await;
    assert!(read_until(&port, &tab, "page done").await);
    let read = logs(&port, &tab).await;
    port.shutdown().await;
    Some(read)
}

/// A frame's document that logs its password into the page's console and clears it at once.
const CLEARS: &str = r#"<input id=v type=password value="hunter2secret"><script>top.console.log("got:" + v.value); v.value = ""; if (top.gone) top.document.querySelector('iframe').remove()</script>"#;

/// Chrome keeps the window of a new frame, and the scripts in it, for the frame's first real document. The
/// history has to move on to that document by itself. A frame around it may have no history to tell: one without
/// any script of its own, or one of another origin.
#[tokio::test]
async fn the_first_document_of_a_frame_is_watched_from_its_start() {
    let srcdoc = |html: &str| {
        let html = serde_json::to_string(html).unwrap();
        format!("f.srcdoc = {}", html.replace("</script>", r"<\/script>"))
    };
    let nested = format!(
        r#"<iframe srcdoc="{}"></iframe>"#,
        CLEARS.replace('"', "&quot;")
    );
    if port_or_skip().is_none() {
        return;
    }
    // A page of another origin that shows /frame of the page around it.
    let other = Server::start(html(
        r#"<script>document.write('<iframe src="' + document.referrer + 'frame"></iframe>')</script>"#,
    ))
    .await;
    for frame in [
        srcdoc(CLEARS),
        "f.src = '/frame'".to_owned(),
        srcdoc(&nested),
        format!("f.src = '{}'", other.url("/")),
    ] {
        for gone in ["", "globalThis.gone = true; "] {
            let Some(read) = read_around_frame(&format!("{gone}{frame}"), "").await else {
                return;
            };
            // Masked. A machine that is too loaded to keep up withholds lines instead, and counts them.
            shown_of(3, &read, &frame);
        }
    }
}

/// A page whose own history starts after a frame in it held the value, or after that frame is gone, and pages
/// that use the name of the history.
#[tokio::test]
async fn a_value_a_frame_held_before_the_page_had_a_history_stays_masked() {
    if port_or_skip().is_none() {
        return;
    }
    const NAMES: [&str; 2] = ["__goat2_sensitive_history__", "__goat2_sensitive_store__"];
    const FIELD: &str = r#"<input id=v type=password value="hunter2secret">"#;
    const LOG: &str = r#"top.console.log("got:" + s); top.document.querySelector("p").textContent = "page done";"#;
    const GONE: &str = "top.document.querySelector('iframe').remove();";
    // Clears the field before it touches the page around it, whose history may start only then.
    let clears = |last: &str| {
        format!(r#"{FIELD}<script>const s = v.value; v.value = ""; {LOG} {last}</script>"#)
    };
    let shows = |path: &str| format!(r#"<p></p><iframe src="{path}"></iframe>"#);
    let scripted = |path: &str| format!("<script>1</script>{}", shows(path));
    let named_element = NAMES
        .map(|name| format!(r#"<div id="{name}"></div>"#))
        .concat();
    let shows_frame_of_referrer = r#"<script>document.write('<iframe src="' + document.referrer + 'frame"></iframe>')</script>"#;
    let named_frames = NAMES
        .map(|name| format!(r#"<iframe name="{name}"></iframe>"#))
        .concat();
    let named_frame = format!("{named_frames}{shows_frame_of_referrer}");
    let kept = format!("<script>const s = sessionStorage.s; {LOG}</script>");
    let submits = r#"<script>document.forms[0].onsubmit = () => { sessionStorage.s = v.value; }; document.forms[0].requestSubmit()</script>"#;
    // What it is, the page, /frame, and /next or the page of another origin, which OTHER stands for.
    for (what, page, frame, next) in [
        ("no script", shows("/frame"), clears(GONE), String::new()),
        (
            "no script, other origin",
            shows("OTHER"),
            clears(""),
            shows_frame_of_referrer.to_owned(),
        ),
        (
            "no script, the frame submits a form",
            shows("/frame"),
            format!(r#"<form action="/next">{FIELD}</form>{submits}"#),
            kept.clone(),
        ),
        (
            "no script, the frame goes on by itself",
            shows("/frame"),
            format!(
                r#"{FIELD}<script>sessionStorage.s = v.value; v.value = ""; location.replace("/next")</script>"#
            ),
            kept.clone(),
        ),
        (
            "no script, in a shadow root",
            format!(
                "<p></p><div><template shadowrootmode=open>{}</template></div>",
                r#"<iframe src="/frame"></iframe>"#
            ),
            clears(""),
            String::new(),
        ),
        (
            "an element with the name in between",
            scripted("/next"),
            clears(GONE),
            format!(r#"{named_element}<iframe src="/frame"></iframe>"#),
        ),
        (
            "a frame with the name in between",
            scripted("OTHER"),
            clears(GONE),
            named_frame,
        ),
        (
            "an element with the name in the frame",
            scripted("/frame"),
            format!("{named_element}{}", clears(GONE)),
            String::new(),
        ),
    ] {
        let Some(port) = port_or_skip() else { return };
        let of_other = next.clone();
        let other = Server::start(html(of_other)).await;
        let page = page.replace("OTHER", &other.url("/"));
        let server = Server::start(std::sync::Arc::new(move |path: &str| {
            let body = match path.split('?').next() {
                Some("/frame") => &frame,
                Some("/next") => &next,
                _ => &page,
            };
            ("text/html".to_owned(), Vec::new(), body.clone())
        }))
        .await;
        let tab = open(&port, &server.url("/")).await;
        assert!(read_until(&port, &tab, "page done").await, "{what}");
        let read = logs(&port, &tab).await;
        port.shutdown().await;
        shown_of(1, &read, what);
    }
}

/// Pages with frames log while those load. A new document that is noticed before it has anything in it costs
/// no line, not even one from the moment of the switch.
#[tokio::test]
async fn what_the_page_logs_while_a_frame_changes_its_document_is_shown() {
    let during = r#"f.contentWindow.addEventListener("pagehide", () => console.log("during"));"#;
    let mut last = Value::Null;
    // On a very loaded machine the document may have begun before it is noticed, and the line is withheld.
    for _ in 0..5 {
        let Some(read) = read_around_frame("f.src = '/plain'", during).await else {
            return;
        };
        if shown_of(3, &read, during) == ["before", "during", "after"] {
            return;
        }
        last = read;
    }
    panic!("withheld every time: {last}");
}

/// Editable elements and shadow roots are only seen by the full read, so the last one is when the frame goes.
#[tokio::test]
async fn a_value_still_in_a_frame_when_it_is_removed_stays_masked() {
    let editable = r#"<div id=v contenteditable aria-label="API key">hunter2secret</div>"#;
    let shadow = r#"<div id=h><template shadowrootmode=open><input type=password value="hunter2secret"></template></div>"#;
    let nested = format!(
        r#"<iframe id=n srcdoc="{}"></iframe>"#,
        editable.replace('"', "&quot;")
    );
    for (html, value) in [
        (editable, "d.getElementById('v').textContent"),
        (shadow, "d.getElementById('h').shadowRoot.firstChild.value"),
        (
            nested.as_str(),
            "d.getElementById('n').contentDocument.getElementById('v').textContent",
        ),
    ] {
        let frame = format!(
            "f.srcdoc = {}; f.onload = () => {{ const d = f.contentDocument; console.log('got:' + {value}); f.remove(); }}",
            serde_json::to_string(html).unwrap()
        );
        let Some(read) = read_around_frame(&frame, "").await else {
            return;
        };
        assert!(!read.to_string().contains("hunter2secret"), "{read}");
        let shown = texts(&read);
        assert_eq!(shown.len(), 3, "{html}: {read}");
        assert!(shown[1].starts_with("got:") && shown[1].len() > 4, "{read}");
    }
}

/// What a frame's history missed is still missing when the frame, and its history, are gone.
#[tokio::test]
async fn what_a_removed_frame_could_not_keep_up_with_is_withheld() {
    let frame = r#"globalThis.busy = true; f.srcdoc = "<input id=v type=password><div id=d></div>"; f.onload = () => {
        const d = f.contentDocument, v = d.getElementById("v"); let n = 0;
        d.getElementById("d").innerHTML = "<div contenteditable>text</div>".repeat(20000);
        const t = setInterval(() => { v.value = "hunter2secret" + n; console.log("got:" + v.value); v.dispatchEvent(new Event("input", {bubbles: true}));
          v.value = ""; if (++n === 20) { clearInterval(t); f.remove(); globalThis.busy = false; } }, 5); }"#;
    let Some(read) = read_around_frame(frame, "").await else {
        return;
    };
    let shown = shown_of(22, &read, frame);
    assert!(shown.len() < 22, "{read}");
    assert_eq!(shown.last().unwrap(), "after", "{read}");
}

/// When the history is late to notice the new document, the value is gone, so the line is withheld and counted.
#[tokio::test]
async fn what_a_frame_logged_before_its_document_was_noticed_is_withheld() {
    let no_timers = r#"const w = f.contentWindow; w.addEventListener("pagehide", () => { for (let n = 1; n < 1000; n++) w.clearTimeout(n); });"#;
    // The second document has no element left when it is noticed.
    for path in ["/frame", "/emptied"] {
        let Some(read) = read_around_frame(&format!("f.src = '{path}'"), no_timers).await else {
            return;
        };
        let shown = shown_of(3, &read, path);
        assert!(
            !shown.iter().any(|t| t.starts_with("got:")),
            "{path}: {read}"
        );
    }
}

/// The history of a heavy page that changes its field all the time may not take all the page's time. It then
/// misses values, and the lines from before it caught up are withheld.
#[tokio::test]
async fn a_history_that_cannot_keep_up_withholds_what_it_missed() {
    let page = r#"<body><p id=p></p><input id=f type=password><div id=d></div><script>
        d.innerHTML = "<div contenteditable>text</div>".repeat(20000); let n = 0;
        const t = setInterval(() => { f.value = "hunter2secret" + n; console.log("got:" + f.value); f.dispatchEvent(new Event("input", {bubbles: true}));
          f.value = ""; if (++n === 60) { clearInterval(t); p.textContent = "page done"; } }, 5)</script>"#;
    let Some((port, _server, tab)) = opened(page).await else {
        return;
    };
    let read = logs(&port, &tab).await;
    assert!(shown_of(60, &read, "heavy page").len() < 60, "{read}");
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
        let page = Server::start(html(body)).await;
        let tab = open(&port, &page.url("/")).await;
        assert!(read_until(&port, &tab, "page done").await);
        let read = logs(&port, &tab).await;
        assert_eq!(texts(&read), ["own line"], "{leave}: {read}");
        assert_eq!(read["dropped"], 2, "{leave}: both are counted");
        // The same when the page's clock is ahead, or the frame goes while the console is turned on.
        let handle = handle_of(&port, &tab).await;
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
                session_id: Some(handle.session_id.clone()),
                method: method.into(),
                params,
            };
            crate::direct_cdp::events::handle_with_target(&handle.browser, event, None);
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
    let page =
        r#"<body><p>page done</p><script>console.error("one"); console.error("two")</script>"#;
    let Some((port, _server, tab)) = opened(page).await else {
        return;
    };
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
    let page = r#"<body><script>if (location.pathname === "/frame") console.log("frame line")</script>
        <button id=b onclick="const i = document.createElement('iframe'); i.src = location.href.replace('127.0.0.1', 'localhost') + 'frame'; document.body.append(i)">page done</button>"#;
    let Some((port, _server, tab)) = opened(page).await else {
        return;
    };
    assert!(texts(&logs(&port, &tab).await).is_empty());
    click(&port, &tab).await;
    assert!(
        eventually(|| async { texts(&logs(&port, &tab).await).contains(&"frame line".to_owned()) })
            .await
    );
    port.shutdown().await;
}

/// Another site would see the console too. It is off there until someone reads it, and then nothing is missing or doubled.
#[tokio::test]
async fn the_console_goes_off_on_another_site_and_stays_on_the_same_one() {
    let page =
        r#"<body><p>page done</p><script>console.log("early " + location.pathname)</script>"#;
    let Some((port, server, tab)) = opened(page).await else {
        return;
    };
    let other = server.url("/other").replace("127.0.0.1", "localhost");
    logs(&port, &tab).await;
    let browser = port.running_browser().await.unwrap();
    let id = tab["tabId"].as_str().unwrap();
    let held = || browser.with_tab(id, |t| t.logs.entries.len()).unwrap();
    for (url, is_on) in [(server.url("/next"), true), (other, false)] {
        ok_parts(send(&port, json!({"op": "navigate", "tabRef": tab, "url": url})).await);
        assert!(read_until(&port, &tab, "page done").await);
        let before = held();
        let line = json!({"op": "evaluate", "tabRef": tab, "expression": "console.log('unasked')"});
        ok_parts(send(&port, line).await);
        assert_eq!(held() > before, is_on, "{url}");
    }
    let read = texts(&logs(&port, &tab).await);
    let expected = "early /,early /next,unasked,early /other,unasked";
    assert_eq!(read.join(","), expected);
    assert_eq!(texts(&logs(&port, &tab).await), read);
    port.shutdown().await;
}

/// A reader meets the console on its way off, before or after asking for it. The page is busy, and logs a line meanwhile.
#[tokio::test]
async fn a_reader_who_meets_the_console_going_off_misses_nothing_and_sees_nothing_twice() {
    let Some((port, _server, tab)) = opened("<body><p>page done</p>").await else {
        return;
    };
    let handle = handle_of(&port, &tab).await;
    let (browser, id) = (&handle.browser, &handle.tab_id);
    let is_on = || !super::is_off(&browser.state.lock().unwrap(), id, &handle.session_id);
    let leave = || super::leave_site(browser, &mut browser.state.lock().unwrap(), id);
    logs(&port, &tab).await;
    for (n, asks_first) in [(1, false), (2, true)] {
        let busy = format!(
            "(() => {{ const work = () => {{ for (let i = 0, x = 0; i < 2e8; i++) x += i; }}; work(); console.log('line {n}'); work(); }})()"
        );
        let run = json!({"expression": busy});
        let busy = handle.cdp("Runtime.evaluate", run);
        let (_, read, ()) = tokio::join!(busy, logs(&port, &tab), async {
            while asks_first && !is_on() {
                tokio::task::yield_now().await;
            }
            leave();
        });
        let line = format!("line {n}");
        let shown = texts(&read);
        assert_eq!(shown.iter().filter(|t| **t == line).count(), 1, "{shown:?}");
        assert_eq!(texts(&logs(&port, &tab).await), shown);
        leave();
        // Asked before the console was even told to go off, which would then be the last word.
        super::enable_console(&handle).await;
        let run = json!({"expression": "console.log('last')"});
        handle.cdp("Runtime.evaluate", run).await.unwrap();
        let shown = texts(&logs(&port, &tab).await);
        assert_eq!(shown.iter().filter(|t| *t == "last").count(), n);
        leave();
    }
    // Someone else is about to turn it on when the tab leaves. Going off has to wait, or that would be the last word.
    super::enable_console(&handle).await;
    let (asking, frame) = browser
        .with_tab(id, |t| {
            let console = &mut t.logs.console;
            (console.asking(&handle.session_id), console.claim("frame"))
        })
        .unwrap();
    leave();
    for _ in 0..3 {
        let run = json!({"expression": "console.log('off')"});
        handle.cdp("Runtime.evaluate", run).await.unwrap();
    }
    handle.cdp("Runtime.enable", json!({})).await.unwrap();
    assert!(asking.is_some());
    drop(asking);
    // A frame of the page before, which never answers, holds nobody up.
    let shown = texts(&logs(&port, &tab).await);
    assert_eq!(shown.iter().filter(|t| *t == "off").count(), 3, "{shown:?}");
    assert!(frame.is_some());
    port.shutdown().await;
}

/// While the console is off nothing says which site a frame's scripts are of, and what was known before is out of date.
#[tokio::test]
async fn a_closed_frame_stays_closed_after_the_tab_showed_its_site_and_came_back() {
    let page = r#"<body><p id=p>page done</p><script>if (location.search) { const f = document.createElement("iframe");
        onmessage = () => { p.textContent = "frame done"; }; f.src = location.search.slice(1); document.body.append(f); }
        if (location.pathname === "/signin") fetch("http://127.0.0.1:1/private").catch(() => parent.postMessage("", "*"))</script>"#;
    let Some((port, server, tab)) = opened(page).await else {
        return;
    };
    let other = Server::start(html(page)).await;
    logs(&port, &tab).await;
    let back = server.url("/?") + &other.url("/signin");
    for (url, done) in [(other.url("/"), "page done"), (back, "frame done")] {
        ok_parts(send(&port, json!({"op": "navigate", "tabRef": tab, "url": url})).await);
        assert!(read_until(&port, &tab, done).await, "{url}");
    }
    let read = logs(&port, &tab).await;
    assert!(!read.to_string().contains("private"), "{read}");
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
    let page = r#"<body><button id=b onclick="console.log('clicked')">page done</button><script>console.log("early")</script>"#;
    let Some((port, _server, tab)) = opened(page).await else {
        return;
    };
    assert_eq!(texts(&logs(&port, &tab).await), ["early"]);
    reattach(&port, &tab).await;
    ok_parts(send(&port, json!({"op": "observe", "tabRef": tab})).await);
    click(&port, &tab).await;
    assert!(eventually(|| async { texts(&logs(&port, &tab).await) == ["early", "clicked"] }).await);
    port.shutdown().await;
}

#[tokio::test]
async fn lines_older_than_the_history_are_withheld_and_counted() {
    let page = r#"<body><input type=password><p>page done</p><script>console.log("unknown secret"); setTimeout(() => console.error("later"), 1500)</script>"#; // discipline-allow: test-fixed-sleep the page's own timer, the test waits for its result
    let Some((port, _server, tab)) = opened(page).await else {
        return;
    };
    // A document whose history did not start with it, as when the script could not be registered.
    let handle = handle_of(&port, &tab).await;
    let forget = "(function () { delete globalThis.__goat2_sensitive_history__; return true; })";
    assert_eq!(handle.call_world(forget, &[]).await.unwrap(), true);
    let read = logs(&port, &tab).await;
    assert!(texts(&read).is_empty(), "{read}");
    assert_eq!(read["dropped"], 1);
    // What it logs from now on is shown.
    assert!(eventually(|| async { texts(&logs(&port, &tab).await) == ["later"] }).await);
    port.shutdown().await;
}

/// The ring keeps 16 KiB of an entry's text, and not the memory of the line it was cut from.
#[test]
fn a_long_line_leaves_no_memory_behind_in_the_ring() {
    let mut buffer = LogBuffer::default();
    let long = "x".repeat(2 * MAX_STORED_TEXT_BYTES);
    let args = json!([{"type": "string", "value": long}, {"type": "string", "value": long}]);
    buffer.record(
        "Runtime.consoleAPICalled",
        &json!({"type": "log", "args": args}),
    );
    let text = &buffer.entries[0].text;
    assert_eq!(text.len(), MAX_STORED_TEXT_BYTES);
    assert!(
        text.capacity() < 2 * MAX_STORED_TEXT_BYTES,
        "{}",
        text.capacity()
    );
}
