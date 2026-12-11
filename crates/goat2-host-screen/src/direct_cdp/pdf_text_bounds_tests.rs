//! Review round 5: every structure of a hostile PDF is read in bounded time and memory (4 MiB inputs), in the Rust
//! copy; apps/desktop/src/screen/PdfTextBounds.test.ts checks the TypeScript copy alike.

use super::extract;
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(3);

fn pdf(body: &str) -> Vec<u8> {
    format!("%PDF-1.4\n{body}\n%%EOF\n").into_bytes()
}

fn timed(pdf: &[u8]) -> (Duration, bool) {
    let started = Instant::now();
    let out = extract(pdf, false);
    (started.elapsed(), out.truncated)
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
    let (took, _) = timed(&pdf(&body));
    assert!(took < LIMIT, "{took:?}");
}

#[test]
fn objects_that_fail_to_parse_are_not_re_parsed_from_every_header_inside_them() {
    let body: String = (1..=30_000).map(|i| format!("{i} 0 obj << /A (")).collect();
    let (took, _) = timed(&pdf(&body));
    assert!(took < LIMIT, "{took:?}");
}

#[test]
fn trailer_keywords_inside_a_string_are_not_each_parsed_to_the_end() {
    let (took, _) = timed(&pdf(&format!(
        "1 0 obj ({}",
        "trailer<</A (".repeat(30_000)
    )));
    assert!(took < LIMIT, "{took:?}");
}

#[test]
fn a_long_run_of_digits_does_not_make_the_object_scan_backtrack() {
    let (took, _) = timed(&pdf(&format!("{} x", "1".repeat(200_000))));
    assert!(took < LIMIT, "{took:?}");
}

#[test]
fn a_dictionary_with_many_keys_is_read_in_linear_time() {
    let keys = (0..200_000)
        .map(|i| format!("/K{i} 1"))
        .collect::<Vec<_>>()
        .join(" ");
    let (took, _) = timed(&pdf(&format!("1 0 obj << {keys} >>\nendobj")));
    assert!(took < LIMIT, "{took:?}");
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
    let (took, _) = timed(&pdf(&body));
    assert!(took < LIMIT, "{took:?}");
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
    let (took, truncated) = timed(&pdf(&body));
    assert!(took < LIMIT, "{took:?}");
    assert!(truncated);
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
    let (took, _) = timed(&pdf(&body));
    assert!(took < LIMIT, "{took:?}");
}
