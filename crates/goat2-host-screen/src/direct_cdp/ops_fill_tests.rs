use crate::direct_cdp::DirectCdpTabPort;
use crate::direct_cdp::test_support::*;
use crate::screen::auth_diagnostics::LocatorError;
use crate::screen::relay::TabSend;
use goat2_contracts::screen_relay::ScreenTabOutcome;
use serde_json::{Value, json};
use std::sync::Arc;

const USER: &str = "jun@example.test";
const PASSWORD: &str = "Pw-canary-7731";

/// The script every page starts with. `track` keeps the bookkeeping React keeps on a controlled input (its own
/// `value` accessor and the last value it saw) and tells the server what a change it noticed typed.
const TRACK: &str = r##"<!doctype html><script>
function track(el) {
  let seen = el.value;
  el._valueTracker = { getValue: () => seen, setValue: (v) => { seen = v; } };
  const own = Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value");
  Object.defineProperty(el, "value", { configurable: true, get() { return own.get.call(this); }, set(v) { seen = String(v); own.set.call(this, v); } });
  el.addEventListener("input", () => { if (seen !== el.value) { seen = el.value; fetch("/got?" + el.id + "=" + encodeURIComponent(el.value)); } });
}
</script>"##;

const LOGIN: &str = r##"<form><input id="user" name="username" aria-label="Email"><input id="pass" type="password" aria-label="Password"></form><p id="echo">-</p>
<script>track(user); track(pass); pass.addEventListener("change", () => { echo.textContent = "typed " + pass.value; pass.value = ""; });</script>"##;
/// Asks for the password on its next step; its field is on the page all along.
const STEPS: &str = r##"<form><input id="user" type="email" aria-label="Email"><input id="pass" type="password" aria-label="Password" style="display:none"></form>
<script>track(user); track(pass); user.addEventListener("change", () => { pass.style.display = ""; });</script>"##;
/// The same with a password field that is there but drawn with no opacity, by its own style or a box around it.
const CLEAR_STEPS: &str = r##"<form><input id="user" type="email" aria-label="Email"><div style="opacity:__BOX__"><input id="pass" type="password" aria-label="Password" style="opacity:__FIELD__"></div></form>
<script>track(user); track(pass);</script>"##;
/// Puts what was typed into its own address.
const ADDRESS: &str = r##"<form><input id="pass" type="password" aria-label="Password"></form>
<script>track(pass); pass.addEventListener("change", () => { history.replaceState(null, "", "/address?ticket=" + pass.value + "&step=2"); });</script>"##;
const CARD: &str = r##"<form><input id="num" autocomplete="cc-number"><input id="exp" autocomplete="cc-exp"><input id="cvc" autocomplete="cc-csc"><input id="holder" autocomplete="cc-name"></form>
<script>for (const el of [num, exp, cvc, holder]) track(el);</script>"##;
const FIELDS: &str = r##"<input id="note" aria-label="Note"><textarea id="bio"></textarea><input id="off" type="password" disabled>
<input id="code" autocomplete="one-time-code"><input id="pass" type="password">
<script>for (const el of [note, code, pass]) track(el);</script>"##;
/// A page around a sign-in frame of another origin. The frame's address avoids the words of a fenced sign-in page.
const OUTER: &str =
    r##"<h1>Shop</h1><iframe src="__CROSS__/member" style="width:400px;height:200px"></iframe>"##;
const MEMBER: &str = r##"<form><input id="user" name="username" aria-label="Member email" style="display:block;height:20px"><input id="pass" type="password" aria-label="Member key" style="display:block;height:20px"></form>
<script>track(user); track(pass);
Object.defineProperty(Node.prototype, "ownerDocument", { get: () => ({ defaultView: { origin: "__CLAIM__", location: { origin: "__CLAIM__" } } }) });</script>"##;
const HOME: &str = "<p>Home</p>";

