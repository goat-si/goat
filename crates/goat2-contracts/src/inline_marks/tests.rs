use std::borrow::Cow;
use std::time::{Duration, Instant};

use super::*;
use crate::{EnvironmentThemeRecord, EnvironmentThemeVariants};

/// A small deterministic generator, so a failure repeats.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % limit as u64) as usize
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len())]
    }
}

#[test]
fn text_without_a_mark_is_borrowed() {
    for text in ["", "a: b", "결론: **완료**", "```\ncode\n```", ":marker[x]"] {
        assert!(matches!(strip_inline_marks(text), Cow::Borrowed(_)));
        assert!(matches!(
            parse_inline_marks(text),
            InlineMarkedText { text: Cow::Borrowed(_), marks } if marks.capacity() == 0
        ));
    }
    assert!(matches!(strip_inline_marks("`:mark[x]`"), Cow::Borrowed(_)));
}

#[test]
fn any_text_gives_ordered_spans_on_character_borders() {
    let pieces = [
        ":mark[",
        ":mark",
        ":",
        "[",
        "]",
        "{",
        "}",
        "rank=1",
        "tone=good",
        "rank=",
        "\"",
        "'",
        " ",
        "\n",
        "\n\n",
        "`",
        "```",
        "\n```\n",
        "~~~",
        "\\",
        "가",
        "🎉",
        "é",
        "- ",
        "> ",
        "| ",
        "    ",
        "# ",
        "a",
        ",",
        "=",
        "\r\n",
        "\t",
        "1. ",
        "---\n",
    ];
    let mut random = Random(0x9e37_79b9_7f4a_7c15);
    for _ in 0..40_000 {
        let text: String = (0..random.below(24))
            .map(|_| random.pick(&pieces))
            .collect();
        for (marked, stripped) in [
            (parse_inline_marks(&text), strip_inline_marks(&text)),
            (
                parse_inline_marks_streaming(&text),
                strip_inline_marks_streaming(&text),
            ),
        ] {
            assert_eq!(marked.text, stripped, "{text:?}");
            let mut at = 0;
            for mark in &marked.marks {
                assert!(at <= mark.start && mark.start < mark.end, "{text:?}");
                assert!(marked.text.get(mark.start..mark.end).is_some(), "{text:?}");
                let utf16 = |to: usize| marked.text[..to].encode_utf16().count();
                assert_eq!(utf16(mark.start), mark.utf16_start, "{text:?}");
                assert_eq!(utf16(mark.end), mark.utf16_end, "{text:?}");
                at = mark.end;
            }
        }
        assert!(text.is_char_boundary(inline_mark_safe_prefix_len(&text)));
    }
}

