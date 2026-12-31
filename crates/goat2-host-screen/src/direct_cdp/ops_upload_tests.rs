//! upload: files under the thread's upload roots attached to a file input, re-verified and staged
//! per tab (tabActions.ts "upload" + uploadSecurity.ts parity).

use super::browser::Browser;
use super::events::handle_transport_event;
use super::security_fetch_webauthn_tests::{insert_tab, make_test_browser};
use super::tab::TabHandle;
use super::test_support::*;
use super::transport::{CdpError, CdpTarget, CdpTransport, TransportEvent};
use crate::screen::relay::TabSend;
use goat2_contracts::screen_relay::ScreenTabOutcome;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use tokio::time::Instant;

// Keep Chrome's automatic favicon request out of the upload network assertion.
const UPLOAD_PAGE: &str = r#"<html><head><link rel="icon" href="data:,"></head><body>
<input type="file" id="many" multiple onchange="report(this, 'many')">
<input type="file" id="one" onchange="report(this, 'one')">
<input type="text" id="text">
<p id="out">-</p>
<script>
function report(input, label) {
  const names = Array.from(input.files).map(f => f.name + ":" + f.size).join(",");
  document.getElementById("out").textContent = label + "=" + names;
}
</script></body></html>"#;

async fn upload(
    port: &super::DirectCdpTabPort,
    tab: &Value,
    selector: &str,
    files: &[&Path],
    roots: &[PathBuf],
) -> ScreenTabOutcome {
    let files: Vec<String> = files
        .iter()
        .map(|f| f.to_string_lossy().into_owned())
        .collect();
    let target = json!({"kind": "selector", "selector": selector});
    upload_to(port, tab, target, json!(files), roots).await
}

async fn upload_to(
    port: &super::DirectCdpTabPort,
    tab: &Value,
    target: Value,
    files: Value,
    roots: &[PathBuf],
) -> ScreenTabOutcome {
    let request = json!({"op": "upload", "tabRef": tab, "target": target, "files": files});
    match port
        .send(
            &thread(),
            serde_json::from_value(request).unwrap(),
            soon(),
            roots,
        )
        .await
    {
        TabSend::Answered(outcome) => outcome,
        other => panic!("not answered: {other:?}"),
    }
}

#[tokio::test]
async fn uploads_attach_verified_files_and_refuse_everything_else() {
    let Some(port) = port_or_skip() else { return };
    let base = tempfile::tempdir().unwrap();
    let root = base.path().join("root");
    let outside = base.path().join("outside");
    std::fs::create_dir_all(root.join("sub")).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(root.join("a.txt"), "hello upload").unwrap();
    std::fs::write(root.join("sub/b.txt"), "bb").unwrap();
    std::fs::write(outside.join("secret.txt"), "top secret").unwrap();
    let roots = vec![root.clone()];
    let server = Server::start(html(UPLOAD_PAGE)).await;
    let tab = open(&port, &server.url("/")).await;

    let (_, value) = ok_parts(
        upload(
            &port,
            &tab,
            "#many",
            &[&root.join("a.txt"), &root.join("sub/b.txt")],
            &roots,
        )
        .await,
    );
    assert!(value.is_none_or(|v| v.get("_verification").is_some() || v.is_object()));
    assert!(read_until(&port, &tab, "many=a.txt:12,b.txt:2").await);
    // The browser holds private copies: the originals can change or go without touching them.
    std::fs::remove_file(root.join("a.txt")).unwrap();
    std::fs::write(root.join("a.txt"), "hello upload").unwrap();

    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(outside.join("secret.txt"), root.join("link.txt")).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("linkdir")).unwrap();
    }
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut refusals: Vec<(&str, Vec<PathBuf>, Vec<PathBuf>, &str)> = vec![
        (
            "#one",
            vec![outside.join("secret.txt")],
            roots.clone(),
            "params_not_allowed",
        ),
        (
            "#one",
            vec![PathBuf::from("a.txt")],
            roots.clone(),
            "params_not_allowed",
        ),
        (
            "#one",
            vec![root.join("sub/../a.txt")],
            roots.clone(),
            "params_not_allowed",
        ),
        (
            "#one",
            vec![root.join("a.txt")],
            Vec::new(),
            "params_not_allowed",
        ),
        (
            "#one",
            vec![root.join("missing.txt")],
            roots.clone(),
            "params_not_allowed",
        ),
        (
            "#one",
            vec![root.join("a.txt"), root.join("sub/b.txt")],
            roots.clone(),
            "params_not_allowed",
        ),
        (
            "#text",
            vec![root.join("a.txt")],
            roots.clone(),
            "field_mismatch",
        ),
    ];
    #[cfg(unix)]
    {
        refusals.push((
            "#one",
            vec![root.join("link.txt")],
            roots.clone(),
            "params_not_allowed",
        ));
        refusals.push((
            "#one",
            vec![root.join("linkdir/secret.txt")],
            roots.clone(),
            "params_not_allowed",
        ));
    }
    for (selector, files, call_roots, reason) in refusals {
        let files: Vec<&Path> = files.iter().map(PathBuf::as_path).collect();
        assert_eq!(
            refusal(upload(&port, &tab, selector, &files, &call_roots).await),
            reason,
            "{selector} {files:?}"
        );
    }
    // Nothing reached the single input.
    assert!(read_until(&port, &tab, "many=a.txt:12,b.txt:2").await);
    let hits = server.hits();
    assert!(hits.iter().all(|(path, _)| path == "/"), "{hits:?}");
    port.shutdown().await;
}

