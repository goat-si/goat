//! `★ Insight ───` blocks: the cases of `apps/mobile/src/lib/markdownAssistantInsights.test.ts` and of the
//! insight tests in `packages/shared/src/markdownPipeline.test.ts`.

use goat2_client_markdown::{
    RichNodeKind, RichRunKind, STYLE_STRONG, markdown_with_assistant_insights as rendered,
    parse_rich, rewrite_assistant_insights,
};
use std::borrow::Cow;

fn rule() -> String {
    "─".repeat(45)
}

fn fence(body: &str, wrap: &str) -> String {
    let rule = rule();
    format!("{wrap}★ Insight {rule}{wrap}\n{body}\n{wrap}{rule}{wrap}")
}

#[test]
fn an_insight_block_becomes_a_quote_headed_by_its_label() {
    for wrap in ["", "`"] {
        let markdown = format!("Done.\n\n{}\n\nAfter.", fence("- one\n- **two**", wrap));
        assert_eq!(
            rendered(&markdown),
            "Done.\n\n> **★ Insight**\n> - one\n> - **two**\n\n\nAfter."
        );
    }
}

#[test]
fn the_rich_parser_shows_one_block_quote_with_a_strong_label() {
    let markdown = format!("Done.\n\n{}\n\nAfter.", fence("A **note**.", ""));
    let document = parse_rich(&rendered(&markdown));
    assert_eq!(document.blocks.len(), 3);
    let quote = &document.blocks[1].nodes;
    assert_eq!(quote[0].kind, RichNodeKind::BlockQuote { alert: None });
    let RichNodeKind::Paragraph { text } = &quote[1].kind else {
        panic!("{quote:?}");
    };
    assert_eq!(text.text, "★ Insight\nA note.");
    assert_eq!(
        (text.runs[0].kind, text.runs[0].style),
        (RichRunKind::Text, STYLE_STRONG)
    );
}

#[test]
fn a_streaming_insight_stays_inside_its_quote() {
    assert_eq!(
        rendered(&format!("★ Insight {}\r\nA note", rule())),
        "> **★ Insight**\r\n> A note"
    );
}

#[test]
fn literal_and_nested_insight_examples_are_unchanged() {
    let rule = rule();
    for markdown in [
        format!("```text\n★ Insight {rule}\nliteral\n{rule}\n```"),
        format!("~~~\n★ Insight {rule}\nstill streaming"),
        format!("- ```text\n  ★ Insight {rule}\n  literal\n  {rule}\n  ```"),
        format!("    ★ Insight {rule}\n    literal\n    {rule}"),
        format!("Paragraph.\n    ★ Insight {rule}\n    literal\n    {rule}"),
        format!("`example\n★ Insight {rule}\nliteral\n{rule}\n`"),
        format!("> ★ Insight {rule}\n> quoted\n> {rule}"),
        format!("- item\n★ Insight {rule}\nlazy"),
        format!("<!--\n★ Insight {rule}\n-->"),
        format!("**한글**입니다 <br>\n\n```\n★ Insight {rule}\nnot a callout\n{rule}\n```"),
        "★ Insight ──\nshort rule".to_string(),
        format!("The ★ Insight {rule}"),
    ] {
        assert!(
            matches!(rendered(&markdown), Cow::Borrowed(_)),
            "{markdown}"
        );
        assert_eq!(rewrite_assistant_insights(&markdown), None, "{markdown}");
    }
}

#[test]
fn a_rule_inside_code_does_not_close_the_insight() {
    let rule = rule();
    let markdown = format!(
        "{}\n\n★ Insight {rule}\nStill",
        fence(&format!("```text\n{rule}\n```"), "")
    );
    assert_eq!(
        rendered(&markdown),
        format!("> **★ Insight**\n> ```text\n> {rule}\n> ```\n\n\n> **★ Insight**\n> Still")
    );
}

#[test]
fn the_closing_rule_needs_the_opening_indent() {
    let rule = rule();
    assert_eq!(
        rendered(&format!(
            "  ★ Insight {rule}\nnote\n{rule}\n  {rule}\nAfter"
        )),
        format!("> **★ Insight**\n> note\n> {rule}\n\nAfter")
    );
}

#[test]
fn rewritten_offsets_map_back_to_the_source() {
    let markdown = format!("전.\n\n{}\n\nAfter.", fence("- [ ] one", ""));
    let insight = rewrite_assistant_insights(&markdown).expect("an insight");
    assert_eq!(insight.markdown, "전.\n\n>\n> - [ ] one\n\n\nAfter.");
    assert_eq!(insight.lines.iter().filter(|line| line.opens).count(), 1);
    for needle in ["[ ]", "one", "After", "전"] {
        let at = insight.markdown.find(needle).unwrap() as u64;
        assert_eq!(
            insight.source_offset(at) as usize,
            markdown.find(needle).unwrap(),
            "{needle}"
        );
    }
}

#[test]
fn every_offset_maps_to_a_character_boundary_in_order() {
    let rule = rule();
    for markdown in [
        format!("★ Insight {rule}"),
        format!("★ Insight {rule}\r\nx\r\n{rule}\r\n"),
        format!("전\n★ Insight {rule}\n한글 😀\n{rule}"),
        format!("★ Insight {rule}\n{rule}\r★ Insight {rule}\ny"),
    ] {
        let insight = rewrite_assistant_insights(&markdown).expect("an insight");
        let mut last = 0;
        for (at, _) in insight.markdown.char_indices() {
            let source = insight.source_offset(at as u64) as usize;
            assert!(markdown.is_char_boundary(source), "{at} -> {source}");
            assert!(source >= last, "{at} -> {source} after {last}");
            last = source;
        }
        let end = insight.markdown.len() as u64;
        assert!(markdown.is_char_boundary(insight.source_offset(end) as usize));
    }
}