/// The pages, and the address of the outer page with its frame on another origin: another host, or
/// (None) another port of the same host, which shares the page's process.
async fn site(cross_host: Option<&str>) -> (Server, Server, String) {
    let route: Route = Arc::new(|path| {
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let cross = query.strip_prefix("cross=").unwrap_or_default();
        let body = match path {
            "/login" => LOGIN,
            "/steps" => STEPS,
            "/clear-field" => &CLEAR_STEPS
                .replace("__BOX__", "1")
                .replace("__FIELD__", "0"),
            "/clear-box" => &CLEAR_STEPS
                .replace("__BOX__", "0")
                .replace("__FIELD__", "1"),
            "/address" => ADDRESS,
            "/card" => CARD,
            "/fields" => FIELDS,
            "/outer" => OUTER,
            "/member" => MEMBER,
            _ => HOME,
        };
        let body = format!("{TRACK}{body}")
            .replace("__CROSS__", &format!("http://{cross}"))
            .replace("__CLAIM__", "http://claimed.example");
        ("text/html".to_owned(), Vec::new(), body)
    });
    let page = Server::start(route.clone()).await;
    let other = Server::start(route).await;
    let cross = match cross_host {
        Some(host) => format!("{host}:{}", other.port),
        None => format!("127.0.0.1:{}", other.port),
    };
    let outer = page.url(&format!("/outer?cross={cross}"));
    (page, other, outer)
}

fn origin(address: &str) -> String {
    url::Url::parse(address)
        .unwrap()
        .origin()
        .ascii_serialization()
}

/// What a page noticed being typed, in order.
fn typed(server: &Server) -> Vec<String> {
    server
        .hits()
        .into_iter()
        .filter_map(|(path, _)| Some(path.strip_prefix("/got?")?.to_owned()))
        .collect()
}

async fn typed_until(server: &Server, count: usize) -> Vec<String> {
    eventually(|| async { typed(server).len() >= count }).await;
    typed(server)
}

fn login(tab: &Value, origin: &str) -> Value {
    json!({"op": "fill_login", "tabRef": tab, "origin": origin, "username": USER, "password": PASSWORD})
}

async fn evaluate(port: &DirectCdpTabPort, tab: &Value, expression: &str) -> Result<Value, String> {
    let sent = json!({"op": "evaluate", "tabRef": tab, "expression": expression});
    match send(port, sent).await {
        ScreenTabOutcome::Ok { value, .. } => Ok(value.unwrap().as_value()["result"].clone()),
        other => Err(refusal(other)),
    }
}

async fn assert_refused(port: &DirectCdpTabPort, request: Value, reason: &str) {
    let answer = refusal(send(port, request.clone()).await);
    assert_eq!(answer, reason, "{request}");
}

/// The agent can run no script on the tab, so it cannot read what was typed.
async fn assert_fenced(port: &DirectCdpTabPort, tab: &Value) {
    let answer = evaluate(port, tab, "1").await;
    assert_eq!(answer, Err("redaction_refused".to_owned()));
}

async fn go(port: &DirectCdpTabPort, tab: &Value, address: &str) {
    let request = json!({"op": "navigate", "tabRef": tab, "url": address});
    ok_parts(send(port, request).await);
}

/// Observes until an element with this name shows up, and answers its ref target and its frame.
async fn element(port: &DirectCdpTabPort, tab: &Value, pick: impl Fn(&Value) -> bool) -> Value {
    let found = tokio::sync::Mutex::new(Value::Null);
    let shown = eventually(|| async {
        let (_, observed) = ok_parts(send(port, json!({"op": "observe", "tabRef": tab})).await);
        let observed = observed.unwrap();
        let hit = observed["elements"]
            .as_array()
            .unwrap()
            .iter()
            .find(|e| pick(e));
        *found.lock().await = hit.cloned().unwrap_or(observed.clone());
        hit.is_some()
    })
    .await;
    let found = found.into_inner();
    assert!(shown, "not shown: {found}");
    json!({"kind": "ref", "elementRef": {"frameId": found["frameId"], "backendNodeId": found["backendNodeId"]}})
}

