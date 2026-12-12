//! Block structure: CommonMark and GFM cases, including the A-gate counterexamples.

mod support;

use goat2_client_markdown::{MAX_NESTING, parse};
use support::outline;

fn check(doc: &str, want: &str) {
    let got = outline(&parse(doc));
    assert_eq!(got.trim_end(), want.trim_end(), "doc: {doc:?}\n{got}");
}

#[test]
fn headings() {
    check(
        "# a\n## b ##\n###### c\n####### d\n#5 e\n#\n",
        "h1 a\nh2 b\nh6 c\np ####### d/#5 e\nh1",
    );
    check("Foo\n===\n\nBar\n---\n", "h1 Foo\nh2 Bar");
    check("Foo\nbar\n---\n", "h2 Foo/bar");
    // A lazy line is never a setext underline.
    check("> Foo\n---\n", "quote\n  p Foo\nhr");
    check("- Foo\n---\n", "ul -\n  li\n    p Foo\nhr");
}

#[test]
fn thematic_breaks() {
    check("***\n- - -\n__ _\n", "hr\nhr\nhr");
    check("a\n***\nb\n", "p a\nhr\np b");
    check("--\n", "p --");
}

#[test]
fn fenced_code() {
    check(
        "```rust title\nfn a() {}\n\n  x\n```\n",
        "code [rust title] \"fn a() {}\\n\\n  x\"",
    );
    check("~~~\na\n~~~~~\n", "code [] \"a\"");
    check("````\na\n```\nb\n`````\n", "code [] \"a\\n```\\nb\"");
    check("```\nnever closed\n", "code(open) [] \"never closed\"");
    check("  ```\n    a\n  b\n  ```\n", "code [] \"  a\\nb\"");
    // A backtick info string may not hold backticks: this is a paragraph with a code span.
    check("``` a`b\nx\n", "p ``` a`b/x");
    check(
        "- ```\n  in item\n  ```\n",
        "ul -\n  li\n    code [] \"in item\"",
    );
}

#[test]
fn indented_code() {
    check(
        "    a\n\n    b\n\n\nc\n",
        "code(indented) [] \"a\\n\\nb\"\np c",
    );
    check("para\n    not code\n", "p para/not code");
    check("\tcode\n", "code(indented) [] \"code\"");
}

#[test]
fn block_quotes() {
    check("> a\n\n> b\n", "quote\n  p a\nquote\n  p b");
    check("> foo\n>\n> bar\n", "quote\n  p foo\n  p bar");
    check("> foo\nbar\n", "quote\n  p foo/bar");
    check("> > nested\n> back\n", "quote\n  quote\n    p nested/back");
}

#[test]
fn lists() {
    check("- a\n- b\n", "ul -\n  li\n    p a\n  li\n    p b");
    check("- a\n\n- b\n", "ul - loose\n  li\n    p a\n  li\n    p b");
    check("- a\n\n  b\n", "ul - loose\n  li\n    p a\n    p b");
    check("- a\n+ b\n", "ul -\n  li\n    p a\nul +\n  li\n    p b");
    check("3. c\n4. d\n", "ol3 .\n  li\n    p c\n  li\n    p d");
    check("a\n2. no\n", "p a/2. no");
    check("a\n1. yes\n", "p a\nol1 .\n  li\n    p yes");
    check("-\tfoo\n", "ul -\n  li\n    p foo");
    check(
        "- a\n  - b\n    - c\n",
        "ul -\n  li\n    p a\n    ul -\n      li\n        p b\n        ul -\n          li\n            p c",
    );
    check(
        "- [x] done\n- [ ] todo\n- [y] no\n",
        "ul -\n  li [x]\n    p done\n  li [ ]\n    p todo\n  li\n    p [y] no",
    );
    check("-\n  foo\n", "ul -\n  li\n    p foo");
    check("-\n\n  foo\n", "ul -\n  li\np foo");
}

#[test]
fn tables() {
    check(
        "| a | b |\n|:-|-:|\n| 1 | 2 |\n| 3 |\n| 4 | 5 | 6 |\n",
        "table [Left, Right] [a | b] [1 | 2] [3] [4 | 5]",
    );
    // The paragraph's last line is the header; earlier lines stay a paragraph (cmark-gfm).
    check(
        "foo\n| a | b |\n| --- | --- |\n| c | d |\n",
        "p foo\ntable [None, None] [a | b] [c | d]",
    );
    check(
        "foo\na | b\n--- | ---\nc | d\n",
        "p foo\ntable [None, None] [a | b] [c | d]",
    );
    // Cell counts differ: no table.
    check("| a | b |\n| --- |\n", "p | a | b |/| --- |");
    // An escaped pipe is a literal pipe, even in code.
    check(
        "| a \\| b | `c \\| d` |\n|---|---|\n",
        "table [None, None] [a | b | {c | d}]",
    );
    check(
        "| a |\n|---|\n| x |\n\nafter\n",
        "table [None] [a] [x]\np after",
    );
    check("| a |\n|---|\n> q\n", "table [None] [a]\nquote\n  p q");
    // GFM: a line without a pipe is still a row; only a blank line or another block ends the table.
    check(
        "| abc | def |\n| --- | --- |\n| bar | baz |\nbar\n\nbar\n",
        "table [None, None] [abc | def] [bar | baz] [bar]\np bar",
    );
}

#[test]
fn html_and_references_stay_text() {
    check("<div>**x**</div>\n", "p <div>**x**</div>");
    check("[a][b]\n\n[b]: /url\n", "p [a][b]\np [b]: /url");
}

#[test]
fn line_endings_and_nul() {
    let lf = parse("# a\n\n- b\n- c\n\n```\nx\n```\n");
    let crlf = parse("# a\r\n\r\n- b\r\n- c\r\n\r\n```\r\nx\r\n```\r\n");
    let cr = parse("# a\r\r- b\r- c\r\r```\rx\r```\r");
    assert_eq!(outline(&lf), outline(&crlf));
    assert_eq!(outline(&lf), outline(&cr));
    check("a\0b\n", "p a\u{FFFD}b");
}

#[test]
fn nesting_is_capped() {
    let doc = format!("{} deep\n", ">".repeat(10_000));
    let blocks = parse(&doc);
    let depth = blocks[0].nodes.iter().map(|n| n.depth).max().unwrap_or(0);
    assert!(depth as usize <= MAX_NESTING, "depth {depth}");
    let doc = format!("{}x\n", "- ".repeat(10_000));
    let blocks = parse(&doc);
    let depth = blocks[0].nodes.iter().map(|n| n.depth).max().unwrap_or(0);
    assert!(depth as usize <= MAX_NESTING + 1, "depth {depth}");
}

#[test]
fn spans_cover_blocks() {
    let doc = "# Title\n\npara one\npara two\n\n> q\n";
    let blocks = parse(doc);
    let spans: Vec<&str> = blocks
        .iter()
        .map(|b| &doc[b.span.byte_start as usize..b.span.byte_end as usize])
        .collect();
    assert_eq!(spans, vec!["# Title", "para one\npara two", "> q"]);
}
