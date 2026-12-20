//! Red-first regression suite for LANE-RS-7 core parser fixes:
//! 1. CJK-flanking emphasis (`**하느냐?**가`, `**장점)**은`, `**12시...:**가`, `__결론__은`,
//!    `***`, `**A****B**`, `2 * 3 + 4 * 5`).
//! 2. Hangul/CJK-stopping bare URLs (`https://goat.si/docs에서`, balanced `()`, explicit links).
//! 3. Backtick-safe GFM tables (`` `string | number` ``, `\|`-only unescaping, alignments,
//!    `32 cols / 200 rows / 2000 cells` amplification caps).

mod support;

use goat2_client_markdown::{Alignment, LinkKind, NodeKind, RichText, parse};
use support::rich;

fn para(doc: &str) -> RichText {
    match &parse(doc)[0].nodes[0].kind {
        NodeKind::Paragraph { text } | NodeKind::Heading { text, .. } => text.clone(),
        other => panic!("expected paragraph, got {other:?}"),
    }
}

#[test]
fn cjk_flanking_emphasis_particles_spaceless_and_arithmetic() {
    // Korean particles after closing punctuation: no raw `**` or `__` leakage.
    assert_eq!(rich(&para("**하느냐?**가")), "**하느냐?**가");
    assert_eq!(rich(&para("**장점)**은")), "**장점)**은");
    assert_eq!(rich(&para("**12시...:**가")), "**12시...:**가");
    assert_eq!(rich(&para("__결론__은")), "**결론**은");
    assert_eq!(rich(&para("_결론_은")), "*결론*은");
    assert_eq!(rich(&para("이것은__결론__은")), "이것은**결론**은");

    // Spaceless Korean emphasis (`***` and `**A****B**`).
    assert_eq!(rich(&para("***하느냐?***가")), "***하느냐?***가");
    assert_eq!(rich(&para("가***나***다")), "가***나***다");
    assert_eq!(rich(&para("**A****B**")), "**AB**");
    assert_eq!(rich(&para("**한글****강조**입니다")), "**한글강조**입니다");
    assert_eq!(rich(&para("**장점)****단점)**은")), "**장점)단점)**은");
    assert_eq!(rich(&para("__결론____요약__은")), "**결론요약**은");

    // Arithmetic and snake_case must NEVER trigger false italics.
    let math_expr = para("2 * 3 + 4 * 5");
    assert_eq!(math_expr.text, "2 * 3 + 4 * 5");
    assert!(math_expr.runs.iter().all(|r| r.style == 0));

    let snake = para("foo_bar_baz 한국어_일반_단어");
    assert_eq!(snake.text, "foo_bar_baz 한국어_일반_단어");
    assert!(snake.runs.iter().all(|r| r.style == 0));

    // Currency range must NOT swallow subsequent emphasis.
    assert_eq!(
        rich(&para("Between $100 and **$200**-$300")),
        "Between $100 and **$200**-$300"
    );
}

#[test]
fn hangul_and_cjk_terminate_bare_urls_while_preserving_parens_and_explicit_links() {
    // Hangul syllables stop bare URLs.
    let t = para("https://goat.si/docs에서 확인하세요");
    assert_eq!(t.links.len(), 1);
    assert_eq!(t.links[0].kind, LinkKind::Autolink);
    assert_eq!(t.links[0].href, "https://goat.si/docs");
    assert_eq!(
        rich(&t),
        "[https://goat.si/docs](https://goat.si/docs)에서 확인하세요"
    );

    // Balanced parentheses stay inside bare URL before Hangul particle.
    let t = para("https://goat.si/docs(v2)에서 보기");
    assert_eq!(t.links.len(), 1);
    assert_eq!(t.links[0].href, "https://goat.si/docs(v2)");
    assert_eq!(
        rich(&t),
        "[https://goat.si/docs(v2)](https://goat.si/docs(v2))에서 보기"
    );

    // Unmatched closing parenthesis before Hangul is excluded.
    let t = para("(https://goat.si/docs(v2))에서");
    assert_eq!(t.links.len(), 1);
    assert_eq!(t.links[0].href, "https://goat.si/docs(v2)");
    assert_eq!(
        rich(&t),
        "([https://goat.si/docs(v2)](https://goat.si/docs(v2)))에서"
    );

    // All required CJK Unicode blocks terminate bare URLs:
    // Jamo (\u1100), Compat Jamo (\u3131), Hangul (\uAC00), CJK punct/kana (\u3002, \u306E),
    // Han (\u4E2D), Fullwidth (\uFF08).
    for suffix in ["\u{1100}", "\u{3131}", "가", "。", "の", "中", "（참고）"] {
        let input = format!("https://goat.si/p{suffix}");
        let t = para(&input);
        assert_eq!(t.links.len(), 1, "suffix {suffix:?}");
        assert_eq!(t.links[0].href, "https://goat.si/p", "suffix {suffix:?}");
    }

    // Bare www. and goat-thread:// also terminate at Hangul.
    let t = para("www.goat.si/guide입니다");
    assert_eq!(t.links.len(), 1);
    assert_eq!(t.links[0].href, "http://www.goat.si/guide");
    assert_eq!(
        rich(&t),
        "[www.goat.si/guide](http://www.goat.si/guide)입니다"
    );

    let t = para("goat-thread://v1/thr_42에서 계속");
    assert_eq!(t.links.len(), 1);
    assert_eq!(t.links[0].href, "goat-thread://v1/thr_42");
    assert_eq!(
        rich(&t),
        "[goat-thread://v1/thr_42](goat-thread://v1/thr_42)에서 계속"
    );

    // Explicit `<...>` and `[...](...)` preserve Hangul/CJK paths.
    let t = para("<https://goat.si/문서> [가이드](https://goat.si/문서/가이드)");
    assert_eq!(t.links.len(), 2);
    assert_eq!(t.links[0].href, "https://goat.si/문서");
    assert_eq!(t.links[1].href, "https://goat.si/문서/가이드");
}

