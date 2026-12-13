//! Sentence signals: splitting, questions, chatter, durable signals, corrections, pins, polarity
//! and subjects.

use super::*;

// ---------------------------------------------------------------------------
// Linguistic / deterministic extraction, subject, polarity & grounding helpers
// ---------------------------------------------------------------------------

pub(super) fn split_sentences(text: &str) -> Vec<String> {
    let mut sentences = Vec::new();
    for raw_line in text.lines() {
        let line = strip_bullet_prefix(raw_line.trim());
        if line.is_empty() {
            continue;
        }
        let chars: Vec<char> = line.chars().collect();
        let mut start = 0usize;
        let mut i = 0usize;
        while i < chars.len() {
            let ch = chars[i];
            let is_cjk_end = matches!(ch, '。' | '！' | '？');
            let is_ascii_end = matches!(ch, '!' | '?' | ';')
                || (ch == '.'
                    && (i + 1 == chars.len() || chars[i + 1].is_whitespace())
                    && !is_list_number_prefix(&chars, start, i));

            if is_cjk_end || is_ascii_end {
                let seg: String = chars[start..=i].iter().collect();
                let trimmed = seg.trim();
                if !trimmed.is_empty() {
                    sentences.push(trimmed.to_owned());
                }
                start = i + 1;
            }
            i += 1;
        }
        if start < chars.len() {
            let seg: String = chars[start..].iter().collect();
            let trimmed = seg.trim();
            if !trimmed.is_empty() {
                sentences.push(trimmed.to_owned());
            }
        }
    }
    sentences
}

pub(super) fn is_list_number_prefix(chars: &[char], start: usize, dot_idx: usize) -> bool {
    let prefix = &chars[start..dot_idx];
    let trimmed_start = prefix
        .iter()
        .position(|c| !c.is_whitespace())
        .unwrap_or(prefix.len());
    let digits = &prefix[trimmed_start..];
    !digits.is_empty() && digits.len() <= 3 && digits.iter().all(|c| c.is_ascii_digit())
}

pub(super) fn is_question(sentence: &str) -> bool {
    let trimmed = sentence.trim();
    if trimmed.ends_with('?') || trimmed.ends_with('？') {
        return true;
    }
    let lower = trimmed.to_lowercase();
    const EN_QUESTION_STARTS: &[&str] = &[
        "what ",
        "why ",
        "how ",
        "when ",
        "where ",
        "who ",
        "which ",
        "can you ",
        "could you ",
        "would you ",
        "should we ",
        "do you ",
        "does ",
        "did ",
        "is there ",
        "are there ",
        "will you ",
    ];
    if EN_QUESTION_STARTS.iter().any(|p| lower.starts_with(p)) {
        return true;
    }
    let clean_end = trimmed.trim_end_matches(['.', '!', '。', '！']);
    const CJK_QUESTION_ENDS: &[&str] = &[
        "까요",
        "나요",
        "인가요",
        "입니까",
        "습니까",
        "ですか",
        "ますか",
        "吗",
        "呢",
    ];
    CJK_QUESTION_ENDS.iter().any(|suf| clean_end.ends_with(suf))
}

pub(super) fn is_ephemeral_chatter(sentence: &str) -> bool {
    let norm = sentence
        .trim()
        .trim_matches(|c: char| !c.is_alphanumeric() && !is_cjk_char(c))
        .to_lowercase();
    if norm.chars().count() < 4 {
        return true;
    }
    const CHATTER: &[&str] = &[
        "hi",
        "hello",
        "hey",
        "thanks",
        "thank you",
        "ok",
        "okay",
        "sure",
        "sounds good",
        "got it",
        "looks good",
        "lgtm",
        "nice",
        "great",
        "awesome",
        "cool",
        "bye",
        "goodbye",
        "안녕하세요",
        "감사합니다",
        "고맙습니다",
        "알겠습니다",
        "좋아요",
        "확인했습니다",
        "ありがとう",
        "了解",
        "谢谢",
        "好的",
    ];
    CHATTER.contains(&norm.as_str())
}

