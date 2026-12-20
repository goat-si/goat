//! Adversarial input: every case must stay linear. The inputs are 100-200 KB, so a quadratic path
//! would take minutes; the bounds are generous for debug builds on a loaded machine.

use goat2_client_markdown::{MarkdownStream, NodeKind, parse};
use std::time::{Duration, Instant};

const BOUND: Duration = Duration::from_secs(8);

fn timed(name: &str, doc: &str) {
    let start = Instant::now();
    let blocks = parse(doc);
    let took = start.elapsed();
    assert!(!blocks.is_empty() || doc.trim().is_empty(), "{name}");
    assert!(took < BOUND, "{name}: {} bytes took {took:?}", doc.len());
}

#[test]
fn inline_storms_are_linear() {
    let n = 50_000;
    let cases: Vec<(&str, String)> = vec![
        ("star nest", "*a **a ".repeat(n / 4)),
        ("underscores", "_a __a ".repeat(n / 4)),
        ("stars", "*".repeat(4 * n)),
        (
            "strong openers",
            "**a ".repeat(n / 2) + &"a** ".repeat(n / 2),
        ),
        ("tildes", "~~a ".repeat(n / 2)),
        ("open brackets", "[".repeat(2 * n) + &"]".repeat(2 * n)),
        ("link openers", "[a](".repeat(n / 2)),
        ("angle destinations", "[a](<".repeat(n / 2)),
        ("titles", "[a](x \"".repeat(n / 3)),
        ("paren titles", "[a](x (".repeat(n / 3)),
        ("nested images", "![".repeat(n / 2) + &"](x)".repeat(n / 2)),
        (
            "links after brackets",
            "[".repeat(n) + &"[a](b) ".repeat(n / 4),
        ),
        ("backtick runs", "BTaBTBTbBTBTBTc".repeat(n / 6)),
        ("escaped backticks", "\\BT".repeat(n)),
        ("lone backticks", "BT ".repeat(2 * n)),
        ("ampersands", "&".repeat(4 * n)),
        ("numeric entities", "&#".repeat(2 * n)),
        ("angles", "<".repeat(4 * n)),
        ("angle words", "<a".repeat(2 * n)),
        ("www", "www.".repeat(n)),
        ("url parens", "http://a.b/".to_string() + &")".repeat(4 * n)),
        ("url entities", "http://a.b/".to_string() + &"&x;".repeat(n)),
        ("autolink letters", "h w g ".repeat(n / 2)),
        ("mixed", "*_~[BT<&!]".repeat(n / 4)),
    ];
    for (name, doc) in cases {
        timed(name, &doc.replace("BT", "\x60"));
    }
}

#[test]
fn block_storms_are_linear() {
    let n = 20_000;
    let cases: Vec<(&str, String)> = vec![
        ("deep quotes", format!("{}x\n", "> ".repeat(n))),
        (
            "deep quote lines",
            format!("{}x\n", ">".repeat(200)).repeat(n / 20),
        ),
        ("deep lists", format!("{}x\n", "- ".repeat(n))),
        ("deep ordered", format!("{}x\n", "1. ".repeat(n / 2))),
        ("list lines", "- a\n  - b\n".repeat(n)),
        ("blank items", "-\n".repeat(n)),
        ("fence lines", "BTBTBT\n".repeat(n)),
        (
            "table rows",
            format!(
                "|{}\n|{}\n{}",
                " a |".repeat(500),
                " - |".repeat(500),
                "x\n".repeat(n)
            ),
        ),
        ("headings", "# h\n".repeat(n)),
        ("setext", "a\n=\n".repeat(n)),
        ("tabs", "\t-\t>\tx\n".repeat(n)),
        ("crlf", "a\r\n\r\n".repeat(n)),
    ];
    for (name, doc) in cases {
        timed(name, &doc.replace("BT", "\x60"));
    }
}

#[test]
fn short_rows_are_not_padded() {
    let doc = format!(
        "|{}\n|{}\n{}",
        " a |".repeat(32),
        " - |".repeat(32),
        "x\n".repeat(60)
    );
    let blocks = parse(&doc);
    let NodeKind::Table { header, rows, .. } = &blocks[0].nodes[0].kind else {
        panic!()
    };
    assert_eq!(header.len(), 32);
    assert_eq!(rows.len(), 60);
    assert!(
        rows.iter().all(|r| r.len() == 1),
        "rows keep their own cells"
    );

    // Oversized 1000x1000 table degrades safely to a paragraph in linear time.
    let huge = format!(
        "|{}\n|{}\n{}",
        " a |".repeat(1000),
        " - |".repeat(1000),
        "x\n".repeat(1000)
    );
    let huge_blocks = parse(&huge);
    assert!(matches!(
        huge_blocks[0].nodes[0].kind,
        NodeKind::Paragraph { .. }
    ));
}

/// One open block of 200 KB pushed a byte at a time and drained every `drain_every` bytes (a frame).
/// Pushes are O(byte); a drain re-renders the open block, so a frame costs O(open block).
fn stream_bytes(doc: &str, drain_every: usize) -> Duration {
    let start = Instant::now();
    let mut stream = MarkdownStream::new();
    for (i, c) in doc.char_indices() {
        stream.push(&doc[i..i + c.len_utf8()]);
        if i % drain_every == 0 {
            let _ = stream.drain();
        }
    }
    let _ = stream.finish();
    assert_eq!(stream.stats().bytes_fed, doc.len() as u64);
    start.elapsed()
}

#[test]
fn long_open_blocks_stream_in_linear_time() {
    let line = "let value = compute(\"가나다\", 42); // 😀\n";
    let fence =
        format!("BTBTBTrust\n{}", line.repeat(200 * 1024 / line.len())).replace("BT", "\x60");
    let took = stream_bytes(&fence, 512);
    assert!(took < BOUND, "200 KB open fence took {took:?}");
    let words = "word **bold** 한글 [link](https://a.b) ";
    let paragraph = words.repeat(200 * 1024 / words.len());
    // Inline syntax can span a whole paragraph, so each drain parses all of it: drain per 4 KB here.
    let took = stream_bytes(&paragraph, 4096);
    assert!(took < BOUND, "200 KB open paragraph took {took:?}");
}