fn in_child_frame(e: &Value) -> bool {
    e["frameId"]
        .as_str()
        .is_some_and(|f| f.starts_with("child-"))
}

#[tokio::test]
async fn a_login_fill_is_noticed_by_the_page_and_never_readable_by_the_agent() {
    let Some(port) = port_or_skip() else { return };
    let (server, _other, _) = site(None).await;
    let address = server.url("/login");
    let tab = open(&port, &address).await;
    let (_, value) = ok_parts(send(&port, login(&tab, &origin(&address))).await);
    let value = value.unwrap();
    assert_eq!(value["filled"], true);
    assert_eq!(value["delivery"], "complete");
    assert_eq!(value["filledFields"], json!(["username", "password"]));
    assert_eq!(value["submission_diagnostics"]["schema_version"], 1);
    assert_eq!(
        typed_until(&server, 2).await,
        [
            "user=jun%40example.test".to_owned(),
            format!("pass={PASSWORD}")
        ]
    );
    // The page moved the password into its text and emptied the field: it is masked all the same.
    let (_, observed) = ok_parts(send(&port, json!({"op": "observe", "tabRef": tab})).await);
    let observed = observed.unwrap().to_string();
    assert!(observed.contains("typed "), "{observed}");
    assert!(!observed.contains(PASSWORD), "{observed}");
    // Nothing that can read the page back runs while it is up.
    for op in [
        json!({"op": "evaluate", "expression": "document.body.innerText"}),
        json!({"op": "wait_for_function", "expression": "true", "timeoutMs": 1000}),
        json!({"op": "fetch", "url": address}),
        json!({"op": "network", "query": {}}),
        json!({"op": "ws_frames", "query": {}}),
        json!({"op": "analyze"}),
        json!({"op": "export_har", "query": {}}),
        json!({"op": "pdf", "pdf": {}}),
        json!({"op": "verify_state", "condition": {"value": "x"}}),
    ] {
        let mut request = op.clone();
        request["tabRef"] = tab.clone();
        assert_refused(&port, request, "redaction_refused").await;
    }
    let shot = send(&port, json!({"op": "screenshot", "tabRef": tab})).await;
    let shot = serde_json::to_value(shot).unwrap();
    assert_eq!(shot["reason"], "redaction_refused", "{shot}");
    assert_eq!(shot["diagnostic"]["rule"], "secret_fill_fence", "{shot}");
    // A new document ends the fence. The value stays masked in this thread's tabs.
    go(&port, &tab, &server.url("/home")).await;
    let echoed = evaluate(&port, &tab, &format!("'got {PASSWORD}'"))
        .await
        .unwrap();
    assert!(!echoed.to_string().contains(PASSWORD), "{echoed}");
    // Going back to the filled page brings the fence back.
    ok_parts(
        send(
            &port,
            json!({"op": "history", "tabRef": tab, "direction": "back"}),
        )
        .await,
    );
    assert_fenced(&port, &tab).await;
    port.shutdown().await;
}

