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

/// What observe's page script finds on a page with these elements.
pub(crate) fn page_answer(
    method: &str,
    params: &Value,
    url: &str,
    elements: &Value,
) -> Option<Result<Value, CdpError>> {
    let answer = json!({"result": {"value": {
        "url": url, "title": "", "omittedCap": 0, "elements": elements,
        "frames": [{"frameId": "main", "parentFrameId": null, "url": url}],
    }}});
    let observes = method == "Runtime.callFunctionOn" && runs(params, scripts::OBSERVE_FN);
    observes.then_some(Ok(answer))
}

async fn observed(fixture: &Fixture) -> Value {
    let outcome = dispatch(&fixture.handle, "observe", &Map::new(), &[]).await;
    assert_eq!(outcome["kind"], "ok", "{outcome}");
    outcome["value"].clone()
}

struct Page {
    port: super::super::DirectCdpTabPort,
    server: Server,
    tab: Value,
}

/// An open page with this body, or None without a browser.
async fn page(body: impl std::fmt::Display) -> Option<Page> {
    let port = port_or_skip()?;
    let html = format!("<!doctype html><meta charset=utf-8><body style='margin:0'>{body}</body>");
    let route = move |_: &str| ("text/html".to_owned(), Vec::new(), html.clone());
    let server = Server::start(Arc::new(route)).await;
    let tab = open(&port, &server.url("/")).await;
    Some(Page { port, server, tab })
}

/// One plain observation of a page with this body.
async fn seen(body: impl std::fmt::Display) -> Option<Value> {
    let page = page(body).await?;
    let seen = page.observe().await;
    page.port.shutdown().await;
    Some(seen)
}

impl Page {
    async fn op(&self, mut request: Value) -> Value {
        request["tabRef"] = self.tab.clone();
        ok_parts(send(&self.port, request).await).1.unwrap()
    }

    async fn observe(&self) -> Value {
        self.observe_with(json!({})).await
    }

    async fn observe_with(&self, mut request: Value) -> Value {
        request["op"] = json!("observe");
        self.op(request).await
    }

    async fn query(&self, query: Value) -> Vec<Value> {
        let seen = self.observe_with(json!({"query": query})).await;
        elements(&seen).to_vec()
    }

    async fn read(&self, format: &str) -> String {
        let read = self.op(json!({"op": "read_page", "format": format})).await;
        read["text"].as_str().unwrap().to_owned()
    }

    /// Whether the element of a selector has this state or value now.
    async fn is(&self, selector: &str, key: &str, wanted: &str) -> bool {
        let target = json!({"kind": "selector", "selector": selector});
        let condition = json!({"target": target, key: wanted});
        let answer = self.op(json!({"op": "verify_state", "condition": condition}));
        answer.await["met"] == true
    }
}

fn elements(seen: &Value) -> &[Value] {
    seen["elements"].as_array().unwrap()
}

fn named<'a>(seen: &'a Value, name: &str) -> &'a Value {
    let found = elements(seen).iter().find(|e| e["name"] == name);
    found.unwrap_or_else(|| panic!("no {name} in {seen}"))
}

fn has_state(element: &Value, state: &str) -> bool {
    let states = element["states"].as_array();
    states.is_some_and(|all| all.iter().any(|s| s == state))
}

fn mentions(seen: &Value, text: &str) -> bool {
    elements(seen).iter().any(|e| e.to_string().contains(text))
}

/// None of these texts, separated by a bar, is anywhere in the observation.
#[track_caller]
fn assert_absent(seen: &Value, texts: &str) {
    for text in texts.split('|') {
        assert!(!mentions(seen, text), "{text} is in {seen}");
    }
}

#[tokio::test]
async fn a_query_never_tells_whether_a_masked_value_holds_the_guess() {
    let body = r#"<input type=password value="hunter2secret"><style>.q::details-content{-webkit-text-security:disc}</style>
<details class=q open><summary>x</summary>zq5</details><p id=p>PIN <b style="-webkit-text-security:disc">zq5</b></p>
<select id=o><option style="-webkit-text-security:disc">zq5</select><div contenteditable aria-label=비번>zq6</div><button>Save draft</button><button>Discard</button><div id=host></div>
<script>host.attachShadow({mode: "closed"}).innerHTML =
'<p>your code is hunter2secret</p><button aria-label="use hunter2secret">x</button><button aria-label="Closed save">y</button>'</script>"#;
    let Some(page) = page(body).await else { return };
    for (id, value) in [("#p", "PIN zq5"), ("#o", "zq5")] {
        assert!(!page.is(id, "value", value).await, "{id}");
    }
    assert!(page.is("summary", "value", "x").await);
    for guess in ["hunter2", "hunter2secret", "zebra", "zq5", "zq6"] {
        for key in ["text", "name"] {
            let found = page.query(json!({key: guess})).await;
            assert!(found.is_empty(), "{key} {guess}: {found:?}");
        }
        // A wait ends alike for a right and a wrong guess, whatever else it asks for.
        let broken = json!({"target": {"kind": "selector", "selector": "###"}});
        for (mut condition, reason) in [
            (json!({}), json!("text_not_found")),
            (json!({"urlIncludes": "nomatch"}), Value::Null),
            (json!({"loadState": "loading"}), Value::Null),
            (broken, json!("invalid_selector")),
        ] {
            condition["text"] = json!(guess);
            let wait = json!({"op": "wait_for", "condition": condition, "timeoutMs": 900});
            let said = page.op(wait).await;
            assert_eq!(said["reason"], reason, "{condition}");
            let early = said["elapsedMs"].as_u64() < Some(600);
            assert_eq!(early, reason == "invalid_selector", "{said}");
        }
    }
    // What is delivered can be searched, in the page and in the closed root alike.
    let saves = page.query(json!({"name": "SAVE", "role": "button"})).await;
    let saves: Vec<&Value> = saves.iter().map(|e| &e["name"]).collect();
    assert_eq!(saves, ["Save draft", "Closed save"]);
    let discards = page.query(json!({"text": "discard"})).await;
    assert_eq!(discards[0]["name"], "Discard");
    // A hidden field is found by its role only.
    let fields = page.query(json!({"role": "textbox"})).await;
    assert!(fields.len() == 2 && fields.iter().all(|e| e["omitted"] == "sensitive"));
    let found = page.query(json!({"role": "textbox", "text": "sensitive"}));
    assert!(found.await.is_empty());
    page.port.shutdown().await;
}

