//! Inline syntax, links and their targets.

mod support;

use goat2_client_markdown::{BlockedReason, LinkKind, LinkTarget, NodeKind, RichText, parse};
use support::rich;

fn para(doc: &str) -> RichText {
    match &parse(doc)[0].nodes[0].kind {
        NodeKind::Paragraph { text } | NodeKind::Heading { text, .. } => text.clone(),
        other => panic!("not a paragraph: {other:?}"),
    }
}

fn check(doc: &str, want: &str) {
    assert_eq!(rich(&para(doc)), want, "doc: {doc:?}");
}

#[test]
fn emphasis() {
    check("*a* **b** ***c***", "*a* **b** ***c***");
    check("_a_ __b__", "*a* **b**");
    check("snake_case_name", "snake_case_name");
    check("a*b*c", "a*b*c");
    check("**a*", "**a*");
    // The outline marks each run: "b" is emphasis and strong.
    check("*a **b** c*", "*a ****b**** c*");
    check("x * a *", "x * a *");
    // Emphasis inside emphasis is still emphasis: one flat run.
    check("*(*foo*)*", "*(foo)*");
}

#[test]
fn strikethrough_needs_two_tildes() {
    check("~~gone~~", "~~gone~~");
    check("~one~", "~one~");
    check("~/.goat2 and a~b", "~/.goat2 and a~b");
    check("a ~~~three~~~", "a ~~~three~~~");
}

#[test]
fn cjk_emphasis() {
    check("**한글(강조)**입니다", "**한글(강조)**입니다");
    check(
        "**Windows 11 Pro, 버전 10.0.26200 (빌드 26200)**이며",
        "**Windows 11 Pro, 버전 10.0.26200 (빌드 26200)**이며",
    );
    check("「**강조**」를", "「**강조**」를");
    check("*日本語*です", "*日本語*です");
}

#[test]
fn code_spans() {
    check("`` a ` b ``", "{a ` b}");
    check("` a `", "{a}");
    check("`  `", "{  }");
    check("\\`code`", "`code`");
    check("`a\nb`", "{a b}");
    check("```x`", "```x`");
}

#[test]
fn escapes_entities_breaks() {
    check("\\*no\\* \\_", "*no* _");
    check(
        "&amp; &copy; &#35; &#x1F600; &bogus; &#0;",
        "& © # 😀 &bogus; \u{FFFD}",
    );
    check("a  \nb\\\nc\nd", "a//b//c/d");
    check("trailing  ", "trailing");
    // Spaces from entities are text, not a hard break.
    check("a&#32;&#32;\nb", "a  /b");
}

#[test]
fn links_and_images() {
    check("[a](https://x.y \"T\")", "[a](https://x.y)");
    check("[a](<b c>)", "[a](b c)");
    check("[a](b(c)d)", "[a](b(c)d)");
    check("[a]( b )", "[a](b)");
    check("[a](b 'c') [d](e (f))", "[a](b) [d](e)");
    check("[a] (b)", "[a] (b)");
    check("[a](b c)", "[a](b c)");
    // An image inside a link: one link holding the image.
    check("[![moon](moon.jpg)](/uri)", "[![moon](moon.jpg)](/uri)");
    // Links cannot contain links: the inner one wins, the outer brackets stay text.
    check("[a [b](c)](d)", "[a [b](c)](d)");
    check("![a *b*](i.png)", "![a b](i.png)");
    // CommonMark: an image description may hold a link; the alt text is its plain text.
    check("![foo [bar](/url)](/url2)", "![foo bar](/url2)");
    check("[**bold** link](u)", "[**bold** link](u)");
    check("*[a*](b)", "*[a*](b)");
    let t = para("[](u)");
    assert_eq!(t.links.len(), 1);
    assert_eq!(t.links[0].display.utf16_len(), 0);
    let t = para("![](x.png)");
    assert_eq!(t.links[0].kind, LinkKind::Image);
}

