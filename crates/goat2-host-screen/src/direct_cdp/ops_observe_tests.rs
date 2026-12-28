//! observe(), its query and read_page on real pages, and what observe asks a scripted browser.

use super::super::browser::Browser;
use super::super::security_fetch_webauthn_tests::{insert_tab, make_test_browser};
use super::super::test_support::*;
use super::super::transport::{CdpError, CdpTarget, CdpTransport, TransportEvent};
use super::*;
use async_trait::async_trait;
use std::sync::{Arc, Mutex};
use tokio::sync::mpsc;

type Answer = Box<dyn Fn(&str, &Value) -> Option<Result<Value, CdpError>> + Send + Sync>;

/// A browser that records every call and answers from a script. What the script leaves out gets the answer of an
/// empty page without cookies or fields.
pub(crate) struct Scripted {
    answer: Answer,
    calls: Mutex<Vec<(String, Value)>>,
}

impl Scripted {
    pub(crate) fn count(&self, wanted: impl Fn(&str, &Value) -> bool) -> usize {
        let calls = self.calls.lock().unwrap();
        calls.iter().filter(|(m, p)| wanted(m, p)).count()
    }

    pub(crate) fn sent(&self, method: &str) -> usize {
        self.count(|m, _| m == method)
    }
}

#[async_trait]
impl CdpTransport for Scripted {
    async fn call(
        &self,
        _target: &CdpTarget,
        method: &str,
        params: Value,
        _deadline: Instant,
    ) -> Result<Value, CdpError> {
        let call = (method.to_owned(), params.clone());
        self.calls.lock().unwrap().push(call);
        if let Some(answer) = (self.answer)(method, &params) {
            return answer;
        }
        Ok(match method {
            "Storage.getCookies" | "Network.getCookies" => json!({"cookies": []}),
            "Page.createIsolatedWorld" => json!({"executionContextId": 9}),
            "DOMSnapshot.captureSnapshot" => json!({"strings": [], "documents": []}),
            "Runtime.callFunctionOn" => {
                json!({"result": {"value": {"values": [], "complete": true}}})
            }
            _ => json!({}),
        })
    }

    fn is_closed(&self) -> bool {
        false
    }

    async fn close(&self) {}
}

pub(crate) struct Fixture {
    pub(crate) transport: Arc<Scripted>,
    pub(crate) browser: Arc<Browser>,
    pub(crate) handle: TabHandle,
    _events: mpsc::UnboundedSender<TransportEvent>,
}

/// A loaded tab at url in a scripted browser.
pub(crate) async fn scripted(
    url: &str,
    answer: impl Fn(&str, &Value) -> Option<Result<Value, CdpError>> + Send + Sync + 'static,
) -> Fixture {
    let transport = Arc::new(Scripted {
        answer: Box::new(answer),
        calls: Mutex::default(),
    });
    let (browser, context, events) = make_test_browser(transport.clone(), Vec::new()).await;
    insert_tab(&browser, &context, url);
    let handle = TabHandle {
        browser: browser.clone(),
        tab_id: "tab-1".to_owned(),
        session_id: "sess-1".to_owned(),
        external_tab_id: None,
        request_id: "req-1".to_owned(),
        deadline: Instant::now() + Duration::from_secs(10),
        frame: None,
    };
    Fixture {
        transport,
        browser,
        handle,
        _events: events,
    }
}

/// The page script a Runtime.callFunctionOn call runs.
pub(crate) fn runs(params: &Value, script: &str) -> bool {
    params["functionDeclaration"] == script
}

fn page_answer(url: &str, elements: Value) -> Value {
    json!({"result": {"value": {
        "url": url, "title": "", "omittedCap": 0, "elements": elements,
        "frames": [{"frameId": "main", "parentFrameId": null, "url": url}],
    }}})
}

async fn observed(fixture: &Fixture, request: Value) -> Value {
    let request = request.as_object().cloned().unwrap();
    let outcome = dispatch(&fixture.handle, "observe", &request, &[]).await;
    assert_eq!(outcome["kind"], "ok", "{outcome}");
    outcome["value"].clone()
}

