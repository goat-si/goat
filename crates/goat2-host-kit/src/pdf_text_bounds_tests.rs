//! Review round 5: every structure of a hostile PDF is read in bounded time and memory (4 MiB inputs), in the Rust
//! copy; apps/desktop/src/screen/PdfTextBounds.test.ts checks the TypeScript copy alike.

use super::parse::{
    Budget, Doc, MAX_CMAP_ENTRIES, MAX_DECODED_BYTES, MAX_PARSED_BYTES, MAX_PARSED_NODES,
    MAX_STREAM_BYTES, MAX_WORK, Pv,
};
use super::{MAX_OPERATORS, PdfStatus, PdfText, extract, extract_inner};

const MAX_INPUT_BYTES: usize = 4 * 1024 * 1024;

fn pdf(body: &str) -> Vec<u8> {
    format!("%PDF-1.4\n{body}\n%%EOF\n").into_bytes()
}

fn bounded(pdf: &[u8]) -> (PdfText, Budget) {
    let (out, budget, _) = extract_inner(pdf, false, MAX_INPUT_BYTES);
    assert!(
        budget.parsed <= MAX_PARSED_BYTES + MAX_INPUT_BYTES,
        "parsed bytes exceeded cap: {budget:?}"
    );
    assert!(
        budget.nodes <= MAX_PARSED_NODES + 64,
        "parsed nodes exceeded cap: {budget:?}"
    );
    assert!(
        budget.decoded <= MAX_DECODED_BYTES + MAX_STREAM_BYTES,
        "decoded bytes exceeded cap: {budget:?}"
    );
    // Each font / page loop checks the cap once per entry before bailing out, so overshoot is at
    // most O(number of fonts/objects), orders of magnitude below the quadratic product.
    assert!(
        budget.cmap_entries <= MAX_CMAP_ENTRIES + 10_000,
        "cmap entries exceeded cap: {budget:?}"
    );
    assert!(
        budget.work <= MAX_WORK + 10_000,
        "work visits exceeded cap: {budget:?}"
    );
    assert!(
        budget.operators <= MAX_OPERATORS + 64,
        "operators exceeded cap: {budget:?}"
    );
    (out, budget)
}

#[test]
fn object_stream_entries_that_alias_one_offset_are_parsed_once() {
    let head = (0..5_000)
        .map(|i| format!("{} 0", 100 + i))
        .collect::<Vec<_>>()
        .join(" ")
        + "\n";
    let data = format!("{head}[{}]", "1 ".repeat(400_000));
    let body = format!(
        "7 0 obj\n<< /Type /ObjStm /N 5000 /First {} /Length {} >>\nstream\n{data}\nendstream\nendobj",
        head.len(),
        data.len()
    );
    let (_, budget) = bounded(&pdf(&body));
    assert!(
        budget.nodes <= 400_500,
        "aliased entries must be parsed once: {budget:?}"
    );
}

#[test]
fn objects_that_fail_to_parse_are_not_re_parsed_from_every_header_inside_them() {
    let body: String = (1..=30_000).map(|i| format!("{i} 0 obj << /A (")).collect();
    let raw = pdf(&body);
    let (out, budget) = bounded(&raw);
    assert!(out.truncated);
    assert!(
        budget.parsed <= MAX_PARSED_BYTES,
        "failed objects must stop at MAX_PARSED_BYTES: {budget:?}"
    );
}

#[test]
fn trailer_keywords_inside_a_string_are_not_each_parsed_to_the_end() {
    let raw = pdf(&format!("1 0 obj ({}", "trailer<</A (".repeat(30_000)));
    let (out, budget) = bounded(&raw);
    assert!(out.truncated);
    assert!(
        budget.parsed <= MAX_PARSED_BYTES,
        "trailer keywords inside strings must stop at MAX_PARSED_BYTES: {budget:?}"
    );
}

#[test]
fn a_long_run_of_digits_does_not_make_the_object_scan_backtrack() {
    let raw = pdf(&format!("{} x", "1".repeat(200_000)));
    let (_, budget) = bounded(&raw);
    assert!(
        budget.parsed <= raw.len() * 2 + 1024,
        "long digit run must stay linear: {budget:?}"
    );
}

