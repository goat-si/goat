//! Comprehensive tests for `parse_rich`:
//! - YAML frontmatter masking (preserving exact byte & UTF-16 source offsets)
//! - `<details><summary>...</summary>...</details>` folds (nested, unclosed, HTML comments, fences)
//! - Currency-safe display (`$$`, `\[`) & inline (`$`, `\(`) LaTeX math (never hijacking `$100-$200`, `$10/$20`)
//! - GFM task checkboxes with exact source byte & UTF-16 offsets and toggling
//! - GitHub Alerts (`> [!NOTE]`, `> [!TIP]`, `> [!IMPORTANT]`, `> [!WARNING]`, `> [!CAUTION]`)
//! - Linear O(N) scaling on adversarial math/details/frontmatter inputs.

use goat2_client_markdown::{
    Alignment, GithubAlertKind, RichNodeKind, RichRunKind, STYLE_STRONG, mask_frontmatter,
    parse_rich, toggle_task_checkbox,
};

#[test]
fn yaml_frontmatter_is_masked_and_task_checkbox_offsets_remain_exact() {
    let doc = concat!(
        "---\n",
        "title: 한글 계획서 😀\n",
        "owner: lane-rs-7\n",
        "---\n",
        "# 할 일 목록\n\n",
        "- [ ] 첫 번째 작업\n",
        "- [x] 두 번째 작업\n",
        "  - [X] 하위 작업\n",
    );

    let parsed = parse_rich(doc);
    let fm = parsed.frontmatter.expect("frontmatter extracted");
    assert_eq!(fm.yaml, "title: 한글 계획서 😀\nowner: lane-rs-7");
    assert_eq!(
        &doc[fm.span.byte_start as usize..fm.span.byte_end as usize],
        "---\ntitle: 한글 계획서 😀\nowner: lane-rs-7\n---"
    );

    // Frontmatter must NOT produce a thematic break or setext heading.
    assert_eq!(parsed.blocks.len(), 2);
    assert!(matches!(
        &parsed.blocks[0].nodes[0].kind,
        RichNodeKind::Heading { level: 1, text, .. } if text.text == "할 일 목록"
    ));

    // Extract every task checkbox and verify exact source byte + UTF-16 offsets.
    let tasks: Vec<_> = parsed.blocks[1]
        .nodes
        .iter()
        .filter_map(|n| match n.kind {
            RichNodeKind::ListItem { task: Some(t) } => Some(t),
            _ => None,
        })
        .collect();
    assert_eq!(tasks.len(), 3);
    assert!(!tasks[0].checked);
    assert!(tasks[1].checked);
    assert!(tasks[2].checked);

    for (task, expected_marker) in tasks.iter().zip(["[ ]", "[x]", "[X]"]) {
        let s = task.marker_span.byte_start as usize;
        let e = task.marker_span.byte_end as usize;
        assert_eq!(&doc[s..e], expected_marker);
        assert_eq!(
            task.marker_span.utf16_start,
            doc[..s].encode_utf16().count() as u64
        );
        assert_eq!(
            task.marker_span.utf16_end,
            doc[..e].encode_utf16().count() as u64
        );
    }

    // Toggling via reported byte offset flips the exact checkbox without touching frontmatter.
    let toggled = toggle_task_checkbox(doc, tasks[0].marker_span.byte_start as usize, true);
    assert!(toggled.starts_with("---\ntitle: 한글 계획서 😀\n"));
    assert!(toggled.contains("- [x] 첫 번째 작업"));
    assert!(toggled.contains("- [x] 두 번째 작업"));

    let masked = mask_frontmatter(doc);
    assert_eq!(masked.len(), doc.len());
    assert_eq!(
        &masked[tasks[0].marker_span.byte_start as usize..tasks[0].marker_span.byte_end as usize],
        "[ ]"
    );
}

