//! Episodic text filters: dump and chatter detection, durable-signal cues, PII checks and bounded
//! sanitizers.

use std::collections::HashSet;
use std::sync::LazyLock;
use unicode_normalization::UnicodeNormalization;

use regex::Regex;

use super::{MAX_TOUCHED_PATHS_PER_ENTRY, neutralize_episodic_text, scan_for_secrets_and_pii};

pub(super) fn sanitize_tag_value(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.trim().chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.') {
            out.push(ch);
        } else {
            out.push('-');
        }
    }
    let trimmed = out.trim_matches('-');
    if trimmed.is_empty() {
        "unknown".to_owned()
    } else if trimmed.len() > 64 {
        trimmed[..64].to_owned()
    } else {
        trimmed.to_owned()
    }
}

pub(super) fn sanitize_touched_paths(paths: &[String]) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for raw in paths {
        let cleaned = neutralize_episodic_text(raw).replace('`', "");
        let trimmed = cleaned.trim();
        if trimmed.is_empty() || trimmed.len() > 240 {
            continue;
        }
        if scan_for_secrets_and_pii(trimmed).is_err() {
            continue;
        }
        if seen.insert(trimmed.to_owned()) {
            out.push(trimmed.to_owned());
            if out.len() >= MAX_TOUCHED_PATHS_PER_ENTRY {
                break;
            }
        }
    }
    out
}

pub(super) fn cap_bullets_to_budget(bullets: Vec<String>, max_chars: usize) -> Vec<String> {
    let mut out = Vec::new();
    let mut used = 0usize;
    for bullet in bullets {
        if used >= max_chars {
            break;
        }
        let remaining = max_chars.saturating_sub(used);
        let len = bullet.chars().count();
        if len <= remaining {
            used += len;
            out.push(bullet);
        } else if remaining >= 24 {
            out.push(truncate_chars(&bullet, remaining));
            break;
        } else {
            break;
        }
    }
    out
}

fn truncate_chars(text: &str, max_chars: usize) -> String {
    let total = text.chars().count();
    if total <= max_chars {
        return text.to_owned();
    }
    if max_chars <= 1 {
        return "…".to_owned();
    }
    let mut out: String = text.chars().take(max_chars - 1).collect();
    // Trim trailing partial whitespace cleanly before ellipsis.
    while out.ends_with(char::is_whitespace) {
        out.pop();
    }
    out.push('…');
    out
}

pub(super) fn strip_fenced_code_blocks(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut in_fence = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            in_fence = !in_fence;
            out.push('\n');
            continue;
        }
        if !in_fence {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

pub(super) fn is_whole_message_dump(text: &str) -> bool {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return true;
    }
    // Whole JSON object/array payload.
    if ((trimmed.starts_with('{') && trimmed.ends_with('}'))
        || (trimmed.starts_with('[') && trimmed.ends_with(']')))
        && (trimmed.contains("\":") || trimmed.lines().count() > 2)
    {
        return true;
    }
    // Whole HTML document.
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("<!doctype html") || lower.starts_with("<html") {
        return true;
    }
    // Multi-line git diff or stack trace dump.
    if trimmed.contains("diff --git ")
        || trimmed.contains("Traceback (most recent call last)")
        || trimmed.contains("stack backtrace:")
        || STACK_PANIC_RE.is_match(trimmed)
    {
        // Only treat whole message as dump if the majority of lines are dump-like; otherwise
        // individual dump lines are stripped below while preserving user sentences around them.
        let lines: Vec<&str> = trimmed.lines().filter(|l| !l.trim().is_empty()).collect();
        let dump_lines = lines.iter().filter(|l| is_raw_dump_line(l)).count();
        if !lines.is_empty() && dump_lines * 2 >= lines.len() {
            return true;
        }
    }
    false
}

pub(super) fn is_raw_dump_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("stack backtrace:")
        || lower.contains("traceback (most recent call last)")
        || STACK_PANIC_RE.is_match(trimmed)
        || STACK_FRAME_RE.is_match(trimmed)
        || trimmed.starts_with("diff --git ")
        || trimmed.starts_with("@@ -")
        || trimmed.starts_with("--- a/")
        || trimmed.starts_with("+++ b/")
        || GIT_INDEX_LINE_RE.is_match(trimmed)
        || lower.starts_with("<!doctype html")
        || lower.contains("<html")
        || lower.contains("<script")
        || lower.contains("<div ")
        || lower.contains("</div>")
        || lower.contains("<body")
        || lower.starts_with("stdout:")
        || lower.starts_with("stderr:")
        || lower.starts_with("exit status:")
        || lower.starts_with("test result:")
        || CARGO_COMPILING_RE.is_match(trimmed)
    {
        return true;
    }

    // Raw JSON line / blob.
    if (trimmed.starts_with('{') && trimmed.contains("\":"))
        || (trimmed.starts_with('[') && trimmed.ends_with(']') && trimmed.contains("\":"))
    {
        return true;
    }

    // Heavy HTML/XML tag density (e.g. scraped markup).
    let open_tags = trimmed.matches('<').count();
    let close_tags = trimmed.matches('>').count();
    if open_tags >= 3 && close_tags >= 3 {
        return true;
    }

    false
}