struct Page {
    port: super::super::DirectCdpTabPort,
    server: Server,
    tab: Value,
}

impl Page {
    async fn open(body: &str) -> Option<Self> {
        let port = port_or_skip()?;
        let html =
            format!("<!doctype html><meta charset=utf-8><body style='margin:0'>{body}</body>");
        let route = move |_: &str| ("text/html".to_owned(), Vec::new(), html.clone());
        let server = Server::start(Arc::new(route)).await;
        let tab = super::super::test_support::open(&port, &server.url("/")).await;
        Some(Self { port, server, tab })
    }

    async fn op(&self, mut request: Value) -> Value {
        request["tabRef"] = self.tab.clone();
        ok_parts(send(&self.port, request).await).1.unwrap()
    }

    async fn observe(&self) -> Value {
        self.op(json!({"op": "observe"})).await
    }

    async fn query(&self, query: Value) -> Vec<Value> {
        let seen = self.op(json!({"op": "observe", "query": query})).await;
        elements(&seen).to_vec()
    }

    async fn read(&self, format: &str) -> String {
        let read = self.op(json!({"op": "read_page", "format": format})).await;
        read["text"].as_str().unwrap().to_owned()
    }

    /// Whether a role selector is in this state now.
    async fn is(&self, selector: &str, state: &str) -> bool {
        let target = json!({"kind": "selector", "selector": selector});
        let condition = json!({"target": target, "state": state});
        let answer = self.op(json!({"op": "verify_state", "condition": condition}));
        answer.await["met"] == true
    }
}

fn elements(seen: &Value) -> &[Value] {
    seen["elements"].as_array().unwrap()
}

fn named<'a>(seen: &'a Value, name: &str) -> &'a Value {
    let mut found = elements(seen).iter().filter(|e| e["name"] == name);
    found
        .next()
        .unwrap_or_else(|| panic!("no {name} in {seen}"))
}

fn has_state(element: &Value, state: &str) -> bool {
    let states = element["states"].as_array();
    states.is_some_and(|all| all.iter().any(|s| s == state))
}

fn mentions(seen: &Value, text: &str) -> bool {
    elements(seen).iter().any(|e| e.to_string().contains(text))
}

const CLOSED_ECHO: &str = r#"<input type=password value="hunter2secret">
<button>Save draft</button><button>Discard</button><div id=host></div>
<script>host.attachShadow({mode: "closed"}).innerHTML =
'<p>your code is hunter2secret</p><button aria-label="use hunter2secret">x</button><button aria-label="Closed save">y</button>'</script>"#;

#[tokio::test]
async fn a_query_never_tells_whether_a_masked_value_holds_the_guess() {
    let Some(page) = Page::open(CLOSED_ECHO).await else {
        return;
    };
    for guess in ["hunter2", "hunter2secret", "zebra"] {
        for key in ["text", "name"] {
            let found = page.query(json!({key: guess})).await;
            assert!(found.is_empty(), "{key} {guess}: {found:?}");
        }
    }
    // What is delivered can be searched, in the page and in the closed root alike.
    let names = |found: Vec<Value>| -> Vec<String> {
        let name = |e: &Value| e["name"].as_str().unwrap_or("").to_owned();
        found.iter().map(name).collect()
    };
    let saves = names(page.query(json!({"name": "SAVE", "role": "button"})).await);
    assert_eq!(saves, ["Save draft", "Closed save"]);
    assert_eq!(
        names(page.query(json!({"text": "discard"})).await)[0],
        "Discard"
    );
    // A hidden field is found by its role only.
    let fields = page.query(json!({"role": "textbox"})).await;
    assert_eq!(fields.len(), 1);
    assert_eq!(fields[0]["omitted"], "sensitive");
    let sensitive = json!({"role": "textbox", "text": "sensitive"});
    assert!(page.query(sensitive).await.is_empty());
    page.port.shutdown().await;
}

