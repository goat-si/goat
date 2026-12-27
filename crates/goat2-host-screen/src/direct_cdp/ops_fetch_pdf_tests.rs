//! PDFs read as text on the direct backend: tab.fetch() of a PDF answers its extracted text (never the file's bytes)
//! with its status. Headless Chromium downloads a PDF it is navigated to (Page.navigate answers isDownload), so
//! tab.fetch() is how a headless tab reads one; tab.read()'s PDF branch for a headful browser that shows the viewer is
//! covered by pdf_text's read tests. The fixtures are shared with apps/desktop (testdata/pdf).

use super::test_support::*;
use base64::Engine as _;
use serde_json::{Value, json};
use std::sync::Arc;

const CHROME_REPORT_TEXT: &str = "Quarterly Report\nRevenue grew 12% to $4.2 million in the third quarter.\n분기 매출이 증가했습니다.\nPage one ends here.\n\nSecond Page\nOperating costs fell by 3%.";

fn fixture_base64(name: &str) -> String {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/direct_cdp/testdata/pdf")
        .join(name);
    base64::engine::general_purpose::STANDARD.encode(std::fs::read(path).unwrap())
}

fn pdf_routes() -> Route {
    let report = fixture_base64("chrome-report.pdf");
    let encrypted = fixture_base64("encrypted.pdf");
    Arc::new(move |path: &str| match path {
        "/report.pdf" => (
            "application/pdf".to_owned(),
            vec![(":body-base64".to_owned(), report.clone())],
            String::new(),
        ),
        "/download" => (
            "application/octet-stream".to_owned(),
            vec![(":body-base64".to_owned(), report.clone())],
            String::new(),
        ),
        "/locked.pdf" => (
            "application/pdf".to_owned(),
            vec![(":body-base64".to_owned(), encrypted.clone())],
            String::new(),
        ),
        _ => (
            "text/html".to_owned(),
            Vec::new(),
            "<html><body>Docs home</body></html>".to_owned(),
        ),
    })
}

async fn fetch_text(port: &super::DirectCdpTabPort, tab: &Value, url: String) -> Value {
    let (_, value) = ok_parts(
        send(
            port,
            json!({"op": "fetch", "tabRef": tab, "url": url, "format": "text", "maxChars": 100_000}),
        )
        .await,
    );
    value.unwrap()
}

#[tokio::test]
async fn fetch_of_a_pdf_answers_its_text_never_its_bytes() {
    let Some(port) = port_or_skip() else { return };
    let server = Server::start(pdf_routes()).await;
    let tab = open(&port, &server.url("/")).await;
    for path in ["/report.pdf", "/download"] {
        let value = fetch_text(&port, &tab, server.url(path)).await;
        assert_eq!(value["text"], json!(CHROME_REPORT_TEXT), "{path}: {value}");
        assert_eq!(
            value["pdf"],
            json!({"status": "text", "pages": 2}),
            "{path}"
        );
    }
    let locked = fetch_text(&port, &tab, server.url("/locked.pdf")).await;
    assert_eq!(locked["text"], json!(""), "{locked}");
    assert_eq!(locked["pdf"]["status"], json!("encrypted"), "{locked}");
    assert!(
        locked["pdf"]["note"]
            .as_str()
            .is_some_and(|n| n.contains("screenshot")),
        "{locked}"
    );
    port.shutdown().await;
}

/// The read decision (a headful browser's PDF viewer; headless downloads PDFs instead), checked on its own.
mod read_decision {
    use super::super::ops_fetch::apply_pdf_read;
    use serde_json::{Value, json};

    fn page(text: &str) -> Value {
        json!({"url": "https://docs.example.test/q3", "title": "report.pdf", "text": text, "truncated": false})
    }

    #[test]
    fn a_pdf_tab_reads_the_documents_text_over_the_viewer_chrome() {
        let mut p = page("---");
        let fetched = json!({"ok": true, "contentType": "application/pdf", "text": super::CHROME_REPORT_TEXT, "truncated": false, "byteLength": 22031, "pdf": {"status": "text", "pages": 2}});
        apply_pdf_read(&mut p, true, Some(&fetched), 0, None);
        assert_eq!(p["text"], json!(super::CHROME_REPORT_TEXT));
        assert_eq!(p["contentType"], json!("application/pdf"));
    }