pub(super) fn is_low_signal_chatter(text: &str) -> bool {
    let trimmed = text.trim();
    let lower = trimmed.to_ascii_lowercase();
    let stripped = lower.trim_matches(|c: char| c.is_ascii_punctuation() || c.is_whitespace());
    if stripped.is_empty() {
        return true;
    }

    if matches!(
        stripped,
        "hi" | "hello"
            | "hey"
            | "thanks"
            | "thank you"
            | "thx"
            | "ty"
            | "ok"
            | "okay"
            | "sure"
            | "yes"
            | "no"
            | "yep"
            | "nope"
            | "lgtm"
            | "got it"
            | "sounds good"
            | "looks good"
            | "nice"
            | "great"
            | "cool"
            | "done"
            | "continue"
            | "go ahead"
            | "status"
            | "git status"
            | "cargo test"
            | "cargo check"
            | "run tests"
            | "안녕"
            | "안녕하세요"
            | "고마워"
            | "고맙습니다"
            | "감사합니다"
            | "네"
            | "예"
            | "아니요"
            | "알겠어"
            | "알겠습니다"
            | "좋아"
            | "좋아요"
            | "확인"
            | "계속해"
            | "진행해"
    ) {
        return true;
    }

    // Pure questions without declarative signal.
    if trimmed.ends_with('?') || trimmed.ends_with('？') {
        return true;
    }
    if lower.starts_with("can you ")
        || lower.starts_with("could you ")
        || lower.starts_with("how do i ")
        || lower.starts_with("what is ")
        || lower.starts_with("why does ")
        || lower.starts_with("please check ")
        || lower.starts_with("check the status")
    {
        return true;
    }

    false
}

pub(super) fn split_candidate_sentences(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || is_raw_dump_line(trimmed) {
            continue;
        }
        // Split long multi-sentence paragraphs on `. ` / `! ` / `? ` while keeping paths and versions intact.
        let mut cur = String::new();
        let chars: Vec<char> = trimmed.chars().collect();
        for (i, &ch) in chars.iter().enumerate() {
            cur.push(ch);
            let at_boundary = matches!(ch, '.' | '!' | '?' | '。' | '！' | '？')
                && chars.get(i + 1).is_some_and(|next| next.is_whitespace());
            if at_boundary && cur.chars().count() >= 12 {
                let s = cur.trim().to_owned();
                if !s.is_empty() {
                    out.push(s);
                }
                cur.clear();
            }
        }
        let rem = cur.trim().to_owned();
        if !rem.is_empty() {
            out.push(rem);
        }
    }
    out
}

pub(super) fn strip_leading_bullet(line: &str) -> &str {
    let trimmed = line.trim();
    for prefix in ["- ", "* ", "• ", "– ", "— "] {
        if let Some(rest) = trimmed.strip_prefix(prefix) {
            return rest.trim();
        }
    }
    trimmed
}

pub(super) fn has_user_durable_signal(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if USER_SIGNAL_EN_RE.is_match(&lower) {
        return true;
    }
    KOREAN_DURABLE_CUES.iter().any(|cue| text.contains(cue))
}

pub(super) fn has_assistant_decision_signal(text: &str) -> bool {
    // Assistant prose is admitted ONLY when it records a concise explicit decision/outcome.
    if text.chars().count() > 260 {
        return false;
    }
    let lower = text.to_ascii_lowercase();
    if ASSISTANT_DECISION_EN_RE.is_match(&lower) {
        return true;
    }
    KOREAN_ASSISTANT_DECISION_CUES
        .iter()
        .any(|cue| text.contains(cue))
}

