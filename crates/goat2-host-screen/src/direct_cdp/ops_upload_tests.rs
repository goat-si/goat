//! upload: files under the thread's upload roots attached to a file input, re-verified and staged
//! per tab (tabActions.ts "upload" + uploadSecurity.ts parity).

use super::test_support::*;
use crate::screen::relay::TabSend;
use goat2_contracts::screen_relay::ScreenTabOutcome;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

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
    let request = json!({"op": "upload", "tabRef": tab, "target": {"kind": "selector", "selector": selector}, "files": files});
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
            let request = json!({"op": "upload", "tabRef": tab, "target": target, "files": [file]});
            let sent = port
                .send(
                    &thread(),
                    serde_json::from_value(request).unwrap(),
                    soon(),
                    &roots,
                )
                .await;
            let TabSend::Answered(outcome) = sent else {
                panic!("not answered")
            };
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
    let request = json!({"op": "upload", "tabRef": tab, "target": target, "files": [file]});
    let sent = port
        .send(
            &thread(),
            serde_json::from_value(request).unwrap(),
            soon(),
            &roots,
        )
        .await;
    let TabSend::Answered(outcome) = sent else {
        panic!("not answered")
    };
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