#[test]
fn backtick_safe_gfm_tables_preserve_escapes_alignments_and_caps() {
    let md = concat!(
        "| Type | Formula | Path |\n",
        "|:---|:---:|---:|\n",
        "| `string | number` | \\frac{1}{2} | C:\\Users\\goat |\n",
        "| ``a | `b` | c`` | x \\| y | `a \\| b` |\n",
    );
    let blocks = parse(md);
    assert_eq!(blocks.len(), 1);
    let NodeKind::Table {
        alignments,
        header,
        rows,
    } = &blocks[0].nodes[0].kind
    else {
        panic!("expected table, got {:?}", blocks[0].nodes[0].kind);
    };
    assert_eq!(
        alignments,
        &vec![Alignment::Left, Alignment::Center, Alignment::Right]
    );
    assert_eq!(header.len(), 3);
    assert_eq!(rows.len(), 2);

    assert_eq!(rich(&rows[0][0].text), "{string | number}");
    assert_eq!(rows[0][1].text.text, "\\frac{1}{2}");
    assert_eq!(rows[0][2].text.text, "C:\\Users\\goat");

    assert_eq!(rich(&rows[1][0].text), "{a | `b` | c}");
    assert_eq!(rows[1][1].text.text, "x | y");
    assert_eq!(rich(&rows[1][2].text), "{a | b}");

    // Column cap: 32 cols allowed, 33 cols degrades to paragraph.
    let ok_32 = format!(
        "|{}\n|{}\n|{}\n",
        " a |".repeat(32),
        " - |".repeat(32),
        " 1 |".repeat(32)
    );
    assert!(matches!(
        parse(&ok_32)[0].nodes[0].kind,
        NodeKind::Table { ref header, .. } if header.len() == 32
    ));
    let over_33 = format!(
        "|{}\n|{}\n|{}\n",
        " a |".repeat(33),
        " - |".repeat(33),
        " 1 |".repeat(33)
    );
    assert!(matches!(
        parse(&over_33)[0].nodes[0].kind,
        NodeKind::Paragraph { .. }
    ));

    // Row cap: 200 data rows allowed, 201 data rows degrades to paragraph.
    let ok_200 = format!("| a |\n|---|\n{}", "| 1 |\n".repeat(200));
    assert!(matches!(
        parse(&ok_200)[0].nodes[0].kind,
        NodeKind::Table { ref rows, .. } if rows.len() == 200
    ));
    let over_201 = format!("| a |\n|---|\n{}", "| 1 |\n".repeat(201));
    assert!(matches!(
        parse(&over_201)[0].nodes[0].kind,
        NodeKind::Paragraph { .. }
    ));

    // Total cell cap: 20 cols * (1 header + 99 rows) = 2000 allowed; 20 * (1 + 100) = 2020 degrades.
    let ok_2000 = format!(
        "|{}\n|{}\n{}",
        " a |".repeat(20),
        " - |".repeat(20),
        format!("|{}\n", " 1 |".repeat(20)).repeat(99)
    );
    assert!(matches!(
        parse(&ok_2000)[0].nodes[0].kind,
        NodeKind::Table { ref header, ref rows, .. } if header.len() == 20 && rows.len() == 99
    ));
    let over_2020 = format!(
        "|{}\n|{}\n{}",
        " a |".repeat(20),
        " - |".repeat(20),
        format!("|{}\n", " 1 |".repeat(20)).repeat(100)
    );
    assert!(matches!(
        parse(&over_2020)[0].nodes[0].kind,
        NodeKind::Paragraph { .. }
    ));
}
