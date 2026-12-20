//! Review round 5: every structure of a hostile PDF is read in bounded time and memory (4 MiB inputs), in the Rust
//! copy; apps/desktop/src/screen/PdfTextBounds.test.ts checks the TypeScript copy alike.

use super::parse::{
    Budget, Doc, MAX_CMAP_ENTRIES, MAX_DECODED_BYTES, MAX_INPUT_BYTES, MAX_PARSED_BYTES,
    MAX_PARSED_NODES, MAX_STREAM_BYTES, MAX_WORK, Pv,
};
use super::{MAX_OPERATORS, PdfStatus, PdfText, extract_inner};

fn pdf(body: &str) -> Vec<u8> {
    format!("%PDF-1.4\n{body}\n%%EOF\n").into_bytes()
}

fn bounded(pdf: &[u8]) -> (PdfText, Budget) {
    let (out, budget, _) = extract_inner(pdf, false);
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
    let (out, budget, pages_visited) = extract_inner(&pdf(&body), false);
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
