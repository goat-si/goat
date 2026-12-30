use chrono::NaiveDate;
use unicode_normalization::UnicodeNormalization;

use super::text::{ISO_DATE, Normalized, has_left_boundary, nfc_lower};

const TASK_EXPLICIT: &[&str] = &[
    "todo",
    "action item",
    "remind me",
    "reminder",
    "follow up with",
    "할 일",
    "할일",
    "리마인드",
    "잊지 말고",
];
const TASK_COMMITMENT: &[&str] = &[
    "need to",
    "needs to",
    "have to",
    "has to",
    "must",
    "should",
    "promised to",
    "해야",
    "제출",
    "납부",
];
const DEADLINE_WORDS: &[&str] = &[
    "by tomorrow",
    "by tonight",
    "by monday",
    "by tuesday",
    "by wednesday",
    "by thursday",
    "by friday",
    "by saturday",
    "by sunday",
    "by next week",
    "by the end of",
    "by end of",
    "deadline",
    "마감",
    "까지",
    "내일",
    "다음 주",
    "이번 주",
];
const RULE_POLICY_EXCLUSIONS: &[&str] = &[
    "always",
    "never",
    "operating rule",
    "operating rules",
    "landing/review",
    "rule:",
    "policy:",
    "invariant",
    "convention",
    "항상",
    "절대",
    "운영규칙",
    "운영 규칙",
    "원칙",
    "규칙",
    "정책",
    "철칙",
    "금지",
    "리뷰 규칙",
    "머지 규칙",
];

fn has_deadline_iso_date(raw: &str) -> bool {
    let lower = nfc_lower(raw);
    let is_short = raw.chars().count() <= 160;
    for m in ISO_DATE.find_iter(&lower) {
        let d = m.as_str();
        if NaiveDate::parse_from_str(d, "%Y-%m-%d").is_err() {
            continue;
        }
        let prefix = &lower[..m.start()];
        let suffix = &lower[m.end()..];
        let trimmed_prefix = prefix.trim_end();
        // Metadata/owner date stamps like `(owner 2026-12-07)`, `[2026-12-07]`, `observed:2026-12-07`
        // are NOT task deadlines.
        let is_metadata_stamp = trimmed_prefix.ends_with("owner")
            || trimmed_prefix.ends_with("observed:")
            || trimmed_prefix.ends_with("updated:")
            || trimmed_prefix.ends_with("created:")
            || trimmed_prefix.ends_with("as of")
            || trimmed_prefix.ends_with("since")
            || (trimmed_prefix.ends_with('[') && suffix.starts_with(']'))
            || (trimmed_prefix.ends_with('(') && suffix.starts_with(')'));
        if is_metadata_stamp {
            continue;
        }
        let has_deadline_cue = ["due", "by", "before", "until", "on", "deadline"]
            .iter()
            .any(|cue| {
                trimmed_prefix.ends_with(cue)
                    && has_left_boundary(trimmed_prefix, trimmed_prefix.len() - cue.len())
            })
            || suffix.trim_start().starts_with("까지")
            || suffix.trim_start().starts_with("마감");
        if has_deadline_cue || is_short {
            return true;
        }
    }
    false
}

fn has_explicit_due_phrase(lower: &str) -> bool {
    let mut from = 0usize;
    while let Some(rel) = lower[from..].find("due ") {
        let start = from + rel;
        if has_left_boundary(lower, start) {
            let rest = lower[start + 4..].trim_start();
            // Reject causal English "due to ..." while keeping "due Friday / due 2026-12-20 / due tomorrow".
            if !rest.starts_with("to ") && !rest.is_empty() {
                return true;
            }
        }
        from = start + 4;
    }
    false
}

pub(super) fn is_task(text: &Normalized, raw: &str) -> bool {
    let trimmed = raw.trim_start();
    if trimmed.starts_with("[ ]") || trimmed.starts_with("- [ ]") {
        return true;
    }
    if text.contains_any(TASK_EXPLICIT) || text.lower.contains("to-do") {
        return true;
    }
    // Standing operating rules / multi-item policy dumps are never tasks even when they contain
    // `must`/`should` and an owner/release date stamp or `마감`.
    if text.contains_any(RULE_POLICY_EXCLUSIONS) {
        return false;
    }
    if raw.chars().count() > 260 {
        let numbered_items = raw.matches("1.").count()
            + raw.matches("2.").count()
            + raw.matches("3.").count()
            + raw.matches("항목").count();
        if numbered_items >= 2 || raw.matches(';').count() >= 3 {
            return false;
        }
    }
    let has_attached_ko_deadline = text.lower.contains("까지");
    let has_deadline = has_deadline_iso_date(raw)
        || text.contains_any(DEADLINE_WORDS)
        || has_attached_ko_deadline
        || has_explicit_due_phrase(&text.lower);
    if !has_deadline {
        return false;
    }
    // Standalone Korean deadline statement ("졸업 논문 마감은 2026-12-30까지", "월말까지 논문 마감")
    // is a real task when it carries an explicit deadline date or `까지` and is not a standing rule.
    if text.contains_term("마감") && (has_deadline_iso_date(raw) || has_attached_ko_deadline) {
        return true;
    }
    let has_attached_ko_commitment = text.lower.contains("해야");
    text.contains_any(TASK_COMMITMENT)
        || has_attached_ko_commitment
        || has_explicit_due_phrase(&text.lower)
}