#[test]
fn github_alerts_all_five_kinds_and_non_alerts() {
    let doc = concat!(
        "> [!NOTE]\n> 참고 **하느냐?**가\n\n",
        "> [!TIP]\n> 팁 내용\n\n",
        "> [!important]\n> 중요 내용\n\n",
        "> [!WARNING]\n>\n> 경고 본문\n\n",
        "> [!CAUTION]\n> 주의 내용\n\n",
        "> [!NOTE] same line is ordinary quote\n\n",
        "> [!UNKNOWN]\n> ordinary quote\n\n",
        "> 일반 인용문\n",
    );

    let parsed = parse_rich(doc);
    assert_eq!(parsed.blocks.len(), 8);

    let alerts: Vec<Option<GithubAlertKind>> = parsed
        .blocks
        .iter()
        .map(|b| match b.nodes[0].kind {
            RichNodeKind::BlockQuote { alert } => alert,
            ref other => panic!("expected BlockQuote, got {other:?}"),
        })
        .collect();
    assert_eq!(
        alerts,
        vec![
            Some(GithubAlertKind::Note),
            Some(GithubAlertKind::Tip),
            Some(GithubAlertKind::Important),
            Some(GithubAlertKind::Warning),
            Some(GithubAlertKind::Caution),
            None,
            None,
            None,
        ]
    );

    // Marker line is stripped from the first paragraph while keeping rich inline parsing.
    let RichNodeKind::Paragraph { text } = &parsed.blocks[0].nodes[1].kind else {
        panic!("expected note body paragraph");
    };
    assert_eq!(text.text, "참고 하느냐?가");
    assert!(text.runs.iter().any(|r| r.style & STYLE_STRONG != 0));

    // Warning with blank separator line dropped its marker-only paragraph cleanly.
    let RichNodeKind::Paragraph { text } = &parsed.blocks[3].nodes[1].kind else {
        panic!("expected warning body paragraph");
    };
    assert_eq!(text.text, "경고 본문");
}

#[test]
fn details_folds_support_summary_nested_folds_tasks_tables_and_unclosed_streaming() {
    let doc = concat!(
        "<details open>\n",
        "<summary>세부 &amp; **요약**</summary>\n\n",
        "- [ ] 폴드 내부 작업\n\n",
        "| 타입 | 경로 |\n",
        "|:---|---:|\n",
        "| `string | number` | C:\\Users\\goat |\n\n",
        "<details>\n",
        "<summary>중첩 폴드</summary>\n\n",
        "중첩 본문\n\n",
        "</details>\n",
        "</details>\n\n",
        "<details>\n",
        "<summary>스트리밍 중</summary>\n",
        "아직 닫히지 않음\n",
    );

    let parsed = parse_rich(doc);
    assert_eq!(parsed.blocks.len(), 2);

    // Block 0: closed outer <details open>
    match &parsed.blocks[0].nodes[0].kind {
        RichNodeKind::Details {
            summary,
            summary_text,
            open,
            closed,
        } => {
            assert!(*open);
            assert!(*closed);
            assert_eq!(summary.as_deref(), Some("세부 & **요약**"));
            let rich_summary = summary_text.as_ref().expect("summary_text");
            assert_eq!(rich_summary.text, "세부 & 요약");
            assert!(
                rich_summary
                    .runs
                    .iter()
                    .any(|r| r.style & STYLE_STRONG != 0)
            );
        }
        other => panic!("expected Details, got {other:?}"),
    }

    // Task inside <details> still carries exact source byte offset in `doc`.
    let inner_task = parsed.blocks[0]
        .nodes
        .iter()
        .find_map(|n| match n.kind {
            RichNodeKind::ListItem { task: Some(t) } => Some(t),
            _ => None,
        })
        .expect("task inside details");
    assert_eq!(
        &doc[inner_task.marker_span.byte_start as usize..inner_task.marker_span.byte_end as usize],
        "[ ]"
    );

    // Table inside <details> preserves backtick pipe and alignments.
    let inner_table = parsed.blocks[0]
        .nodes
        .iter()
        .find(|n| matches!(n.kind, RichNodeKind::Table { .. }))
        .expect("table inside details");
    let RichNodeKind::Table {
        alignments, rows, ..
    } = &inner_table.kind
    else {
        unreachable!()
    };
    assert_eq!(alignments, &vec![Alignment::Left, Alignment::Right]);
    assert_eq!(rows[0][0].text.text, "string | number");
    assert_eq!(rows[0][1].text.text, "C:\\Users\\goat");

    // Nested <details> node exists with parent = Some(0) and depth = 1.
    let nested = parsed.blocks[0]
        .nodes
        .iter()
        .find(|n| {
            n.depth == 1
                && matches!(
                    &n.kind,
                    RichNodeKind::Details { summary: Some(s), open: false, closed: true, .. }
                        if s == "중첩 폴드"
                )
        })
        .expect("nested details");
    assert_eq!(nested.parent, Some(0));

    // Block 1: unclosed streaming <details>
    assert!(matches!(
        &parsed.blocks[1].nodes[0].kind,
        RichNodeKind::Details {
            summary: Some(s),
            open: false,
            closed: false,
            ..
        } if s == "스트리밍 중"
    ));
}