#[test]
fn a_dictionary_with_many_keys_is_read_in_linear_time() {
    let keys = (0..200_000)
        .map(|i| format!("/K{i} 1"))
        .collect::<Vec<_>>()
        .join(" ");
    let raw = pdf(&format!("1 0 obj << {keys} >>\nendobj"));
    let (_, budget) = bounded(&raw);
    assert!(
        budget.nodes <= 400_500,
        "dictionary parse must stay linear in key count: {budget:?}"
    );
}

#[test]
fn pages_that_inherit_one_large_resource_dictionary_do_not_copy_it_per_page() {
    let fonts = (0..100_000)
        .map(|i| format!("/F{i} 9 0 R"))
        .collect::<Vec<_>>()
        .join(" ");
    let kids = vec!["3 0 R"; 1_000].join(" ");
    let body = [
        "1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj".to_owned(),
        format!("2 0 obj << /Type /Pages /Resources << /Font << {fonts} >> >> /Kids [{kids}] /Count 1000 >> endobj"),
        "3 0 obj << /Type /Page /Parent 2 0 R /Contents 4 0 R >> endobj".to_owned(),
        "4 0 obj << /Length 22 >>\nstream\nBT /F5 1 Tf (x) Tj ET\nendstream\nendobj".to_owned(),
        "9 0 obj << /Type /Font /Subtype /Type1 >> endobj".to_owned(),
    ]
    .join("\n");
    let (_, budget) = bounded(&pdf(&body));
    assert!(
        budget.nodes <= 250_000,
        "inherited resource dict must be shared, not re-parsed per page: {budget:?}"
    );
}

#[test]
fn an_ascii85_stage_that_expands_past_the_stream_cap_stops_there() {
    let data = format!("{}~>", "z".repeat(3_000_000));
    let body = [
        "1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj".to_owned(),
        "2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj".to_owned(),
        "3 0 obj << /Type /Page /Parent 2 0 R /Contents 4 0 R >> endobj".to_owned(),
        format!(
            "4 0 obj << /Filter /ASCII85Decode /Length {} >>\nstream\n{data}\nendstream\nendobj",
            data.len()
        ),
    ]
    .join("\n");
    let (out, budget) = bounded(&pdf(&body));
    assert!(out.truncated);
    assert!(
        budget.decoded <= MAX_STREAM_BYTES + 16,
        "ASCII85 expansion must stop at MAX_STREAM_BYTES: {budget:?}"
    );
}