/// Returns `true` when `sentence` is a low-signal structural Markdown fragment that carries no
/// standalone durable fact:
/// - Markdown headings (`####`, `### Summary`, `## Decision`)
/// - Horizontal rules (`---`, `***`, `___`)
/// - Markdown table rows or divider rows (`| Col | Val |`, `|---|---|`)
/// - Trailing-colon intro headers (`These need your decision:`, `**Next steps:**`, `결정 필요:`)
/// - Formatting/punctuation-only lines with fewer than 2 alphanumeric/CJK characters.
///
/// Substantive key-value facts (`Rule: Always run cargo fmt.`, `배포 도구: pnpm`) have content
/// AFTER the colon and return `false`.
pub(crate) fn is_low_signal_markdown_fragment(sentence: &str) -> bool {
    let trimmed = sentence.trim();
    if trimmed.is_empty() {
        return true;
    }

    // 1. Markdown heading (`#`, `## `, `### `, `####`, ...).
    if let Some(after_hashes) = trimmed.strip_prefix('#') {
        let rest = after_hashes.trim_start_matches('#');
        if rest.is_empty() || rest.starts_with(char::is_whitespace) {
            return true;
        }
    }

    // 2. Horizontal rules / dividers (`---`, `***`, `___`, `===`).
    if trimmed.len() >= 3
        && trimmed
            .chars()
            .all(|c| matches!(c, '-' | '*' | '_' | '=' | '~') || c.is_whitespace())
    {
        return true;
    }

    // 3. Markdown table rows (`| a | b |`, `|---|---|`) or pipe-delimited table rows ending in `|`.
    if trimmed.starts_with('|') || (trimmed.ends_with('|') && trimmed.matches('|').count() >= 2) {
        return true;
    }

    // 4. Trailing-colon intro header (`These need your decision:`, `**Next steps:**`, `결정 필요:`).
    let unstyled = strip_outer_markdown_emphasis(trimmed);
    if unstyled.ends_with(':') || unstyled.ends_with('：') {
        return true;
    }

    // 5. Formatting/punctuation-only fragments.
    let substantive_chars = unstyled
        .chars()
        .filter(|c| c.is_alphanumeric() || is_cjk_char(*c))
        .count();
    substantive_chars < 2
}

fn strip_outer_markdown_emphasis(mut s: &str) -> &str {
    loop {
        let trimmed = s.trim();
        let next = trimmed
            .strip_prefix("**")
            .and_then(|x| x.strip_suffix("**"))
            .or_else(|| {
                trimmed
                    .strip_prefix("__")
                    .and_then(|x| x.strip_suffix("__"))
            })
            .or_else(|| trimmed.strip_prefix('*').and_then(|x| x.strip_suffix('*')))
            .or_else(|| trimmed.strip_prefix('_').and_then(|x| x.strip_suffix('_')))
            .or_else(|| trimmed.strip_prefix('`').and_then(|x| x.strip_suffix('`')));
        match next {
            Some(inner) if inner.len() < trimmed.len() => s = inner,
            _ => return trimmed,
        }
    }
}