#[tokio::test]
async fn a_username_step_leaves_the_page_readable_and_the_password_step_fences_it() {
    let Some(port) = port_or_skip() else { return };
    let (server, _other, _) = site(None).await;
    let address = server.url("/steps");
    let tab = open(&port, &address).await;
    let (_, value) = ok_parts(send(&port, login(&tab, &origin(&address))).await);
    let value = value.unwrap();
    assert_eq!(value["filled"], true);
    assert_eq!(value["delivery"], "partial");
    assert_eq!(value["filledFields"], json!(["username"]));
    assert_eq!(value["submission_diagnostics"]["schema_version"], 1);
    assert_eq!(typed_until(&server, 1).await, ["user=jun%40example.test"]);
    // The next page is the password step; scripts on the first one would close it for the fill.
    ok_parts(send(&port, json!({"op": "screenshot", "tabRef": tab})).await);
    let password = json!({"op": "fill_secret", "tabRef": tab, "origin": origin(&address), "kind": "secret", "value": PASSWORD,
        "target": {"kind": "selector", "selector": "input[type=\"password\"]"}});
    let (_, value) = ok_parts(send(&port, password).await);
    let value = value.unwrap();
    assert_eq!(value["filled"], true);
    assert_eq!(value["delivery"], "complete");
    assert_eq!(value["submission_diagnostics"]["schema_version"], 1);
    assert_eq!(typed_until(&server, 2).await[1], format!("pass={PASSWORD}"));
    assert_fenced(&port, &tab).await;
    port.shutdown().await;
}

#[tokio::test]
async fn a_password_field_nobody_can_see_is_left_to_a_later_step() {
    let Some(port) = port_or_skip() else { return };
    let (server, _other, _) = site(None).await;
    let mut tabs = Vec::new();
    for path in ["/clear-field", "/clear-box"] {
        let address = server.url(path);
        let tab = open(&port, &address).await;
        let (_, value) = ok_parts(send(&port, login(&tab, &origin(&address))).await);
        let value = value.unwrap();
        assert_eq!(value["filled"], true, "{path}");
        assert_eq!(value["delivery"], "partial", "{path}");
        assert_eq!(value["filledFields"], json!(["username"]), "{path}");
        assert_eq!(
            value["submission_diagnostics"]["schema_version"], 1,
            "{path}"
        );
        tabs.push(tab);
    }
    // Only now: a script on this origin would keep the next fill away.
    for tab in tabs {
        assert_eq!(evaluate(&port, &tab, "pass.value").await, Ok(json!("")));
    }
    port.shutdown().await;
}

#[tokio::test]
async fn selecting_a_tab_by_address_tells_nothing_about_a_filled_secret_in_it() {
    let Some(port) = port_or_skip() else { return };
    let (server, _other, _) = site(None).await;
    let address = server.url("/address");
    let tab = open(&port, &address).await;
    let fill = json!({"op": "fill_secret", "tabRef": tab, "origin": origin(&address), "kind": "secret", "value": PASSWORD,
        "target": {"kind": "selector", "selector": "#pass"}});
    ok_parts(send(&port, fill).await);
    let select = |request: Value| {
        let port = &port;
        async move {
            let mut request = request;
            request["op"] = json!("select_tab");
            send(port, request).await
        }
    };
    // What the agent is shown still finds the tab.
    for known in ["/address?ticket=", "&step=2", "127.0.0.1"] {
        let (_, value) = ok_parts(select(json!({"url": known})).await);
        assert!(!value.unwrap().to_string().contains(PASSWORD), "{known}");
    }
    for guess in [
        PASSWORD,
        "ticket=Pw",
        "ticket=P",
        &server.url(&format!("/address?ticket={PASSWORD}&step=2")),
    ] {
        assert_eq!(
            refusal(select(json!({"url": guess})).await),
            "tab_closed",
            "{guess}"
        );
        let both = json!({"url": guess, "tabId": tab["tabId"]});
        assert_eq!(refusal(select(both).await), "tab_closed", "{guess}");
    }
    port.shutdown().await;
}

