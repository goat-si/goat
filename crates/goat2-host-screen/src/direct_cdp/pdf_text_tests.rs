//! pdf_text on the fixtures shared with apps/desktop (PdfText.ts reads the same files and answers the same text),
//! plus cut input.

use super::ops_fetch::MAX_FETCH_PDF_BYTES;
use goat2_host_kit::pdf_text::{PdfStatus, extract};

const CHROME_REPORT_TEXT: &str = "Quarterly Report\nRevenue grew 12% to $4.2 million in the third quarter.\n분기 매출이 증가했습니다.\nPage one ends here.\n\nSecond Page\nOperating costs fell by 3%.";
const STRUCTURED_TEXT: &str = "Invoice #2041\nAmount due: 1,250.00 EUR\nfinal notice \u{2192} paid\nSigned by the treasurer\nThe end";

fn fixture(name: &str) -> Vec<u8> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("src/direct_cdp/testdata/pdf")
        .join(name);
    std::fs::read(path).unwrap()
}

#[test]
fn chrome_printed_pdf_reads_as_its_text() {
    let out = extract(&fixture("chrome-report.pdf"), false, MAX_FETCH_PDF_BYTES);
    assert_eq!(out.status, PdfStatus::Text);
    assert_eq!(out.text, CHROME_REPORT_TEXT);
    assert_eq!((out.pages, out.truncated), (2, false));
    assert_eq!(out.note(), None);
}

#[test]
fn structured_pdf_reads_object_streams_differences_kerning_inline_images_and_forms() {
    let out = extract(&fixture("structured.pdf"), false, MAX_FETCH_PDF_BYTES);
    assert_eq!(out.status, PdfStatus::Text);
    assert_eq!(out.text, STRUCTURED_TEXT);
    assert_eq!(out.pages, 1);
}

#[test]
fn encrypted_and_scanned_pdfs_answer_their_status_and_a_note() {
    let locked = extract(&fixture("encrypted.pdf"), false, MAX_FETCH_PDF_BYTES);
    assert_eq!(
        (locked.status, locked.text.as_str(), locked.pages),
        (PdfStatus::Encrypted, "", 1)
    );
    assert!(locked.note().is_some_and(|n| n.contains("encrypted")));
    let scanned = extract(&fixture("scanned.pdf"), false, MAX_FETCH_PDF_BYTES);
    assert_eq!(
        (scanned.status, scanned.text.as_str(), scanned.pages),
        (PdfStatus::NoText, "", 2)
    );
    assert!(scanned.note().is_some_and(|n| n.contains("no text layer")));
    assert_eq!(
        scanned.info(),
        serde_json::json!({"status": "no_text", "pages": 2, "note": scanned.note().unwrap()})
    );
}

#[test]
fn a_cut_download_answers_what_was_read_and_says_it_was_cut() {
    let whole = fixture("chrome-report.pdf");
    let cut = &whole[..whole.len() * 6 / 10];
    let out = extract(cut, true, MAX_FETCH_PDF_BYTES);
    assert!(out.truncated);
    assert_ne!(out.status, PdfStatus::Encrypted);
    assert!(out.note().is_some());
}

#[test]
fn non_pdf_bytes_are_unreadable() {
    let out = extract(
        b"<html><body>not a pdf</body></html>",
        false,
        MAX_FETCH_PDF_BYTES,
    );
    assert_eq!((out.status, out.pages), (PdfStatus::Unreadable, 0));
}