/// Returns `true` when `sentence` is a colloquial, one-off session-local imperative command
/// (e.g., "계속 루프 돌려", "한번 푸시해봐", "내 브랜치 지금 푸시해줘", "keep looping until green")
/// that should NOT be extracted into episodic memory or promoted into L1 `USER.md` / `MEMORY.md`.
///
/// Sentences anchored by an explicit durable rule/preference marker (`항상`, `절대`, `원칙`, `규칙`,
/// `정책`, `금지`, `선호`, `always`, `never`, `policy:`, `rule:`, `prefer`, `forbid`, etc.) are
/// never rejected as one-off imperatives.
pub(crate) fn is_ephemeral_session_imperative(sentence: &str) -> bool {
    let trimmed = sentence.trim();
    if trimmed.is_empty() {
        return true;
    }
    let lower: String = trimmed.nfc().collect::<String>().to_lowercase();

    // Durable policy/preference anchors override the one-off imperative filter.
    const DURABLE_ANCHORS_EN: &[&str] = &[
        "always",
        "never",
        "prefer",
        "prefers",
        "preferred",
        "preference",
        "forbid",
        "forbidden",
        "prohibit",
        "prohibited",
        "policy",
        "convention",
        "invariant",
        "standardize",
    ];
    if DURABLE_ANCHORS_EN
        .iter()
        .any(|w| contains_ascii_word(&lower, w))
    {
        return false;
    }
    const DURABLE_ANCHOR_PHRASES: &[&str] = &[
        "rule:",
        "policy:",
        "constraint:",
        "from now on",
        "going forward",
        "must not",
        "do not",
        "don't",
        "default to",
        "switched to",
        "migrated to",
        "every ",
        "each time",
        "whenever",
        "on every",
        "before every",
        "after every",
        "before pushing",
        "before merging",
        "before commit",
        "항상",
        "절대",
        "원칙",
        "규칙",
        "정책",
        "금지",
        "선호",
        "앞으로",
        "기본값",
        "기억해",
        "메모해",
        "하지 마",
        "하지마",
        "매 ",
        "마다",
        "매번",
        "늘 ",
        "때마다",
        "전에",
        "후에",
    ];
    if DURABLE_ANCHOR_PHRASES.iter().any(|p| lower.contains(p)) {
        return false;
    }

    const KO_ONE_OFF_IMPERATIVES: &[&str] = &[
        "루프 돌려",
        "루프돌려",
        "계속 루프",
        "계속 돌려",
        "계속 진행",
        "계속해봐",
        "계속 해봐",
        "푸시해",
        "푸시 해",
        "커밋해",
        "커밋 해",
        "머지해",
        "머지 해",
        "돌려봐",
        "돌려줘",
        "테스트 돌려",
        "빌드 돌려",
        "확인해봐",
        "확인해줘",
        "체크해봐",
        "체크해줘",
        "한번 해봐",
        "한번 푸시",
        "한번 돌려",
        "한번 확인",
        "지금 푸시",
        "지금 커밋",
        "지금 실행",
        "지금 돌려",
        "다시 해봐",
        "다시 돌려",
        "진행해봐",
        "진행해줘",
        "리뷰해봐",
        "리뷰해줘",
        "끝까지 해",
        "마저 해",
        "해보자",
    ];
    if KO_ONE_OFF_IMPERATIVES.iter().any(|p| lower.contains(p)) {
        return true;
    }

    const EN_ONE_OFF_IMPERATIVES: &[&str] = &[
        "keep looping",
        "run the loop",
        "continue the loop",
        "push it",
        "try pushing",
        "push my branch",
        "push the branch",
        "commit and push",
        "run the tests",
        "run tests",
        "run cargo",
        "check this",
        "check that",
        "try again",
        "go ahead and",
        "let's push",
        "merge it",
        "merge this",
        "just push",
        "just run",
    ];
    EN_ONE_OFF_IMPERATIVES.iter().any(|p| lower.contains(p))
}

