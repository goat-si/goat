use super::super::testkit;

#[tokio::test]
async fn capabilities_recordings_match_helper() {
    for fixture in testkit::fixtures("capabilities") {
        testkit::replay(&fixture).await;
    }
}

#[test]
fn markdown_matches_helper_prose_examples() {
    use super::markdown::markdown_text_lines;
    let cases: &[(&str, &[&str])] = &[
        ("## HOLD waiting", &["HOLD waiting"]),
        ("- HOLD waiting", &["HOLD waiting"]),
        ("```\nHOLD waiting\n```", &[]),
        ("<!--\nHOLD waiting\n-->", &[]),
        ("**HOLD** [until](https://a)", &["HOLD until"]),
        ("hello\nHOLD now", &["hello", "HOLD now"]),
        ("> - HOLD now", &["HOLD now"]),
        ("    HOLD now", &[]),
        ("<div>\nHOLD\n</div>", &[]),
        ("HOLDING", &["HOLDING"]),
        ("`HOLD` now", &["HOLD now"]),
        ("*HOLD", &["*HOLD"]),
        ("[HOLD", &["[HOLD"]),
        ("![x] HOLD", &["![x] HOLD"]),
        ("&#72;OLD x", &["HOLD x"]),
        ("- item\n    HOLD x", &["item", "HOLD x"]),
        ("Paragraph\n    HOLD x", &["Paragraph", "HOLD x"]),
        ("<https://example.com> HOLD", &["https://example.com HOLD"]),
        ("~~HOLD~~", &["HOLD"]),
        ("`a*b`", &["a*b"]),
        ("<span>HOLD</span>", &["HOLD"]),
        ("- [ ] HOLD", &["HOLD"]),
        ("- a\n    - b\n        - HOLD", &["a", "b", "HOLD"]),
        ("[HOLD][id]\n\n[id]: /x", &["HOLD"]),
        ("a | b\n---|---\nHOLD | x", &[]),
        ("foo&NewLine;HOLD now", &["foo", "HOLD now"]),
        ("&nbsp;HOLD now", &["HOLD now"]),
        ("&MediumSpace;HOLD", &["HOLD"]),
        ("![alt][id]HOLD\n\n[id]: /x", &["HOLD"]),
        ("![alt][id]HOLD\n\n```\n[id]: /x\n```", &["![alt][id]HOLD"]),
        ("- a\n\nend\n\n    HOLD", &["a", "end"]),
    ];
    for (input, expected) in cases {
        assert_eq!(&markdown_text_lines(input), expected, "{input:?}");
    }
}