/// A secret split over elements is only recognised while all of them are there, so nothing may take some away
/// before that: what a narrower read returns is what a plain observation delivers.
#[tokio::test]
async fn every_narrower_read_returns_rows_of_the_plain_observation() {
    let body = r#"<input type=password value=zebrafish><div>zebra</div><p>fish</p>
<button><span>Save</span></button><div id=host></div>
<script>host.attachShadow({mode: "closed"}).innerHTML = "zebra<button aria-label=fish>x</button>"</script>"#;
    let Some(page) = Page::open(body).await else {
        return;
    };
    let plain = page.observe().await;
    assert!(
        !mentions(&plain, "zebra") && !mentions(&plain, "fish"),
        "{plain}"
    );
    for role in ["generic", "paragraph", "text", "button", "textbox"] {
        let wanted = |e: &&Value| e["role"].as_str().unwrap().contains(role);
        let expected: Vec<&Value> = elements(&plain).iter().filter(wanted).collect();
        let found = page.query(json!({"role": role})).await;
        assert_eq!(found.iter().collect::<Vec<_>>(), expected, "{role}");
    }
    // The other ways to ask for less.
    for (request, count) in [
        (json!({"scope": "div"}), 1),
        (json!({"scope": "p"}), 1),
        (json!({"interactiveOnly": true}), 3),
        (json!({"fullPage": false}), elements(&plain).len()),
        (json!({"limits": {"elements": 2}}), 2),
    ] {
        let mut asked = request.clone();
        asked["op"] = json!("observe");
        let found = page.op(asked).await;
        assert_eq!(elements(&found).len(), count, "{request}: {found}");
        for row in elements(&found) {
            assert!(elements(&plain).contains(row), "{request}: {row}");
        }
    }
    page.port.shutdown().await;
}

/// What a scope leaves out, and what comes right after the last element that fits, still tells that a text is one half of
/// a secret.
#[tokio::test]
async fn a_secret_is_recognised_across_the_edge_of_what_is_read() {
    let field = "<input type=password value=zebrafish>";
    let closed = "<div id=s>zebra</div><div id=host></div><script>host.attachShadow({mode: 'closed'}).innerHTML = 'fish'</script>";
    let rows = "<i>x</i>".repeat(4094);
    for (body, request, count) in [
        (format!("{field}{closed}"), json!({"scope": "#s"}), 1),
        (
            format!("{rows}{field}<div>zebra</div><p>fish</p>"),
            json!({}),
            4096,
        ),
    ] {
        let Some(page) = Page::open(&body).await else {
            return;
        };
        let mut asked = request.clone();
        asked["op"] = json!("observe");
        let seen = page.op(asked).await;
        assert_eq!(elements(&seen).len(), count, "{request}");
        let last = elements(&seen).last().unwrap();
        assert_eq!(last["text"], "[REDACTED]", "{request}: {last}");
        assert_eq!(seen["truncated"] == true, count == 4096, "{request}");
        page.port.shutdown().await;
    }
    // Nothing can be picked from what is only read to recognise a secret: its own edge has nothing behind it.
    let rows = "<i>x</i>".repeat(4350);
    let Some(page) = Page::open(&format!("{rows}{field}<div id=s>zebra</div><p>fish</p>")).await
    else {
        return;
    };
    assert!(page.query(json!({"text": "zebra"})).await.is_empty());
    let scoped = page.op(json!({"op": "observe", "scope": "#s"})).await;
    assert!(elements(&scoped).is_empty(), "{scoped}");
    assert_eq!(scoped["truncated"], true);
    page.port.shutdown().await;
}