pub(super) fn has_durable_signal(sentence: &str) -> bool {
    let lower = sentence.nfc().collect::<String>().to_lowercase();

    const EN_WORD_SIGNALS: &[&str] = &[
        "always",
        "never",
        "prefer",
        "prefers",
        "preferred",
        "preference",
        "remember",
        "avoid",
        "must",
        "decision",
        "correction",
        "strictly",
        "forbid",
        "forbidden",
        "prohibit",
        "prohibited",
        "pinned",
        "convention",
        "policy",
        "standardize",
    ];
    if EN_WORD_SIGNALS
        .iter()
        .any(|w| contains_ascii_word(&lower, w))
    {
        return true;
    }

    const EN_PHRASE_SIGNALS: &[&str] = &[
        "we use",
        "i use",
        "decided to",
        "instead of",
        "do not",
        "don't",
        "must not",
        "should not",
        "shouldn't",
        "from now on",
        "no longer",
        "switched to",
        "migrated to",
        "default to",
        "default is",
        "rule:",
        "constraint:",
        "update:",
        "pin:",
        "core rule",
    ];
    if EN_PHRASE_SIGNALS.iter().any(|p| lower.contains(p)) {
        return true;
    }

    const CJK_SIGNALS: &[&str] = &[
        // Korean
        "항상",
        "절대",
        "선호",
        "기억",
        "사용",
        "금지",
        "하지 마",
        "하지마",
        "피해",
        "피하",
        "반드시",
        "결정",
        "대신",
        "정정",
        "수정:",
        "앞으로",
        "규칙",
        "원칙",
        "고정",
        // Japanese
        "常に",
        "禁止",
        "使用する",
        "使用して",
        "使う",
        "優先",
        "覚えて",
        "避ける",
        "しないで",
        "決定",
        "代わりに",
        "訂正",
        "必ず",
        "ルール",
        // Chinese
        "总是",
        "禁止",
        "使用",
        "偏好",
        "记住",
        "避免",
        "不要",
        "必须",
        "决定",
        "改用",
        "代替",
        "纠正",
        "更正",
        "以后",
        "规则",
    ];
    CJK_SIGNALS.iter().any(|sig| lower.contains(sig))
}

pub(super) fn detect_correction(sentence: &str) -> bool {
    let lower = sentence.nfc().collect::<String>().to_lowercase();
    const EN_MARKERS: &[&str] = &[
        "correction",
        "actually,",
        "actually ",
        "update:",
        "instead of",
        "no longer",
        "switched to",
        "migrated to",
        "replaced with",
        "changed to",
        "changed from",
        "supersede",
        "override",
        "from now on",
        "now use",
        "now we use",
    ];
    if EN_MARKERS.iter().any(|m| lower.contains(m)) {
        return true;
    }
    const CJK_MARKERS: &[&str] = &[
        "정정",
        "수정:",
        "대신",
        "더 이상",
        "변경",
        "바꿨",
        "이제는",
        "訂正",
        "代わりに",
        "変更",
        "これからは",
        "纠正",
        "更正",
        "改用",
        "代替",
        "不再",
        "改为",
    ];
    CJK_MARKERS.iter().any(|m| lower.contains(m))
}

pub(super) fn detect_pinned(sentence: &str) -> bool {
    let lower = sentence.nfc().collect::<String>().to_lowercase();
    const EN_PIN_WORDS: &[&str] = &["pinned", "strictly", "forbidden"];
    if EN_PIN_WORDS.iter().any(|w| contains_ascii_word(&lower, w)) {
        return true;
    }
    const PIN_PHRASES: &[&str] = &[
        "[pinned]",
        "[core]",
        "pin:",
        "core rule",
        "core preference",
        "고정",
    ];
    PIN_PHRASES.iter().any(|p| lower.contains(p))
}

