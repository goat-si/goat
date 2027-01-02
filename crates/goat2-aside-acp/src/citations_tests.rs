use serde_json::json;

use super::*;

fn run_whole(input: &str) -> String {
    let mut filter = CitationStreamFilter::default();
    let mut out = filter.push(input);
    out.push_str(&filter.finish());
    out
}

fn run_by_chars(input: &str, catalog_payload: Option<&Value>) -> String {
    let mut filter = CitationStreamFilter::default();
    if let Some(payload) = catalog_payload {
        filter.ingest_value(payload);
    }
    let mut out = String::new();
    for ch in input.chars() {
        let mut buf = [0u8; 4];
        let s = ch.encode_utf8(&mut buf);
        out.push_str(&filter.push(s));
    }
    out.push_str(&filter.finish());
    out
}

/// Simulates 1-byte reads from a pipe/socket reassembled at UTF-8 boundaries (as `cli.rs` does).
fn run_by_single_bytes(input: &str, catalog_payload: Option<&Value>) -> String {
    let mut filter = CitationStreamFilter::default();
    if let Some(payload) = catalog_payload {
        filter.ingest_value(payload);
    }
    let mut out = String::new();
    let mut pending = Vec::new();
    for &byte in input.as_bytes() {
        pending.push(byte);
        let valid = match std::str::from_utf8(&pending) {
            Ok(_) => pending.len(),
            Err(e) => e.valid_up_to(),
        };
        if valid > 0 {
            let s = std::str::from_utf8(&pending[..valid]).expect("valid utf8");
            out.push_str(&filter.push(s));
            pending.drain(..valid);
        }
    }
    assert!(pending.is_empty(), "all input bytes were valid UTF-8");
    out.push_str(&filter.finish());
    out
}