/// The parts of an editor that cannot be edited are still what a secret editor holds.
#[tokio::test]
async fn no_label_is_read_out_of_a_sensitive_editor() {
    let body = r#"<div contenteditable aria-label=password><span contenteditable=false id=a>sword</span><span>fish</span>
<label contenteditable=false for=f><b>sword</b></label></div>
<button aria-labelledby=a>Go</button><input id=f>
<div contenteditable aria-label=Notes><span contenteditable=false><b id=t>Table tools</b><button aria-labelledby=t>x</button></span></div>"#;
    let Some(page) = Page::open(body).await else {
        return;
    };
    let seen = page.observe().await;
    assert!(!mentions(&seen, "sword"), "{seen}");
    named(&seen, "Go");
    assert_eq!(named(&seen, "Table tools")["role"], "button");
    page.port.shutdown().await;
}

#[tokio::test]
async fn a_query_reads_the_whole_page_before_the_callers_limits_cut() {
    let body = "<a href=/x>filler words</a>".repeat(60)
        + "<button>Wanted one</button><button>Wanted two</button>";
    let Some(page) = Page::open(&body).await else {
        return;
    };
    let find = |limits: Value| {
        page.op(json!({"op": "observe", "query": {"name": "wanted"}, "limits": limits}))
    };
    let seen = find(json!({"elements": 5, "totalChars": 60})).await;
    assert_eq!(elements(&seen).len(), 2, "{seen}");
    assert_eq!(seen["limits"]["maxElements"], 5);
    let seen = find(json!({"elements": 1})).await;
    assert_eq!(elements(&seen).len(), 1, "{seen}");
    assert_eq!(seen["truncated"], true);
    assert_eq!(seen["omitted"]["byReason"]["cap"], 1);
    let seen = find(json!({"totalChars": 4})).await;
    assert_eq!(seen["truncated"], true);
    assert!(!mentions(&seen, "Wanted"), "{seen}");
    page.port.shutdown().await;
}

#[tokio::test]
async fn closed_shadow_boxes_are_where_the_page_shows_them() {
    let place = "position:absolute;left:30px;width:80px;height:20px";
    let body = format!(
        "<div style='height:4000px;width:3000px'></div><button style='{place};top:700px'>Open one</button>
        <div id=host style='{place};top:740px'></div>
        <script>host.attachShadow({{mode: 'closed'}}).innerHTML = '<button aria-label=\"Closed one\" style=\"width:80px;height:20px\">x</button>'; scrollTo(10, 500)</script>"
    );
    let Some(page) = Page::open(&body).await else {
        return;
    };
    let seen = page.observe().await;
    let at = |name: &str| {
        let b = &named(&seen, name)["bounds"];
        ["x", "y", "width", "height"].map(|k| b[k].as_f64().unwrap())
    };
    assert_eq!(at("Open one"), [20.0, 200.0, 80.0, 20.0]);
    assert_eq!(at("Closed one"), [20.0, 240.0, 80.0, 20.0]);
    page.port.shutdown().await;
}

/// One button in a closed root of the main document, scrolled by 100 x 600 layout pixels.
fn closed_snapshot() -> Value {
    json!({
        "strings": ["", "https://app.example/", "DIV", "closed", "BUTTON", "aria-label", "Closed one"],
        "documents": [{
            "documentURL": 1, "scrollOffsetX": 100.0, "scrollOffsetY": 600.0,
            "nodes": {
                "parentIndex": [-1, 0, 1, 2], "nodeType": [9, 1, 11, 1], "nodeName": [0, 2, 0, 4],
                "nodeValue": [0, 0, 0, 0], "backendNodeId": [1, 10, 11, 12],
                "attributes": [[], [], [], [5, 6]], "shadowRootType": {"index": [2], "value": [3]},
            },
            "layout": {"nodeIndex": [3], "bounds": [[160.0, 700.0, 80.0, 40.0]], "styles": [[0, 0, 0, 0]], "text": [0]},
        }],
    })
}