#[test]
fn autolinks() {
    check(
        "<https://a.b/c> <me@x.io>",
        "[https://a.b/c](https://a.b/c) [me@x.io](mailto:me@x.io)",
    );
    check(
        "see https://a.b/c). and www.ex.com/p?",
        "see [https://a.b/c](https://a.b/c)). and [www.ex.com/p](http://www.ex.com/p)?",
    );
    check(
        "(https://a.b/x(y))",
        "([https://a.b/x(y)](https://a.b/x(y)))",
    );
    check(
        "thread goat-thread://v1/thr_1.",
        "thread [goat-thread://v1/thr_1](goat-thread://v1/thr_1).",
    );
    check("**https://a.b**", "[**https://a.b**](https://a.b)");
    check(
        "xhttps://a.b xwww.a.b www.x",
        "xhttps://a.b xwww.a.b [www.x](http://www.x)",
    );
    check(
        "http://localhost:3000/x",
        "[http://localhost:3000/x](http://localhost:3000/x)",
    );
    check("[https://a.b](https://c.d)", "[https://a.b](https://c.d)");
}

#[test]
fn link_targets_are_classified_after_decoding() {
    let target = |doc: &str| para(doc).links[0].target.clone();
    let dangerous = LinkTarget::Blocked {
        reason: BlockedReason::DangerousScheme,
    };
    for doc in [
        "[x](javascript:alert(1))",
        "[x](JavaScript:alert(1))",
        "[x](java&#9;script:alert(1))",
        "[x](java&#x09;script:alert(1))",
        "[x](&#106;avascript:alert(1))",
        "[x](<javascript:alert(1)>)",
        "[x](vbscript:x)",
        "![x](data:image/png;base64,AA)",
        "<javascript:alert(1)>",
    ] {
        assert_eq!(target(doc), dangerous, "{doc}");
    }
    assert_eq!(
        target("[f](src/lib.rs#L10-L20)"),
        LinkTarget::File {
            path: "src/lib.rs".into(),
            line: Some(10),
            column: None,
            end_line: Some(20),
            network: false,
        }
    );
    assert_eq!(
        target("[t](goat-thread://v1/thr_abc)"),
        LinkTarget::Thread {
            thread_id: "thr_abc".into()
        }
    );
    assert_eq!(
        target("[t](codex://threads/019A2B3C-4d5e-7f60-8a9b-0c1d2e3f4a5b)"),
        LinkTarget::Thread {
            thread_id: "codex-019a2b3c-4d5e-7f60-8a9b-0c1d2e3f4a5b".into()
        }
    );
    for other in ["[t](codex://threads/new)", "[t](codex://settings)"] {
        let blocked = matches!(target(other), LinkTarget::Blocked { .. });
        assert!(blocked, "{other}");
    }
    assert!(matches!(
        target("[u](file://server/share/a.txt)"),
        LinkTarget::File { network: true, .. }
    ));
    // The decoded destination is kept, blocked or not.
    assert_eq!(
        para("[x](java&#9;script:1)").links[0].href,
        "java\tscript:1"
    );
}

#[test]
fn reversed_github_pr_links_keep_their_style_and_open_the_pr() {
    let url = "https://github.com/goat-si/goat/pull/7598";
    let doc = format!("병합 **[{url}](#7598)** 완료");
    let t = para(&doc);
    assert_eq!(t.text, "병합 #7598 완료");
    assert_eq!(t.links[0].href, url);
    assert_eq!(t.links[0].target, LinkTarget::Web { url: url.into() });
    let run = t.runs.iter().find(|r| r.link == Some(0)).unwrap();
    assert_eq!(run.style, goat2_client_markdown::STYLE_STRONG);
    assert_eq!(run.display.utf16_len(), 5);
    assert_eq!(
        &doc[run.source.byte_start as usize..run.source.byte_end as usize],
        "#7598"
    );
    let rich = goat2_client_markdown::parse_rich(&doc);
    let goat2_client_markdown::RichNodeKind::Paragraph { text } = &rich.blocks[0].nodes[0].kind
    else {
        panic!()
    };
    assert_eq!(text.text, t.text);
    assert_eq!(text.links, t.links);
}