#[test]
fn one_differences_array_shared_by_many_fonts_is_not_walked_once_per_font() {
    let names = vec!["/a"; 100_000].join(" ");
    let fonts = (0..3_000)
        .map(|i| format!("/F{i} {} 0 R", 10 + i))
        .collect::<Vec<_>>()
        .join(" ");
    let shows = (0..3_000)
        .map(|i| format!("/F{i} 1 Tf (x) Tj"))
        .collect::<Vec<_>>()
        .join(" ");
    let objects = (0..3_000)
        .map(|i| {
            format!(
                "{} 0 obj << /Type /Font /Subtype /Type1 /Encoding 9 0 R >> endobj",
                10 + i
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let content = format!("BT {shows} ET");
    let body = [
        "1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj".to_owned(),
        "2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj".to_owned(),
        format!("3 0 obj << /Type /Page /Parent 2 0 R /Resources << /Font << {fonts} >> >> /Contents 4 0 R >> endobj"),
        format!("4 0 obj << /Length {} >>\nstream\n{content}\nendstream\nendobj", content.len()),
        format!("9 0 obj << /Differences [1 {names}] >> endobj"),
        objects,
    ]
    .join("\n");
    let (_, budget) = bounded(&pdf(&body));
    assert!(
        budget.truncated,
        "shared /Differences array must stop at mapping budget: {budget:?}"
    );
}

// Review round 6: shared page-tree arrays, content arrays and filter arrays are work per visit, and parsing keeps a
// bounded number of values however often one region is re-parsed.

#[test]
fn a_kids_array_shared_by_many_page_tree_nodes_is_not_walked_once_per_node() {
    let nodes = (0..1_000)
        .map(|i| format!("{} 0 obj << /Type /Pages /Kids 5 0 R >> endobj", 10 + i))
        .collect::<Vec<_>>()
        .join("\n");
    let refs = (0..1_000)
        .map(|i| format!("{} 0 R", 10 + i))
        .collect::<Vec<_>>()
        .join(" ");
    let body = [
        "1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj".to_owned(),
        format!("2 0 obj << /Type /Pages /Kids [{refs}] >> endobj"),
        format!("5 0 obj [{}] endobj", "6 0 R ".repeat(600_000)),
        nodes,
    ]
    .join("\n");
    let (out, budget) = bounded(&pdf(&body));
    assert!(out.truncated);
    assert!(
        budget.work <= MAX_WORK + 1_000,
        "shared Kids walk must stop at MAX_WORK: {budget:?}"
    );
}

#[test]
fn pages_that_share_one_large_contents_array_of_references_leading_nowhere_stop_at_the_work_budget()
{
    let pages = (0..1_000)
        .map(|i| format!("{} 0 obj << /Type /Page /Contents 5 0 R >> endobj", 10 + i))
        .collect::<Vec<_>>()
        .join("\n");
    let refs = (0..1_000)
        .map(|i| format!("{} 0 R", 10 + i))
        .collect::<Vec<_>>()
        .join(" ");
    let body = [
        "1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj".to_owned(),
        format!("2 0 obj << /Type /Pages /Kids [{refs}] >> endobj"),
        format!("5 0 obj [{}] endobj", "9 0 R ".repeat(100_000)),
        // Each reference follows a chain of 16 references that ends in a number, not a stream.
        (0..16)
            .map(|i| {
                let num = if i == 0 { 9 } else { 2000 + i };
                let next = if i == 15 {
                    "1".to_owned()
                } else {
                    format!("{} 0 R", 2001 + i)
                };
                format!("{num} 0 obj {next} endobj")
            })
            .collect::<Vec<_>>()
            .join("\n"),
        pages,
    ]
    .join("\n");
    let (out, budget, pages_visited) = extract_inner(&pdf(&body), false, MAX_INPUT_BYTES);
    assert!(out.truncated);
    assert_eq!(out.pages, 1_000);
    assert_eq!(out.status, PdfStatus::NoText);
    assert_eq!(
        budget.work,
        MAX_WORK + 1,
        "must stop immediately at MAX_WORK ({MAX_WORK}), spent {}",
        budget.work
    );
    assert_eq!(
        pages_visited, 10,
        "must stop on page 10 of 1000 instead of walking all pages: {pages_visited}"
    );
}

#[test]
fn an_empty_stream_with_a_large_shared_filter_array_is_not_re_filtered_per_reference() {
    let body = [
        "1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj".to_owned(),
        "2 0 obj << /Type /Pages /Kids [3 0 R] >> endobj".to_owned(),
        "3 0 obj << /Type /Page /Contents 5 0 R >> endobj".to_owned(),
        format!("5 0 obj [{}] endobj", "6 0 R ".repeat(2_000)),
        "6 0 obj << /Filter 7 0 R /Length 0 >>\nstream\n\nendstream\nendobj".to_owned(),
        format!("7 0 obj [{}] endobj", "/AHx ".repeat(100_000)),
    ]
    .join("\n");
    let (out, budget) = bounded(&pdf(&body));
    assert!(out.truncated);
    assert!(
        budget.work <= MAX_WORK + 2_000,
        "shared filter array must stop at MAX_WORK: {budget:?}"
    );
}

/// Values the loaded document holds, nested ones included.
fn retained_values(bytes: &[u8]) -> usize {
    let mut doc = Doc::new(bytes);
    let mut extra = Vec::new();
    doc.load(&mut extra);
    let mut stack: Vec<&Pv> = doc.objects.values().map(|o| &o.value).collect();
    let mut count = 0usize;
    while let Some(v) = stack.pop() {
        count += 1;
        match v {
            Pv::Arr(items) => stack.extend(items.iter()),
            Pv::Dict(d) => stack.extend(d.values()),
            _ => {}
        }
    }
    count
}

#[test]
fn object_stream_offsets_into_whitespace_before_one_large_array_keep_at_most_a_million_parsed_values()
 {
    let head = (0..200)
        .map(|i| format!("{} {i}", 100 + i))
        .collect::<Vec<_>>()
        .join(" ")
        + "\n";
    let data = format!("{head}{}[{}]", " ".repeat(200), "1 ".repeat(1_800_000));
    let body = format!(
        "7 0 obj\n<< /Type /ObjStm /N 200 /First {} /Length {} >>\nstream\n{data}\nendstream\nendobj",
        head.len(),
        data.len()
    );
    let count = retained_values(&pdf(&body));
    // A million values is the per-document parse budget: about 64 MiB here.
    assert!(count <= 1_000_000, "{count}");
}

#[test]
fn one_w_array_of_empty_width_lists_shared_by_many_composite_fonts_is_not_walked_once_per_font() {
    let fonts = (0..2_000)
        .map(|i| format!("/F{i} {} 0 R", 10 + i))
        .collect::<Vec<_>>()
        .join(" ");
    let shows = (0..2_000)
        .map(|i| format!("/F{i} 1 Tf <0001> Tj"))
        .collect::<Vec<_>>()
        .join(" ");
    let objects = (0..2_000)
        .map(|i| {
            format!(
                "{} 0 obj << /Type /Font /Subtype /Type0 /Encoding /Identity-H /DescendantFonts [8 0 R] >> endobj",
                10 + i
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let content = format!("BT {shows} ET");
    let body = [
        "1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj".to_owned(),
        "2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj".to_owned(),
        format!("3 0 obj << /Type /Page /Parent 2 0 R /Resources << /Font << {fonts} >> >> /Contents 4 0 R >> endobj"),
        format!("4 0 obj << /Length {} >>\nstream\n{content}\nendstream\nendobj", content.len()),
        "8 0 obj << /Type /Font /Subtype /CIDFontType2 /W 9 0 R >> endobj".to_owned(),
        format!("9 0 obj [{}] endobj", "0 [] ".repeat(450_000)),
        objects,
    ]
    .join("\n");
    let (_, budget) = bounded(&pdf(&body));
    assert!(
        budget.truncated,
        "shared /W empty width lists must stop at mapping budget: {budget:?}"
    );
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
        let (out, budget, _) = extract_inner(case.as_bytes(), false, MAX_INPUT_BYTES);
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
    let cut = extract(pdf, false, 9);
    assert!(cut.truncated && cut.text.is_empty());
    let out = extract(pdf, false, pdf.len());
    assert!(!out.truncated);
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
    let out = extract(&pdf, false, MAX_INPUT_BYTES);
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
    let (out, budget, _) = extract_inner(&pdf, false, MAX_INPUT_BYTES);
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
    let (out, budget, _) = extract_inner(&pdf, false, MAX_INPUT_BYTES);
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
    let (_, budget, _) = extract_inner(&pdf, false, MAX_INPUT_BYTES);
    assert!(
        budget.cmap_entries <= 50_002,
        "50k codespace ranges + 1 bfchar must stay bounded: {budget:?}"
    );
    assert!(
        budget.operators <= 400_064,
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
    let (out, budget, _) = extract_inner(&pdf, false, MAX_INPUT_BYTES);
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
    let (out, budget, _) = extract_inner(
        &mapped_pdf(&cmap, b"BT /F1 12 Tf <0001> Tj ET"),
        false,
        MAX_INPUT_BYTES,
    );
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
    let (out, budget, _) = extract_inner(&mapped_pdf(&cmap, &content), false, MAX_INPUT_BYTES);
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
    let (_, budget, _) = extract_inner(&pdf, false, MAX_INPUT_BYTES);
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
    let out = extract(&pdf, false, MAX_INPUT_BYTES);
    assert!(out.truncated);
    assert!(out.text.encode_utf16().count() <= super::MAX_TEXT_CHARS);
}
