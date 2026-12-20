//! pdf_text on the fixtures shared with apps/desktop (PdfText.ts reads the same files and answers the same text),
//! plus hostile and cut input.

use super::parse::{
    MAX_CMAP_ENTRIES, MAX_DECODED_BYTES, MAX_PARSED_BYTES, MAX_PARSED_NODES, MAX_STREAM_BYTES,
};
use super::{MAX_OPERATORS, PdfStatus, extract, extract_inner};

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
    let out = extract(&fixture("chrome-report.pdf"), false);
    assert_eq!(out.status, PdfStatus::Text);
    assert_eq!(out.text, CHROME_REPORT_TEXT);
    assert_eq!((out.pages, out.truncated), (2, false));
    assert_eq!(out.note(), None);
}

#[test]
fn structured_pdf_reads_object_streams_differences_kerning_inline_images_and_forms() {
    let out = extract(&fixture("structured.pdf"), false);
    assert_eq!(out.status, PdfStatus::Text);
    assert_eq!(out.text, STRUCTURED_TEXT);
    assert_eq!(out.pages, 1);
}

#[test]
fn encrypted_and_scanned_pdfs_answer_their_status_and_a_note() {
    let locked = extract(&fixture("encrypted.pdf"), false);
    assert_eq!(
        (locked.status, locked.text.as_str(), locked.pages),
        (PdfStatus::Encrypted, "", 1)
    );
    assert!(locked.note().is_some_and(|n| n.contains("encrypted")));
    let scanned = extract(&fixture("scanned.pdf"), false);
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
    let out = extract(cut, true);
    assert!(out.truncated);
    assert_ne!(out.status, PdfStatus::Encrypted);
    assert!(out.note().is_some());
}

#[test]
fn non_pdf_bytes_are_unreadable() {
    let out = extract(b"<html><body>not a pdf</body></html>", false);
    assert_eq!((out.status, out.pages), (PdfStatus::Unreadable, 0));
}

#[test]
fn hostile_input_stays_linear() {
    let cases = [
        format!(
            "%PDF-1.4\n1 0 obj << >> stream\n{}\nendstream\n%%EOF",
            "BT ".repeat(20_000)
        ),
        format!(
            "%PDF-1.4\n1 0 obj << >> stream\nBT {} ET\nendstream\n%%EOF",
            "<".repeat(20_000)
        ),
        format!("%PDF-1.4\n1 0 obj {}\nendobj\n%%EOF", "[".repeat(20_000)),
        format!(
            "%PDF-1.4\n1 0 obj << >> stream\nBT {} ET\nendstream\n%%EOF",
            "(".repeat(20_000)
        ),
    ];
    for case in cases {
        let (out, budget, _) = extract_inner(case.as_bytes(), false);
        assert!(
            budget.parsed <= case.len() * 4 + 1024 && budget.parsed <= MAX_PARSED_BYTES,
            "hostile input parsed bytes grew super-linearly: {budget:?}"
        );
        assert!(
            budget.nodes <= MAX_PARSED_NODES + 64,
            "hostile input node count exceeded cap: {budget:?}"
        );
        assert!(
            budget.operators <= case.len() * 2 + 1024 && budget.operators <= MAX_OPERATORS + 1,
            "hostile input operator count grew super-linearly: {budget:?}"
        );
        assert_ne!(out.status, PdfStatus::Text);
    }
}

#[test]
fn bare_content_stream_without_a_page_tree_still_reads() {
    let pdf = b"%PDF-1.4\n1 0 obj << /Length 44 >> stream\nBT /F1 12 Tf (Attention Is All You Need) Tj ET\nendstream endobj\n%%EOF";
    let out = extract(pdf, false);
    assert_eq!(
        (out.status, out.text.as_str()),
        (PdfStatus::Text, "Attention Is All You Need")
    );
}

#[test]
fn output_is_capped_on_a_char_boundary() {
    let run = "가".repeat(600_000);
    let mut pdf = b"%PDF-1.4\n1 0 obj << >> stream\nBT (".to_vec();
    pdf.extend_from_slice(run.as_bytes());
    pdf.extend_from_slice(b") Tj ET\nendstream\n%%EOF");
    let out = extract(&pdf, false);
    assert!(out.truncated);
    assert!(out.text.encode_utf16().count() <= super::MAX_TEXT_CHARS);
}