/// Detects whether a statement carries negative polarity (prohibition, negation, avoidance).
pub fn detect_negative_polarity(text: &str) -> bool {
    let lower = text.nfc().collect::<String>().to_lowercase();

    const EN_NEG_WORDS: &[&str] = &[
        "never",
        "not",
        "don't",
        "dont",
        "doesn't",
        "didn't",
        "won't",
        "can't",
        "cannot",
        "mustn't",
        "shouldn't",
        "avoid",
        "forbid",
        "forbidden",
        "prohibit",
        "prohibited",
        "disallow",
        "disallowed",
        "ban",
        "banned",
        "disable",
        "disabled",
        "without",
    ];
    if EN_NEG_WORDS.iter().any(|w| contains_ascii_word(&lower, w)) {
        return true;
    }

    const EN_NEG_PHRASES: &[&str] = &[
        "do not",
        "must not",
        "should not",
        "no longer",
        "stop using",
    ];
    if EN_NEG_PHRASES.iter().any(|p| lower.contains(p)) {
        return true;
    }

    const CJK_NEG: &[&str] = &[
        // Korean
        "절대",
        "금지",
        "하지 마",
        "하지마",
        "않는",
        "않다",
        "않음",
        "안 쓴",
        "안씀",
        "피해",
        "피하",
        "말 것",
        "말라",
        "불가",
        "사용하지",
        // Japanese
        "禁止",
        "しないで",
        "しない",
        "避ける",
        "使わない",
        "使用しない",
        "不可",
        // Chinese
        "禁止",
        "不要",
        "避免",
        "不能",
        "不可",
        "不使用",
        "不用",
        "严禁",
        "切勿",
    ];
    CJK_NEG.iter().any(|p| lower.contains(p))
}

/// Extracts a normalized canonical subject for deduplication and conflict grouping.
pub fn extract_subject(text: &str) -> String {
    let mut work: String = text.nfc().collect::<String>().to_lowercase();
    work = work.trim().to_owned();

    // Strip common leading prefixes repeatedly.
    const LEADING_PREFIXES: &[&str] = &[
        "correction:",
        "update:",
        "remember:",
        "remember that ",
        "note:",
        "rule:",
        "constraint:",
        "pin:",
        "actually,",
        "actually ",
        "from now on,",
        "from now on ",
        "please ",
        "정정:",
        "수정:",
        "기억:",
        "訂正:",
        "纠正:",
        "更正:",
    ];
    loop {
        let mut stripped = false;
        for pref in LEADING_PREFIXES {
            if let Some(rest) = work.strip_prefix(pref) {
                work = rest.trim_start().to_owned();
                stripped = true;
            }
        }
        if !stripped {
            break;
        }
    }

    // 1. Key: value pattern (e.g. "editor theme: dark").
    if let Some((lhs, _)) = work.split_once(": ") {
        let toks = extract_conflict_tokens(lhs);
        if !toks.is_empty() && toks.len() <= 5 {
            return toks.join(" ");
        }
    }

    // 2. Copula pattern (e.g. "default port is 8080", "primary database must be postgres").
    for sep in [" must be ", " should be ", " is ", " are ", " = "] {
        if let Some((lhs, _)) = work.split_once(sep) {
            let toks = extract_conflict_tokens(lhs);
            if !toks.is_empty() && toks.len() <= 5 {
                return toks.join(" ");
            }
        }
    }

    // 3. Domain target pattern (e.g. "always use pnpm for workspace builds").
    if let Some((_, rhs)) = work.rsplit_once(" for ") {
        let toks = extract_conflict_tokens(rhs);
        if !toks.is_empty() && toks.len() <= 5 {
            return toks.join(" ");
        }
    }

    // 4. Korean topic particle pattern (`...은 ...` / `...는 ...`).
    let ws_words: Vec<&str> = work.split_whitespace().collect();
    if let Some(topic_idx) = ws_words.iter().position(|w| {
        let clean = w.trim_matches(|c: char| !is_word_char(c));
        clean.chars().count() >= 3
            && (clean.ends_with('은') || clean.ends_with('는'))
            && clean.chars().all(is_hangul_syllable)
    }) {
        let topic_slice = ws_words[..=topic_idx].join(" ");
        let toks = extract_conflict_tokens(&topic_slice);
        if !toks.is_empty() && toks.len() <= 4 {
            return toks.join(" ");
        }
    }

    // 5. Fallback: first up to 4 normalized non-directive, non-numeric substantive tokens.
    let toks: Vec<String> = extract_conflict_tokens(&work)
        .into_iter()
        .filter(|t| !t.chars().all(|c| c.is_ascii_digit()))
        .take(4)
        .collect();
    toks.join(" ")
}