/// A secret split over elements is only recognised while all of them are there, so nothing may take some away
/// before that: what a narrower read returns is what a plain observation delivers.
#[tokio::test]
async fn every_narrower_read_returns_rows_of_the_plain_observation() {
    let body = r#"<input type=password value=zebrafish><div>zebra</div><p>fish</p>
<button><span>Save</span></button><div id=host></div>
<script>host.attachShadow({mode: "closed"}).innerHTML = "zebra<button aria-label=fish>x</button>"</script>"#;
    let Some(page) = page(body).await else { return };
    let plain = page.observe().await;
    assert_absent(&plain, "zebra|fish");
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
        let found = page.observe_with(request.clone()).await;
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
    let scoped = format!("{field}{closed}");
    let whole = format!("{rows}{field}<div>zebra</div><p>fish</p>");
    for (body, request, count) in [
        (scoped, json!({"scope": "#s"}), 1),
        (whole, json!({}), 4096),
    ] {
        let Some(page) = page(body).await else { return };
        let seen = page.observe_with(request.clone()).await;
        assert_eq!(elements(&seen).len(), count, "{request}");
        let last = elements(&seen).last().unwrap();
        assert_eq!(last["text"], "[REDACTED]", "{request}: {last}");
        assert_eq!(seen["truncated"] == true, count == 4096, "{request}");
        page.port.shutdown().await;
    }
    // Nothing can be picked from what is only read to recognise a secret: its own edge has nothing behind it. A viewport
    // read has the same edge, deeper in the page.
    let (scope, view) = (json!({"scope": "#s"}), json!({"fullPage": false}));
    for (count, request) in [(4350, scope), (16_638, view)] {
        let rows = "<i>x</i>".repeat(count);
        let body = format!("{rows}{field}<b id=s>zebra</b><p>fish</p>");
        let Some(edge) = page(body).await else { return };
        assert!(edge.query(json!({"text": "zebra"})).await.is_empty());
        let seen = edge.observe_with(request).await;
        assert!(!mentions(&seen, "zebra"), "{count}");
        assert!(seen["truncated"] == true && elements(&seen).is_empty() == (count == 4350));
        edge.port.shutdown().await;
    }
}

/// What is in view is delivered however many elements the page has above it.
#[tokio::test]
async fn a_viewport_read_reaches_past_the_rows_above_the_view() {
    let rows = "<p>x</p>".repeat(5000);
    let body = format!("{rows}<button>In view</button><script>scrollTo(0, 1e7)</script>");
    let Some(page) = page(body).await else { return };
    let seen = page.observe_with(json!({"fullPage": false})).await;
    assert_eq!(named(&seen, "In view")["role"], "button");
    assert_eq!(seen["truncated"], false);
    page.port.shutdown().await;
}