#[test]
fn currency_safe_display_and_inline_math_never_hijacks_prices() {
    let doc = concat!(
        "가격은 $100-$200 이며 할인 시 $10/$20, 범위 $100–$200, 비용 $5 and $10, 태그 $100-$USD $10/$mo 입니다.\n\n",
        "혼합: $100-$200($x^2 + y^2$) 그리고 $100은($a + b$)와 \\(\\alpha\\, + \\beta\\) 그리고 **확률 $p$**로\n\n",
        "$$\n\\frac{a}{b} = c\n$$\n\n",
        "\\[\n\\int_0^1 x\\,dx = \\frac{1}{2}\n\\]\n\n",
        "$$E = mc^2$$\n\n",
        "```tex\n$$\\not_math$$\n```\n",
    );

    let parsed = parse_rich(doc);
    assert_eq!(parsed.blocks.len(), 6);

    // Block 0: pure currency text -> ZERO math ranges!
    let RichNodeKind::Paragraph { text: p0 } = &parsed.blocks[0].nodes[0].kind else {
        panic!("expected paragraph 0");
    };
    assert!(
        p0.math_ranges.is_empty(),
        "currency must never produce math: {:?}",
        p0.math_ranges
    );
    assert!(p0.runs.iter().all(|r| r.kind == RichRunKind::Text));

    // Block 1: currency followed by real inline math -> only real math extracted with uncorrupted LaTeX!
    let RichNodeKind::Paragraph { text: p1 } = &parsed.blocks[1].nodes[0].kind else {
        panic!("expected paragraph 1");
    };
    let texes: Vec<&str> = p1.math_ranges.iter().map(|m| m.tex.as_str()).collect();
    assert_eq!(
        texes,
        vec!["x^2 + y^2", "a + b", "\\alpha\\, + \\beta", "p"]
    );
    assert!(p1.math_ranges.iter().all(|m| !m.display_mode));
    // Bold math run preserves STYLE_STRONG.
    let bold_math = p1
        .runs
        .iter()
        .find(|r| r.kind == RichRunKind::InlineMath && r.math == Some(3))
        .expect("bold math run");
    assert_ne!(bold_math.style & STYLE_STRONG, 0);

    // Verify contiguous tiling of runs over p1.text.
    let mut byte_cursor = 0u64;
    let mut u16_cursor = 0u64;
    for r in &p1.runs {
        assert_eq!(r.display.byte_start, byte_cursor);
        assert_eq!(r.display.utf16_start, u16_cursor);
        byte_cursor = r.display.byte_end;
        u16_cursor = r.display.utf16_end;
    }
    assert_eq!(byte_cursor as usize, p1.text.len());

    // Block 2: multi-line `$$` block.
    assert!(matches!(
        &parsed.blocks[2].nodes[0].kind,
        RichNodeKind::MathBlock { tex, closed: true, .. } if tex == "\\frac{a}{b} = c"
    ));

    // Block 3: multi-line `\[ ... \]` block with raw `\,` preserved!
    assert!(matches!(
        &parsed.blocks[3].nodes[0].kind,
        RichNodeKind::MathBlock { tex, closed: true, .. } if tex == "\\int_0^1 x\\,dx = \\frac{1}{2}"
    ));

    // Block 4: single-line `$$E = mc^2$$`.
    assert!(matches!(
        &parsed.blocks[4].nodes[0].kind,
        RichNodeKind::MathBlock { tex, closed: true, .. } if tex == "E = mc^2"
    ));

    // Block 5: fenced code block containing `$$` is NOT math.
    assert!(matches!(
        &parsed.blocks[5].nodes[0].kind,
        RichNodeKind::CodeBlock { language: Some(l), code, .. }
            if l == "tex" && code == "$$\\not_math$$"
    ));
}