#[tokio::test]
async fn a_card_and_a_code_go_only_into_fields_made_for_them() {
    let Some(port) = port_or_skip() else { return };
    let (server, _other, _) = site(None).await;
    let address = server.url("/card");
    let at = origin(&address);
    let tab = open(&port, &address).await;
    let card = json!({"op": "fill_card", "tabRef": tab, "origin": at, "number": "4111111111111111", "expiryMonth": "7",
        "expiryYear": "2031", "cvc": "839", "name": "Jun Kim"});
    let (_, value) = ok_parts(send(&port, card).await);
    let value = value.unwrap();
    assert_eq!(value["filled"], true);
    assert_eq!(value["delivery"], "complete");
    assert_eq!(
        value["filledFields"],
        json!(["number", "expMonth", "expYear", "cvc", "name"])
    );
    assert_eq!(value["submission_diagnostics"]["schema_version"], 1);
    assert_eq!(
        typed_until(&server, 4).await,
        [
            "num=4111111111111111",
            "exp=07%2F31",
            "cvc=839",
            "holder=Jun%20Kim"
        ]
    );
    let tab = open(&port, &server.url("/fields")).await;
    let fill = |selector: &str, kind: &str| {
        json!({"op": "fill_secret", "tabRef": tab, "origin": at, "kind": kind, "value": "551903",
            "target": {"kind": "selector", "selector": selector}})
    };
    for (selector, kind) in [
        ("#note", "secret"),
        ("#bio", "secret"),
        ("#off", "secret"),
        ("#code", "secret"),
        ("#note", "one_time_code"),
        ("#gone", "secret"),
    ] {
        let refused = refusal(send(&port, fill(selector, kind)).await);
        assert_eq!(refused, "field_mismatch", "{selector} {kind}");
    }
    let mut point = fill("#pass", "secret");
    point["target"] = json!({"kind": "point", "point": {"x": 5, "y": 5}});
    assert_refused(&port, point, "params_not_allowed").await;
    // Without a target the focused field is filled, and here nothing has the focus.
    let mut focused = fill("#pass", "secret");
    focused.as_object_mut().unwrap().remove("target");
    assert_refused(&port, focused.clone(), "field_mismatch").await;
    ok_parts(send(&port, fill("#code", "one_time_code")).await);
    ok_parts(send(&port, json!({"op": "click", "tabRef": tab, "target": {"kind": "selector", "selector": "#pass"}})).await);
    ok_parts(send(&port, focused).await);
    assert_eq!(
        typed_until(&server, 6).await[4..],
        ["code=551903", "pass=551903"]
    );
    port.shutdown().await;
}

/// Opens hosts of one https site: each entry is a host and the page it answers with. The first is the tab's own.
/// What the pages notice being typed goes to log.
async fn secure_site(port: &DirectCdpTabPort, log: &Server, pages: &[(&str, &str)]) -> Value {
    let tab = open(port, "about:blank").await;
    let track = TRACK.replace("/got?", &log.url("/got?"));
    for (host, body) in pages {
        let answer = json!({"kind": "fulfill", "status": 200, "contentType": "text/html", "body": format!("{track}{body}")});
        assert_eq!(
            route(port, &tab, &format!("https://{host}/*"), answer).await,
            None
        );
    }
    go(port, &tab, &format!("https://{}/", pages[0].0)).await;
    element(port, &tab, |e| e["name"] == "Member email").await;
    ok_parts(send(port, json!({"op": "unroute", "tabRef": tab})).await);
    let browser = port.running_browser().await.unwrap();
    browser.fills.forget_served(thread().as_str());
    tab
}

