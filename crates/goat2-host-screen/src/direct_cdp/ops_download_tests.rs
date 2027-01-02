use super::*;
use crate::direct_cdp::dynamic_secrets::DynamicSecrets;
use crate::direct_cdp::events::handle_transport_event;
use crate::direct_cdp::security_fetch_webauthn_tests::{
    RecordingTransport, insert_tab, make_test_browser,
};
use crate::direct_cdp::test_support::*;
use crate::direct_cdp::transport::{CdpTarget, TransportEvent};

#[test]
fn programs_are_known_by_their_cleaned_name() {
    for name in [
        "setup.exe",
        "Setup.EXE",
        "x.tar.sh",
        "evil.exe. ",
        "a/b/run.Command",
        "p.pdf.js",
    ] {
        assert!(
            is_blocked_program(&sanitize_download_filename(name)),
            "{name}"
        );
    }
    for name in [
        "report.csv",
        "exe",
        "archive.tar.gz",
        "data.bin",
        "a.exe.txt",
    ] {
        assert!(
            !is_blocked_program(&sanitize_download_filename(name)),
            "{name}"
        );
    }
}

#[test]
fn storing_moves_one_regular_file_into_its_own_folder() {
    let (context, tab) = (incoming().unwrap(), TabFolder::create().unwrap());
    let from = context.path().join("id-1");
    std::fs::write(&from, b"a,b").unwrap();
    let (folder, path, bytes, sha256) = store(&from, &tab, "id-1", "report.csv").unwrap();
    assert_eq!(sha256.len(), 64);
    assert_eq!((bytes, folder.parent()), (3, Some(tab.path())));
    assert_eq!(std::fs::read(&path).unwrap(), b"a,b");
    assert!(!from.exists());
    // A folder is no file, a missing one neither, and a sparse file past the cap is refused.
    assert!(store(context.path(), &tab, "id-2", "x").is_err());
    assert!(store(&from, &tab, "id-3", "x").is_err());
    let big = std::fs::File::create(&from).unwrap();
    big.set_len(MAX_DOWNLOAD_BYTES + 1).unwrap();
    drop(big);
    assert_eq!(
        store(&from, &tab, "id-4", "x"),
        Err(DownloadState::TooLarge)
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(tab.path()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
    }
    let gone = tab.path().to_owned();
    drop(tab);
    assert!(!gone.exists());
}

fn begin(id: &str, name: &str, frame: &str) -> Value {
    json!({"guid": id, "frameId": frame, "url": "https://app.example/export?key=k1", "suggestedFilename": name})
}

fn progress(id: &str, total: u64, received: u64, state: &str) -> Value {
    json!({"guid": id, "totalBytes": total, "receivedBytes": received, "state": state})
}

/// Programs, oversized downloads, a fourth one at a time and downloads of unknown frames are cancelled
/// in the browser.
#[tokio::test]
async fn downloads_that_may_not_stay_are_cancelled() {
    let transport = Arc::new(RecordingTransport::new());
    let (browser, ctx, _tx) = make_test_browser(transport.clone(), Vec::new()).await;
    insert_tab(&browser, &ctx, "https://app.example/");
    enable(&browser, &ctx.id, Instant::now() + Duration::from_secs(5)).await;
    let dir = browser.downloads.get(&ctx.id).unwrap();
    let state_of = |id: &str| {
        browser
            .with_tab("tab-1", |t| t.downloads.get_mut(id).map(|d| d.state))
            .flatten()
    };
    let cancelled = || -> Vec<String> {
        transport
            .recorded()
            .into_iter()
            .filter(|(_, method, _)| method == "Browser.cancelDownload")
            .filter_map(|(_, _, params)| params["guid"].as_str().map(str::to_owned))
            .collect()
    };
    on_begin(&browser, &begin("program", "setup.exe", "main-frame-1"));
    on_begin(&browser, &begin("stranger", "a.csv", "frame-of-nobody"));
    on_begin(&browser, &begin("../../escape", "a.csv", "main-frame-1"));
    for id in ["one", "two", "three", "four"] {
        on_begin(&browser, &begin(id, "a.csv", "main-frame-1"));
    }
    assert_eq!(state_of("program"), Some(DownloadState::BlockedExecutable));
    assert_eq!(state_of("three"), Some(DownloadState::Running));
    assert_eq!(state_of("four"), Some(DownloadState::Cancelled));
    assert_eq!(state_of("../../escape"), None);
    // Announced as too large, and one that lied about its size.
    on_progress(
        &browser,
        &progress("one", MAX_DOWNLOAD_BYTES + 1, 0, "inProgress"),
    );
    on_progress(
        &browser,
        &progress("two", 10, MAX_DOWNLOAD_BYTES + 1, "inProgress"),
    );
    assert_eq!(state_of("one"), Some(DownloadState::TooLarge));
    assert_eq!(state_of("two"), Some(DownloadState::TooLarge));
    // The program finished before the cancel arrived: its file goes all the same.
    std::fs::write(dir.path().join("program"), b"MZ").unwrap();
    on_progress(&browser, &progress("program", 2, 2, "completed"));
    assert!(
        eventually(|| async {
            let cancelled = cancelled();
            ["program", "stranger", "one", "two", "four"]
                .iter()
                .all(|id| cancelled.iter().any(|c| c == id))
                && !dir.path().join("program").exists()
        })
        .await
    );
    assert!(!cancelled().iter().any(|id| id == "three"));
    // The tab closed while its download ran: nothing of it stays.
    browser.state.lock().unwrap().drop_tab("tab-1");
    on_progress(&browser, &progress("three", 10, 5, "inProgress"));
    assert!(eventually(|| async { cancelled().iter().any(|id| id == "three") }).await);
}

/// The extension's reports become records of the attached tab: its file is named, never moved.
#[tokio::test]
async fn an_attached_tabs_download_is_noted_from_the_extensions_reports() {
    let transport = Arc::new(RecordingTransport::new());
    let (browser, ctx, _tx) = make_test_browser(transport, Vec::new()).await;
    insert_tab(&browser, &ctx, "https://app.example/");
    browser.with_tab("tab-1", |t| t.external_tab_id = Some(7));
    let observed = |id: &str, filename: &str, state: &str| {
        handle_transport_event(
            &browser,
            TransportEvent::DownloadObserved {
                external_tab_id: Some(7),
                download_id: id.to_owned(),
                filename: filename.to_owned(),
                state: state.to_owned(),
                mime: Some("text/csv".to_owned()),
                total_bytes: Some(12),
            },
        );
    };
    handle_transport_event(
        &browser,
        TransportEvent::Cdp {
            target: CdpTarget::chrome_tab(7, None),
            method: "Page.downloadWillBegin".to_owned(),
            params: begin("g", "report.csv", "f"),
        },
    );
    observed("1", "goat-downloads/s/report.csv", "in_progress");
    let mask = ReplyMask::new(&DynamicSecrets::of_values(&["report-7"]));
    let find = |name: Option<&str>, url: Option<&str>| {
        let finished = browser.with_tab("tab-1", |t| t.downloads.finished())?;
        finished.into_iter().find(|d| d.is_wanted(name, url, &mask))
    };
    assert!(find(None, None).is_none(), "still running");
    let saved = std::env::temp_dir()
        .join("goat-downloads")
        .join("report.csv");
    observed("1", &saved.to_string_lossy(), "complete");
    observed("2", "tool.exe", "complete");
    observed("3", "my report-7.csv", "complete");
    // A filter for a masked value finds nothing: it cannot be used to guess one.
    assert!(find(Some("report-7"), None).is_none());
    assert!(find(Some("my "), None).is_some());
    let report = find(Some("REPORT"), Some("/export")).unwrap();
    assert_eq!(report.url, "https://app.example/export?key=");
    assert_eq!(
        (report.path.as_deref(), report.bytes),
        (Some(saved.as_path()), 12)
    );
    let tool = find(Some("tool"), None).unwrap();
    assert_eq!(
        (tool.state, tool.path),
        (DownloadState::BlockedExecutable, None)
    );
    assert!(
        find(None, Some("k1")).is_none(),
        "the query value is not kept"
    );
    // An action of the agent retires what came before it.
    browser.with_tab("tab-1", |t| t.downloads.note_action(Instant::now()));
    assert!(find(None, None).is_none());
}

const PAGE: &str = r#"<html><body>
<input type="password" value="budget-2026">
<a id="csv" href="/export?key=k1">csv</a>
<a id="exe" href="/setup">exe</a>
<a id="named" download="my budget-2026.csv" href="/plain">named</a>
<button id="popup" onclick="window.open('/export?key=k2')">new tab</button>
</body></html>"#;

fn site(path: &str) -> (String, Vec<(String, String)>, String) {
    let attachment = |name: &str| {
        vec![(
            "Content-Disposition".to_owned(),
            format!("attachment; filename=\"{name}\""),
        )]
    };
    match path.split('?').next().unwrap_or(path) {
        "/export" => (
            "text/csv".to_owned(),
            attachment("report.csv"),
            "a,b\n1,2\n".to_owned(),
        ),
        "/setup" => (
            "application/octet-stream".to_owned(),
            attachment("setup.exe"),
            "MZ".to_owned(),
        ),
        "/plain" => ("text/csv".to_owned(), Vec::new(), "plain".to_owned()),
        _ => ("text/html".to_owned(), Vec::new(), PAGE.to_owned()),
    }
}

#[tokio::test]
async fn a_wait_answers_the_download_the_last_click_started() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(Arc::new(site)).await;
    let tab = open(&port, &server.url("/")).await;
    let click = |selector: &str| {
        let target = json!({"kind": "selector", "selector": selector});
        send(
            &port,
            json!({"op": "click", "tabRef": tab, "target": target}),
        )
    };
    let wait = |mut request: Value| {
        request["op"] = json!("wait_for_download");
        request["tabRef"] = tab.clone();
        send(&port, request)
    };
    ok_parts(click("#csv").await);
    let (_, met) = ok_parts(
        wait(json!({"filename": "REPORT", "urlIncludes": "/export", "timeoutMs": 15_000})).await,
    );
    let met = met.unwrap();
    let file = &met["download"];
    assert_eq!(
        (&met["met"], &file["state"]),
        (&json!(true), &json!("completed")),
        "{met}"
    );
    assert_eq!(
        (&file["filename"], &file["bytes"]),
        (&json!("report.csv"), &json!(8))
    );
    assert!(
        file["url"].as_str().unwrap().ends_with("/export?key="),
        "{met}"
    );
    let path = PathBuf::from(file["path"].as_str().unwrap());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "a,b\n1,2\n");
    // Each download answers one wait.
    let (_, again) = ok_parts(wait(json!({"timeoutMs": 0})).await);
    assert_eq!(again.unwrap()["met"], false);

    ok_parts(click("#exe").await);
    let (_, program) = ok_parts(wait(json!({"timeoutMs": 15_000})).await);
    let program = program.unwrap();
    assert_eq!(program["download"]["state"], "blocked_executable");
    assert_eq!(program["download"]["path"], "");

    // The name holds a value of a password field: the file gets another one, so its path can be shown.
    ok_parts(click("#named").await);
    let (_, named) = ok_parts(wait(json!({"timeoutMs": 15_000})).await);
    let named = named.unwrap();
    assert!(!named.to_string().contains("budget-2026"), "{named}");
    let renamed = named["download"]["path"].as_str().unwrap();
    assert_eq!(std::fs::read_to_string(renamed).unwrap(), "plain");

    // The wait may start first, and other calls run beside it.
    let (waited, clicked) = tokio::join!(wait(json!({"timeoutMs": 15_000})), async {
        tokio::task::yield_now().await;
        click("#popup").await
    });
    ok_parts(clicked);
    let (_, opened) = ok_parts(waited);
    assert_eq!(opened.unwrap()["download"]["filename"], "report.csv");

    let mismatch = wait(json!({"filename": "other", "timeoutMs": 200})).await;
    assert_eq!(ok_parts(mismatch).1.unwrap()["status"], "timeout");
    ok_parts(send(&port, json!({"op": "close", "tabRef": tab})).await);
    assert!(!path.exists(), "the file goes with its tab");
    port.shutdown().await;
}

#[test]
fn download_filename_glob_and_sha256_enforce_matching_and_file_safety() {
    use sha2::{Digest as _, Sha256};

    assert!(matches_download_filename("Q4-Report.csv", "*.csv"));
    assert!(matches_download_filename("Q4-Report.csv", "q4-*.CSV"));
    assert!(!matches_download_filename("Q4-Report.csv.exe", "*.csv"));
    assert!(matches_download_filename("data-7.json", "data-?.json"));
    assert!(!matches_download_filename("data-77.json", "data-?.json"));
    assert!(matches_download_filename("monthly-report.csv", ".csv"));

    let dir = tempfile::tempdir().expect("tempdir");
    let file = dir.path().join("safe.txt");
    std::fs::write(&file, b"hello download").expect("write");
    let expected = format!("{:x}", Sha256::digest(b"hello download"));
    assert_eq!(compute_file_sha256(&file).unwrap(), expected);

    #[cfg(unix)]
    {
        let link = dir.path().join("sym.txt");
        std::os::unix::fs::symlink(&file, &link).expect("symlink");
        assert!(
            compute_file_sha256(&link).is_err(),
            "symlinks must be refused fail-closed"
        );
    }
}