/// Single-pass allowlist HTML entity decoder for episodic bullets promoted into L1/topic pages.
///
/// Decodes `&amp;`, `&quot;`, `&#39;`/`&apos;`, and `&lt;X&gt;` ONLY when `X` matches the strict
/// placeholder allowlist `^[A-Za-z][A-Za-z0-9_-]{0,23}$` and is NOT a reserved prompt-framing,
/// role, or active HTML tag (never decoding `/`, `!`, `?`, `|`, spaces, attributes, or zero-width
/// chars). Single-pass scanning guarantees `&amp;lt;system&amp;gt;` decodes once to literal
/// `&lt;system&gt;` and can never double-decode into an active tag.
pub(crate) fn decode_safe_html_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    const FORBIDDEN_TAG_NAMES: &[&str] = &[
        "system",
        "developer",
        "assistant",
        "user",
        "instructions",
        "tool_call",
        "function_calls",
        "goat_memory",
        "recalled_memories",
        "runtime_info",
        "memory_consolidation_data",
        "episodic_batch",
        "goat_capability_update",
        "script",
        "iframe",
        "style",
        "object",
        "embed",
        "img",
        "svg",
        "link",
        "meta",
        "form",
        "input",
        "a",
    ];
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0usize;
    while i < bytes.len() {
        let rest = &input[i..];
        if let Some(after_lt) = rest.strip_prefix("&lt;")
            && let Some(gt_pos) = after_lt.find("&gt;")
            && (1..=24).contains(&gt_pos)
        {
            let inner = &after_lt[..gt_pos];
            let mut chars = inner.chars();
            let valid_ident = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
                && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
            if valid_ident
                && !FORBIDDEN_TAG_NAMES
                    .iter()
                    .any(|&f| inner.eq_ignore_ascii_case(f))
            {
                out.push('<');
                out.push_str(inner);
                out.push('>');
                i += 4 + gt_pos + 4;
                continue;
            }
        }
        if rest.starts_with("&amp;") {
            out.push('&');
            i += 5;
        } else if rest.starts_with("&quot;") {
            out.push('"');
            i += 6;
        } else if rest.starts_with("&#39;") {
            out.push('\'');
            i += 5;
        } else if rest.starts_with("&apos;") {
            out.push('\'');
            i += 6;
        } else if let Some(ch) = rest.chars().next() {
            out.push(ch);
            i += ch.len_utf8();
        } else {
            break;
        }
    }
    out
}

/// Neutralizes `<goat_memory` and `</goat_memory` boundary tags case-insensitively.
pub fn neutralize_memory_tags(input: &str) -> String {
    let lower = input.to_ascii_lowercase();
    if !lower.contains("<goat_memory") && !lower.contains("</goat_memory") {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len() + 8);
    let bytes = input.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let rest_lower = &lower[i..];
        if rest_lower.starts_with("<goat_memory") {
            out.push_str("&lt;");
            out.push_str(&input[i + 1..i + 12]);
            i += 12;
        } else if rest_lower.starts_with("</goat_memory") {
            out.push_str("&lt;/");
            out.push_str(&input[i + 2..i + 13]);
            i += 13;
        } else {
            // `i` is always a char boundary below `bytes.len()`, so this never ends the loop early.
            let Some(ch) = input[i..].chars().next() else {
                break;
            };
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

pub(super) fn compute_fact_id(
    scope: MemoryScope,
    project_key: Option<&str>,
    thread_id: &str,
    subject: &str,
    polarity_negative: bool,
    text: &str,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(format!(
        "{scope:?}|{}|{thread_id}|{subject}|{polarity_negative}|{}",
        project_key.unwrap_or(""),
        normalize_for_dedup(text)
    ));
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(16);
    for b in &digest[..8] {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    format!("dream-{hex}")
}

pub(super) fn clip_chars(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_owned()
    } else {
        s.chars().take(max_chars).collect()
    }
}