#[test]
fn exact_korean_repros_whole_char_and_byte_splits() {
    let cases = [
        (
            "이름은 카본인데 <citation refs=\"VKVvM9weAuqsagapmm6N9\">소재는 아라미드이고, AR 필름 2장이 같이 들어 있어</citation>.",
            "이름은 카본인데 소재는 아라미드이고, AR 필름 2장이 같이 들어 있어.",
        ),
        (
            "필름 가운데에 선이 보여도 바로 떼지 마. <citation refs=\"z59M_JCArcmBhJuGgJBsV\">시간이 지나면 보통 옅어진다</citation>고 삼성이 안내하고 있어.",
            "필름 가운데에 선이 보여도 바로 떼지 마. 시간이 지나면 보통 옅어진다고 삼성이 안내하고 있어.",
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(run_whole(input), expected, "whole: {input}");
        assert_eq!(run_by_chars(input, None), expected, "1-char: {input}");
        assert_eq!(
            run_by_single_bytes(input, None),
            expected,
            "1-byte: {input}"
        );
    }
}

#[test]
fn multi_ref_quotes_extra_attrs_self_closing_and_variant_tags() {
    let input = "A <citation refs=\"a,b\" title='x > y'>one</citation> \
                 <cite index='1-2' source=\"web\">two</cite> \
                 <antml:cite index=\"3\">three</antml:cite> \
                 <antml:citation refs=\"z\"/> \
                 <citation refs=\"self\" /> \
                 <CITATION refs=\"u\">four</CITATION >";
    let expected = "A one two three   four";
    assert_eq!(run_whole(input), expected);
    assert_eq!(run_by_chars(input, None), expected);
    assert_eq!(run_by_single_bytes(input, None), expected);
}

#[test]
fn preserves_fenced_and_inline_code_and_ordinary_angle_brackets() {
    let input = "\
```xml
<citation refs=\"in-fence\">keep fence</citation>
```
~~~html
<antml:cite index=\"1\">keep tilde</antml:cite>
~~~
inline `<citation refs=\"in-code\">keep1</citation>`, double `` `<cite index=\"2\">keep2</cite>` ``, \
triple ```<citation refs=\"in-triple\">keep3</citation>```
math: x < 5 && a < b, html: <div>ok</div>, autolink: <https://example.com>, \
escaped: \\<citation refs=\"e\">kept</citation>, \
real: <citation refs=\"ok\">stripped</citation>";
    let expected = "\
```xml
<citation refs=\"in-fence\">keep fence</citation>
```
~~~html
<antml:cite index=\"1\">keep tilde</antml:cite>
~~~
inline `<citation refs=\"in-code\">keep1</citation>`, double `` `<cite index=\"2\">keep2</cite>` ``, \
triple ```<citation refs=\"in-triple\">keep3</citation>```
math: x < 5 && a < b, html: <div>ok</div>, autolink: <https://example.com>, \
escaped: \\<citation refs=\"e\">kept, \
real: stripped";
    assert_eq!(run_whole(input), expected);
    assert_eq!(run_by_chars(input, None), expected);
    assert_eq!(run_by_single_bytes(input, None), expected);
}

#[test]
fn flushes_unclosed_and_malformed_tags_without_losing_text() {
    let cases = [
        (
            "hello <citation refs=\"unclosed",
            "hello <citation refs=\"unclosed",
        ),
        ("hello <citation refs=\"a\">world</cit", "hello world</cit"),
        (
            "hello <citation refs=\"a\">world</citation extra>",
            "hello world</citation extra>",
        ),
        (
            "prefix <cit<citation refs=\"a\">ok</citation>",
            "prefix <citok",
        ),
        (
            "unclosed backtick `oops\n\n<citation refs=\"a\">recovered</citation>",
            "unclosed backtick `oops\n\nrecovered",
        ),
    ];
    for (input, expected) in cases {
        assert_eq!(run_whole(input), expected, "whole: {input}");
        assert_eq!(run_by_chars(input, None), expected, "1-char: {input}");
        assert_eq!(
            run_by_single_bytes(input, None),
            expected,
            "1-byte: {input}"
        );
    }
}

#[test]
fn resolves_safe_http_urls_into_markdown_links_and_guards_against_unsafe_or_nested_links() {
    let payload = json!({
        "role": "toolResult",
        "content": [{
            "text": "{\"results\":[{\"id\":\"ref1\",\"url\":\"https://example.com/a_(1)\"},{\"id\":\"ref_js\",\"url\":\"javascript:alert(1)\"},{\"id\":\"ref_file\",\"url\":\"file:///etc/passwd\"}]}"
        }],
        "citations": {
            "ref2": { "url": "http://docs.example.org/guide?q=a b" }
        }
    });
    let input = "\
<citation refs=\"ref1\">가격 [10만원]</citation>이고 \
<citation refs=\"ref2\">see [already](https://other.test)</citation>, \
<citation refs=\"ref_js\">js blocked</citation>, \
<citation refs=\"ref_file\">file blocked</citation>, \
<citation refs=\"ref1\">use `arr[0]` here</citation>.";
    let expected = "\
[가격 \\[10만원\\]](https://example.com/a_%281%29)이고 \
see [already](https://other.test), \
js blocked, \
file blocked, \
[use `arr[0]` here](https://example.com/a_%281%29).";

    let mut filter = CitationStreamFilter::default();
    filter.ingest_value(&payload);
    let mut whole = filter.push(input);
    whole.push_str(&filter.finish());
    assert_eq!(whole, expected);
    assert_eq!(run_by_chars(input, Some(&payload)), expected);
    assert_eq!(run_by_single_bytes(input, Some(&payload)), expected);
}

#[test]
fn unclosed_or_multiline_resolved_citation_flushes_plain_text_without_dangling_bracket() {
    let payload = json!({ "citations": { "r1": "https://example.com/doc" } });
    let unclosed = "Start <citation refs=\"r1\">still streaming";
    assert_eq!(
        run_by_chars(unclosed, Some(&payload)),
        "Start still streaming"
    );

    let multiline = "Start <citation refs=\"r1\">line 1\nline 2</citation> end";
    assert_eq!(
        run_by_chars(multiline, Some(&payload)),
        "Start line 1\nline 2 end"
    );
}

#[test]
fn streaming_unmapped_citation_emits_inner_text_immediately_without_waiting_for_close() {
    let mut filter = CitationStreamFilter::default();
    assert_eq!(filter.push("<citation refs=\"unknown\">"), "");
    assert_eq!(filter.push("시간이 지나면"), "시간이 지나면");
    assert_eq!(filter.push(" 보통 옅어진다</cit"), " 보통 옅어진다");
    assert_eq!(filter.push("ation>고"), "고");
    assert_eq!(filter.finish(), "");
}

#[test]
fn cgate_regressions_unclosed_tag_newlines_escaped_backticks_and_trailing_backslash() {
    // P1: unclosed citation tag must never cross a newline and swallow blockquotes or prose.
    let blockquote =
        "The stream truncated at <citation refs=\"abc\"\n> This is a blockquote on the next line";
    assert_eq!(run_whole(blockquote), blockquote);
    assert_eq!(run_by_chars(blockquote, None), blockquote);

    let prose = "Malformed <citation refs=\"unclosed\nValue is 15\" and x > 5.";
    assert_eq!(run_whole(prose), prose);
    assert_eq!(run_by_chars(prose, None), prose);

    // P2: backslash-escaped backticks must not open inline code spans.
    let escaped_ticks = "Use \\` to quote: <citation refs=\"a\">hello</citation> and \\` again.";
    let escaped_expected = "Use \\` to quote: hello and \\` again.";
    assert_eq!(run_whole(escaped_ticks), escaped_expected);
    assert_eq!(run_by_chars(escaped_ticks, None), escaped_expected);

    // Backslash inside inline code is literal, so `foo\` closes before the citation.
    let code_slash = "Keep `foo\\` then <citation refs=\"a\">unwrap</citation>";
    assert_eq!(run_whole(code_slash), "Keep `foo\\` then unwrap");
    assert_eq!(run_by_chars(code_slash, None), "Keep `foo\\` then unwrap");

    // P2: trailing odd backslash in resolved citation label must be escaped before `]`.
    let payload = json!({ "citations": { "r1": "https://example.com/win" } });
    let win_path = "<citation refs=\"r1\">C:\\</citation>";
    assert_eq!(
        run_by_chars(win_path, Some(&payload)),
        "[C:\\\\](https://example.com/win)"
    );
}

#[test]
fn normalizes_pua_citation_markers_across_splits_and_preserves_code_and_malformed() {
    let input = concat!(
        "Fact one\u{E200}cite\u{E202}turn0search0\u{E201}. ",
        "Multi\u{E200}cite\u{E202}turn0search0\u{E202}turn0news1\u{E201} ",
        "Empty\u{E200}cite\u{E201} ",
        "Adj\u{E200}cite\u{E202}r1\u{E201}\u{E200}cite\u{E202}r2\u{E201}! ",
        "Code `\u{E200}cite\u{E202}keep_inline\u{E201}` ",
        "Other \u{E200}entity\u{E202}keep_other\u{E201}\n",
        "```txt\n\u{E200}cite\u{E202}keep_fence\u{E201}\n```\n",
        "Unclosed \u{E200}cite\u{E202}tail"
    );
    let expected = concat!(
        "Fact one. ",
        "Multi ",
        "Empty ",
        "Adj! ",
        "Code `\u{E200}cite\u{E202}keep_inline\u{E201}` ",
        "Other \u{E200}entity\u{E202}keep_other\u{E201}\n",
        "```txt\n\u{E200}cite\u{E202}keep_fence\u{E201}\n```\n",
        "Unclosed \u{E200}cite\u{E202}tail"
    );
    assert_eq!(run_whole(input), expected);
    assert_eq!(run_by_chars(input, None), expected);
    assert_eq!(run_by_single_bytes(input, None), expected);

    // Newline or non-ref char inside unterminated PUA marker aborts losslessly without hiding
    // subsequent tags/code or letting a stray PUA_END swallow prose.
    let broken = concat!(
        "A\u{E200}cite\u{E202}bad\nB\u{E200}cite\u{E202}bad2\u{E200}cite\u{E202}ok\u{E201}C ",
        "D\u{E200}cite\u{E202}trunc <citation refs=\"a\">kept</citation> plain prose\u{E201}"
    );
    let broken_expected = "A\u{E200}cite\u{E202}bad\nB\u{E200}cite\u{E202}bad2C D\u{E200}cite\u{E202}trunc kept plain prose\u{E201}";
    assert_eq!(run_whole(broken), broken_expected);
    assert_eq!(run_by_chars(broken, None), broken_expected);
    assert_eq!(run_by_single_bytes(broken, None), broken_expected);
}

#[test]
fn unwraps_quote_wrappers_including_nested_inside_resolved_citation_and_preserves_code() {
    let payload = json!({ "citations": { "r1": "https://example.com/doc" } });
    let input = concat!(
        "He said <quote>exact words</quote> and ",
        "<QUOTE source=\"s1\">loud</QUOTE> ",
        "<antml:quote>ns</antml:quote><quote/> ",
        "<citation refs=\"r1\"><quote>linked quote</quote></citation> ",
        "inline `<quote>keep1</quote>`\n",
        "~~~md\n<quote>keep2</quote>\n~~~"
    );
    let expected = concat!(
        "He said exact words and ",
        "loud ",
        "ns ",
        "[linked quote](https://example.com/doc) ",
        "inline `<quote>keep1</quote>`\n",
        "~~~md\n<quote>keep2</quote>\n~~~"
    );
    let mut filter = CitationStreamFilter::default();
    filter.ingest_value(&payload);
    let mut whole = filter.push(input);
    whole.push_str(&filter.finish());
    assert_eq!(whole, expected);
    assert_eq!(run_by_chars(input, Some(&payload)), expected);
    assert_eq!(run_by_single_bytes(input, Some(&payload)), expected);
}

#[test]
fn strips_zero_width_chars_inside_citation_and_quote_delimiters_only_outside_code() {
    let payload = json!({ "citations": { "ref1": "https://example.com/zw" } });
    let input = concat!(
        "<\u{200B}cit\u{200C}ation re\u{200D}fs=\"ref\u{2060}1\"\u{FEFF}>",
        "<\u{200B}qu\u{200D}ote\u{FEFF}>linked</\u{200B}qu\u{2060}ote\u{FEFF}>",
        "</\u{200C}cit\u{200B}ation\u{2060} > ",
        "<\u{FEFF}cite/\u{200B}>",
        "pua\u{E200}\u{200B}ci\u{200D}te\u{FEFF}\u{E202}turn0search0\u{2060}\u{E201} ",
        "emoji \u{1F468}\u{200D}\u{1F4BB} ",
        "other <\u{200B}div>keep</\u{200B}div> ",
        "inline `<\u{200B}citation refs=\"x\">code</\u{200B}citation>`\n",
        "```xml\n<\u{200B}quote\u{FEFF}>fenced</\u{200D}quote>\n```"
    );
    let expected = concat!(
        "[linked](https://example.com/zw) ",
        "pua ",
        "emoji \u{1F468}\u{200D}\u{1F4BB} ",
        "other <\u{200B}div>keep</\u{200B}div> ",
        "inline `<\u{200B}citation refs=\"x\">code</\u{200B}citation>`\n",
        "```xml\n<\u{200B}quote\u{FEFF}>fenced</\u{200D}quote>\n```"
    );
    let mut filter = CitationStreamFilter::default();
    filter.ingest_value(&payload);
    let mut whole = filter.push(input);
    whole.push_str(&filter.finish());
    assert_eq!(whole, expected);
    assert_eq!(run_by_chars(input, Some(&payload)), expected);
    assert_eq!(run_by_single_bytes(input, Some(&payload)), expected);
}
