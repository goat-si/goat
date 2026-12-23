//! Codex directives: the cases of `packages/shared/src/codexMarkdownDirectives.test.ts`, the block and inline
//! contexts where a directive must stay as written, and the source spans native clients draw chips from.

use goat2_client_markdown::{
    CodexArtifactTemplate, CodexArtifactTemplateKind, CodexDirectiveKind, CodexFileCitation,
    CodexMarkdownSegment, LinkTarget, NodeKind, classify_link, find_codex_directives, parse,
    render_codex_directives_for_copy as copy, render_codex_inline_directives_as_markdown as inline,
    split_codex_artifact_template_markdown as split,
};

const FILE_CITATION: &str = r#":codex-file-citation{path="outputs/report.xlsx" purpose="output"}"#;
const FILE_LINK: &str = "[report.xlsx](<outputs/report.xlsx>)";
const FOLLOW_UP: &str =
    r#":codex-followup[Prepare print version]{prompt="Prepare the document for printing."}"#;
const ARTIFACT_TEMPLATE: &str = r#"::artifact-template{skill_name="artifact-template-hello-world" skill_directory="/Users/test/.codex/skills/artifact-template-hello-world" display_name="Hello World" artifact_kind="document"}"#;

fn hello_world() -> CodexArtifactTemplate {
    CodexArtifactTemplate {
        artifact_kind: CodexArtifactTemplateKind::Document,
        display_name: "Hello World".into(),
        gallery_kind: None,
        skill_directory: "/Users/test/.codex/skills/artifact-template-hello-world".into(),
        skill_name: "artifact-template-hello-world".into(),
    }
}

fn is_unchanged(markdown: &str) {
    assert_eq!(inline(markdown), markdown);
    assert_eq!(copy(markdown), markdown);
    assert_eq!(find_codex_directives(markdown), []);
    let whole = split(markdown);
    assert!(
        matches!(whole.as_slice(), [CodexMarkdownSegment::Markdown { markdown: text, .. }] if text == markdown),
        "{whole:?}"
    );
}

/// The one link of a one-paragraph document, as the feed parser reads the rendered Markdown.
fn only_link(markdown: &str) -> LinkTarget {
    let blocks = parse(markdown);
    let NodeKind::Paragraph { text } = &blocks[0].nodes[0].kind else {
        panic!("not a paragraph: {markdown}");
    };
    assert_eq!(text.links.len(), 1, "{markdown}");
    classify_link(&text.links[0].href)
}

#[test]
fn a_file_citation_becomes_a_link_and_keeps_its_source_span() {
    let markdown = format!("완료: {FILE_CITATION}.");
    assert_eq!(inline(&markdown), format!("완료: {FILE_LINK}."));
    let found = find_codex_directives(&markdown);
    assert_eq!(found.len(), 1);
    let at = markdown.find(FILE_CITATION).unwrap();
    assert_eq!(found[0].source.byte_start as usize, at);
    assert_eq!(found[0].source.byte_end as usize, at + FILE_CITATION.len());
    assert_eq!(
        found[0].source.utf16_start as usize,
        markdown[..at].encode_utf16().count()
    );
    assert_eq!(
        found[0].kind,
        CodexDirectiveKind::FileCitation(CodexFileCitation {
            path: "outputs/report.xlsx".into(),
            href: "outputs/report.xlsx".into(),
            label: "report.xlsx".into(),
            line_range_start: None,
        })
    );
}