/// The page gets files sent in parts whole and at once, and a disabled input gets none.
#[tokio::test]
async fn files_sent_in_parts_reach_the_page_whole() {
    let Some(port) = port_or_skip() else { return };
    let base = tempfile::tempdir().unwrap();
    let root = base.path().canonicalize().unwrap();
    let text = "0123456789".repeat(super::ops_upload::PART_BYTES / 5);
    let paths =
        ["보고서.txt", "empty.csv"].map(|name| root.join(name).to_string_lossy().into_owned());
    std::fs::write(&paths[0], &text).unwrap();
    std::fs::write(&paths[1], "").unwrap();
    let server = Server::start(html(UPLOAD_PAGE)).await;
    let tab = open(&port, &server.url("/")).await;
    let browser = port.running_browser().await.unwrap();
    let tab_id = tab["tabId"].as_str().unwrap().to_owned();
    let handle = TabHandle {
        session_id: browser.with_tab(&tab_id, |t| t.session_id.clone()).unwrap(),
        browser,
        tab_id,
        external_tab_id: None,
        request_id: "req-1".to_owned(),
        deadline: soon(),
        frame: None,
    };
    let evaluate = async |expression: &str| {
        let params = json!({"expression": expression, "awaitPromise": true, "returnByValue": !expression.ends_with("many")});
        handle.cdp("Runtime.evaluate", params).await.unwrap()["result"].take()
    };
    let input = json!({"objectId": evaluate("window.many").await["objectId"]});
    let node = handle.cdp("DOM.describeNode", input).await.unwrap();
    let input = json!({"backendNodeId": node["node"]["backendNodeId"]});
    for (before, outcome, page) in [
        (
            "",
            "ok",
            json!([
                format!("many=보고서.txt:{},empty.csv:0", text.len()),
                "text/plain",
                "text/csv",
                text
            ]),
        ),
        (
            "out.textContent = '-'; many.value = ''; many.disabled = true",
            "refused",
            json!(["-"]),
        ),
    ] {
        evaluate(before).await;
        let staged = super::ops_upload::stage(paths.to_vec(), vec![root.clone()])
            .await
            .unwrap();
        let sent =
            super::ops_upload::deliver_in_parts(&handle, input.clone(), None, staged, || true)
                .await;
        assert_eq!(sent["kind"], outcome, "{sent}");
        let seen = evaluate("(async () => [out.textContent, ...[...many.files].map(f => f.type), ...(many.files[0] ? [await many.files[0].text()] : [])])()").await;
        assert!(seen["value"] == page, "{outcome}");
    }
    // An input the page changes between two parts gets nothing.
    let input = evaluate("window.many").await["objectId"].take();
    for (change, undo) in [
        ("many.multiple = false", "many.multiple = true"),
        (
            "many.webkitdirectory = true",
            "many.webkitdirectory = false",
        ),
        ("many.type = 'text'", "many.type = 'file'"),
        ("many.disabled = true", "many.disabled = false"),
        (
            "window.many = many; many.remove()",
            "document.body.append(many)",
        ),
    ] {
        evaluate("many.disabled = false").await;
        for (seq, answer) in ["held", "field_mismatch"].into_iter().enumerate() {
            let part = json!({"uploadId": "u", "seq": seq, "total": 2, "chunkBase64": "YQ==", "fileName": "a"});
            let call = json!({"objectId": input, "functionDeclaration": super::ops_upload::UPLOAD_PARTS_FN, "arguments": [{"value": part}], "returnByValue": true});
            let answered = handle.cdp("Runtime.callFunctionOn", call).await.unwrap();
            assert_eq!(answered["result"]["value"], answer, "{change}");
            evaluate(change).await;
        }
        assert_eq!(
            evaluate("(many.files || []).length").await["value"],
            0,
            "{change}"
        );
        evaluate(undo).await;
    }
    port.shutdown().await;
}