pub(super) fn normalize_dedupe_key(text: &str) -> String {
    text.nfc()
        .collect::<String>()
        .to_lowercase()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn normalize_shingle_tokens(text: &str) -> Vec<String> {
    let nfc: String = text.nfc().collect();
    let lower = nfc.to_lowercase();
    let mut tokens = Vec::new();
    let mut cur = String::new();
    for ch in lower.chars() {
        if ch.is_alphanumeric() {
            cur.push(ch);
        } else if !cur.is_empty() {
            tokens.push(std::mem::take(&mut cur));
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

pub(super) fn has_passport_pii(text: &str) -> bool {
    if PII_PASSPORT_MRZ_RE.is_match(text) {
        return true;
    }
    let lower = text.to_ascii_lowercase();
    let has_keyword = lower.contains("passport") || text.contains("여권");
    has_keyword && PII_PASSPORT_NUM_RE.is_match(text)
}

pub(super) fn has_luhn_payment_card(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if !bytes[i].is_ascii_digit() {
            i += 1;
            continue;
        }
        // Reject runs glued to a preceding alphanumeric/underscore token.
        if i > 0 && (bytes[i - 1].is_ascii_alphanumeric() || bytes[i - 1] == b'_') {
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            continue;
        }

        let start = i;
        let mut end = i;
        let mut prev_sep = false;
        while end < bytes.len() {
            let b = bytes[end];
            if b.is_ascii_digit() {
                prev_sep = false;
                end += 1;
            } else if matches!(b, b' ' | b'-') && !prev_sep {
                prev_sep = true;
                end += 1;
            } else {
                break;
            }
        }
        // Trim trailing separator.
        let mut trimmed_end = end;
        while trimmed_end > start && !bytes[trimmed_end - 1].is_ascii_digit() {
            trimmed_end -= 1;
        }
        // Reject runs glued to a trailing alphanumeric/underscore token.
        let glued_after = trimmed_end < bytes.len()
            && (bytes[trimmed_end].is_ascii_alphanumeric() || bytes[trimmed_end] == b'_');
        if !glued_after {
            let digits: Vec<u8> = bytes[start..trimmed_end]
                .iter()
                .copied()
                .filter(u8::is_ascii_digit)
                .map(|b| b - b'0')
                .collect();
            if (13..=19).contains(&digits.len())
                && !digits.iter().all(|&d| d == digits[0])
                && passes_luhn(&digits)
            {
                return true;
            }
        }
        i = end.max(start + 1);
    }
    false
}

fn passes_luhn(digits: &[u8]) -> bool {
    let mut sum: u32 = 0;
    for (idx_from_right, &d) in digits.iter().rev().enumerate() {
        let mut val = u32::from(d);
        if !idx_from_right.is_multiple_of(2) {
            val *= 2;
            if val > 9 {
                val -= 9;
            }
        }
        sum += val;
    }
    sum.is_multiple_of(10)
}

// ---------------------------------------------------------------------------
// Static regexes & cue lists
// ---------------------------------------------------------------------------

pub(super) static PII_KOREAN_RRN_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b\d{6}-[1-4]\d{6}\b").expect("korean rrn regex compiles"));

pub(super) static PII_KOREAN_PCCC_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\bP\d{12}\b").expect("korean pccc regex compiles"));

static PII_PASSPORT_NUM_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\b[A-Z]{1,2}\d{7,8}\b").expect("passport num regex compiles"));

static PII_PASSPORT_MRZ_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"\bP<[A-Z]{3}[A-Z<]{6,}").expect("passport mrz regex compiles"));

static STACK_PANIC_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"thread '[^']+' panicked").expect("stack panic regex compiles"));

static STACK_FRAME_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*(?:at\s+\S+\([^)]*:\d+(?::\d+)?\)|\d+:\s+0x[0-9a-fA-F]+)")
        .expect("stack frame regex compiles")
});

static GIT_INDEX_LINE_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^index [0-9a-f]{7,}\.\.[0-9a-f]{7,}").expect("git index line regex compiles")
});

static CARGO_COMPILING_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^\s*(?:Compiling|Finished|Running)\s+\S+").expect("cargo output regex compiles")
});

static USER_SIGNAL_EN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?x)
        \b(?:
            prefer(?:s|red)?|
            always|
            never|
            must(?:\s+not)?|
            do\s+not|
            don't|
            avoid|
            default(?:s|ed)?\s+to|
            from\s+now\s+on|
            going\s+forward|
            remember\s+that|
            keep\s+in\s+mind|
            decided(?:\s+to)?|
            decision|
            let's\s+go\s+with|
            we\s+will\s+use|
            we\s+use|
            i\s+use|
            standardize\s+on|
            architecture|
            convention|
            policy|
            constraint|
            invariant|
            source\s+of\s+truth|
            switched\s+to|
            migrated\s+to|
            instead\s+of|
            no\s+longer|
            stopped\s+using|
            my\s+name\s+is|
            timezone|
            hosted\s+on|
            runs\s+on|
            deploy(?:ed|s)?\s+to|
            production\s+is
        )\b|\brule\s*:
        ",
    )
    .expect("user signal regex compiles")
});

static ASSISTANT_DECISION_EN_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?x)
        \b(?:
            decided\s+to|
            we\s+decided|
            default(?:ed|s)?\s+to|
            switched\s+default\s+to|
            standardized\s+on|
            agreed\s+to
        )\b|\b(?:decision|policy)\s*:
        ",
    )
    .expect("assistant decision regex compiles")
});

const KOREAN_DURABLE_CUES: &[&str] = &[
    "항상",
    "절대",
    "선호",
    "결정",
    "기본",
    "앞으로",
    "사용한다",
    "사용해",
    "쓰자",
    "쓰지 마",
    "금지",
    "원칙",
    "규칙",
    "기억해",
    "메모해",
    "전환했",
    "대신",
    "정책",
    "제약",
    "기본값",
    "내 이름은",
    "우리 팀",
];

const KOREAN_ASSISTANT_DECISION_CUES: &[&str] = &[
    "결정:",
    "결정했",
    "기본값으로 설정",
    "정책으로 확정",
    "기준으로 확정",
];