#[tokio::test]
async fn closed_shadow_boxes_are_css_pixels_on_a_scaled_display() {
    const URL: &str = "https://app.example/";
    for (metrics, expected) in [
        (
            json!({"contentSize": {"width": 2880, "height": 9000}, "cssContentSize": {"width": 1440, "height": 4500}}),
            Some(json!({"x": 30.0, "y": 50.0, "width": 40.0, "height": 20.0})),
        ),
        // Without a scale the boxes would be guesses.
        (json!({}), None),
    ] {
        let fixture = scripted(URL, move |method, params| match method {
            "DOMSnapshot.captureSnapshot" => Some(Ok(closed_snapshot())),
            "Page.getLayoutMetrics" => Some(Ok(metrics.clone())),
            "Runtime.callFunctionOn" if runs(params, scripts::OBSERVE_FN) => {
                Some(Ok(page_answer(URL, json!([]))))
            }
            _ => None,
        })
        .await;
        let outcome = dispatch(&fixture.handle, "observe", &Map::new(), &[]).await;
        match expected {
            Some(bounds) => assert_eq!(named(&outcome["value"], "Closed one")["bounds"], bounds),
            None => assert_eq!(outcome["reason"], "unavailable", "{outcome}"),
        }
    }
}

#[tokio::test]
async fn a_closed_shadow_element_cut_by_the_edge_keeps_its_center() {
    let fixture = scripted("https://app.example/", |method, _| {
        let quad = json!({"quads": [[-20.0, -4.0, 60.0, -4.0, 60.0, 16.0, -20.0, 16.0]]});
        (method == "DOM.getContentQuads").then_some(Ok(quad))
    })
    .await;
    let center = super::super::pierce::closed_shadow_node_center(&fixture.handle, 12).await;
    assert_eq!(center, Ok((20.0, 6.0)));
}

#[tokio::test]
async fn transparent_native_inputs_are_observed_and_other_transparent_things_are_not() {
    let body = r#"<style>.t{opacity:0}</style>
<input type=checkbox class=t aria-label="clear check" style="width:0;height:0">
<input type=radio class=t aria-label="clear radio">
<input type=file class=t aria-label="clear file">
<input class=t aria-label="clear text">
<label for=b>Boxless labelled</label><input id=b class=t style="width:0;height:0;border:0;padding:0">
<input class=t aria-label="nowhere" style="width:0;height:0;border:0;padding:0">
<input class=t aria-label="untouchable" style="pointer-events:none">
<input type=checkbox class=t aria-label="not displayed" style="display:none">
<button class=t>clear button</button><p class=t>clear words</p>"#;
    let Some(page) = Page::open(body).await else {
        return;
    };
    let seen = page.observe().await;
    for name in ["clear check", "clear radio", "clear file", "clear text"] {
        assert!(named(&seen, name)["field"].is_object(), "{name}");
    }
    assert!(named(&seen, "Boxless labelled")["field"].is_object());
    for gone in [
        "nowhere",
        "untouchable",
        "not displayed",
        "clear button",
        "clear words",
    ] {
        assert!(!mentions(&seen, gone), "{gone}: {seen}");
    }
    page.port.shutdown().await;
}

#[tokio::test]
async fn a_field_is_one_element_whatever_it_holds() {
    let body = r#"<select aria-label=Country><optgroup label=EU><option>France</option><option selected>Spain</option></optgroup></select>
<div contenteditable aria-label=Editor><p>One <b>bold</b></p><ul><li tabindex=0>Item</li></ul>
<div contenteditable=false><button>Insert table</button></div></div>
<div contenteditable aria-label="API key"><p>k-77</p><div contenteditable=false><button>Copy k-77</button></div></div>"#;
    let Some(page) = Page::open(body).await else {
        return;
    };
    let seen = page.observe().await;
    let rows: Vec<(&str, &str)> = elements(&seen)
        .iter()
        .map(|e| {
            let name = e["name"].as_str().or(e["omitted"].as_str());
            (e["role"].as_str().unwrap(), name.unwrap_or(""))
        })
        .collect();
    // The tools a page puts inside an editor are no part of its text.
    let expected = [
        ("combobox", "Country"),
        ("textbox", "Editor"),
        ("button", "Insert table"),
        ("textbox", "sensitive"),
    ];
    assert_eq!(rows, expected, "{seen}");
    assert_eq!(
        named(&seen, "Country")["field"]["selected"],
        json!(["Spain"])
    );
    page.port.shutdown().await;
}