#[test]
fn rich_parser_stays_linear_on_adversarial_inputs() {
    let repeated_math = "$x$ ".repeat(10_000);
    let doc = parse_rich(&repeated_math);
    let RichNodeKind::Paragraph { text } = &doc.blocks[0].nodes[0].kind else {
        panic!("expected paragraph");
    };
    assert_eq!(text.math_ranges.len(), 10_000);

    let repeated_currency = "$100-$200 $10/$20 ".repeat(5_000);
    let doc2 = parse_rich(&repeated_currency);
    let RichNodeKind::Paragraph { text: t2 } = &doc2.blocks[0].nodes[0].kind else {
        panic!("expected paragraph");
    };
    assert!(t2.math_ranges.is_empty());

    let deep_details = format!(
        "{}leaf{}",
        "<details><summary>s</summary>\n".repeat(40),
        "\n</details>".repeat(40)
    );
    let doc3 = parse_rich(&deep_details);
    assert!(!doc3.blocks.is_empty());
    let max_depth = doc3.blocks[0]
        .nodes
        .iter()
        .map(|n| n.depth)
        .max()
        .unwrap_or(0);
    assert!(
        max_depth <= 17,
        "details depth must stay capped: {max_depth}"
    );

    for hostile in ["<", "<a", "<!--", "<a \"", "<a '\""] {
        let filler = hostile.repeat(200_000 / hostile.len());
        for doc in [
            format!("<details>{filler}"),
            format!("<details><summary>{filler}</summary>x</details>"),
        ] {
            assert!(!parse_rich(&doc).blocks.is_empty());
        }
    }
    assert!(
        !parse_rich(&format!("<details {}", "\"a\" ".repeat(50_000)))
            .blocks
            .is_empty()
    );
    let quoted = parse_rich("<details title=\"a > b\">x</details>");
    assert_eq!(quoted.blocks.len(), 1);
    assert!(matches!(
        quoted.blocks[0].nodes[0].kind,
        RichNodeKind::Details { .. }
    ));

    let escaped = parse_rich("$$\na\n\\$$");
    assert_eq!(escaped.blocks.len(), 1);
    assert!(matches!(
        escaped.blocks[0].nodes[0].kind,
        RichNodeKind::Paragraph { .. }
    ));
    let closed = parse_rich("$$\na\n\\$$\nb\n$$");
    assert!(
        matches!(&closed.blocks[0].nodes[0].kind, RichNodeKind::MathBlock { tex, .. } if tex == "a\n\\$$\nb")
    );
}

