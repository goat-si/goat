//! Exact 64-bit number field values, safe download file names, page script timers and OOPIF detach.

use super::browser::SessionRole;
use super::download_filename::{MAX_DOWNLOAD_FILENAME_BYTES, sanitize_download_filename};
use super::redact::{ObserveLimits, finalize_observation};
use super::security_fetch_webauthn_tests::make_test_browser;
use super::stability::cleanup_detached_oopif;
use super::tab::TabEntry;
use super::transport::{CdpError, CdpTarget, CdpTransport};
use async_trait::async_trait;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::time::Instant;

#[test]
fn a_number_field_keeps_its_exact_64bit_value() {
    let exact_i64 = "9007199254740993";
    let raw = json!({
        "url": "https://example.org/",
        "title": "Numbers",
        "ref": {"threadId": "t", "tabId": "tab-1", "generation": 1},
        "surfaceGeneration": 1,
        "frames": [{"frameId": "main", "parentFrameId": null, "url": "https://example.org/"}],
        "elements": [{
            "frameId": "main",
            "backendNodeId": 101,
            "role": "spinbutton",
            "name": "Account Sequence",
            "field": {"kind": "number", "filled": true, "value": exact_i64}
        }]
    });
    let (obs, _) = finalize_observation(&raw, &ObserveLimits::default(), &Default::default());
    assert_eq!(obs["elements"][0]["field"]["value"], json!(exact_i64));
}

#[test]
fn download_filename_sanitizer_enforces_nfc_240b_cjk_and_windows_reserved_names() {
    // 1. Windows reserved device names (bare & with extensions, case-insensitive) prefixed with `_`.
    for (input, expected) in [
        ("CON", "_CON"),
        ("nul.txt", "_nul.txt"),
        ("PRN.tar.gz", "_PRN.tar.gz"),
        ("aux.pdf", "_aux.pdf"),
        ("COM1.csv", "_COM1.csv"),
        ("lpt9.json", "_lpt9.json"),
        ("CON. . .", "_CON"),
    ] {
        assert_eq!(sanitize_download_filename(input), expected, "input={input}");
    }

    // 2. Unicode NFC normalization (NFD "e\u{0301}" -> NFC "\u{00E9}").
    let nfd = "cafe\u{0301}.pdf";
    let normalized = sanitize_download_filename(nfd);
    assert_eq!(normalized, "caf\u{00E9}.pdf");

    // 3. > 240 UTF-8 byte CJK filename truncated on valid char boundaries preserving extension.
    let long_cjk = format!("{}.pdf", "한".repeat(120)); // 360 bytes + 4 bytes
    let safe = sanitize_download_filename(&long_cjk);
    assert!(
        safe.len() <= MAX_DOWNLOAD_FILENAME_BYTES,
        "must be <= 240 UTF-8 bytes, got {}",
        safe.len()
    );
    assert!(
        safe.ends_with(".pdf"),
        "extension must be preserved: {safe}"
    );

    // 4. Path traversal & control/bidi chars stripped.
    let traversal = "../../etc/\u{202E}passwd\x00.txt";
    let clean = sanitize_download_filename(traversal);
    assert!(!clean.contains("..") && !clean.contains('/') && !clean.contains('\0'));
    assert!(!clean.contains('\u{202E}'));
    assert!(clean.ends_with(".txt"));
}

#[test]
fn page_scripts_cancel_their_timers_when_they_finish() {
    assert!(
        super::scripts::PAGE_WAIT_FN.contains("cancelAnimationFrame"),
        "page_wait.js must cancel pending rAF on finish"
    );
    assert!(
        super::scripts::PAGE_WITNESS_FN.contains("clearTimeout"),
        "page_witness.js must clear pending settle timer on finish"
    );
}

struct DummyTransport;

#[async_trait]
impl CdpTransport for DummyTransport {
    async fn call(
        &self,
        _target: &CdpTarget,
        _method: &str,
        _params: Value,
        _deadline: Instant,
    ) -> Result<Value, CdpError> {
        Ok(json!({}))
    }
    fn is_closed(&self) -> bool {
        false
    }
    async fn close(&self) {}
}

#[tokio::test]
async fn leak_free_oopif_detach_cleans_sessions_frame_sessions_and_frames() {
    let (browser, ctx, _events) = make_test_browser(Arc::new(DummyTransport), Vec::new()).await;
    let mut state = browser.state.lock().unwrap();
    state
        .frames
        .navigated("main-1", "https://example.org/", None);
    state
        .frames
        .navigated("oopif-1", "https://child.example/", Some("main-1"));
    state.frames.navigated(
        "oopif-nested",
        "https://grandchild.example/",
        Some("oopif-1"),
    );
    state
        .sessions
        .insert("sess-main".to_owned(), SessionRole::Tab("tab-1".to_owned()));
    state.sessions.insert(
        "sess-oopif-1".to_owned(),
        SessionRole::Child {
            tab: Some("tab-1".to_owned()),
            context: Some("ctx-1".to_owned()),
            worker_url: None,
        },
    );
    state.sessions.insert(
        "sess-oopif-nested".to_owned(),
        SessionRole::Child {
            tab: Some("tab-1".to_owned()),
            context: Some("ctx-1".to_owned()),
            worker_url: None,
        },
    );
    let mut frame_sessions = HashMap::new();
    frame_sessions.insert("oopif-1".to_owned(), "sess-oopif-1".to_owned());
    frame_sessions.insert("oopif-nested".to_owned(), "sess-oopif-nested".to_owned());
    state.tabs.insert(
        "tab-1".to_owned(),
        TabEntry {
            frame_sessions,
            ..super::stability_transport_tests::attached_tab(ctx, "sess-main")
        },
    );

    cleanup_detached_oopif(&mut state, Some("sess-oopif-1"), None, None);
    assert!(!state.sessions.contains_key("sess-oopif-1"));
    assert!(
        !state.sessions.contains_key("sess-oopif-nested"),
        "nested child OOPIF session must be cleaned up (P1 #8)"
    );
    assert!(
        !state.tabs["tab-1"].frame_sessions.contains_key("oopif-1")
            && !state.tabs["tab-1"]
                .frame_sessions
                .contains_key("oopif-nested"),
        "frame_sessions must remove detached OOPIF and nested child OOPIFs"
    );
    assert!(
        !state.frames.url.contains_key("oopif-1") && !state.frames.url.contains_key("oopif-nested"),
        "frames table must remove detached OOPIF and its nested children"
    );
    assert!(
        state.frames.url.contains_key("main-1"),
        "main frame must remain intact"
    );
}