const DIRECTORY_PAGE: &str = r#"<html><head><link rel="icon" href="data:,"></head><body>
<input type="file" id="dir" webkitdirectory onchange="report(this)"><input type="file" id="plain" onchange="report(this)">
<button id="pick" onclick="document.getElementById('dir').click()">pick</button><div id="closed"></div><p id="out">-</p>
<script>
function report(input) {
  document.getElementById("out").textContent = Array.from(input.files).map(f => f.webkitRelativePath + ":" + f.size).sort().join(",");
}
</script></body></html>"#;

#[tokio::test]
async fn one_directory_goes_to_a_webkitdirectory_input_only() {
    let Some(port) = port_or_skip() else { return };
    let base = tempfile::tempdir().unwrap();
    let album = base.path().join("album");
    std::fs::create_dir_all(album.join("deep")).unwrap();
    std::fs::write(album.join("a.txt"), "a").unwrap();
    std::fs::write(album.join("deep/b.txt"), "bb").unwrap();
    let roots = vec![base.path().to_path_buf()];
    let server = Server::start(html(DIRECTORY_PAGE)).await;
    for selector in ["#dir", "#pick"] {
        let tab = open(&port, &server.url("/")).await;
        ok_parts(upload(&port, &tab, selector, &[&album], &roots).await);
        assert!(
            read_until(&port, &tab, "album/a.txt:1,album/deep/b.txt:2").await,
            "{selector}"
        );
    }
    let tab = open(&port, &server.url("/")).await;
    let file = album.join("a.txt");
    for (selector, files) in [
        ("#plain", vec![album.as_path()]),
        ("#dir", vec![file.as_path()]),
        ("#dir", vec![album.as_path(), album.as_path()]),
    ] {
        let refused = upload(&port, &tab, selector, &files, &roots).await;
        assert_eq!(refusal(refused), "params_not_allowed", "{selector}");
    }
    std::fs::write(album.join("deep/.env"), "x").unwrap();
    let refused = upload(&port, &tab, "#dir", &[&album], &roots).await;
    assert_eq!(refusal(refused), "params_not_allowed");
    port.shutdown().await;
}
const CHOOSER_HOLDER: &str = r#"<!doctype html><body style="margin:0">
<iframe src="__CROSS__/frame" style="position:absolute;left:50px;top:50px;width:400px;height:200px"></iframe>
<iframe src="/frame?same" style="position:absolute;left:500px;top:50px;width:400px;height:200px"></iframe></body>"#;
const CHOOSER_FRAME: &str = r#"<!doctype html><body><button onclick="file.click()"></button><input id="file" type="file" hidden
 onchange="out.textContent = who + ' got ' + this.files[0].name"><p id="out">-</p>
<script>var who = location.search.includes('same') ? 'Same' : 'Cross'; document.querySelector('button').textContent = who + ' pick';</script></body>"#;

async fn labelled(port: &super::DirectCdpTabPort, tab: &Value, label: &str) -> Value {
    let found = tokio::sync::Mutex::new(Value::Null);
    let shown = eventually(|| async {
        let seen = ok_parts(send(port, json!({"op": "observe", "tabRef": tab})).await)
            .1
            .unwrap();
        let hit = seen["elements"].as_array().unwrap().iter().find(|e| {
            [&e["name"], &e["text"]]
                .iter()
                .any(|v| v.as_str().is_some_and(|s| s.contains(label)))
        });
        let Some(hit) = hit else { return false };
        *found.lock().await = json!({"kind": "ref", "elementRef": {
            "frameId": hit["frameId"], "backendNodeId": hit["backendNodeId"]}});
        true
    })
    .await;
    assert!(shown, "{label} never appeared");
    found.into_inner()
}