    #[test]
    fn b7_pdf_read_paginates_with_offset_and_max_chars() {
        let mut p = page("");
        let fetched = json!({"ok": true, "contentType": "application/pdf", "text": "0123456789abcdefghij", "truncated": false, "byteLength": 20, "pdf": {"status": "text", "pages": 1}});
        apply_pdf_read(&mut p, true, Some(&fetched), 0, Some(10));
        assert_eq!(p["text"], json!("0123456789"));
        assert_eq!(p["offset"], json!(0));
        assert_eq!(p["hasMore"], json!(true));
        assert_eq!(p["nextOffset"], json!(10));
        assert_eq!(p["truncated"], json!(true));

        let mut p2 = page("");
        apply_pdf_read(&mut p2, true, Some(&fetched), 10, Some(10));
        assert_eq!(p2["text"], json!("abcdefghij"));
        assert_eq!(p2["offset"], json!(10));
        assert_eq!(p2["hasMore"], json!(false));
        assert!(p2.get("nextOffset").is_none());
        assert_eq!(p2["truncated"], json!(false));
    }

    #[test]
    fn a_pdf_without_text_reads_as_the_fallback_with_its_note() {
        let mut p = page("1 / 3");
        let fetched = json!({"ok": true, "contentType": "application/pdf", "text": "", "truncated": false, "byteLength": 605, "pdf": {"status": "encrypted", "pages": 1, "note": "The PDF is encrypted; its text cannot be read. Use tab.screenshot() to view its pages."}});
        apply_pdf_read(&mut p, true, Some(&fetched), 0, Some(10_000));
        let text = p["text"].as_str().unwrap();
        assert!(
            text.contains("Size: 605 bytes") && text.contains("The PDF is encrypted"),
            "{text}"
        );
        assert_eq!(p["contentType"], json!("application/pdf"));
    }

    #[test]
    fn a_page_that_only_embeds_a_pdf_keeps_its_own_text() {
        let mut p = page("Welcome to the docs portal");
        let fetched =
            json!({"ok": true, "contentType": "text/html", "text": "Welcome", "truncated": false});
        apply_pdf_read(&mut p, true, Some(&fetched), 0, None);
        assert_eq!(p, page("Welcome to the docs portal"));
    }

    #[test]
    fn without_a_fetch_answer_only_a_wordless_pdf_tab_gets_the_fallback() {
        let mut words = page("Quarterly Report");
        apply_pdf_read(&mut words, true, None, 0, None);
        assert_eq!(words, page("Quarterly Report"));
        let mut stub = page("---");
        apply_pdf_read(&mut stub, true, None, 0, None);
        assert!(
            stub["text"]
                .as_str()
                .unwrap()
                .starts_with("Inline PDF document: report.pdf")
        );
        assert_eq!(stub["contentType"], json!("application/pdf"));
    }
}

/// An address without an extension names a PDF by the /pdf/ segment before the document's id. The page itself shows
/// no words, as in Chrome's viewer.
#[tokio::test]
async fn a_wordless_page_behind_a_pdf_segment_is_read_as_its_pdf() {
    let Some(port) = port_or_skip() else { return };
    let report = fixture_base64("chrome-report.pdf");
    let shown = Arc::new(std::sync::Mutex::new(std::collections::HashSet::new()));
    let server = Server::start(Arc::new(move |path: &str| {
        // The first request is the navigation, the next one the read's own.
        if shown.lock().unwrap().insert(path.to_owned()) {
            return (
                "text/html".to_owned(),
                Vec::new(),
                "<body></body>".to_owned(),
            );
        }
        let body = vec![(":body-base64".to_owned(), report.clone())];
        ("application/pdf".to_owned(), body, String::new())
    }))
    .await;
    for (path, is_pdf) in [
        ("/pdf/2401.01234v2", true),
        ("/PDF/2401.01234v2/", true),
        ("/files/q3.PDF", true),
        ("/pdf/", false),
        ("/pdf/tools/merge", false),
        ("/get?file=/pdf/1", false),
    ] {
        let tab = open(&port, &server.url(path)).await;
        let read = send(&port, json!({"op": "read_page", "tabRef": tab})).await;
        let read = ok_parts(read).1.unwrap();
        let expected = if is_pdf { CHROME_REPORT_TEXT } else { "" };
        assert_eq!(read["text"], expected, "{path}");
        ok_parts(send(&port, json!({"op": "close", "tabRef": tab})).await);
    }
    port.shutdown().await;
}