#[test]
fn unrelated_and_malformed_colon_syntax_is_unchanged() {
    for markdown in [
        "Meeting at 10:30",
        ":::note\ncontent\n:::",
        r#":codex-file-citation-extra{path="outputs/report.xlsx"}"#,
        r#":codex-followup-extra[Label]{prompt="Prompt"}"#,
        r#":codex-file-citation{purpose="output"}"#,
        r#":codex-file-citation{path="  "}"#,
        r#":codex-file-citation{path="a.md""#,
        r#":codex-file-citation {path="a.md"}"#,
        ":codex-followup[Prepare print version]",
        r#":codex-followup[ ]{prompt="Prepare the document for printing."}"#,
        r#":codex-followup[&nbsp;]{prompt="Prepare the document for printing."}"#,
        r#":codex-followup[Label]{prompt=" "}"#,
        r#"::artifact-template{display_name="Hello World"}"#,
    ] {
        is_unchanged(markdown);
    }
}

#[test]
fn directives_inside_code_are_unchanged() {
    for directive in [FILE_CITATION, FOLLOW_UP, ARTIFACT_TEMPLATE] {
        for markdown in [
            format!("```\n{directive}\n```"),
            format!("```md\ntext\n\n{directive}\n```\n\nAfter."),
            format!("~~~~\n~~~\n{directive}\n~~~~"),
            // Still streaming: the fence has not closed yet.
            format!("Before.\n\n```\n{directive}"),
            format!("- item\n\n  ```\n  {directive}\n  ```"),
            format!("> ```\n> {directive}\n> ```"),
            format!("    {directive}"),
            format!("`{directive}`"),
            format!("`` `{directive} ``"),
        ] {
            is_unchanged(&markdown);
        }
    }
}

#[test]
fn a_directive_after_a_closed_fence_is_still_rendered() {
    let markdown = format!("```\n{FILE_CITATION}\n```\n{FILE_CITATION}");
    assert_eq!(
        inline(&markdown),
        format!("```\n{FILE_CITATION}\n```\n{FILE_LINK}")
    );
}

#[test]
fn excluded_citation_syntax_is_unchanged() {
    for markdown in [
        format!("\\{FILE_CITATION}"),
        format!("[See {FILE_CITATION}](https://example.com)"),
        format!("[See {FILE_CITATION}][docs]\n\n[docs]: https://example.com"),
        format!("![See {FILE_CITATION}](https://example.com/a.png)"),
        format!("<!-- {FILE_CITATION} -->"),
        format!("<div>\n{FILE_CITATION}\n</div>"),
        format!("text <a title='{FILE_CITATION}'>"),
    ] {
        is_unchanged(&markdown);
    }
    // Brackets that are no link do not exclude it.
    assert_eq!(
        inline(&format!("[See {FILE_CITATION}][missing]")),
        format!("[See {FILE_LINK}][missing]")
    );
}