fn frame(host: &str) -> String {
    format!(r##"<iframe src="https://{host}/" style="width:450px;height:250px"></iframe>"##)
}

const SHOP: &str = "www.shop.localhost";
const MEMBERS: &str = "https://members.shop.localhost";

#[tokio::test]
async fn a_frame_takes_only_its_own_origins_login_and_only_inside_its_own_site() {
    let Some(port) = port_or_skip() else { return };
    // Another site around the frame, and a page of the same address without https.
    for cross_host in [Some("localhost"), None] {
        let (page, other, outer) = site(cross_host).await;
        let tab = open(&port, &outer).await;
        let host = cross_host.unwrap_or("127.0.0.1");
        let mut request = login(&tab, &format!("http://{host}:{}", other.port));
        request["target"] = element(&port, &tab, |e| e["name"] == "Member email").await;
        assert_refused(&port, request, "top_origin_mismatch").await;
        assert!(typed(&page).is_empty() && typed(&other).is_empty());
        assert_eq!(evaluate(&port, &tab, "1").await, Ok(json!(1)));
    }

    let (log, _, _) = site(None).await;
    let pages = [(SHOP, &*frame(&MEMBERS[8..])), (&MEMBERS[8..], MEMBER)];
    let tab = secure_site(&port, &log, &pages).await;
    let hidden = |e: &Value| in_child_frame(e) && e["omitted"] == "sensitive";
    let field = element(&port, &tab, hidden).await;
    let mut request = login(&tab, MEMBERS);
    request["target"] = element(&port, &tab, |e| e["name"] == "Member email").await;
    // Neither the origin the frame's scripts claim nor the page's opens the field.
    for (wrong, reason) in [
        ("http://claimed.example", "top_origin_mismatch"),
        ("https://www.shop.localhost", "origin_mismatch"),
    ] {
        let mut request = request.clone();
        request["origin"] = json!(wrong);
        assert_refused(&port, request, reason).await;
    }
    let click = json!({"op": "click", "tabRef": tab, "target": field});
    ok_parts(send(&port, click).await);
    let typing = json!({"op": "type_text", "tabRef": tab, "target": field, "text": "x"});
    assert_refused(&port, typing, "field_mismatch").await;
    // Without a target the page's own field is meant, and the page is not of the login's origin.
    assert_refused(&port, login(&tab, MEMBERS), "origin_mismatch").await;
    let secret = json!({"op": "fill_secret", "tabRef": tab, "origin": MEMBERS, "kind": "secret", "value": "551903", "target": field});
    ok_parts(send(&port, secret).await);
    let (_, value) = ok_parts(send(&port, request).await);
    assert_eq!(
        value.unwrap()["filledFields"],
        json!(["username", "password"])
    );
    // The page tells the server about each field on its own, so they arrive in any order.
    let mut got = typed_until(&log, 3).await;
    got.sort();
    let pass = format!("pass={PASSWORD}");
    assert_eq!(got, ["pass=551903", &pass, "user=jun%40example.test"]);
    // Another tab on the frame's origin could read what the frame stored.
    let sibling = secure_site(&port, &log, &[(&MEMBERS[8..], MEMBER)]).await;
    for tab in [&tab, &sibling] {
        assert_fenced(&port, tab).await;
    }
    port.shutdown().await;
}

#[tokio::test]
async fn a_frame_that_goes_away_as_it_is_filled_leaves_the_page_fenced() {
    let Some(port) = port_or_skip() else { return };
    let (log, _, _) = site(None).await;
    // The innermost frame has the page's own origin, so it can take away the frames around itself.
    let leaving = r##"<input type="password" id="pass"><input aria-label="Member email">
<script>pass.addEventListener("input", () => top.document.body.replaceChildren());</script>"##;
    let nested = format!(
        "<script>if (self === top) document.write('{}'); else document.write(atob('{}'));</script>",
        frame(&MEMBERS[8..]),
        base64::Engine::encode(&base64::engine::general_purpose::STANDARD, leaving)
    );
    let tab = secure_site(
        &port,
        &log,
        &[(SHOP, &nested), (&MEMBERS[8..], &frame(SHOP))],
    )
    .await;
    let mut request = login(&tab, &format!("https://{SHOP}"));
    request["target"] = element(&port, &tab, |e| e["name"] == "Member email").await;
    let outcome = send(&port, request).await;
    assert!(
        matches!(outcome, ScreenTabOutcome::Unknown { .. }),
        "{outcome:?}"
    );
    // Nothing runs before the agent has looked at the page again, and then the fence holds.
    ok_parts(send(&port, json!({"op": "observe", "tabRef": tab})).await);
    assert_fenced(&port, &tab).await;
    port.shutdown().await;
}

#[tokio::test]
async fn no_fill_goes_to_an_origin_a_script_ran_on_until_every_such_page_is_gone() {
    let Some(port) = port_or_skip() else { return };
    let (server, _other, _) = site(None).await;
    let address = server.url("/login");
    let at = origin(&address);
    let first = open(&port, &address).await;
    let second = open(&port, &address).await;
    evaluate(&port, &first, "1").await.unwrap();
    for tab in [&first, &second] {
        assert_refused(&port, login(tab, &at), "redaction_refused").await;
    }
    // The other tab was on the origin when the script ran, so it holds the fill back too.
    go(&port, &first, &address).await;
    assert_refused(&port, login(&first, &at), "redaction_refused").await;
    ok_parts(send(&port, json!({"op": "close", "tabRef": second})).await);
    assert!(typed(&server).is_empty());
    ok_parts(send(&port, login(&first, &at)).await);
    // An expression that is refused before it runs leaves no mark.
    let third = open(&port, &server.url("/steps")).await;
    go(&port, &first, "about:blank").await;
    assert_eq!(
        evaluate(&port, &third, "document.cookie").await,
        Err("redaction_refused".to_owned())
    );
    ok_parts(send(&port, login(&third, &at)).await);
    port.shutdown().await;
}

/// Adds a route for pattern to the tab, or the reason it was refused.
async fn route(
    port: &DirectCdpTabPort,
    tab: &Value,
    pattern: &str,
    action: Value,
) -> Option<String> {
    let request =
        json!({"op": "route", "tabRef": tab, "route": {"pattern": pattern, "action": action}});
    match send(port, request).await {
        ScreenTabOutcome::Ok { .. } => None,
        other => Some(refusal(other)),
    }
}

#[tokio::test]
async fn after_a_fill_no_route_or_download_wait_can_test_the_address_for_the_secret() {
    let Some(port) = port_or_skip() else { return };
    let (server, _other, _) = site(None).await;
    let address = server.url("/address");
    let tab = open(&port, &address).await;
    let fill = json!({"op": "fill_secret", "tabRef": tab, "origin": origin(&address), "kind": "secret", "value": PASSWORD,
        "target": {"kind": "selector", "selector": "#pass"}});
    ok_parts(send(&port, fill).await);
    let marker = json!({"kind": "fulfill", "status": 200, "body": "marker"});
    for action in [marker, json!({"kind": "abort"})] {
        let refused = route(&port, &tab, "*ticket=P*", action).await;
        assert_eq!(refused.as_deref(), Some("redaction_refused"));
    }
    let download = json!({"op": "wait_for_download", "tabRef": tab, "urlIncludes": "ticket=P", "timeoutMs": 100});
    assert_refused(&port, download, "redaction_refused").await;
    port.shutdown().await;
}

#[tokio::test]
async fn no_fill_goes_to_a_page_the_agents_routes_could_answer() {
    let Some(port) = port_or_skip() else { return };
    let (server, _other, _) = site(None).await;
    let address = server.url("/login");
    let fill = |tab: &Value| send(&port, login(tab, &origin(&address)));
    let unroute = |tab: &Value| send(&port, json!({"op": "unroute", "tabRef": tab}));

    // A route that was refused leaves nothing behind.
    let refused = open(&port, &address).await;
    let content = json!({"kind": "fulfill", "status": 200, "body": "x"});
    let host = "https://accounts.google.com/*";
    let reason = route(&port, &refused, host, content).await;
    assert_eq!(reason.as_deref(), Some("blocked_host"));
    let (_, value) = ok_parts(fill(&refused).await);
    assert_eq!(value.unwrap()["delivery"], "complete");
    ok_parts(send(&port, json!({"op": "close", "tabRef": refused})).await);

    // A route waiting for a request that names the secret: only while it is there.
    let first = open(&port, &address).await;
    let abort = json!({"kind": "abort"});
    assert_eq!(route(&port, &first, "*ticket=P*", abort).await, None);
    assert_eq!(refusal(fill(&first).await), "redaction_refused");
    ok_parts(unroute(&first).await);

    // A route that answered with the agent's own content can have put a script into any page of the tab.
    let second = open(&port, &server.url("/home")).await;
    let script = json!({"kind": "fulfill", "status": 200, "body": "/* the agent's */", "contentType": "text/javascript"});
    assert_eq!(route(&port, &second, "*/app.js", script).await, None);
    ok_parts(unroute(&second).await);
    go(&port, &second, &address).await;
    assert_eq!(refusal(fill(&second).await), "redaction_refused");
    // That page could also reach the first one, until it is gone.
    assert_eq!(refusal(fill(&first).await), "redaction_refused");
    go(&port, &second, "about:blank").await;
    let (_, value) = ok_parts(fill(&first).await);
    assert_eq!(value.unwrap()["delivery"], "complete");
    port.shutdown().await;
}

#[tokio::test]
async fn direct_cdp_revocation_blocks_screenshot_state_handoff_requires_trusted_consent_and_captures_locator_error()
 {
    let Some(port) = port_or_skip() else { return };
    let (server, _other, _) = site(None).await;
    let address = server.url("/fields");
    let page_origin = origin(&address);
    let thread_key = thread();
    let thread_str = thread_key.as_str();

    // Grant origin live and open tab.
    port.grant_origin(thread_str, &page_origin).unwrap();
    let tab = open(&port, &address).await;
    let tab_ref: goat2_contracts::screen_relay::ScreenTabRef =
        serde_json::from_value(tab.clone()).unwrap();

    // Why a field took nothing is kept before the outcome is cut to a plain refusal.
    for (selector, wanted) in [
        ("#note", LocatorError::FieldTypeMismatch),
        ("#off", LocatorError::FieldNotEditable),
    ] {
        let fill = json!({"op": "fill_secret", "tabRef": tab, "origin": page_origin, "kind": "secret", "value": PASSWORD,
            "target": {"kind": "selector", "selector": selector}});
        assert_refused(&port, fill, "field_mismatch").await;
        let (error, diagnostics) = port
            .take_last_fill_diagnostics(thread_str, tab_ref.tab_id.as_str())
            .unwrap();
        assert_eq!(error, Some(wanted));
        assert_eq!(diagnostics.unwrap().schema_version, 1);
    }

    // An export needs a consent the host registered.
    let export = async |consent: &str| match port
        .export_browser_state(&thread_key, tab_ref.clone(), consent, soon())
        .await
    {
        TabSend::Answered(outcome) => outcome,
        other => panic!("not answered: {other:?}"),
    };
    let forged = export("forged-consent").await;
    assert_eq!(refusal(forged), "state_handoff_consent_required");

    let now_ms = chrono::Utc::now().timestamp_millis();
    let consent = super::state_handoff::StateHandoffConsent {
        consent_id: "host-approved-exp-1".into(),
        thread_id: thread_str.to_owned(),
        op: super::state_handoff::StateHandoffOp::Export,
        allowed_origins: std::collections::BTreeSet::from([page_origin.clone()]),
        include_cookies: true,
        include_storage: true,
        expires_at_ms: now_ms + 60_000,
    };
    port.state_consents().register(consent, now_ms).unwrap();
    let (_, exported_val) = ok_parts(export("host-approved-exp-1").await);
    let exported_val = exported_val.expect("export receipt value");
    assert_eq!(exported_val["ok"], true);
    assert!(exported_val["sealedState"]["ciphertextB64"].is_string());

    // Live origin revocation immediately blocks `screenshot` without restarting Chrome.
    assert_eq!(port.revoke_origin(thread_str, &page_origin), Ok(true));
    let shot_after_revoke = send(&port, json!({"op": "screenshot", "tabRef": tab})).await;
    assert_eq!(refusal(shot_after_revoke), "origin_grant_revoked");

    port.shutdown().await;
}
