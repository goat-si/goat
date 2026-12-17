//! Suppress common silence transcriptions without substring matching ordinary speech.

pub(super) fn guard(text: &str, voiced_ms: u32) -> Option<String> {
    let words: Vec<_> = text.split_whitespace().collect();
    if words.is_empty() || (voiced_ms < 250 && words.len() > 6) {
        return None;
    }
    let clean = collapse_runs(&words);
    if phantom(&clean) { None } else { Some(clean) }
}

fn collapse_runs(words: &[&str]) -> String {
    let mut rest = words;
    let mut out = String::new();
    while !rest.is_empty() {
        // A phrase with a digit of any script repeats on purpose ("7 7 7", "７ ７ ７"): only a loop of words collapses.
        let width = (1..=6.min(rest.len() / 3)).find(|&n| {
            rest[..n] == rest[n..2 * n]
                && rest[..n] == rest[2 * n..3 * n]
                && !rest[..n]
                    .iter()
                    .any(|word| word.chars().any(char::is_numeric))
        });
        let (phrase, tail) = rest.split_at(width.unwrap_or(1));
        for word in phrase {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(word);
        }
        rest = tail;
        if width.is_some() {
            while let Some(tail) = rest.strip_prefix(phrase) {
                rest = tail;
            }
        }
    }
    out
}

fn phantom(text: &str) -> bool {
    let normalized = text
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_ascii_lowercase();
    let compact: String = normalized.chars().filter(|c| c.is_alphanumeric()).collect();
    if matches!(
        compact.as_str(),
        "" | "시청해주셔서감사합니다"
            | "시청해주셔서고맙습니다"
            | "시청감사합니다"
            | "구독과좋아요부탁드려요"
            | "구독과좋아요부탁드립니다"
            | "자막제공"
    ) || matches!(
        normalized.as_str(),
        "thanks for watching" | "thank you for watching" | "please subscribe" | "subtitles by"
    ) {
        return true;
    }
    if let Some(name) = normalized
        .strip_prefix("mbc 뉴스")
        .or_else(|| normalized.strip_prefix("mbc뉴스"))
        .and_then(|s| s.strip_suffix("입니다"))
    {
        let name = name.trim().trim_matches(['.', '…']).trim();
        return name.chars().count() <= 5 && name.chars().all(|c| ('가'..='힣').contains(&c));
    }
    // Require a credit prefix and a short name, not a mention elsewhere in a sentence.
    ["subtitles by ", "자막 제공: ", "자막제공: "]
        .iter()
        .any(|prefix| {
            normalized.strip_prefix(prefix).is_some_and(|name| {
                name.split_whitespace().count() <= 4
                    && name
                        .chars()
                        .all(|c| c.is_alphanumeric() || " .'-_".contains(c))
            })
        })
}

#[cfg(test)]
#[path = "transcript_guard_tests.rs"]
mod tests;