const PLAYBOOK_PREFIXES: &[&str] = &[
    "how to ",
    "steps to ",
    "steps for ",
    "procedure for ",
    "process for ",
    "checklist for ",
    "playbook for ",
    "the way to ",
];
const PLAYBOOK_KO: &[&str] = &["방법", "절차", "순서", "체크리스트"];
const CLAUSE_END: &[char] = &[':', ';', ',', '.', '!', '?', '\n', '(', ')'];
const HANGUL_PARTICLES: &[&str] = &["의", "을", "를", "은", "는", "이", "가", "에"];
const KO_PLAYBOOK_STOPWORDS: &[&str] = &[
    "할", "수", "있", "있는", "없", "없는", "하", "하는", "되", "되는", "될", "된", "한", "해",
    "볼", "줄", "쓸", "그", "이", "저", "것", "거", "게", "등", "때", "좀", "더", "잘", "안", "못",
    "다", "또", "및", "위해", "대한", "통해", "같은", "이런", "그런", "저런", "어떤", "무슨",
    "다른", "모든", "내", "제", "우리", "여기", "거기", "어디", "지금", "나중", "그냥", "일단",
    "먼저", "다시", "맞지", "같아", "아닌", "이거", "저거", "그거", "가장", "제일", "좋은", "빠른",
    "쉬운",
];
const EN_PLAYBOOK_STOPWORDS: &[&str] = &[
    "the",
    "a",
    "an",
    "to",
    "for",
    "of",
    "in",
    "on",
    "with",
    "this",
    "that",
    "it",
    "be",
    "do",
    "can",
    "use",
    "get",
    "make",
    "way",
    "thing",
    "stuff",
    "something",
    "anything",
];

fn strip_particle(token: &str) -> &str {
    for p in HANGUL_PARTICLES {
        if let Some(stem) = token.strip_suffix(p)
            && !stem.is_empty()
        {
            return stem;
        }
    }
    token
}

fn is_substantive_playbook_token(token: &str, is_korean: bool) -> bool {
    let trimmed = token.trim();
    if trimmed.is_empty() || trimmed.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    if is_korean {
        if KO_PLAYBOOK_STOPWORDS.contains(&trimmed) {
            return false;
        }
        let stem = strip_particle(trimmed);
        if KO_PLAYBOOK_STOPWORDS.contains(&stem) {
            return false;
        }
        stem.chars().filter(|c| c.is_alphabetic()).count() >= 2
    } else {
        let lower = trimmed.to_ascii_lowercase();
        !EN_PLAYBOOK_STOPWORDS.contains(&lower.as_str())
            && lower.chars().filter(|c| c.is_ascii_alphabetic()).count() >= 3
    }
}

pub(super) fn playbook_subject(text: &str) -> Option<String> {
    // Long unstructured voice transcripts / prose paragraphs without a heading or colon separator
    // must not auto-mint new playbook pages from incidental "방법"/"how to" clauses.
    if text.chars().count() > 220 && !text.contains(':') && !text.contains('\n') {
        return None;
    }
    let lower = nfc_lower(text);
    for prefix in PLAYBOOK_PREFIXES {
        if let Some(at) = lower.find(prefix) {
            let rest = &lower[at + prefix.len()..];
            let clause = rest.split(CLAUSE_END).next().unwrap_or("");
            let clause = clause.split(" - ").next().unwrap_or("");
            let words: Vec<&str> = clause.split_whitespace().take(5).collect();
            if words
                .iter()
                .any(|w| is_substantive_playbook_token(w, false))
            {
                return Some(words.join(" "));
            }
        }
    }
    let nfc: String = text.nfc().collect();
    for marker in PLAYBOOK_KO {
        let Some(at) = nfc.find(marker) else {
            continue;
        };
        let before = &nfc[..at];
        let clause = before.rsplit(CLAUSE_END).next().unwrap_or("");
        let mut tokens: Vec<&str> = clause.split_whitespace().collect();
        if tokens.len() > 3 {
            tokens = tokens.split_off(tokens.len() - 3);
        }
        // Strip trailing auxiliary/stopword tokens directly before `방법`/`절차` (e.g. `할 수 있는`).
        while tokens.last().is_some_and(|t| {
            KO_PLAYBOOK_STOPWORDS.contains(t) || KO_PLAYBOOK_STOPWORDS.contains(&strip_particle(t))
        }) {
            tokens.pop();
        }
        let cleaned: Vec<&str> = tokens
            .into_iter()
            .filter(|t| !KO_PLAYBOOK_STOPWORDS.contains(t))
            .map(strip_particle)
            .filter(|t| !t.is_empty() && !KO_PLAYBOOK_STOPWORDS.contains(t))
            .collect();
        if cleaned
            .iter()
            .any(|t| is_substantive_playbook_token(t, true))
        {
            return Some(cleaned.join(" "));
        }
    }
    None
}