/// A button inside a frame opens that frame's chooser, whichever process the frame runs in.
#[tokio::test]
async fn a_button_in_a_child_frame_uploads_through_its_chooser() {
    let Some(port) = port_or_skip() else { return };
    let base = tempfile::tempdir().unwrap();
    let file = base.path().join("report.txt");
    std::fs::write(&file, "report").unwrap();
    let roots = vec![base.path().to_path_buf()];
    for own_process in [true, false] {
        let route: Route = std::sync::Arc::new(|path: &str| {
            let cross = path.split_once("cross=").map_or("", |(_, c)| c).to_owned();
            let body = if path.starts_with("/frame") {
                CHOOSER_FRAME
            } else {
                CHOOSER_HOLDER
            };
            (
                "text/html".to_owned(),
                Vec::new(),
                body.replace("__CROSS__", &format!("http://{cross}")),
            )
        });
        let page = Server::start(route.clone()).await;
        let other = Server::start(route).await;
        let cross = if own_process {
            format!("localhost:{}", page.port)
        } else {
            format!("127.0.0.1:{}", other.port)
        };
        let tab = open(&port, &page.url(&format!("/?cross={cross}"))).await;
        for who in ["Cross", "Same"] {
            let target = labelled(&port, &tab, &format!("{who} pick")).await;
            let outcome = upload_to(&port, &tab, target, json!([file]), &roots).await;
            assert!(
                matches!(outcome, ScreenTabOutcome::Ok { .. }),
                "{who} own_process={own_process}: {outcome:?}"
            );
            labelled(&port, &tab, &format!("{who} got report.txt")).await;
        }
    }
    port.shutdown().await;
}

const COVERED_TRIGGERS: &str = r#"<html><head><link rel="icon" href="data:,"></head><body style="margin:0">
<div style="position:relative;width:200px;height:40px"><button id="styled" style="width:200px;height:40px">Choose</button>
<input id="over" type="file" style="position:absolute;inset:0;opacity:0" onchange="out.textContent='over=' + this.files[0].name"></div>
<button id="hidden" style="position:absolute;left:20px;top:100px;width:100px;height:40px" onclick="over.click()">Hidden</button>
<div style="position:absolute;left:0;top:90px;width:200px;height:80px;background:#ccc" onclick="out.textContent='layer'"></div>
<p id="out" style="position:absolute;top:200px">-</p></body></html>"#;

/// A transparent file input over a styled button opens the button's chooser. Any other layer covers the trigger.
#[tokio::test]
async fn a_covered_trigger_is_refused_unless_a_file_input_covers_it() {
    let Some(port) = port_or_skip() else { return };
    let base = tempfile::tempdir().unwrap();
    let file = base.path().join("a.txt");
    std::fs::write(&file, "a").unwrap();
    let roots = vec![base.path().to_path_buf()];
    let server = Server::start(html(COVERED_TRIGGERS)).await;
    let tab = open(&port, &server.url("/")).await;
    assert_eq!(
        refusal(upload(&port, &tab, "#hidden", &[&file], &roots).await),
        "occluded"
    );
    ok_parts(upload(&port, &tab, "#styled", &[&file], &roots).await);
    assert!(read_until(&port, &tab, "over=a.txt").await);
    port.shutdown().await;
}
const SIBLING_HOLDER: &str = r#"<!doctype html><body><iframe src="/a" style="width:300px;height:100px"></iframe>
<iframe src="/b" style="width:300px;height:100px"></iframe></body>"#;

/// The files go to a chooser of the trigger's own frame, not to one the trigger opens in another frame, even of
/// the same origin.
#[tokio::test]
async fn a_trigger_cannot_open_the_chooser_of_a_sibling_frame() {
    let Some(port) = port_or_skip() else { return };
    let base = tempfile::tempdir().unwrap();
    let file = base.path().join("a.txt");
    std::fs::write(&file, "a").unwrap();
    let roots = vec![base.path().to_path_buf()];
    let server = Server::start(std::sync::Arc::new(|path: &str| {
        let body = match path {
            "/a" => "<body><button onclick=\"parent.frames[1].document.querySelector('input').click()\">Pick</button></body>",
            "/b" => "<body><input type=file hidden onchange=\"out.textContent='sibling got it'\"><p id=out>Waiting</p></body>",
            _ => SIBLING_HOLDER,
        };
        ("text/html".to_owned(), Vec::new(), body.to_owned())
    }))
    .await;
    let tab = open(&port, &server.url("/")).await;
    labelled(&port, &tab, "Waiting").await;
    let target = labelled(&port, &tab, "Pick").await;
    let outcome = upload_to(&port, &tab, target, json!([file]), &roots).await;
    assert!(
        matches!(outcome, ScreenTabOutcome::Unknown { .. }),
        "{outcome:?}"
    );
    let seen = ok_parts(send(&port, json!({"op": "observe", "tabRef": tab})).await)
        .1
        .unwrap();
    assert!(!seen.to_string().contains("sibling got it"));
    port.shutdown().await;
}

