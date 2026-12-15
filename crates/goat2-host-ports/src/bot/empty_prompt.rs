//! `EmptyPromptFilter`: whether a reply's trailing `NEEDS INPUT:` footer asks the person for
//! anything.
//!
//! Models often close a reply with a polite footer such as `NEEDS INPUT: none` or
//! `입력 필요: 없음`. Such a footer asks nothing, so it must never make a thread look like it waits
//! on the person ("Needs You") or park work. The filter is pure and deterministic: it reads only
//! the last non-blank line, matches the label in English or Korean (case, markdown emphasis,
//! bullets and full-width colons tolerated), and compares the value with
//! [EMPTY_PROMPT_PHRASES], a multilingual list of "nothing needed" answers. A footer whose value
//! is a real question is [FooterVerdict::Asks] and is kept as written.
use std::borrow::Cow;

/// Values that mean "nothing needed", compared after trimming quotes, brackets, emphasis and
/// trailing punctuation, case-insensitively.
pub const EMPTY_PROMPT_PHRASES: &[&str] = &[
    "none",
    "n/a",
    "na",
    "nil",
    "null",
    "nothing",
    "no",
    "nope",
    "not needed",
    "no input needed",
    "nothing needed",
    "nothing required",
    "-",
    "—",
    "(none)",
    "없음",
    "없습니다",
    "없어요",
    "필요 없음",
    "필요없음",
    "해당 없음",
    "없음.",
    "无",
    "没有",
    "無",
    "不需要",
    "なし",
    "ありません",
    "特になし",
    "нет",
    "ничего",
    "ninguno",
    "ninguna",
    "nada",
    "aucun",
    "aucune",
    "rien",
    "keine",
    "keiner",
    "nichts",
    "nenhum",
    "nenhuma",
    "nessuno",
    "niente",
    "geen",
    "yok",
];

/// What a reply's last line says about input from the person.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FooterVerdict {
    /// No `NEEDS INPUT` footer on the last non-blank line.
    Absent,
    /// A footer that asks nothing.
    Empty,
    /// A footer that asks the person this.
    Asks(String),
}

/// The footer filter ([FooterVerdict]).
pub struct EmptyPromptFilter;

fn trim_marks(s: &str) -> &str {
    s.trim_matches(|c: char| {
        c.is_whitespace()
            || matches!(
                c,
                '"' | '\''
                    | '('
                    | ')'
                    | '['
                    | ']'
                    | '{'
                    | '}'
                    | '“'
                    | '”'
                    | '‘'
                    | '’'
                    | '`'
                    | '*'
                    | '_'
                    | '.'
                    | '。'
                    | '!'
                    | '！'
                    | '~'
                    | '…'
            )
    })
}

fn footer(line: &str) -> Option<&str> {
    let mut s = line.trim_start();
    s = s.trim_start_matches(|c: char| {
        c.is_whitespace() || matches!(c, '-' | '*' | '>' | '`' | '_')
    });
    let rest = if s.get(..11).is_some_and(|p| {
        p.eq_ignore_ascii_case("needs input") || p.eq_ignore_ascii_case("needs_input")
    }) {
        &s[11..]
    } else {
        s.strip_prefix("입력 필요")?
    };
    let boundary = rest.chars().next();
    if boundary
        .is_some_and(|c| !c.is_whitespace() && !matches!(c, '*' | '_' | '`' | ':' | '：' | '-'))
    {
        return None;
    }
    let rest = rest.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, '*' | '_' | '`'));
    if rest.is_empty() {
        return Some(rest);
    }
    let rest = rest
        .strip_prefix(':')
        .or_else(|| rest.strip_prefix('：'))
        .or_else(|| rest.strip_prefix('-'))
        .unwrap_or(rest);
    Some(rest.trim().trim_start_matches(['*', '_', '`']).trim())
}