#[tokio::test]
async fn names_are_made_of_the_text_a_person_sees() {
    let body = r#"<button>Save<style>.x{color:red}</style><script>var y = 1</script><template>tpl</template><span style="display:none">gone</span><span style="visibility:hidden">unseen<i style="visibility:visible"> now</i></span><span hidden>attr</span></button>
<h2>Plan <select><option>Free</option><option>Pro</option></select><span contenteditable>typed</span></h2>
<label>Amount<select><option>EUR</option></select></label>
<p id=hint style="display:none">Hidden hint<script>1</script></p><a href=/a aria-labelledby=hint>x</a>
<div role=dialog aria-labelledby="t1 t2" tabindex=0><b id=t1>Delete</b> <b id=t2>file</b></div>
<button><svg width=9 height=9><title>Close</title></svg></button>
<label for=p2><span hidden>password</span>Word</label><input id=p2 value=zebra9>"#;
    let Some(page) = Page::open(body).await else {
        return;
    };
    let seen = page.observe().await;
    for (role, name) in [
        ("button", "Save now"),
        ("heading", "Plan"),
        ("combobox", "Amount"),
        ("link", "Hidden hint"),
        ("dialog", "Delete file"),
        ("button", "Close"),
    ] {
        assert_eq!(named(&seen, name)["role"], role, "{name}: {seen}");
    }
    // A hidden word still tells that a field holds a secret.
    let hidden: Vec<&Value> = elements(&seen)
        .iter()
        .filter(|e| e["omitted"] == "sensitive")
        .collect();
    assert_eq!(hidden.len(), 1, "{seen}");
    page.port.shutdown().await;
}

#[tokio::test]
async fn text_that_only_repeats_its_parent_comes_once() {
    let body = r#"<button><span>Save</span></button><a href=/a><div> Read
 more </div></a><button>Buy <span>now</span></button>
<h2><a href=/post>First post</a></h2><a href=/two><h3>Second post</h3></a>
<a href=/p>Photo</a><a href=/p>Photo</a><a href=/q>Photo</a><p>Echo</p><p>Echo</p>"#;
    let Some(page) = Page::open(body).await else {
        return;
    };
    let seen = page.observe().await;
    let texts: Vec<&str> = elements(&seen)
        .iter()
        .filter_map(|e| e["text"].as_str())
        .collect();
    assert_eq!(texts, ["Buy", "now", "Echo", "Echo"], "{seen}");
    let base = page.server.url("");
    let expected = format!(
        "Save\n[Read more]({base}/a)\nBuy\nnow\n## [First post]({base}/post)\n### [Second post]({base}/two)\n[Photo]({base}/p)\n[Photo]({base}/q)\nEcho\nEcho"
    );
    assert_eq!(page.read("markdown").await, expected);
    assert_eq!(
        page.read("text").await,
        "Save\nRead more\nBuy\nnow\nFirst post\nSecond post\nPhoto\nPhoto\nEcho\nEcho"
    );
    page.port.shutdown().await;
}

#[tokio::test]
async fn a_visible_child_of_a_hidden_element_is_observed() {
    let body = r#"<div style="visibility:hidden" tabindex=0>hidden words<button>hidden button</button>
<button style="visibility:visible">shown button</button></div>
<div style="display:none"><button style="display:block">undisplayed</button></div>
<div hidden><button>attribute</button></div>
<div id=h style="visibility:hidden">slotted words<b style="visibility:visible">slotted bold</b></div>
<script>h.attachShadow({mode: "open"}).innerHTML = "<slot></slot>"</script>"#;
    let Some(page) = Page::open(body).await else {
        return;
    };
    let seen = page.observe().await;
    let shown = named(&seen, "shown button");
    assert_eq!(shown["parentBackendNodeId"], Value::Null);
    assert!(mentions(&seen, "slotted bold"));
    for gone in [
        "hidden words",
        "hidden button",
        "undisplayed",
        "attribute",
        "slotted words",
    ] {
        assert!(!mentions(&seen, gone), "{gone}: {seen}");
    }
    page.port.shutdown().await;
}

