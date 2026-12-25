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