impl EmptyPromptFilter {
    /// Whether a footer's value (or a request's whole text) means "nothing needed". An empty
    /// value counts as nothing needed.
    pub fn is_empty_prompt(value: &str) -> bool {
        let normalized = trim_marks(value).to_lowercase();
        normalized.is_empty()
            || EMPTY_PROMPT_PHRASES
                .iter()
                .any(|phrase| trim_marks(phrase).to_lowercase() == normalized)
    }

    /// The verdict on `text`'s last non-blank line.
    pub fn classify(text: &str) -> FooterVerdict {
        let Some(line) = text.lines().rev().find(|line| !line.trim().is_empty()) else {
            return FooterVerdict::Absent;
        };
        match footer(line) {
            None => FooterVerdict::Absent,
            Some(value) if Self::is_empty_prompt(value) => FooterVerdict::Empty,
            Some(value) => FooterVerdict::Asks(value.to_owned()),
        }
    }

    /// `text` without an [FooterVerdict::Empty] footer (and the blank lines before it); any other
    /// text is returned unchanged.
    pub fn strip_empty_footer(text: &str) -> Cow<'_, str> {
        if Self::classify(text) != FooterVerdict::Empty {
            return Cow::Borrowed(text);
        }
        let end = text.trim_end_matches(char::is_whitespace);
        let start = end.rfind('\n').map_or(0, |i| i + 1);
        Cow::Borrowed(text[..start].trim_end_matches(char::is_whitespace))
    }

    /// Whether a question put to the person (its non-empty summary) asks nothing: an empty
    /// footer, or only a "nothing needed" phrase. An empty summary is not judged here: a request
    /// with no words may still be real.
    pub fn asks_nothing(summary: &str) -> bool {
        let summary = summary.trim();
        !summary.is_empty()
            && (Self::classify(summary) == FooterVerdict::Empty || Self::is_empty_prompt(summary))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn phrases_and_variants() {
        assert!(EMPTY_PROMPT_PHRASES.len() >= 25);
        for phrase in EMPTY_PROMPT_PHRASES {
            assert_eq!(
                EmptyPromptFilter::classify(&format!("reply\nNEEDS INPUT: {phrase}")),
                FooterVerdict::Empty,
                "{phrase}"
            );
        }
        for text in [
            "- **NEEDS INPUT:** 없음",
            "> `Needs input`: none",
            "* NEEDS_INPUT： (none)",
            "입력 필요: 없습니다",
            "NEEDS INPUT",
            "NEEDS INPUT - none",
            "NEEDS INPUT none",
        ] {
            assert_eq!(
                EmptyPromptFilter::classify(text),
                FooterVerdict::Empty,
                "{text}"
            );
        }
    }
    #[test]
    fn requests_absence_and_strip() {
        for value in ["which branch should I use?", "없음이 아니라 배포 승인 필요"] {
            let text = format!("hello\nNEEDS INPUT: {value}\n");
            assert_eq!(
                EmptyPromptFilter::classify(&text),
                FooterVerdict::Asks(value.into())
            );
            assert_eq!(EmptyPromptFilter::strip_empty_footer(&text), text);
        }
        for text in [
            "hello",
            "NEEDS INPUT: none\nmore text",
            "NEEDS INPUTTING: none",
        ] {
            assert_eq!(EmptyPromptFilter::classify(text), FooterVerdict::Absent);
        }
        assert_eq!(
            EmptyPromptFilter::strip_empty_footer("hello\n\nNEEDS INPUT: none\n\n"),
            "hello"
        );
        for nothing in [
            "NEEDS INPUT: none",
            "없음",
            "  n/a. ",
            "**NEEDS INPUT:** なし",
        ] {
            assert!(EmptyPromptFilter::asks_nothing(nothing), "{nothing}");
        }
        for real in [
            "",
            "   ",
            "Approve the deploy?",
            "NEEDS INPUT: which branch?",
        ] {
            assert!(!EmptyPromptFilter::asks_nothing(real), "{real:?}");
        }
    }
}