#[tokio::test]
async fn details_say_whether_they_are_open() {
    let body = "<details open tabindex=0 aria-label=One><summary>First</summary>shown</details>
<details tabindex=0 aria-label=Two><summary>Second</summary>not yet</details>";
    let Some(page) = Page::open(body).await else {
        return;
    };
    let seen = page.observe().await;
    for (name, state, other) in [
        ("One", "expanded", "collapsed"),
        ("Two", "collapsed", "expanded"),
    ] {
        let element = named(&seen, name);
        assert!(
            has_state(element, state) && !has_state(element, other),
            "{element}"
        );
    }
    let summary = |text: &str| elements(&seen).iter().find(|e| e["text"] == text).unwrap();
    assert!(has_state(summary("First"), "expanded"), "{seen}");
    assert!(has_state(summary("Second"), "collapsed"), "{seen}");
    page.port.shutdown().await;
}

const COVERED: &str = r#"<style>button,input,.at{position:absolute;width:100px;height:30px;left:20px}</style>
<button style="top:20px">Under sheet</button><button style="top:20px;left:300px">Beside sheet</button>
<button style="top:60px;width:300px">Half under</button>
<div style="position:absolute;left:0;top:0;width:200px;height:200px;background:#fff"><button style="top:100px">On sheet</button></div>
<button style="top:300px">Under glass</button><a href=/g class=at style="top:300px"></a>
<label class=at style="top:400px"><input type=checkbox aria-label=Toggle style="top:0;left:0;opacity:0"><span style="position:absolute;inset:0;background:#0f0"></span></label>
<input type=checkbox id=tick aria-label=Tick style="top:450px"><label for=tick class=at style="top:450px;background:#0f0"></label>
<button style="top:500px;pointer-events:none">Untouchable</button>
<div class=at style="top:550px;overflow:hidden;height:10px"><button style="top:20px;left:0">Clipped</button></div>
<iframe style="position:absolute;left:300px;top:300px;width:200px;height:100px;border:0" srcdoc="<body style='margin:0'><button>Framed</button><button style='position:absolute;top:50px;left:0'>Framed free</button>"></iframe>
<div style="position:absolute;left:300px;top:300px;width:200px;height:40px;background:#eee"></div>
<button style="top:3000px">Far below</button>"#;

#[tokio::test]
async fn elements_wholly_covered_by_a_painted_layer_are_occluded() {
    let Some(page) = Page::open(COVERED).await else {
        return;
    };
    let framed = |seen: &Value| mentions(seen, "Framed free");
    assert!(eventually(|| async { framed(&page.observe().await) }).await);
    let seen = page.observe().await;
    let covered: Vec<&str> = elements(&seen)
        .iter()
        .filter(|e| has_state(e, "occluded"))
        .map(|e| e["name"].as_str().unwrap_or(""))
        .collect();
    assert_eq!(covered, ["Under sheet", "Framed"], "{seen}");
    assert!(has_state(named(&seen, "Far below"), "offscreen"));
    // The waits read these states.
    let under = "role=button[name=\"Under sheet\"]";
    let beside = "role=button[name=\"Beside sheet\"]";
    assert!(page.is(under, "hidden").await && !page.is(under, "visible").await);
    assert!(page.is(beside, "visible").await && !page.is(beside, "hidden").await);
    page.port.shutdown().await;
}

#[tokio::test]
async fn a_modal_dialog_covers_the_page_behind_it() {
    let body = "<button>Behind</button><dialog id=d><button>Inside</button></dialog><script>d.showModal()</script>";
    let Some(page) = Page::open(body).await else {
        return;
    };
    let seen = page.observe().await;
    assert!(has_state(named(&seen, "Behind"), "occluded"), "{seen}");
    assert!(!has_state(named(&seen, "Inside"), "occluded"), "{seen}");
    page.port.shutdown().await;
}