#[test]
fn literal_paths_and_lines_round_trip_through_the_link() {
    for (path, written) in [
        (r"C:\work\a&copy;.txt", r"C:\work\a&amp;copy;.txt"),
        ("/tmp/a&copy;.txt", "/tmp/a&amp;copy;.txt"),
        (
            r"C:\Users\test\[draft]\report.md",
            r"C:\Users\test\[draft]\report.md",
        ),
        (r"\\server\share\report.md", r"\\server\share\report.md"),
        ("/tmp/report%5C.md", "/tmp/report%5C.md"),
        ("/tmp/a#b?c.md", "/tmp/a#b?c.md"),
    ] {
        let markdown = format!(r#":codex-file-citation{{path="{written}" line_range_start="7"}}"#);
        for render in [inline, copy] {
            let link = only_link(&render(&markdown));
            assert!(
                matches!(&link, LinkTarget::File { path: got, line: Some(7), .. } if got == path),
                "{path}: {link:?}"
            );
        }
    }
}

#[test]
fn line_numbers_are_read_like_the_web_client() {
    let href = |line: &str| {
        inline(&format!(
            r#":codex-file-citation{{path=a.md line_range_start="{line}"}}"#
        ))
    };
    for (line, want) in [
        ("12", "#L12"),
        (" 12 ", "#L12"),
        ("12.0", "#L12"),
        ("1e2", "#L100"),
        ("0x10", "#L16"),
        ("0", ""),
        ("-3", ""),
        ("1.5", ""),
        ("12a", ""),
        ("", ""),
        ("9007199254740993", ""),
        ("Infinity", ""),
        ("inf", ""),
    ] {
        assert_eq!(href(line), format!("[a.md](<a.md{want}>)"), "{line:?}");
    }
}

#[test]
fn follow_ups_become_their_label_markdown() {
    let markdown =
        format!("- {FOLLOW_UP}\n- :codex-followup[Review **document**]{{prompt=\"Review it.\"}}");
    let want = "- Prepare print version\n- Review **document**";
    assert_eq!(inline(&markdown), want);
    assert_eq!(copy(&markdown), want);
}

#[test]
fn artifact_cards_split_the_surrounding_markdown() {
    let markdown = format!("전 Before\n\n{ARTIFACT_TEMPLATE}\n\nAfter");
    let segments = split(&markdown);
    let [
        CodexMarkdownSegment::Markdown {
            markdown: before,
            source: first,
        },
        CodexMarkdownSegment::ArtifactTemplate {
            template,
            source: card,
        },
        CodexMarkdownSegment::Markdown {
            markdown: after,
            source: last,
        },
    ] = segments.as_slice()
    else {
        panic!("{segments:?}");
    };
    assert_eq!(
        (before.as_str(), after.as_str()),
        ("전 Before\n\n", "\n\nAfter")
    );
    assert_eq!(template, &hello_world());
    assert_eq!((first.utf16_start, card.utf16_start), (0, 10));
    assert_eq!(last.utf16_start as usize, 10 + ARTIFACT_TEMPLATE.len());
    assert_eq!(last.byte_end as usize, markdown.len());
}

#[test]
fn a_byte_order_mark_does_not_hide_a_fence() {
    is_unchanged(&format!("\u{feff}```\n{FILE_CITATION}\n```"));
    assert_eq!(
        inline(&format!("\u{feff}{FILE_CITATION}")),
        format!("\u{feff}{FILE_LINK}")
    );
}

#[test]
fn copying_uses_the_text_shown_by_chips_and_cards() {
    assert_eq!(
        copy(&format!(
            "Created {FILE_CITATION}.\n\n{ARTIFACT_TEMPLATE}\n\n- {FOLLOW_UP}"
        )),
        format!(
            "Created {FILE_LINK}.\n\nHello World (Document template)\n\n- Prepare print version"
        )
    );
}

#[test]
fn adversarial_input_stays_linear() {
    let n = 20_000;
    for unit in [
        ":codex-followup[",
        ":codex-followup{a=\"",
        ":codex-followup[`a`]{prompt=p} ",
        ":codex-file-citation[`a`]{path=p} ",
        ":codex-file-citation{a ",
        "[a](b (",
        "[a](<b",
        "[a][",
        "<!--",
        "<?",
        "<![CDATA[",
        "<!A",
        "<a b='",
        "`a``b```",
        "[[",
        "]]",
        "&amp",
        "> ",
        "- ",
        "::artifact-template{\n",
        "[a]: b\n",
        "![",
    ] {
        let markdown = format!("{}\n{FILE_CITATION}\n\n{ARTIFACT_TEMPLATE}", unit.repeat(n));
        let started = std::time::Instant::now();
        let _ = copy(&markdown);
        let took = started.elapsed();
        assert!(took.as_secs() < 5, "{unit:?} took {took:?}");
    }
}

#[test]
fn a_long_bracket_run_in_cdata_stays_linear() {
    let markdown = format!(
        "<![CDATA[{}\n★ Insight ───\n{FILE_CITATION}",
        "]".repeat(200_000)
    );
    let started = std::time::Instant::now();
    assert_eq!(copy(&markdown), markdown);
    let _ = goat2_client_markdown::rewrite_assistant_insights(&markdown);
    let took = started.elapsed();
    assert!(took.as_secs() < 5, "took {took:?}");
}