/// A page whose closed-shadow button opens a chooser, first loading another document into the frame when told to.
struct ChooserPage {
    navigates: bool,
    browser: OnceLock<Weak<Browser>>,
    sent: Mutex<Vec<String>>,
}

fn page_event(browser: &Arc<Browser>, method: &str, params: Value) {
    let event = TransportEvent::Cdp {
        target: CdpTarget::session("sess-1"),
        method: method.to_owned(),
        params,
    };
    handle_transport_event(browser, event);
}

fn document(loader: &str) -> Value {
    json!({"frame": {"id": "main-frame-1", "loaderId": loader, "url": "https://app.example/"}})
}

#[async_trait::async_trait]
impl CdpTransport for ChooserPage {
    async fn call(
        &self,
        _target: &CdpTarget,
        method: &str,
        params: Value,
        _deadline: Instant,
    ) -> Result<Value, CdpError> {
        self.sent.lock().unwrap().push(method.to_owned());
        Ok(match method {
            "DOM.describeNode" => json!({"node": {"nodeName": "BUTTON", "attributes": []}}),
            "DOM.getContentQuads" => json!({"quads": [[0, 0, 10, 0, 10, 10, 0, 10]]}),
            "Input.dispatchMouseEvent" if params["type"] == "mouseMoved" => {
                let browser = self.browser.get().and_then(Weak::upgrade).unwrap();
                page_event(
                    &browser,
                    "Page.fileChooserOpened",
                    json!({"frameId":"main-frame-1","backendNodeId":8,"mode":"selectSingle"}),
                );
                json!({})
            }
            "DOM.setFileInputFiles" => {
                assert_eq!(params["backendNodeId"], 9);
                json!({})
            }
            "Input.dispatchMouseEvent" if params["type"] == "mouseReleased" => {
                let browser = self.browser.get().and_then(Weak::upgrade).unwrap();
                if self.navigates {
                    page_event(&browser, "Page.frameNavigated", document("second"));
                }
                let chooser =
                    json!({"frameId": "main-frame-1", "backendNodeId": 9, "mode": "selectSingle"});
                page_event(&browser, "Page.fileChooserOpened", chooser);
                // A different child can report its own chooser before the click RPC returns.
                page_event(
                    &browser,
                    "Page.fileChooserOpened",
                    json!({"frameId":"sibling","backendNodeId":10,"mode":"selectSingle"}),
                );
                json!({})
            }
            _ => json!({}),
        })
    }

    fn is_closed(&self) -> bool {
        false
    }

    async fn close(&self) {}
}

/// A frame keeps its id when another document loads into it: files meant for the first one never reach the second.
#[tokio::test]
async fn files_do_not_follow_the_trigger_into_another_document() {
    let folder = tempfile::tempdir().unwrap();
    let root = folder.path().canonicalize().unwrap();
    let file = root.join("a.txt");
    std::fs::write(&file, "a").unwrap();
    for navigates in [false, true] {
        let page = Arc::new(ChooserPage {
            navigates,
            browser: OnceLock::new(),
            sent: Mutex::default(),
        });
        let (browser, context, _events) = make_test_browser(page.clone(), Vec::new()).await;
        page.browser.set(Arc::downgrade(&browser)).unwrap();
        insert_tab(&browser, &context, "https://app.example/");
        page_event(&browser, "Page.frameNavigated", document("first"));
        browser.with_tab("tab-1", |t| t.pierced_closed_nodes.insert(7));
        let handle = TabHandle {
            browser: browser.clone(),
            tab_id: "tab-1".to_owned(),
            session_id: "sess-1".to_owned(),
            external_tab_id: None,
            request_id: "req-1".to_owned(),
            deadline: Instant::now() + std::time::Duration::from_secs(10),
            frame: None,
        };
        let button = super::pierce::CLOSED_SHADOW_ID_OFFSET + 7;
        let request = json!({
            "target": {"kind": "ref", "elementRef": {"backendNodeId": button}},
            "files": [file.to_string_lossy()],
        });
        let request = request.as_object().unwrap();
        let outcome = super::ops_upload::run(&handle, request, std::slice::from_ref(&root)).await;
        let sent = page
            .sent
            .lock()
            .unwrap()
            .iter()
            .any(|m| m == "DOM.setFileInputFiles");
        assert_eq!(sent, !navigates, "{outcome}");
        assert_eq!(outcome["kind"], if navigates { "unknown" } else { "ok" });
    }
}