const VIEWER: &str = "chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/index.html";

#[tokio::test]
async fn a_tab_that_shows_a_pdf_says_so() {
    const URL: &str = "https://papers.example/pdf/2401.01234v2?download=1";
    let frame = |url: &str, mime: &str| json!({"frame": {"id": "f", "url": url, "mimeType": mime}});
    let with = |mut top: Value, child: Value| {
        top["childFrames"] = json!([child]);
        top
    };
    let words = json!([{"frameId": "main", "backendNodeId": 1, "role": "paragraph", "text": "Read it below"}]);
    let html = || frame(URL, "text/html");
    let viewer = || frame(VIEWER, "text/html");
    for (what, tree, elements, is_pdf) in [
        ("its type", frame(URL, "application/pdf"), json!([]), true),
        ("the viewer", with(html(), viewer()), json!([]), true),
        ("no PDF", html(), json!([]), false),
        (
            "a PDF in a frame",
            with(html(), with(frame(URL, "text/html"), viewer())),
            json!([]),
            false,
        ),
        ("a page with words", with(html(), viewer()), words, false),
    ] {
        let fixture = scripted(URL, move |method, params| match method {
            "Page.getFrameTree" => Some(Ok(json!({"frameTree": tree.clone()}))),
            "Runtime.callFunctionOn" if runs(params, scripts::OBSERVE_FN) => {
                Some(Ok(page_answer(URL, elements.clone())))
            }
            _ => None,
        })
        .await;
        let seen = observed(&fixture, json!({})).await;
        let expected = if is_pdf {
            json!("application/pdf")
        } else {
            Value::Null
        };
        assert_eq!(seen["contentType"], expected, "{what}");
    }
}

#[tokio::test]
async fn the_recorded_type_of_the_page_tells_a_pdf() {
    const URL: &str = "https://papers.example/files/77?key=1";
    for (mime, asked) in [("application/pdf", 0), ("text/html", 1)] {
        let fixture = scripted(URL, move |method, params| {
            (method == "Runtime.callFunctionOn" && runs(params, scripts::OBSERVE_FN))
                .then(|| Ok(page_answer(URL, json!([]))))
        })
        .await;
        for (method, params) in [
            (
                "Network.requestWillBeSent",
                json!({"requestId": "1", "loaderId": "1", "frameId": "main-frame-1", "type": "Document", "documentURL": URL, "request": {"method": "GET", "url": URL}}),
            ),
            (
                "Network.responseReceived",
                json!({"requestId": "1", "type": "Document", "response": {"url": URL, "status": 200, "mimeType": mime}}),
            ),
        ] {
            let event = TransportEvent::Cdp {
                target: CdpTarget::session("sess-1"),
                method: method.to_owned(),
                params,
            };
            super::super::events::handle_transport_event(&fixture.browser, event);
        }
        let seen = observed(&fixture, json!({})).await;
        assert_eq!(
            seen["contentType"] == "application/pdf",
            mime == "application/pdf"
        );
        // The frame tree is only asked when the record does not know.
        assert_eq!(fixture.transport.sent("Page.getFrameTree"), asked, "{mime}");
    }
}

#[tokio::test]
async fn dom_generation_records_mutations_even_when_the_visible_rows_return_to_normal() {
    let Some(page) = Page::open(r#"<button onclick="this.toggleAttribute('data-state');this.toggleAttribute('data-state')">Change</button>"#).await else {return};
    let before = page.observe().await;
    let unchanged = page.observe().await;
    ok_parts(
        send(
            &page.port,
            json!({"op":"click","tabRef":page.tab,
        "target":{"kind":"selector","selector":"button"}}),
        )
        .await,
    );
    let after = page.observe().await;
    page.port.shutdown().await;
    assert_eq!(before["domGeneration"], unchanged["domGeneration"]);
    assert!(
        before["domGeneration"].is_u64()
            && after["domGeneration"].as_u64() > before["domGeneration"].as_u64()
    );
}
