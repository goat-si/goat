use super::super::*;

#[tokio::test]
async fn tab_wait_for_download_verifies_safe_receipt_and_blocks_executables_and_oversized() {
    use sha2::{Digest as _, Sha256};

    let tmp = tempfile::tempdir().expect("tempdir");
    let safe_path = tmp.path().join("report-2026.csv");
    let payload = b"id,total\n1,42\n";
    std::fs::write(&safe_path, payload).expect("write safe csv");
    let expected_sha = format!("{:x}", Sha256::digest(payload));
    let safe_path_str = safe_path.to_string_lossy().into_owned();
    let safe_path_str_2 = safe_path_str.clone();
    let symlink_path = tmp.path().join("sneaky.csv");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&safe_path, &symlink_path).expect("symlink");
    #[cfg(not(unix))]
    let symlink_path = tmp.path().join("missing.csv");
    let symlink_path_str = symlink_path.to_string_lossy().into_owned();

    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let calls_cb = calls.clone();
    let (s, recorded) = tab_session(move |req| match req {
        ScreenTabRequest::WaitForDownload { .. } => {
            let n = calls_cb.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            match n {
                0 => Some(ok(Some(json!({
                    "status": "met",
                    "met": true,
                    "download": {
                        "filename": "report-2026.csv",
                        "path": safe_path_str,
                        "bytes": 0,
                        "mimeType": "text/csv",
                        "state": "completed",
                        "url": "https://app.example/export"
                    }
                })))),
                1 => Some(ok(Some(json!({
                    "status": "met",
                    "met": true,
                    "download": {
                        "filename": "installer.exe",
                        "path": "/tmp/should-never-leak/installer.exe",
                        "bytes": 4096,
                        "mimeType": "application/x-msdownload",
                        "state": "completed",
                        "url": "https://app.example/installer.exe"
                    }
                })))),
                2 => Some(ok(Some(json!({
                    "status": "met",
                    "met": true,
                    "download": {
                        "filename": "archive.zip",
                        "path": "/tmp/too-large.zip",
                        "bytes": 104_857_601u64,
                        "mimeType": "application/zip",
                        "state": "completed",
                        "url": "https://app.example/archive.zip"
                    }
                })))),
                3 => Some(ok(Some(json!({
                    "status": "met",
                    "met": true,
                    "download": {
                        "filename": "sneaky.csv",
                        "path": symlink_path_str,
                        "bytes": 0,
                        "mimeType": "text/csv",
                        "state": "completed",
                        "url": "https://app.example/sneaky.csv"
                    }
                })))),
                _ => Some(ok(Some(json!({
                    "status": "met",
                    "met": true,
                    "download": {
                        "filename": "partial.csv",
                        "path": safe_path_str_2,
                        "bytes": 5,
                        "mimeType": "text/csv",
                        "state": "cancelled",
                        "url": "https://app.example/partial.csv"
                    }
                })))),
            }
        }
        other => desktop(other),
    });

    let code = r#"
        const t = await screen.openTab({ url: 'https://app.example/' });
        const safe = await t.waitForDownload({ filenameGlob: 'report-*.csv', timeoutMs: 45000 });
        const exe = await t.waitForDownload({ filenameGlob: '*.exe', timeoutMs: 5000 });
        const big = await t.waitForDownload({ timeoutMs: 5000 });
        const sym = await t.waitForDownload({ timeoutMs: 5000 });
        const cancelled = await t.waitForDownload({ timeoutMs: 5000 });
        const bad = [];
        for (const fn of [
            () => t.waitForDownload({ saveAs: '/etc/passwd' }),
            () => t.waitForDownload({ timeoutMs: 200000 }),
            () => t.waitForDownload({ filenameGlob: '*.csv', filename: '.csv' }),
        ]) {
            try { await fn(); bad.push('ok'); } catch (e) { bad.push([e.code, e.nothingSent]); }
        }
        return { safe, exe, big, sym, cancelled, bad };
    "#;

    let res = completed_cell(&s, "turn-wait-dl", "c-wait-dl", code).await;
    let val = &res.frame["value"];

    // 1. Unknown-size safe file gets real disk bytes & verified SHA-256 and no blockedReason.
    assert_eq!(val["safe"]["met"], true);
    assert_eq!(val["safe"]["suggestedFilename"], "report-2026.csv");
    assert_eq!(val["safe"]["path"], safe_path.to_string_lossy().as_ref());
    assert_eq!(val["safe"]["bytes"], payload.len());
    assert_eq!(val["safe"]["mimeType"], "text/csv");
    assert_eq!(val["safe"]["sha256"], expected_sha);
    assert!(val["safe"].get("blockedReason").is_none());

    // 2. Executable extension is blocked defense-in-depth with empty path & empty sha256.
    assert_eq!(val["exe"]["suggestedFilename"], "installer.exe");
    assert_eq!(val["exe"]["blockedReason"], "blocked_executable");
    assert_eq!(val["exe"]["state"], "blocked_executable");
    assert_eq!(val["exe"]["path"], "");
    assert_eq!(val["exe"]["sha256"], "");

    // 3. >100 MiB download is blocked with blockedReason = "too_large" and empty path.
    assert_eq!(val["big"]["blockedReason"], "too_large");
    assert_eq!(val["big"]["state"], "too_large");
    assert_eq!(val["big"]["path"], "");
    assert_eq!(val["big"]["sha256"], "");

    // 4. Symlink / unverified file withholds path and reports verification_failed.
    assert_eq!(val["sym"]["blockedReason"], "verification_failed");
    assert_eq!(val["sym"]["path"], "");
    assert_eq!(val["sym"]["sha256"], "");

    // 5. Unfinished/cancelled download never returns a file path.
    assert_eq!(val["cancelled"]["state"], "cancelled");
    assert_eq!(val["cancelled"]["path"], "");
    assert_eq!(val["cancelled"]["sha256"], "");

    // 6. Invalid arguments refused unsent.
    let invalid = json!(["invalid_argument", true]);
    assert_eq!(val["bad"], json!([invalid, invalid, invalid]));

    // 7. Wire requests carry glob & bounded timeouts.
    let seen = tab_requests(&recorded);
    assert_eq!(
        seen,
        vec![
            json!({"op":"wait_for_download","filename":"report-*.csv","timeoutMs":45000}),
            json!({"op":"wait_for_download","filename":"*.exe","timeoutMs":5000}),
            json!({"op":"wait_for_download","timeoutMs":5000}),
            json!({"op":"wait_for_download","timeoutMs":5000}),
            json!({"op":"wait_for_download","timeoutMs":5000}),
        ]
    );
}