#[tokio::test]
async fn a_query_reads_the_whole_page_before_the_callers_limits_cut() {
    let body = "<a href=/x>filler words</a>".repeat(60)
        + "<button>Wanted one</button><button>Wanted two</button>";
    let Some(page) = page(body).await else { return };
    let query = json!({"name": "wanted"});
    let find = |limits: Value| page.observe_with(json!({"query": query, "limits": limits}));
    let seen = find(json!({"elements": 5, "totalChars": 60})).await;
    assert_eq!(elements(&seen).len(), 2, "{seen}");
    assert_eq!(seen["limits"]["maxElements"], 5);
    let seen = find(json!({"elements": 1})).await;
    assert_eq!(elements(&seen).len(), 1, "{seen}");
    assert!(seen["truncated"] == true && seen["wholeElements"] == 1);
    assert_eq!(seen["omitted"]["byReason"]["cap"], 1);
    let seen = find(json!({"totalChars": 4})).await;
    assert!(seen["truncated"] == true && seen["wholeElements"] == 0);
    assert_absent(&seen, "Wanted");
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
    let Some(seen) = seen(body).await else { return };
    let at = |name: &str| {
        let b = &named(&seen, name)["bounds"];
        ["x", "y", "width", "height"].map(|k| b[k].as_f64().unwrap())
    };
    assert_eq!(at("Open one"), [20.0, 200.0, 80.0, 20.0]);
    assert_eq!(at("Closed one"), [20.0, 240.0, 80.0, 20.0]);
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
    let scaled = json!({"contentSize": {"width": 2880, "height": 9000}, "cssContentSize": {"width": 1440, "height": 4500}});
    let bounds = json!({"x": 30.0, "y": 50.0, "width": 40.0, "height": 20.0});
    // Without a scale the boxes would be guesses.
    for (metrics, expected) in [(scaled, Some(bounds)), (json!({}), None)] {
        let fixture = scripted(URL, move |method, params| match method {
            "DOMSnapshot.captureSnapshot" => Some(Ok(closed_snapshot())),
            "Page.getLayoutMetrics" => Some(Ok(metrics.clone())),
            _ => page_answer(method, params, URL, &json!([])),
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

/// Each page and then all its rows: what can be used says what it is, also where the page hides the control itself, a name is
/// made of the words a person sees, and what is hidden has no row.
#[tokio::test]
async fn a_page_has_these_rows() {
    let row = |e: &Value| {
        let words = "/role|/name|/text|/field/kind|/field/selected/0|/omitted".split('|');
        let mut words: Vec<&str> = words.filter_map(|at| e.pointer(at)?.as_str()).collect();
        let states = e["states"].as_array().into_iter().flatten();
        words.extend(states.filter_map(Value::as_str));
        words.join(" ")
    };
    let pages = [
        r#"<style>.t{opacity:0}</style>
<input type=checkbox class=t aria-label="clear check" style="width:0;height:0"><input type=radio class=t aria-label="clear radio"><input type=file class=t aria-label="clear file">
<input class=t aria-label="clear text"><label for=b>Boxless labelled</label><input id=b class=t style="width:0;height:0;border:0;padding:0">
<input class=t aria-label="nowhere" style="width:0;height:0;border:0;padding:0"><input class=t aria-label="untouchable" style="pointer-events:none"><input type=checkbox class=t aria-label="not displayed" style="display:none">
<button class=t>clear button</button><p class=t>clear words</p>"#,
        "checkbox clear check checkbox offscreen|radio clear radio radio|button clear file file|textbox clear text text|generic Boxless labelled|textbox Boxless labelled text offscreen",
        r#"<select aria-label=Country><optgroup label=EU><option>France</option><option selected>Spain</option></optgroup></select>
<div contenteditable aria-label=Editor><p>One <b>bold</b></p><ul><li tabindex=0>Item</li></ul>
<div contenteditable=false><button>Insert table</button></div></div>
<div contenteditable aria-label="API key"><p>k-77</p><div contenteditable=false><button>Copy k-77</button></div></div>"#,
        "combobox Country select Spain|textbox Editor contenteditable|button Insert table|textbox contenteditable sensitive",
        r##"<div style=cursor:pointer><h4>Card</h4><p>Text <i>in</i></p></div><div role=OPTION>One</div><div role="menuitemcheckbox x">Mark</div>
<svg width=9 height=9><title>Chart</title></svg><button><svg width=9 height=9><title>Close</title></svg></button><i title=Tip tabindex=0></i>
<label>Upload<input type=file hidden></label><label for=c><b>Accept</b></label><input type=checkbox id=c style=display:none>
<label>Two <input type=checkbox hidden><button>In</button></label><div contenteditable role=generic aria-label=Msg>Draft</div>
<input type=submit value=Send><input type=submit><input type=reset><input type=image alt=Go src=x>"##,
        "heading Card pointer|paragraph Text pointer|generic in pointer|option One|menuitemcheckbox Mark|img Chart|button Close|generic Tip|button Upload file|checkbox Accept checkbox|generic Two|button In|textbox Msg contenteditable|button Send|button Submit|button Reset|button Go other pointer",
        r#"<button>Save<style>.x{color:red}</style><script>var y = 1</script><template>tpl</template><span style="display:none">gone</span><span style="visibility:hidden">unseen<i style="visibility:visible"> now</i></span><span hidden>attr</span></button>
<h2>Plan <select><option>Free</option><option>Pro</option></select><span contenteditable>typed</span></h2><label>Amount<select><option>EUR</option></select></label>
<p id=hint style="display:none">Hidden hint<script>1</script></p><a href=/a aria-labelledby=hint>x</a><div role=dialog aria-labelledby="t1 t2" tabindex=0><b id=t1>Delete</b> <b id=t2>file</b></div>
<button><svg width=9 height=9><title>Close</title></svg></button><label for=p2><span hidden>password</span>Word</label><input id=p2 value=zebra9>"#,
        "button Save now Save|generic now|heading Plan|combobox select Free|textbox contenteditable|generic Amount|combobox Amount select EUR|link Hidden hint x pointer|dialog Delete file|generic Delete|generic file|button Close|generic Word|textbox text sensitive",
        r#"<div style="visibility:hidden" tabindex=0>hidden words<button>hidden button</button><button style="visibility:visible">shown button</button></div>
<div style="display:none"><button style="display:block">undisplayed</button></div><div hidden><button>attribute</button></div>
<div id=h style="visibility:hidden">slotted words<b style="visibility:visible">slotted bold</b></div>
<script>h.attachShadow({mode: "open"}).innerHTML = "<slot></slot>"</script>"#,
        "button shown button|generic slotted bold",
        // A label with something else to use in it stands for nothing.
        r#"<p id=h><button>Slotted</button></p><label>S <x-d></x-d><input type=checkbox hidden></label><label for=a>A <label for=b>B</label></label><input type=checkbox id=a hidden><input type=checkbox id=b hidden>
<label>L <x-c></x-c><input type=checkbox hidden></label><fieldset disabled><label>Off<input type=checkbox hidden></label></fieldset>
<script>const open = (e, html) => e.attachShadow({mode: "open"}).innerHTML = html; open(h, "<label><slot></slot><input type=checkbox hidden></label>"); open(document.querySelector("x-d"), "<button>Deep</button>")</script>"#,
        "button Slotted|generic S|button Deep|generic A|checkbox B checkbox|generic L|checkbox Off checkbox disabled",
        "<details open tabindex=0 aria-label=One><summary>First</summary>shown</details><details tabindex=0 aria-label=Two><summary>Second</summary>not yet</details>",
        "generic One shown expanded|generic First expanded|generic Two not yet collapsed|generic Second collapsed",
        // What is masked in a row does not come back as its name because the page says it elsewhere too.
        "<input type=password value=zebrafish><input type=password value=CARTED><label>zebra<input type=radio hidden></label><p role=option><b>fish</b></p><h2 id=m>Menu</h2><p>fish<p>zebra<p role=tab><b>CAR</b><p role=option><b>TED</b><p role=option aria-labelledby=m>",
        "textbox password sensitive|textbox password sensitive|radio [REDACTED] radio|option|generic [REDACTED]|heading Menu|paragraph fish|paragraph zebra|tab|generic [REDACTED]|option|generic [REDACTED]|option",
        "<button>Behind</button><dialog id=d><button>Inside</button></dialog><script>d.showModal()</script>",
        "button Behind occluded|dialog|button Inside focused",
        r#"<div contenteditable aria-label=password><span contenteditable=false id=a>sword</span><span>fish</span>
<label contenteditable=false for=f><b>sword</b></label></div><button aria-labelledby=a>Go</button><input id=f>
<div contenteditable aria-label=Notes><span contenteditable=false><b id=t>Table tools</b><button aria-labelledby=t>x</button></span></div>"#,
        "textbox contenteditable sensitive|button Go|textbox text|textbox Notes contenteditable|generic Table tools|button Table tools x",
    ];
    for page in pages.chunks(2) {
        let (body, expected) = (page[0], page[1]);
        let Some(seen) = seen(body).await else { return };
        let rows: Vec<String> = elements(&seen).iter().map(row).collect();
        assert_eq!(rows.join("|"), expected);
        let all =
            |key: &str| -> Vec<Value> { elements(&seen).iter().map(|e| e[key].clone()).collect() };
        let (ids, mut parents) = (all("backendNodeId"), all("parentBackendNodeId").into_iter());
        assert!(parents.all(|up| up.is_null() || ids.contains(&up)));
    }
}

/// A name repeats words, so it holds nothing that a row hides, and never stands between the halves of a secret.
#[tokio::test]
async fn names_never_give_away_what_rows_hide() {
    let digits = "<i role=textbox aria-label=OTP>zq</i><i role=textbox aria-label=OTP>7</i>";
    let pin = "<x-p>zq7pin</x-p><script>for (const h of document.querySelectorAll('x-p')) h.attachShadow({mode: 'open'}).innerHTML = '****'</script>";
    let split = "<i>zebra</i><p style=cursor:pointer><i>fish</i><i>copy</i>|<i>ze</i><p style=cursor:pointer><i>bra</i><i>fi</i><p>sh|\
        <b>zebra</b><input type=submit><b>fish</b>|<b title=x tabindex=0>zebra</b><b>fish</b>|<h3>zebra</h3><input type=image><a href=/x>fish</a>|\
        <b>zebra</b><p role=option><i>fish</i> <i>x</i>|<p role=option><i>Go</i> <i>zebra</i><p>fish|<p>zebra<p role=menuitem><a href=/x>fish</a>|\
        <p role=option>zebra</p><button title=Copy></button><p role=option>fish|<p>zebra<p role=tab>fish<sup>new</sup>|\
        <div role=tab><i>x</i><h4>zebra</h4></div><h4>fish</h4>|<h3>zebra</h3><label><input type=file hidden></label><p>fish|\
        <i aria-label=zebra tabindex=0></i><input type=reset><p role=option><i>fish</i> <i>x</i>|\
        <b>zebra</b><p role=switch aria-label=Dark></p><b>fish</b>|<b>zebra</b><label><input type=checkbox hidden aria-label=Keep></label><b>fish</b>|\
        <label>zebra <b>fish</b><input type=checkbox hidden></label>|<input type=password value=zq7wvk><p role=option><i>copy</i><x-z></x-z></p><b>wvk</b><script>document.querySelector('x-z').attachShadow({mode: 'open'}).innerHTML = 'zq7'</script>|\
        <input type=password value=zq7wvk><input type=button value=zq7><svg><title>x</title></svg><b>wvk</b>|<label>zebra<input type=checkbox hidden aria-label='Keep me signed in'></label><b>fish</b>|\
        <svg aria-label=Logo><title>zebra</title></svg><b>fish</b>|<b id=z>zebra</b><b>fish</b><p role=option aria-labelledby=z></p>|\
        <svg style=-webkit-text-security:disc><title>zq7title</title></svg>|<input type=password value=zq7><p role=option>Code<b>zq7.</b></p><label>CVV<b>zq7:</b><input type=checkbox hidden></label><p role=tab><b>pin zq7</b><b>copy</b>|\
        <svg aria-label=Logo><title><b>zebra</b></title></svg><b>fish</b>|<script>document.cookie = 'session=zq7'</script><p role=option>Code<b>zq7</b></p>|\
        <input type=password value=zqxwvk><x-o>z</x-o><x-o>q</x-o><x-o>x</x-o><x-o>w</x-o><x-o>v</x-o><x-o>k</x-o><script>for (const o of document.querySelectorAll('x-o')) { o.role = 'option'; \
        o.attachShadow({mode: 'open'}).innerHTML = 'Go<i>' + o.textContent + '</i>' }</script>";
    let split = split.split('|');
    let split = split.map(|body| format!("<input type=password value=zebrafish>{body}"));
    let hidden = ["div role=option", "div style=cursor:pointer", "label"].map(|tag| {
        // What stands after the name of an end tag does not count.
        format!("<{tag}><p>Code</p>{digits}<input type=checkbox hidden></{tag}><{tag}>Code <i style=opacity:0>zq7clear</i>{pin}</{tag}>")
    });
    for body in split.chain(hidden) {
        let Some(seen) = seen(body).await else { return };
        assert_absent(&seen, "zebra|fish|\"bra|\"sh\"|zq7|zq 7|Goz|Gok");
    }
    // Digits far apart are no code. Which of them it has is not told by what is hidden or has no name either.
    let body = "<input type=password value=1590><input type=password value=0715><form>Find <input name=matches></form><select id=d></select><script>\
        for (let i = 1; i < 32; i++) { d.add(new Option(('0' + i).slice(-2))); document.body.insertAdjacentHTML('beforeend', '<button>' + i + '</button><p role=option>' + i + '</p><a href=/x>' + i + '</a><input type=button value=' + i + '>') }\
        for (let i = 0; i < 60; i++) document.cookie = 'session' + i + '=eyJ' + i + 'e1'.repeat(150); document.body.append(...Array.from({length: 1500}, () => Object.assign(document.createElement('p'), {textContent: 'The tree '.repeat(6)})))</script>";
    let Some(seen) = seen(body).await else { return };
    assert_absent(&seen, "moreOptions|REDACTED");
    let nameless = |e: &&Value| e["role"] == "button" && e["name"].is_null();
    assert_eq!(elements(&seen).iter().filter(nameless).count(), 31);
}

/// Where not everything fits, what can be used in view comes first. The rows keep the order of the page.
#[tokio::test]
async fn what_is_left_of_a_long_page_is_what_can_be_used() {
    let body = "<label id=m>Above<input type=checkbox hidden></label><h2>Words</h2><button>Here</button><p style='margin-top:2000px'>End</p><script>scrollTo(0, 30)</script>";
    let Some(page) = page(body).await else { return };
    for count in 1..4 {
        let limits = json!({"limits": {"elements": count}});
        let seen = page.observe_with(limits).await;
        let kept: Vec<&Value> = elements(&seen).iter().map(|e| &e["name"]).collect();
        assert_eq!(kept, ["Above", "Words", "Here"][3 - count..]);
        assert!(seen["truncated"] == true && seen["scrolled"]["y"] == 30);
    }
    // A label stands for the control the page hides. What else it holds cannot be told, so it is not brought to a state.
    let label = json!({"kind": "selector", "selector": "#m"});
    let click = json!({"op": "click", "target": label, "tabRef": page.tab});
    ok_parts(send(&page.port, click).await);
    assert!(has_state(named(&page.observe().await, "Above"), "checked"));
    let wait = json!({"op": "wait_for", "condition": {"target": label, "checked": true}});
    assert_eq!(page.op(wait).await["met"], true);
    let off = json!({"op": "click", "target": label, "checked": false, "tabRef": page.tab});
    assert_eq!(refusal(send(&page.port, off).await), "field_mismatch");
    page.port.shutdown().await;
}

/// A list says what can be chosen, by the place selecting by index counts in, and never a secret it is split over.
#[tokio::test]
async fn a_select_lists_its_options_by_their_index() {
    let body = r#"<input type=password value=zebrafish><select aria-label=Color><option hidden>None</option><option>Red</option>
<optgroup label=x disabled><option>Blue</option></optgroup></select><select aria-label=Long id=l></select>
<select aria-label=Split><option>x</option><option>zebra</option><option>fish</option></select><input type=password value=0730>
<select aria-label=Hour><option>06<option>07<option>08</select><select aria-label=Minute><option>15<option>30</select><p>x</p>
<b>zebra</b><select><option>One</option></select><b>fish</b><div style=cursor:pointer><p>zebra</p><p>fish</p></div><div style=cursor:pointer><i>Go</i> <i>zebra</i></div><b>fish</b><p>x</p><b>at 07</b><select aria-label=Gate><option>Pick<option>30</select><p>x</p>
<select><option>zebra<option>x</select><select><option>fish<option>x</select><select aria-label=password><option>zq1</option></select>
<select aria-label=Huge id=h></select><select aria-label=Mixed id=t><option></select><script>for (let i = 0; i < 80; i++) l.add(new Option("n" + i, i, false, i === 70));
h.innerHTML = "<option hidden>".repeat(40000) + "<option selected>End"; h.options[0].hidden = false;
h.options[0].label = "First"; t.options[0].label = "password=" + "zq2 ".repeat(9) + "Bearer zq3opaqueToken1234 ".repeat(60)</script>"#;
    let Some(seen) = seen(body).await else { return };
    let field = |name: &str| named(&seen, name)["field"].clone();
    let color =
        json!([{"index": 1, "label": "Red"}, {"index": 2, "label": "Blue", "disabled": true}]);
    assert_eq!(field("Color")["options"], color);
    // Which labels are hidden would spell the secret.
    for (name, count) in ["Mixed", "Minute Gate", "Split Hour"].into_iter().zip(1..) {
        for field in name.split(' ').map(field) {
            let hidden = field["options"].is_null() && field["moreOptions"] == count;
            assert!(hidden, "{field}");
        }
    }
    let (long, huge) = (field("Long"), field("Huge"));
    assert_eq!(long["options"][49], json!({"index": 70, "label": "n70"}));
    assert!(long["options"][50].is_null() && long["moreOptions"] == 30);
    assert_eq!(huge["options"][1], json!({"index": 40_000, "label": "End"}));
    assert_eq!(huge["moreOptions"], 39_000);
    assert_absent(&seen, "zebra|fish|zq1|zq3");
}

/// The options of a list never take the place of what the page says.
#[tokio::test]
async fn options_only_use_the_text_budget_that_is_left() {
    let options: String = (0..52).map(|n| format!("<option>Country {n}")).collect();
    let row = format!("<tr><td>User<td><select>{options}</select><td>Active");
    let body = format!("<main><table>{}</table></main>", row.repeat(400));
    let Some(page) = page(body).await else { return };
    let read = page.read("text").await;
    let limits = json!({"limits": {"totalChars": 5000}});
    let (few, all) = (page.observe_with(limits).await, page.observe().await);
    page.port.shutdown().await;
    assert_eq!(read.matches("Active").count(), 400);
    for (seen, whole) in [(&few, false), (&all, true)] {
        let texts = elements(seen).iter().filter(|e| e["text"] == "Active");
        assert_eq!(texts.count() == 400, whole);
        assert_eq!(seen["truncated"], !whole);
    }
    // A list without its options does not make the rows after it count as cut.
    assert!(few["wholeElements"].as_u64() > Some(100), "{few}");
    let lists = elements(&all).iter().filter(|e| e["role"] == "combobox");
    let lists: Vec<&Value> = lists.map(|e| &e["field"]).collect();
    assert!(lists[0]["options"][49].is_object());
    assert!(lists[399]["options"].is_null() && lists[399]["moreOptions"] == 52);
}

/// What a page draws as dots is dots in an observation and in a read, outside of fields too.
#[tokio::test]
async fn text_drawn_as_dots_is_never_read() {
    let body = r#"<style>.d,.q::details-content{-webkit-text-security:disc}</style><main><p>Pin <b class=d>zq71kx</b></p><p class=d>zq72kx <i>zq73kx</i></p>
<button>Copy <s class=d>zq74kx</s></button><button aria-labelledby=l></button><u id=l class=d>zq75kx</u><div id=o>zq76kx</div><div id=c></div>
<h2>Code <x-s>zq</x-s><style> </style><x-s>7</x-s><i><x-s>v</x-s>w</i></h2><h3>Code<x-s>zq7</x-s></h3><h4>Code<x-s>q
7</x-s></h4><h5>Code<x-s>q&#xfdd0;8</x-s></h5><select id=t size=4 style=appearance:base-select><option selected>Pin<x-s>zq</x-s><x-s>7</x-s></select><p>Code <x-s id=s>zq6xs</x-s></p><button><x-s id=n>zq7named</x-s></button><details class=q open><summary>More</summary>zq7inside</details><img class=d alt=zq7pic src=x>
<select size=3><option class=d>zq7option</option><optgroup class=d label=g><option selected>zq7group</option></optgroup></select>
<select><option>x<b class=d>zq7part</b><i style=display:none>zq7none</i></option></select><table><tr class=d><td>zq77kx<td>zq78kx</table><p class=d>a<span style="-webkit-text-security:none">Shown</span></p></main>
<script>o.attachShadow({mode:"open"}).innerHTML="<p class=d style='-webkit-text-security:square'><slot></slot></p>";
const g = document.body.appendChild(document.createElement("iframe")).contentDocument, k = g.body.appendChild(g.createElement("x-s"));
k.textContent = "zq7inner"; for (const h of [...document.querySelectorAll("x-s"), k]) h.attachShadow({mode:"closed"}).innerHTML="<b class=e><slot></slot><slot name=x>-</slot></b><slot name=y>\\n</slot><style>.e{-webkit-text-security:disc}</style>";
c.attachShadow({mode:"closed"}).innerHTML="<p style='-webkit-text-security:circle'>zq79kx<button>zq70kx</button></p>";
if (top !== self) { s.textContent = 'zq6framed'; n.textContent = 'zq7framed' } else { const f = document.createElement("iframe"); f.src = "http://localhost:" + location.port; f.height = 500; document.body.append(f) }</script>"#;
    let Some(page) = page(body).await else { return };
    // No answer tells whether a guess is right, before or after an observation.
    let texts = ["Shown", "Code zq", "zq6xs", "Code zx"];
    for text in texts.iter().cycle().take(8) {
        let wait = json!({"op": "wait_for", "condition": {"text": text}, "timeoutMs": 600});
        let said = page.op(wait).await;
        let reason = (*text != "Shown").then_some("text_not_found");
        assert_eq!(said["met"], reason.is_none(), "{text}");
        assert_eq!(said["reason"].as_str(), reason, "{text}");
        page.observe().await;
    }
    assert!(!page.is("#s", "value", "zq6xs").await && !page.is("#t", "value", "Pinzq7").await);
    // The same page in a frame of another site.
    let framed = || async { page.observe().await.to_string().matches("Shown").count() == 2 };
    assert!(eventually(framed).await);
    assert!(page.query(json!({"text": "zq6x"})).await.is_empty());
    let seen = page.observe().await.to_string();
    let read = page.read("text").await;
    page.port.shutdown().await;
    for said in [&seen, &read] {
        let mut hidden = ["zq7", "zq6", "q 7", "q8"].iter();
        assert!(hidden.all(|word| !said.contains(word)), "{said}");
        let shown = ["Pin", "Shown", "•"].iter().all(|word| said.contains(word));
        assert!(shown, "{said}");
    }
}

/// A frame of another site with more hidden words than are looked for is left out. The page around it is still read.
#[tokio::test]
async fn a_frame_full_of_dots_does_not_stop_the_read_of_the_page() {
    let body = r#"<p>Here</p><script>if (top === self) { const f = document.createElement("iframe");
f.src = "http://localhost:" + location.port; f.height = 500; document.body.append(f) } else for (let i = 0; i < 3000; i++) {
const h = document.body.appendChild(document.createElement("x-s")); h.textContent = "zq" + i;
h.attachShadow({mode: "closed"}).innerHTML = "<b style='-webkit-text-security:disc'><slot></slot></b>" }</script>"#;
    let Some(page) = page(body).await else { return };
    let loaded =
        json!({"op": "wait_for", "condition": {"loadState": "networkIdle"}, "timeoutMs": 8000});
    assert_eq!(page.op(loaded).await["met"], true);
    let seen = page.observe().await;
    page.port.shutdown().await;
    assert!(mentions(&seen, "Here") && !mentions(&seen, "zq"), "{seen}");
    assert_eq!(seen["frames"][1]["omitted"], "cross_origin", "{seen}");
}

#[tokio::test]
async fn text_that_only_repeats_its_parent_comes_once() {
    let body = r#"<button><span>Save</span></button><a href=/a><div> Read
 more </div></a><button>Buy <span>now</span></button>
<h2><a href=/post>First post</a></h2><a href=/two><h3>Second post</h3></a>
<a href=/p>Photo</a><a href=/p>Photo</a><a href=/q>Photo</a><p>Echo</p><p>Echo</p>"#;
    let Some(page) = page(body).await else { return };
    let seen = page.observe().await;
    let rows = elements(&seen).iter();
    let texts: Vec<&str> = rows.filter_map(|e| e["text"].as_str()).collect();
    assert_eq!(texts, ["Buy", "now", "Echo", "Echo"], "{seen}");
    let base = page.server.url("");
    let expected = format!(
        "Save\n[Read more]({base}/a)\nBuy now\n## [First post]({base}/post)\n### [Second post]({base}/two)\n[Photo]({base}/p) [Photo]({base}/q)\nEcho\nEcho"
    );
    assert_eq!(page.read("markdown").await, expected);
    let plain = "Save\nRead more\nBuy now\nFirst post\nSecond post\nPhoto Photo\nEcho\nEcho";
    assert_eq!(page.read("text").await, plain);
    page.port.shutdown().await;
}

/// A read keeps what the page's layout says: links in their sentence, lists, tables, code, and the main part alone.
#[tokio::test]
async fn a_page_reads_as_the_document_it_shows() {
    let body = r#"<nav><a href=/home>Home</a></nav><main><h1 style="display:contents">Title</h1>
<p>Hello <b>bold</b> and <a href=/x>a <i>link</i></a>, tail<br>next <span style="visibility:hidden">hidden</span></p>
<ul><li>One<ol start=3><li>Deep</li></ol></li><li><p>Two</p><p>more</p></li></ul>
<table><tr><th>A<th>B<th>C<tr><td>1<td><td>x|<a href=/y>y</a></table>
<pre>fn a() {
    b(```)
}</pre><div id=host> slotted</div><button aria-label=Close></button><img alt=Logo></main><footer>Foot</footer>
<script>host.attachShadow({mode: "open"}).innerHTML = "Light<slot></slot>"</script>"#;
    let Some(page) = page(body).await else { return };
    let base = page.server.url("");
    let expected = format!(
        "# Title\nHello bold and [a link]({base}/x), tail\nnext\n- One\n  3. Deep\n- Two\n  more\n| A | B | C |\n| --- | --- | --- |\n| 1 |  | x\\|[y]({base}/y) |\n````\nfn a() {{\n    b(```)\n}}\n````\nLight slotted\nClose Logo"
    );
    assert_eq!(page.read("markdown").await, expected);
    let plain = "Title\nHello bold and a link, tail\nnext\nOne\nDeep\nTwo\nmore\nA\tB\tC\n1\t\tx|y\nfn a() {\n    b(```)\n}\nLight slotted\nClose Logo";
    assert_eq!(page.read("text").await, plain);
    let nav = json!({"op": "read_page", "scope": "nav"});
    assert_eq!(page.op(nav).await["text"], format!("[Home]({base}/home)"));
    let part = json!({"op": "read_page", "scope": "p i"});
    assert_eq!(page.op(part).await["text"], format!("[link]({base}/x)"));
    page.port.shutdown().await;
}

/// Reading puts the pieces of a text back together, so what only the pieces give away together is masked in all of them.
#[tokio::test]
async fn a_read_never_joins_the_pieces_of_a_secret() {
    let blank = " ".repeat(249_985);
    let cut = format!(
        "<input type=password value=zebrafish><p>ze<a href=/a>bra</a><a href=/a>bra</a>fish, <b>zebra</b><i role=navigation>x </i><b>fish</b></p>x{blank}sk-proj-ABCDEFGHIJKLMNOPQRSTUVWX1234"
    );
    let Some(cut) = page(cut).await else { return };
    let text = cut.read("text").await;
    assert_eq!(text, "zebra fish, zebra fish\nx [REDACTED]");
    cut.port.shutdown().await;
    let filler = "word ".repeat(5000);
    let key = "AbCdEfGh1234".repeat(200);
    let lines = [
        "line<br>\n".repeat(12),
        format!("<b>Bearer</b><br>\n<b>opaque</b><i>{key} </i><br><i>TokenValue12345678</i>, "),
    ];
    let (lines, far) = (lines.concat().repeat(2), " ".repeat(100));
    let plans: String = (200..600).map(|n| format!("word{n} ")).collect();
    let body = format!(
        "<input type=password value=zebrafish><nav>{filler}<pre id=long>{filler}-----BEGIN PRIVATE KEY-----\n{key}\n-----END PRIVATE KEY-----</pre><p>zebra</p></nav><main><p>fish</p>
<p>ze<a href=/a>bra</a>fish</p><p>Card 4111 1111<a href=/b> 1111 1111</a> due</p><p>Card 4111 1111<br>1111 1111 due</p>
<div style='display:flex'>4111<i></i>1111<i></i>1111<i></i>1111</div><p>Bearer<br>opaqueTokenValue12345</p>
<p>api_key =<br>zq81hhx0pl</p><p>4111 1111 <b>x</b><br> 1111 1111</p>
<pre>4111 1111\n1111 1111</pre><pre>4111\t1111\t1111\t1111</pre><pre>4111&nbsp;1111&nbsp;1111&nbsp;1111</pre>
<pre>password =\nhunter2value</pre><pre><span style='display:block'>4111 1111</span><span style='display:block'>1111 1111</span></pre>
<p>Key<span>sk-proj-ABCDEFGHIJKLMNOP1234</span></p><p>Send <code>Cookie: sid=abc123def</code></p>
<p>zebra<span style='display:inline-block'>fish</span></p><p>4111 1111 <input aria-label='1111 1111'></p>
<table><tr><th>a<th>b<tr><td><div>4111 1111</div><div>1111 1111</div><td><div>Bearer</div><div>opaqueTokenValue12345</div></table>
<p>token = Bearer<br>opaqueTokenValue12345</p><p>Bearer<br>opa<b>queTokenValue12345</b></p>
<div style='display:flex'><i>Bearer</i><i>opaqueTokenValue12345</i></div><ol><meter role=listitem max=9e15 value=4111111111111111>x</meter></ol>
<p>Key<code><i>sk-ABCDEFGHIJ</i><i>KLMNOP1234</i></code></p><p>Send <code>Cookie: <span>sid=abc123def</span></code></p>
<pre>git clone https://deploy:<span>hunter2pass</span>@git.example.com/r.git</pre><p>https://app.example/cb#access_token=<b>2YotnFZFEjr1</b></p>
<div style='white-space:pre-wrap'>GET / HTTP/1.1\nCookie: sid=abc123def</div><p>Send <code>Cookie:\n<span>sid=abc123def</span></code> (<b>Cookie</b>:\nsid=abc123<wbr>def)</p><p>Auth<b>Bearer\nopaque</b><i>TokenValue12345</i></p>
<p><b>Token</b><i>eyJhbGciOiJSUzI1NiJ9</i>.<i id=jwt></i>.<i>c2lnbmF0dXJlMTIzNDU2</i></p><pre>cd https://example.com\nmake\ntoken=hunter2222\n./run</pre><p>data:<b>sk-ABCDEFGHIJ</b><i>KLMNOP1234</i></p><p>Auth<b>Bearer <i id=one></i><i id=two></i></b></p><p>Key<code>A3-ABCDEF<i>-GHIJKL-MNOPQ-RSTUV-WXYZ2-34567</i></code><a href=/c>Copy</a></p><p>token = <b>0001234567890</b></p><p><b>Bearer</b> opaqueTok<br>\nenValue12345678</p><p><b>Bearer</b> <i>opaque</i> <br><i>TokenValue12345678</i></p><p><b>Bearer</b> opaqueTok <br>enValue12345678</p><p>Bearer <br>opaque <br>TokenValue12345678</p>
<p>Token<b>g2s1.{key}</b><i>.TokenValue12345678</i></p><p>Basic<br>dXNlcjpw<br>YXNzd29yZA</p><p>Basic<br>zebra<br>fish</p><p>Plans:<!-- -->Basic Standard<br>Premium {plans}sk-proj-QRSTUVWXYZABCDEF5678 {plans}sk-proj-ABCDEFGH<br>IJKLMNOP1234</p><p><b>\"</b><i>se</i><b>cret=\"Zk9qWx7r</b><i>Zk9qWx7r</i></p><p>Key A3-ABCDEF<b>-GHIJKL-MNOPQ-RSTUV-WXYZ2-34567</b><a href=/c>Copy</a></p><p>1<b id=dot></b><i>.A1b2A1b2A1b2</i></p><p>Bearer<br>{far}op<br>{far}aq<br>{far}ue<br>TokenValue12345678</p>
<p><i style='display:inline-block;margin-right:9px'>Bearer</i>AbCdEfGh1234AbCd<br>QrStUvWx5678QrSt</p><p><i style='display:inline-block'>Bearer</i><i style='display:inline-block'>opaque</i><i style='display:inline-block'>TokenValue12345678</i></p>
<p>{lines}<b>Bearer</b><br>\n<span style='display:inline-block'>opaque</span><span style='display:inline-block'>TokenValue12345678</span></p><p>https://h.io/<b>sk-ABCDEFGH</b><i>IJKLMNOP1234</i>/../x</p><p id=nodes></p><p id=count></p><p>Safe <a href=/c>https://example.com</a>. End</p></main><script>dot.textContent = 'password=' + 'A1b2'.repeat(125) + 'A1'; one.textContent = 'A1b2'.repeat(75); two.textContent = 'A1b2'.repeat(175); jwt.textContent = 'eyJ' + 'A1b2'.repeat(600); nodes.append('4111 1111', ' ', '1111 1111'); for (let i = 1; i < 32; i++) count.append(i, ' ')</script>"
    );
    let Some(page) = page(body).await else { return };
    let request = json!({"op": "read_page", "maxChars": 12_000});
    let read = page.op(request).await;
    let text = read["text"].as_str().unwrap();
    for gone in
        "zebra|bra|fish|111|opaque|queTok|zq81|hunter2|sk-proj|ABCDE|KLMN|abc123|A1b2|c2ln|TokenV|AbCd|YXNz|Zk9q|QrSt|2Yotn|0123|enVal|IJKL|word word"
            .split('|')
    {
        assert!(!text.contains(gone), "{gone}: {text}");
    }
    let base = page.server.url("");
    let days: Vec<String> = (1..32).map(|day| day.to_string()).collect();
    let end = format!(
        "{}\nSafe [https://example.com/]({base}/c). End",
        days.join(" ")
    );
    assert!(text.ends_with(&end), "{text}");
    let code = "cd https://example.com/\nmake\ntoken=[REDACTED]\n./run";
    assert!(text.contains(code), "{text}");
    let long = page.op(json!({"op": "read_page", "scope": "#long"})).await;
    let long = long["text"].as_str().unwrap();
    assert!(long.contains("word [REDACTED]") && !long.contains("AbCd"));
    assert_eq!(read["truncated"], false);
    assert_eq!(read["part"], "main");
    page.port.shutdown().await;
}

/// The browser connection ends at 64 MiB, and all tabs with it. So a page that repeats a long text is read in part.
#[tokio::test]
async fn an_answer_is_never_larger_than_the_connection_takes() {
    let texts = "<b>x</b>".repeat(4352);
    let link = format!("<a href='/?q={}'>{texts}</a>", "a".repeat(8000));
    let button = "<button aria-labelledby=l></button>".repeat(4352);
    let label = format!("<i id=l>{}</i>{button}", "가".repeat(8000));
    let rows = format!("<p>{}</p>", "word ".repeat(3200)).repeat(250);
    let lines = "word<br>\n".repeat(2500);
    let (data, seen) = ("A".repeat(3_000_000), "n".repeat(2100));
    let data = format!("<p>{seen}</p><a href='data:text/csv,{data}'>x</a>");
    let pages = [link, label, rows, lines, data].into_iter();
    for (body, letter) in pages.zip("x가wwn".chars()) {
        let Some(page) = page(body).await else { return };
        let count = page.read("markdown").await.matches(letter).count();
        assert!(count > 2000, "{letter}: {count}");
        assert!(!elements(&page.observe().await).is_empty(), "{letter}");
        page.port.shutdown().await;
    }
}

/// Names stand in where a page shows no words, what speaks to the person stays, and a frame keeps its texts to itself.
#[tokio::test]
async fn a_read_keeps_what_has_no_words_of_its_own() {
    let body = r#"<main><h1 aria-label=GoatHub><svg></svg></h1><button aria-label=Dismiss><span style="display:none">x</span></button>
<div role=tab aria-label=Files></div><a href=/z aria-label=Zoom><input aria-label=Level></a><p style="opacity:0" tabindex=0 aria-label=Ghost></p>
<form><input name=childNodes aria-label=First><input name=shadowRoot aria-label=Next><input name=parentNode aria-label=Last><p>In a form</p><input type=hidden name=nodeType><input type=hidden name=tagName><input type=hidden name=getAttribute></form>
<div role=button tabindex=0>Go<input type=hidden name=nextSibling form=f><form id=f></form></div>
<p>Basic<br>Professional<br>FAQ ●●●</p><input type=password value='BlueRiver stone'><p><b>Basic</b> Blue<br><b>River </b>stone</p><input type=password value='My Basic SunFlower!9x'><p><b>My</b> Basic Sun<br><b>Flower</b>!9x</p>
<p id=rows></p><script>for (let i = 0; i < 40; i++) rows.append('Office ' + i + ': Basic Standard', document.createElement('br'), 'Premium plans. ')</script>
<p>before <iframe srcdoc="<body style='display:inline'>inside"></iframe> after</p></main>
<div role=alert>Payment failed</div><dialog open>Sure?</dialog><aside>Aside</aside>"#;
    let Some(page) = page(body).await else { return };
    let row = |i| format!("Office {i}: Basic Standard|Premium plans. ");
    let rows = (0..40).map(row).collect::<String>();
    let wanted = format!(
        "GoatHub|Dismiss|Files|Level|First Next Last|In a form|Go|Basic|Professional|FAQ ••••••••|Basic [REDACTED]|[REDACTED][REDACTED]|My Basic [REDACTED]|[REDACTED]!9x|{}|before|inside|after|Payment failed|Sure?",
        rows.trim_end()
    );
    assert_eq!(page.read("text").await.replace('\n', "|"), wanted);
    assert_eq!(named(&page.observe().await, "Go")["role"], "button");
    let form = json!({"op": "read_page", "scope": "form"});
    assert_eq!(page.op(form).await["text"], "First Next Last\nIn a form");
    page.port.shutdown().await;
}

#[tokio::test]
async fn elements_wholly_covered_by_a_painted_layer_are_occluded() {
    let body = r#"<style>button,input,.at{position:absolute;width:100px;height:30px;left:20px}</style>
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
    let Some(page) = page(body).await else { return };
    assert!(eventually(|| async { mentions(&page.observe().await, "Framed free") }).await);
    let seen = page.observe().await;
    let covered = elements(&seen).iter().filter(|e| has_state(e, "occluded"));
    let names: Vec<&str> = covered.map(|e| e["name"].as_str().unwrap_or("")).collect();
    assert_eq!(names, ["Under sheet", "Framed"], "{seen}");
    assert!(has_state(named(&seen, "Far below"), "offscreen"));
    // The waits read these states.
    for (name, covered) in [("Under sheet", true), ("Beside sheet", false)] {
        let at = format!("role=button[name=\"{name}\"]");
        assert_eq!(page.is(&at, "state", "hidden").await, covered);
        assert_eq!(page.is(&at, "state", "visible").await, !covered);
    }
    page.port.shutdown().await;
}

const VIEWER: &str = "chrome-extension://mhjfbmdgcfjbbpaeojofohoefgiehjai/index.html";

/// By the type its document was recorded with, else by the browser's frames, which are only asked then.
#[tokio::test]
async fn a_tab_that_shows_a_pdf_says_so() {
    const URL: &str = "https://papers.example/pdf/2401.01234v2?download=1";
    let frame = |url: &str, mime: &str| json!({"frame": {"id": "f", "url": url, "mimeType": mime}});
    let with = |top: Value, child| json!({"frame": top["frame"], "childFrames": [child]});
    let words = json!([{"frameId": "main", "backendNodeId": 1, "role": "paragraph", "text": "Read it below"}]);
    let html = || frame(URL, "text/html");
    let viewer = || with(html(), frame(VIEWER, "text/html"));
    let (pdf, no) = ("application/pdf", json!([]));
    for (what, recorded, tree, elements, is_pdf, asked) in [
        ("its type", "", frame(URL, pdf), &no, true, 1),
        ("the viewer", "", viewer(), &no, true, 1),
        ("no PDF", "", html(), &no, false, 1),
        ("a framed PDF", "", with(html(), viewer()), &no, false, 1),
        ("a page with words", "", viewer(), &words, false, 0),
        ("recorded as a PDF", pdf, html(), &no, true, 0),
        ("recorded as a page", "text/html", html(), &no, false, 1),
    ] {
        let elements = elements.clone();
        let fixture = scripted(URL, move |method, params| match method {
            "Page.getFrameTree" => Some(Ok(json!({"frameTree": tree}))),
            _ => page_answer(method, params, URL, &elements),
        })
        .await;
        let request = json!({"requestId": "1", "loaderId": "1", "frameId": "main-frame-1", "type": "Document", "documentURL": URL, "request": {"method": "GET", "url": URL}});
        let response = json!({"requestId": "1", "type": "Document", "response": {"url": URL, "status": 200, "mimeType": recorded}});
        let events = [
            ("Network.requestWillBeSent", request),
            ("Network.responseReceived", response),
        ];
        for (method, params) in events.into_iter().filter(|_| !recorded.is_empty()) {
            let (target, method) = (CdpTarget::session("sess-1"), method.to_owned());
            let event = TransportEvent::Cdp {
                target,
                method,
                params,
            };
            super::super::events::handle_transport_event(&fixture.browser, event);
        }
        let expected = json!(is_pdf.then_some(pdf));
        assert_eq!(observed(&fixture).await["contentType"], expected, "{what}");
        assert_eq!(fixture.transport.sent("Page.getFrameTree"), asked, "{what}");
    }
}

#[tokio::test]
async fn a_challenge_is_named_and_nothing_that_could_act_on_the_page_is_sent() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(|path: &str| {
        let wall = r##"<div id="px-captcha" style="height:100px"></div>"##;
        let shown = if path.starts_with("/wall") { wall } else { "" };
        // The box stays as it is and brings up a challenge.
        let ticked = r##"fetch('/ticked'); event.preventDefault(); w.id = 'px-captcha'"##;
        let page = format!(r##"<!doctype html>{shown}<button id="b" onclick="fetch('/pressed')">Go</button><input id="c" type="checkbox" onclick="{ticked}"><div id="w" style="height:100px"></div>"##);
        ("text/html".to_owned(), Vec::new(), page)
    }))
    .await;
    let press = json!({"op": "click", "target": {"kind": "selector", "selector": "#b"}});
    let sent = async |tab: &Value, request: &Value| {
        let mut request = request.clone();
        request["tabRef"] = tab.clone();
        send(&port, request).await
    };
    let look = json!({"op": "observe"});
    let named = async |tab: &Value| ok_parts(sent(tab, &look).await).1.unwrap()["challenge"].take();
    let tab = open(&port, &server.url("/wall")).await;
    let shown = json!({"vendor": "perimeterx", "kind": "widget"});
    assert_eq!(named(&tab).await, shown);
    for request in [
        press.clone(),
        json!({"op": "click", "target": {"kind": "point", "point": {"x": 40, "y": 40}}}),
        json!({"op": "press_key", "key": "Enter"}),
        json!({"op": "hover", "target": press["target"]}),
        json!({"op": "scroll", "deltaY": 40}),
        json!({"op": "select_text", "target": press["target"], "text": "Go"}),
        json!({"op": "emulate", "emulation": {"offline": true}}),
        json!({"op": "evaluate", "expression": "b.click()"}),
    ] {
        let answer = refusal(sent(&tab, &request).await);
        assert_eq!(answer, "bot_challenge", "{request}");
    }
    assert!(!server.hits().iter().any(|(path, _)| path == "/pressed"));
    // The host takes back its own emulation also then.
    let reset = json!({"op": "emulate", "emulation": {"reset": true}});
    ok_parts(sent(&tab, &reset).await);
    // Leaving the page stays possible, and an ordinary page is used as before.
    let away = json!({"op": "navigate", "url": server.url("/plain")});
    ok_parts(sent(&tab, &away).await);
    assert_eq!(named(&tab).await, false);
    ok_parts(sent(&tab, &press).await);
    // A click that did not take is not tried again once it brought up a challenge.
    let tick =
        json!({"op": "click", "target": {"kind": "selector", "selector": "#c"}, "checked": true});
    let (_, tried) = ok_parts(sent(&tab, &tick).await);
    assert_eq!(tried.unwrap()["checked"], false);
    assert_eq!(refusal(sent(&tab, &press).await), "bot_challenge");
    let hits = server.hits();
    assert_eq!(hits.iter().filter(|hit| hit.0 == "/ticked").count(), 1);
    port.shutdown().await;
}
