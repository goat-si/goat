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