/// A message with well-formed marks: its source, its text and its marks.
fn message(random: &mut Random) -> (String, String, Vec<(String, u8, &'static str)>) {
    let words = [
        "결론은",
        "캐시",
        "done",
        "**굵게**",
        "`a]b`",
        "[링크](https://example.test/x)",
        "🎉",
        "arr[0]",
    ];
    let (mut source, mut plain, mut marks) = (String::new(), String::new(), Vec::new());
    for _ in 0..1 + random.below(8) {
        match random.below(9) {
            // A backtick nothing closes, brackets inside a label, and braces that hold prose.
            3 => {
                source.push_str("\n\n5` :mark[tall]{rank=2} [x] y\n\n");
                plain.push_str("\n\n5` tall [x] y\n\n");
                marks.push(("tall".to_owned(), 2, "neutral"));
            }
            4 => {
                source.push_str(":mark[see [1] and [2]]{rank=1} ");
                plain.push_str("see [1] and [2] ");
                marks.push(("see [1] and [2]".to_owned(), 1, "neutral"));
            }
            5 => {
                source.push_str(":mark[Voice]{the words stay here} :mark[a] b ");
                plain.push_str("Voice{the words stay here} a b ");
                marks.push(("Voice".to_owned(), 2, "neutral"));
                marks.push(("a".to_owned(), 2, "neutral"));
            }
            0 => {
                let code = "\n\n```\n:mark[code]{rank=1}\n```\n\n";
                source.push_str(code);
                plain.push_str(code);
            }
            1 => {
                source.push_str("\n- ");
                plain.push_str("\n- ");
            }
            2 => {
                let word = random.pick(&words);
                source.push_str(word);
                plain.push_str(word);
            }
            _ => {
                let label = [random.pick(&words), random.pick(&words)].join(" ");
                let rank = 1 + random.below(3);
                let tone = InlineMarkTone::ALL[random.below(4)].as_str();
                source.push_str(&format!(":mark[{label}]{{rank={rank} tone={tone}}} "));
                plain.push_str(&format!("{label} "));
                marks.push((label, rank as u8, tone));
            }
        }
    }
    (source, plain, marks)
}

#[test]
fn well_formed_marks_come_back_as_written() {
    let mut random = Random(42);
    for _ in 0..5_000 {
        let (source, plain, expected) = message(&mut random);
        let marked = parse_inline_marks(&source);
        assert_eq!(marked.text, plain, "{source:?}");
        let marks: Vec<_> = marked
            .marks
            .iter()
            .map(|m| {
                let text = marked.text[m.start..m.end].to_owned();
                (text, m.rank.number(), m.tone.as_str())
            })
            .collect();
        assert_eq!(marks, expected, "{source:?}");
    }
}

#[test]
fn no_prefix_of_a_stream_shows_mark_syntax() {
    let mut random = Random(7);
    for _ in 0..400 {
        let (source, _, _) = message(&mut random);
        let visible = source.replace("```\n:mark[code]{rank=1}\n```", "");
        let mut before = String::new();
        for (end, _) in visible.char_indices() {
            let part = &visible[..end];
            let shown = parse_inline_marks_streaming(part).text;
            // What a person has read never changes: Slack can only append.
            assert!(
                shown.starts_with(&before),
                "{part:?}: {before:?} -> {shown:?}"
            );
            before = shown.to_string();
            let shown = shown.replace("{the words stay here}", "");
            let shown = shown.split("{the").next().unwrap_or_default();
            assert!(!shown.contains(":mark"), "{part:?} -> {shown:?}");
            assert!(!shown.contains('{'), "{part:?} -> {shown:?}");
            assert!(!shown.ends_with([':', '}']), "{part:?} -> {shown:?}");
            let safe = &part[..inline_mark_safe_prefix_len(part)];
            assert_eq!(
                parse_inline_marks(safe),
                parse_inline_marks_streaming(safe),
                "{part:?}"
            );
        }
    }
}

#[test]
fn the_safe_prefix_ends_before_an_unfinished_mark() {
    for (text, safe) in [
        ("done :mark[a]{rank=1}", "done :mark[a]{rank=1}"),
        ("a :mark[b", "a "),
        ("a :mark[b]{ra", "a "),
        ("a :mark[b :mark[c]{ra", "a "),
        ("a :ma", "a "),
        ("a :mark[b\n\nc", "a :mark[b\n\nc"),
        ("a :mark[b]", "a "),
        ("a ` :mark[b]", "a ` "),
    ] {
        assert_eq!(&text[..inline_mark_safe_prefix_len(text)], safe, "{text:?}");
    }
}

#[test]
fn hostile_input_takes_linear_time() {
    let ticks: String = (1..900).map(|n| "`".repeat(n) + " ").collect();
    let size = 400_000;
    for piece in [
        ":mark[",
        ":mark[]",
        ":mark[a]{",
        ":mark[a]{rank=1 ",
        ":mark[a] {",
        "[",
        ":mark[[",
        "]{",
        ":mark[a]{rank=\"",
        "` :mark[",
        "`` ` ",
        ":",
        "> ",
        "- ",
        "* ",
        "1. ",
        "- * ",
        "> - ",
        "- - -\n",
        "{a ",
        "]{a",
        "| :mark[",
        "\\",
        ticks.as_str(),
    ] {
        let body = piece.repeat(size / piece.len());
        let started = Instant::now();
        for text in [
            format!(":mark[{body}"),
            format!("{body}x\n\n:mark[a]{{rank=1}}"),
            format!("{body}\n:mark[a]"),
        ] {
            parse_inline_marks(&text);
            parse_inline_marks_streaming(&text);
        }
        let took = started.elapsed();
        // Quadratic work on this much text takes minutes.
        assert!(took < Duration::from_secs(10), "{piece:.20?} took {took:?}");
    }
}

#[test]
fn ranks_are_numbers_and_colors_are_hex() {
    assert_eq!(
        serde_json::to_string(&InlineMarkRank::KeyPoint).unwrap(),
        "2"
    );
    assert!(serde_json::from_str::<InlineMarkRank>("4").is_err());
    let color = |raw: &str| InlineMarkColor::parse(raw).map(String::from);
    assert_eq!(color("#FA0").as_deref(), Some("#ffaa00"));
    assert_eq!(color(" #ABCDEF80 ").as_deref(), Some("#abcdef80"));
    for bad in ["red", "#12345", "#ggg", "url(x)", "#", "#가나"] {
        assert_eq!(color(bad), None, "{bad}");
    }
}

fn record(extra: serde_json::Value) -> EnvironmentThemeRecord {
    let mut theme = serde_json::json!({
        "id": "t", "label": "T", "appearance": "dark", "colors": {"canvas": "#101010"},
        "updatedAt": "2026-12-24T00:00:00Z"
    });
    theme
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    serde_json::from_value(theme).unwrap()
}

#[test]
fn a_theme_without_marks_is_written_as_before() {
    let theme = record(serde_json::json!({"variants": {"light": {"canvas": "#ffffff"}}}));
    assert_eq!(theme.marks, None);
    assert_eq!(
        serde_json::to_value(&theme.variants).unwrap(),
        serde_json::json!({"light": {"canvas": "#ffffff"}})
    );
    assert!(serde_json::to_value(&theme).unwrap().get("marks").is_none());
}

#[test]
fn a_theme_keeps_its_marks_and_those_of_its_variants() {
    let marks = serde_json::json!({
        "shape": "band", "intensity": "medium", "ranks": {"1": "#ffd666"}, "tones": {"warn": "#ff8866"}
    });
    let variants =
        serde_json::json!({"light": {"canvas": "#ffffff", "marks": {"ranks": {"1": "#aa7700"}}}});
    let theme = record(serde_json::json!({"marks": marks, "variants": variants}));
    let written = serde_json::to_value(&theme).unwrap();
    assert_eq!(written["marks"], marks);
    assert_eq!(written["variants"], variants);
    let Some(EnvironmentThemeVariants {
        light: Some(light), ..
    }) = theme.variants
    else {
        panic!("the light variant is there");
    };
    // The colors read as before: marks are not a color role.
    assert_eq!(light.keys().collect::<Vec<_>>(), ["canvas"]);
}

#[test]
fn marks_this_build_cannot_read_leave_the_theme_readable() {
    for marks in [
        serde_json::json!({"shape": "glow"}),
        serde_json::json!({"ranks": {"1": "url(https://example.test)"}}),
        serde_json::json!("band"),
        serde_json::json!(null),
    ] {
        let theme = record(serde_json::json!({
            "marks": marks, "variants": {"dark": {"text": "#ffffff", "marks": marks}}
        }));
        assert_eq!(theme.marks, None);
        let dark = theme.variants.unwrap().dark.unwrap();
        assert_eq!((dark.marks, dark.colors.len()), (None, 1));
    }
}

#[test]
fn a_published_theme_with_marks_nobody_can_read_is_refused() {
    let call = |marks: serde_json::Value, variant: serde_json::Value| {
        serde_json::from_value::<crate::AppearanceThemeSetInput>(serde_json::json!({
            "clientRequestId": "k", "marks": marks,
            "variants": {"dark": {"canvas": "#101010", "marks": variant}}
        }))
    };
    let (good, bad) = (
        serde_json::json!({"shape": "band"}),
        serde_json::json!({"shape": "glow"}),
    );
    assert!(call(good.clone(), good.clone()).is_ok());
    assert!(call(bad.clone(), good.clone()).is_err());
    let refused = call(good, bad).unwrap_err().to_string();
    assert!(refused.starts_with("dark.marks: "), "{refused}");
}