#[test]
fn cgate_regressions_display_math_prose_double_backslash_blockquote_and_table_backslash() {
    // P1-1a: Inline `$$...$$` / `\[...\]` followed by Korean particle must NOT hijack subsequent display math blocks.
    let doc1 = concat!(
        "$$E = mc^2$$는 아인슈타인의 공식입니다.\n\n",
        "$$\nF = ma\n$$\n\n",
        "\\[E = mc^2\\]는 공식입니다.\n\n",
        "\\[\nF = ma\n\\]\n\n",
        "$$a$$ and $$b$$\n",
    );
    let parsed1 = parse_rich(doc1);
    assert_eq!(parsed1.blocks.len(), 5);
    assert!(matches!(
        &parsed1.blocks[0].nodes[0].kind,
        RichNodeKind::Paragraph { text }
            if text.math_ranges.len() == 1
                && text.math_ranges[0].display_mode
                && text.math_ranges[0].tex == "E = mc^2"
    ));
    assert!(matches!(
        &parsed1.blocks[1].nodes[0].kind,
        RichNodeKind::MathBlock { tex, closed: true, .. } if tex == "F = ma"
    ));
    assert!(matches!(
        &parsed1.blocks[2].nodes[0].kind,
        RichNodeKind::Paragraph { text }
            if text.math_ranges.len() == 1
                && text.math_ranges[0].display_mode
                && text.math_ranges[0].tex == "E = mc^2"
    ));
    assert!(matches!(
        &parsed1.blocks[3].nodes[0].kind,
        RichNodeKind::MathBlock { tex, closed: true, .. } if tex == "F = ma"
    ));
    assert!(matches!(
        &parsed1.blocks[4].nodes[0].kind,
        RichNodeKind::Paragraph { text }
            if text.math_ranges.len() == 2
                && text.math_ranges[0].tex == "a"
                && text.math_ranges[1].tex == "b"
    ));

    // P1-1b: Unclosed `$$` must never swallow a fenced code block before a later `$$`.
    let doc_fence = "$$\nunclosed\n\n```md\ncode\n```\n\n$$\n";
    let parsed_fence = parse_rich(doc_fence);
    assert!(
        parsed_fence.blocks.iter().any(
            |b| matches!(&b.nodes[0].kind, RichNodeKind::CodeBlock { code, .. } if code == "code")
        ),
        "unclosed $$ must not swallow fenced code block: {:?}",
        parsed_fence.blocks
    );

    // P1-2: Verbatim `\\` inside `$...$` must NOT desync source alignment for subsequent `\(...\)` or `\$`.
    let doc2 = r"$\begin{pmatrix} 1 \\ 2 \end{pmatrix}$ and \(x + 1\)";
    let parsed2 = parse_rich(doc2);
    let RichNodeKind::Paragraph { text: p2 } = &parsed2.blocks[0].nodes[0].kind else {
        panic!("expected paragraph");
    };
    assert_eq!(p2.math_ranges.len(), 2, "got {:?}", p2.math_ranges);
    assert_eq!(
        p2.math_ranges[0].tex,
        r"\begin{pmatrix} 1 \\ 2 \end{pmatrix}"
    );
    assert_eq!(
        &doc2[p2.math_ranges[0].source.byte_start as usize
            ..p2.math_ranges[0].source.byte_end as usize],
        r"$\begin{pmatrix} 1 \\ 2 \end{pmatrix}$"
    );
    assert_eq!(p2.math_ranges[1].tex, "x + 1");
    assert_eq!(
        &doc2[p2.math_ranges[1].source.byte_start as usize
            ..p2.math_ranges[1].source.byte_end as usize],
        r"\(x + 1\)"
    );

    let doc3 = r"$a \\ b$ costs \$x and \$y";
    let parsed3 = parse_rich(doc3);
    let RichNodeKind::Paragraph { text: p3 } = &parsed3.blocks[0].nodes[0].kind else {
        panic!("expected paragraph");
    };
    assert_eq!(
        p3.math_ranges.len(),
        1,
        "escaped dollars must stay text: {:?}",
        p3.math_ranges
    );
    assert_eq!(p3.math_ranges[0].tex, r"a \\ b");

    // P2-1: Cell ending with `\\` right before delimiter `|` without space must not eat the delimiter.
    let doc_tbl = "| Path | Next |\n|---|---|\n| C:\\Users\\\\| ok |\n";
    let parsed_tbl = parse_rich(doc_tbl);
    let RichNodeKind::Table { rows, .. } = &parsed_tbl.blocks[0].nodes[0].kind else {
        panic!("expected table");
    };
    assert_eq!(rows[0][0].text.text, "C:\\Users\\");
    assert_eq!(rows[0][1].text.text, "ok");

    // P2-3: Multi-line `$$...$$` inside a blockquote keeps accurate source span through closing `$$`.
    let doc_bq = "> $$a\n> b$$\n";
    let parsed_bq = parse_rich(doc_bq);
    let RichNodeKind::Paragraph { text: bq_p } = &parsed_bq.blocks[0].nodes[1].kind else {
        panic!("expected blockquote paragraph");
    };
    assert_eq!(bq_p.math_ranges.len(), 1);
    assert_eq!(
        &doc_bq[bq_p.math_ranges[0].source.byte_start as usize
            ..bq_p.math_ranges[0].source.byte_end as usize],
        "$$a\n> b$$"
    );
}
