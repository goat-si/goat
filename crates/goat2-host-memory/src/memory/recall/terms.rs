//! Recall query terms: low-signal and generic-term lexicons, signal ranking and the skip checks.

use goat2_contracts::MemoryAccessCeiling;

use super::render::is_hangul_syllable;
use super::{
    MEMORY_RECALL_PREV_MSG_MAX_CHARS, META_TURN_SKIP_MAX_CHARS, META_TURN_SKIP_MAX_TERMS,
    SHORT_MESSAGE_THRESHOLD_CHARS, TurnRecallRequest,
};

/// Low-signal conversational filler skipped on recall.
const LOW_SIGNAL_FILLER: &[&str] = &[
    "ok",
    "okay",
    "yes",
    "no",
    "yep",
    "nope",
    "sure",
    "thanks",
    "thank",
    "thx",
    "ty",
    "hi",
    "hello",
    "hey",
    "bye",
    "cool",
    "great",
    "nice",
    "good",
    "done",
    "continue",
    "proceed",
    "go",
    "lgtm",
    "sounds",
    "alright",
    "네",
    "응",
    "어",
    "아니",
    "아니요",
    "감사",
    "고마워",
    "고맙습니다",
    "감사합니다",
    "안녕",
    "안녕하세요",
    "좋아",
    "좋아요",
    "알겠어",
    "알겠습니다",
    "계속",
    "진행",
    "진행해",
];

/// Generic common English/dev vocabulary that MUST NOT clear the relevance gate on its own as a
/// single-word overlap (prevents false-positive recall on unrelated prompts sharing common words
/// like "build", "test", "file", "check", "rules").
const GENERIC_COMMON_TERMS: &[&str] = &[
    "build",
    "builds",
    "test",
    "tests",
    "testing",
    "check",
    "checks",
    "file",
    "files",
    "code",
    "run",
    "runs",
    "running",
    "rule",
    "rules",
    "note",
    "notes",
    "work",
    "working",
    "make",
    "fix",
    "update",
    "change",
    "changes",
    "use",
    "uses",
    "using",
    "step",
    "steps",
    "data",
    "time",
    "list",
    "show",
    "help",
    "need",
    "want",
    "like",
    "just",
    "more",
    "only",
    "also",
    "some",
    "next",
    "last",
    "same",
    "new",
    "old",
    "add",
    "set",
    "get",
    "keep",
    "always",
    "never",
    "status",
    "error",
    "errors",
    "issue",
    "issues",
    "project",
    "projects",
    "thread",
    "threads",
    "system",
    "config",
    "default",
    "option",
    "options",
    "value",
    "values",
    "state",
    "mode",
    "type",
    "name",
    "path",
    "line",
    "lines",
    "text",
    "message",
    "messages",
    "turn",
    "turns",
    "session",
    "sessions",
    "agent",
    "agents",
    "bot",
    "bots",
    "user",
    "memory",
    "memories",
    "result",
    "results",
    "diff",
    "review",
    "verify",
    "output",
    "summary",
    "summarize",
    "happened",
    "everything",
    "updates",
    "going",
    "ready",
    "almost",
    "left",
    "again",
    "now",
    "yet",
    "try",
    "doing",
    "thing",
    "things",
    "look",
    "looks",
];

/// Generic common Korean dev/status/meta vocabulary that MUST NOT clear the relevance gate on its
/// own or count as a high-signal proper noun (preserves real 2-char Korean names like "병준",
/// "로마", and domain nouns like "배포", "결제", "인증").
const GENERIC_COMMON_TERMS_KO: &[&str] = &[
    "상태",
    "상황",
    "확인",
    "진행",
    "작업",
    "테스트",
    "빌드",
    "수정",
    "변경",
    "사항",
    "파일",
    "코드",
    "에러",
    "오류",
    "문제",
    "메모리",
    "세션",
    "스레드",
    "에이전트",
    "지금",
    "여기",
    "이거",
    "그거",
    "저거",
    "다시",
    "한번",
    "잠깐",
    "잠깐만",
    "완료",
    "결과",
    "내용",
    "부분",
    "경우",
    "방식",
    "이유",
    "방법",
    "정도",
    "기준",
    "기본",
    "전체",
    "현재",
    "최근",
    "다음",
    "단계",
    "이전",
    "관련",
    "사용",
    "실행",
    "처리",
    "설정",
    "출력",
    "입력",
    "요청",
    "응답",
    "시작",
    "종료",
    "체크",
    "리뷰",
    "머지",
    "푸시",
    "커밋",
    "브랜치",
    "이슈",
    "문서",
    "설명",
    "질문",
    "답변",
    "요약",
    "정리",
    "어때",
    "어떻게",
    "뭐야",
    "뭐하고",
    "됐어",
    "끝났어",
    "되고",
    "있어",
    "없어",
    "해줘",
    "해봐",
    "알려줘",
    "보여줘",
    "진행해",
    "계속",
    "확인해",
    "체크해",
    "실행해",
    "정리해",
    "요약해",
    "알려",
    "보여",
    "봐줘",
    "돌려",
];

/// Role headers / control markers stripped at line starts inside recalled snippets (§2 #3, §4.2).
pub(super) const FORBIDDEN_ROLE_PREFIXES: &[&str] = &[
    "system:",
    "assistant:",
    "human:",
    "user:",
    "developer:",
    "tool:",
    "model:",
    "<|",
];