#[test]
fn only_a_matching_github_pr_number_can_replace_an_anchor() {
    let url = "https://github.com/team-1/repo_name/pull/17";
    check(&format!("[{url}](#17)"), &format!("[#17]({url})"));
    for label in [
        "Section",
        "https://github.com/team-1/repo_name/pull/18",
        "https://github.com.example/team/repo/pull/17",
        "https://github.com/team/../pull/17",
        "https://github.com/team/repo/issues/17",
        "https://github.com/team/repo/pull/17/files",
    ] {
        let doc = format!("[{label}](#17)");
        check(&doc, &doc);
    }
    check(&format!("![{url}](#17)"), &format!("![{url}](#17)"));
    assert!(para(&format!("`[{url}](#17)`")).links.is_empty());
    assert_eq!(
        para(&format!("[{url}](#17 \"Title\")")).links[0].href,
        "#17"
    );
}

#[test]
fn link_spans() {
    let doc = "x [ab](u) y";
    let t = para(doc);
    let link = &t.links[0];
    assert_eq!(
        &t.text[link.display.byte_start as usize..link.display.byte_end as usize],
        "ab"
    );
    assert_eq!(
        &doc[link.source.byte_start as usize..link.source.byte_end as usize],
        "[ab](u)"
    );
    let run = t.runs.iter().find(|r| r.link.is_some()).expect("link run");
    assert_eq!(
        &doc[run.source.byte_start as usize..run.source.byte_end as usize],
        "ab"
    );
}

#[test]
fn cjk_style_runs_before_particles() {
    use goat2_client_markdown::{STYLE_CODE, STYLE_EMPHASIS, STYLE_STRIKETHROUGH, STYLE_STRONG};
    let input = "잠시 뒤 `.3` 올라가면 거기에 **버스트 리렌더 제거(#6011) + Labs/구코드 정리(#6015) + 멀티 봇 Pen 2 캐시(#6017) + 전수 캐시 지연 수정 + `IMG_3390~3392` 수정(#6016)**까지 한꺼번에 얹혀서 재접속·전환 반응까지 훨씬 더 빠릿해질 겁니다.";
    let rendered = para(input);
    assert_eq!(rendered.text, input.replace("**", "").replace('`', ""));
    assert!(
        rendered
            .runs
            .iter()
            .any(|r| r.style == STYLE_CODE | STYLE_STRONG)
    );
    for (input, expected, style) in [
        ("한국어__(설명)__은", "한국어(설명)은", STYLE_STRONG),
        ("日本語_「引用」_に", "日本語「引用」に", STYLE_EMPHASIS),
        ("中文**（说明）**的", "中文（说明）的", STYLE_STRONG),
        ("~~취소(1)~~도", "취소(1)도", STYLE_STRIKETHROUGH),
        (
            "***기울임(예)***을",
            "기울임(예)을",
            STYLE_STRONG | STYLE_EMPHASIS,
        ),
    ] {
        let result = para(input);
        assert_eq!(result.text, expected);
        assert!(result.runs.iter().any(|r| r.style == style));
        assert_eq!(result.runs.last().unwrap().style, 0);
    }
}

#[test]
fn cjk_syntax_in_opaque_regions() {
    for input in [
        "$한국어__(설명)__은$",
        "$$\n**한글(예)**도\n$$",
        "<div>**한글(예)**도</div>",
        r#"<span title="한국어__(설명)__은">"#,
        "https://example.com/a_b_(c)",
        "foo_bar_baz snake_case_ident",
        "**미완성(예)",
    ] {
        let result = para(input);
        assert_eq!(result.text, input);
        assert!(result.runs.iter().all(|r| r.style == 0));
    }
}

#[test]
fn a_dollar_in_code_never_closes_math() {
    check("$수식 `코드$값`", "$수식 {코드$값}");
    check(
        "가격은 $5, ``echo `$x` 종결``",
        "가격은 $5, {echo `$x` 종결}",
    );
    check(
        "가격은 $5, `echo $x` **확인(1)**도",
        "가격은 $5, {echo $x} **확인(1)**도",
    );
    check("$x `b$ c` d$ **확인(1)**도", "$x `b$ c` d$ **확인(1)**도");
}