fn pdf_with(objects: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut out = b"%PDF-1.4\n".to_vec();
    for (num, body) in objects {
        out.extend_from_slice(format!("{num} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }
    out.extend_from_slice(b"trailer\n<< /Root 1 0 R >>\n%%EOF\n");
    out
}

fn stream(body: &[u8]) -> Vec<u8> {
    let mut out = format!("<< /Length {} >>\nstream\n", body.len()).into_bytes();
    out.extend_from_slice(body);
    out.extend_from_slice(b"\nendstream");
    out
}

#[test]
fn a_content_array_that_repeats_one_large_stream_stops_at_the_decoded_bytes_budget() {
    // A 1 MB comment: no text and no operators, so only the decoded-bytes budget can stop 200 reads of it.
    let mut big = b"%".to_vec();
    big.extend(std::iter::repeat_n(b'x', 1_000_000));
    let refs = vec!["5 0 R"; 200].join(" ");
    let pdf = pdf_with(&[
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
        (
            3,
            format!("<< /Type /Page /Parent 2 0 R /Contents [{refs}] >>").into_bytes(),
        ),
        (5, stream(&big)),
    ]);
    let (out, budget, _) = extract_inner(&pdf, false);
    assert!(out.truncated);
    assert!(
        budget.decoded <= MAX_DECODED_BYTES + MAX_STREAM_BYTES,
        "decoded bytes exceeded cap: {budget:?}"
    );
    assert!(
        budget.work <= 64,
        "stopped reading repeated 1 MB stream once decoded cap hit, spent work={}",
        budget.work
    );
}

#[test]
fn to_unicode_ranges_that_overwrite_the_same_codes_stop_at_the_mapping_budget() {
    let ranges = vec!["<0000> <FFFF> <0041>"; 1_000].join("\n");
    let cmap = format!(
        "begincmap\n1 begincodespacerange <0000> <FFFF> endcodespacerange\n1000 beginbfrange\n{ranges}\nendbfrange\nendcmap"
    );
    let pdf = pdf_with(&[
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
        (3, b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 4 0 R >> >> /Contents 6 0 R >>".to_vec()),
        (4, b"<< /Type /Font /Subtype /Type0 /Encoding /Identity-H /ToUnicode 5 0 R >>".to_vec()),
        (5, stream(cmap.as_bytes())),
        (6, stream(b"BT /F1 12 Tf <0001> Tj ET")),
    ]);
    let (out, budget, _) = extract_inner(&pdf, false);
    assert!(out.truncated);
    assert_eq!(
        budget.cmap_entries,
        MAX_CMAP_ENTRIES + 1,
        "overwriting bfrange entries must stop immediately at MAX_CMAP_ENTRIES: {budget:?}"
    );
}

#[test]
fn many_codespace_ranges_and_a_long_shown_string_stay_within_bounded_work() {
    let spaces: Vec<String> = (0..50_000u32)
        .map(|i| {
            let code = 0x1000_0000 + i * 2;
            format!("<{code:08X}> <{code:08X}>")
        })
        .collect();
    let cmap = format!(
        "begincmap\n50000 begincodespacerange\n{}\nendcodespacerange\n1 beginbfchar <0041> <0041> endbfchar\nendcmap",
        spaces.join("\n")
    );
    let content = format!("BT /F1 12 Tf <{}> Tj ET", "00".repeat(400_000));
    let pdf = pdf_with(&[
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
        (3, b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 4 0 R >> >> /Contents 6 0 R >>".to_vec()),
        (4, b"<< /Type /Font /Subtype /Type0 /Encoding /Identity-H /ToUnicode 5 0 R >>".to_vec()),
        (5, stream(cmap.as_bytes())),
        (6, stream(content.as_bytes())),
    ]);
    let (_, budget, _) = extract_inner(&pdf, false);
    assert!(
        budget.cmap_entries <= 50_002,
        "50k codespace ranges + 1 bfchar must stay bounded: {budget:?}"
    );
    assert!(
        budget.operators <= 400_064 && budget.operators <= MAX_OPERATORS + 1,
        "long shown string decoding must stay linear in bytes: {budget:?}"
    );
}

#[test]
fn a_large_raw_stream_referenced_many_times_stops_at_the_budget_without_re_reading_it() {
    let mut raw = b"%".to_vec();
    raw.extend(std::iter::repeat_n(b'x', 2_000_000));
    let refs = vec!["5 0 R"; 300_000].join(" ");
    let pdf = pdf_with(&[
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
        (
            3,
            format!("<< /Type /Page /Parent 2 0 R /Contents [{refs}] >>").into_bytes(),
        ),
        (5, stream(&raw)),
    ]);
    let (out, budget, _) = extract_inner(&pdf, false);
    assert!(out.truncated);
    assert!(
        budget.decoded <= MAX_DECODED_BYTES + MAX_STREAM_BYTES,
        "decoded bytes exceeded cap: {budget:?}"
    );
    assert!(
        budget.work <= 64,
        "must stop after hitting decoded-bytes cap rather than walking 300k refs: {budget:?}"
    );
}

fn mapped_pdf(cmap: &str, content: &[u8]) -> Vec<u8> {
    pdf_with(&[
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
        (3, b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 4 0 R >> >> /Contents 6 0 R >>".to_vec()),
        (4, b"<< /Type /Font /Subtype /Type0 /Encoding /Identity-H /ToUnicode 5 0 R >>".to_vec()),
        (5, stream(cmap.as_bytes())),
        (6, stream(content)),
    ])
}

#[test]
fn a_cmap_range_whose_destination_is_very_long_is_not_expanded_into_every_code() {
    let dst = "0041".repeat(4_000);
    let cmap = format!(
        "begincmap\n1 begincodespacerange <0000> <FFFF> endcodespacerange\n1 beginbfrange\n<0000> <FFFF> <{dst}>\nendbfrange\nendcmap"
    );
    let (out, budget, _) = extract_inner(&mapped_pdf(&cmap, b"BT /F1 12 Tf <0001> Tj ET"), false);
    assert!(out.truncated);
    assert!(
        budget.cmap_entries <= 10,
        "overlong bfrange destination must not expand 65k entries: {budget:?}"
    );
}

#[test]
fn a_mapped_string_shown_many_times_stops_at_the_output_cap_while_it_is_decoded() {
    let dst = "0041".repeat(250);
    let cmap = format!(
        "begincmap\n1 begincodespacerange <0000> <FFFF> endcodespacerange\n1 beginbfchar\n<0001> <{dst}>\nendbfchar\nendcmap"
    );
    let mut content = b"BT /F1 12 Tf (".to_vec();
    for _ in 0..1_500_000 {
        content.extend_from_slice(&[0, 1]);
    }
    content.extend_from_slice(b") Tj ET");
    let (out, budget, _) = extract_inner(&mapped_pdf(&cmap, &content), false);
    assert!(out.truncated);
    assert!(out.text.encode_utf16().count() <= super::MAX_TEXT_CHARS);
    assert!(
        budget.operators <= super::MAX_TEXT_CHARS / 200 + 64,
        "must stop decoding once output cap is reached: {budget:?}"
    );
}

#[test]
fn a_cid_width_range_with_an_absurd_cid_finishes() {
    let pdf = pdf_with(&[
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
        (3, b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 4 0 R >> >> /Contents 6 0 R >>".to_vec()),
        (4, b"<< /Type /Font /Subtype /Type0 /Encoding /Identity-H /DescendantFonts [5 0 R] >>".to_vec()),
        (5, b"<< /Type /Font /Subtype /CIDFontType2 /W [100000000000000000000 100000000000000000000 500] >>".to_vec()),
        (6, stream(b"BT /F1 12 Tf <0001> Tj ET")),
    ]);
    let (_, budget, _) = extract_inner(&pdf, false);
    assert!(
        budget.cmap_entries <= 16,
        "absurd CID width range must exit without spinning: {budget:?}"
    );
}

#[test]
fn a_simple_font_whose_glyph_names_expand_to_many_units_stops_at_the_output_cap() {
    let name = format!("uni{}", "0041".repeat(63));
    let mut content = b"BT /F1 12 Tf (".to_vec();
    content.extend(std::iter::repeat_n(1u8, 3_000_000));
    content.extend_from_slice(b") Tj ET");
    let pdf = pdf_with(&[
        (1, b"<< /Type /Catalog /Pages 2 0 R >>".to_vec()),
        (2, b"<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_vec()),
        (3, b"<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 4 0 R >> >> /Contents 6 0 R >>".to_vec()),
        (4, format!("<< /Type /Font /Subtype /Type1 /Encoding << /Differences [1 /{name}] >> >>").into_bytes()),
        (6, stream(&content)),
    ]);
    let out = extract(&pdf, false);
    assert!(out.truncated);
    assert!(out.text.encode_utf16().count() <= super::MAX_TEXT_CHARS);
}