pub(super) fn pick_top_signal_terms(substantive: &[String], max_terms: usize) -> Vec<String> {
    let mut ranked: Vec<String> = substantive
        .iter()
        .filter(|t| t.chars().count() >= 2 && !is_generic_common_term(t))
        .cloned()
        .collect();
    ranked.sort_by(|a, b| {
        let a_prio = term_signal_priority(a);
        let b_prio = term_signal_priority(b);
        b_prio
            .cmp(&a_prio)
            .then_with(|| b.chars().count().cmp(&a.chars().count()))
    });
    ranked.truncate(max_terms);
    ranked
}

pub(super) fn is_generic_common_term(term: &str) -> bool {
    if GENERIC_COMMON_TERMS.contains(&term) || GENERIC_COMMON_TERMS_KO.contains(&term) {
        return true;
    }
    if term.chars().any(is_hangul_syllable) {
        let stemmed = goat2_memory::search::strip_hangul_suffix(term);
        if GENERIC_COMMON_TERMS_KO.contains(&stemmed.as_str()) {
            return true;
        }
    }
    false
}

fn term_signal_priority(term: &str) -> u8 {
    if term.chars().any(is_hangul_syllable)
        || term.contains('_')
        || term.contains('-')
        || term.contains('/')
        || term.contains('.')
        || term.chars().any(|c| c.is_ascii_digit())
    {
        3
    } else if term.chars().count() >= 5 {
        2
    } else {
        1
    }
}

/// Returns `true` when per-turn recall MUST be skipped with zero disk/index overhead (§4.2 #1).
pub fn should_skip_recall(req: &TurnRecallRequest) -> bool {
    if !req.memory_enabled || req.incognito || req.is_continuation || req.is_bare_slash_command {
        return true;
    }
    let effective = req.ceiling.resolve(req.memory_enabled, &req.thread_kind);
    if effective == MemoryAccessCeiling::None {
        return true;
    }
    let trimmed = req.current_user_message.trim();
    if trimmed.is_empty() || is_bare_slash_input(trimmed) {
        return true;
    }

    let substantive = extract_substantive_terms(trimmed);
    if substantive.is_empty() {
        return true;
    }

    // Short meta/status/chatter turn guard (applies on ALL turns including turn 0): skip with
    // zero disk/embedding overhead when the message is short, contains no entities, and every
    // substantive token is generic/meta vocabulary (e.g. "지금 상태 어때?", "what's the status?").
    if trimmed.chars().count() <= META_TURN_SKIP_MAX_CHARS
        && substantive.len() <= META_TURN_SKIP_MAX_TERMS
        && !contains_likely_entity(trimmed, &substantive)
        && substantive.iter().all(|t| is_generic_common_term(t))
    {
        return true;
    }

    // Short low-signal follow-up guard (§4.2 #1): < 4 substantive tokens AND no entities AND
    // session already received recall on a prior turn.
    if req.prior_recall_turns > 0
        && substantive.len() < 4
        && !contains_likely_entity(trimmed, &substantive)
    {
        return true;
    }

    false
}

/// True ONLY for a bare single-token native slash command (e.g. `/compact`, `/review`).
pub fn is_bare_slash_input(raw_text: &str) -> bool {
    let trimmed = raw_text.trim();
    trimmed.starts_with('/')
        && trimmed.len() > 1
        && trimmed[1..]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':'))
}

/// Builds the zero-LLM recall query: current user message + up to 120 chars of previous user
/// message when the current message is short (< 40 chars).
pub fn build_recall_query(current: &str, previous: Option<&str>) -> String {
    let cur = current.trim();
    if cur.chars().count() < SHORT_MESSAGE_THRESHOLD_CHARS
        && let Some(prev) = previous.map(str::trim).filter(|s| !s.is_empty())
    {
        let prev_clip: String = prev
            .chars()
            .take(MEMORY_RECALL_PREV_MSG_MAX_CHARS)
            .collect();
        return format!("{cur} {prev_clip}");
    }
    cur.to_owned()
}

/// Extracts normalized, stopword-filtered, Hangul-stemmed substantive query terms.
pub fn extract_substantive_terms(text: &str) -> Vec<String> {
    let mut terms = crate::bot::notes::recall_terms(text);
    terms.retain(|t| !LOW_SIGNAL_FILLER.contains(&t.as_str()));
    terms
}

/// Heuristic entity detector (proper nouns, code/path identifiers, numbers, or non-filler Hangul
/// nouns) used by the short low-signal follow-up guard.
fn contains_likely_entity(raw: &str, substantive: &[String]) -> bool {
    if substantive.iter().any(|t| {
        t.contains('_')
            || t.contains('-')
            || t.contains('/')
            || t.contains('.')
            || t.contains(':')
            || t.chars().any(|c| c.is_ascii_digit())
    }) {
        return true;
    }
    if substantive.iter().any(|t| {
        t.chars().any(is_hangul_syllable) && t.chars().count() >= 2 && !is_generic_common_term(t)
    }) {
        return true;
    }
    for (idx, word) in raw.split_whitespace().enumerate() {
        let clean = word.trim_matches(|c: char| !c.is_alphanumeric());
        if clean.len() < 2 {
            continue;
        }
        let is_all_caps = clean.len() >= 2
            && clean
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
            && clean.chars().any(|c| c.is_ascii_uppercase());
        let is_mid_sentence_proper =
            idx > 0 && clean.chars().next().is_some_and(char::is_uppercase);
        if is_all_caps || is_mid_sentence_proper {
            return true;
        }
    }
    false
}
