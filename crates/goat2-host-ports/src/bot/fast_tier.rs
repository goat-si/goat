//! The fast tier of a bot turn (PRD bot redesign 4.1 #4): a deterministic check, in no time and
//! without a model, of whether a person's message is small talk or a quick question the bot can
//! answer at once from the conversation. A fast-tier turn gets a one-line hint in the engine text
//! ([FAST_TIER_HINT]) so the session answers in its final message with no tool calls at all.
//! Nothing else changes: the bot's model and options stay what the person chose (S5c-C1a, no
//! silent downgrade), and the person's words in the log stay as sent.
//!
//! Moved down from `goat2-host-core/src/bot/fast_tier.rs` so `goat2-host-ports` owns the pure
//! classifier shared across bot prompt/guard helpers.

/// The most characters a fast-tier message has.
pub const MAX_CHARS: usize = 280;
/// The most lines a fast-tier message has.
pub const MAX_LINES: usize = 4;
/// The fullest the session's context may be for a fast-tier turn.
pub const MAX_CONTEXT_RATIO: f64 = 0.60;
/// The most context tokens the session may hold for a fast-tier turn, whatever its window.
pub const MAX_CONTEXT_TOKENS: u64 = 150_000;

/// The hint a fast-tier turn carries ahead of the person's message (engine text only).
pub const FAST_TIER_HINT: &str = "[Quick message: if this conversation already completely answers it with zero tool calls or edits needed, reply now in one short message as your final message (do not call goat_send_to_user): GOAT delivers your final message.]";

/// What the classifier looks at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FastTierInput<'a> {
    pub text: &'a str,
    /// Attachments and composer context records the message carries.
    pub attachments: usize,
    /// Sent directly by the person (local UI or Slack), not by an agent, a child or a routine.
    pub from_person: bool,
    /// The bot's previous turn ran a tool (a command, a lookup, a search, a file change, a
    /// helper).
    pub prior_turn_used_tools: bool,
    /// Used over maximum tokens of the session's context, when known.
    pub context_usage_ratio: Option<f64>,
    /// Tokens the session's context holds, when known.
    pub used_tokens: Option<u64>,
}

/// How a bot turn is prepared.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnTier {
    FastTier,
    Standard,
}

/// Decides the tier of one message; see the module docs for the rules.
pub fn classify_fast_tier(input: &FastTierInput<'_>) -> TurnTier {
    let text = input.text.trim();
    let fast = input.from_person
        && input.attachments == 0
        && !input.prior_turn_used_tools
        && input
            .context_usage_ratio
            .is_none_or(|ratio| ratio <= MAX_CONTEXT_RATIO)
        && input
            .used_tokens
            .is_none_or(|used| used <= MAX_CONTEXT_TOKENS)
        && !text.is_empty()
        && text.chars().count() <= MAX_CHARS
        && text.lines().count() <= MAX_LINES
        && !text.contains("```")
        && !has_url(text)
        && !has_path(text)
        && !asks_for_work(text);
    if fast {
        TurnTier::FastTier
    } else {
        TurnTier::Standard
    }
}

fn has_url(text: &str) -> bool {
    let lower = text.to_lowercase();
    ["http://", "https://", "www.", "ftp://", "file://"]
        .iter()
        .any(|p| lower.contains(p))
}

/// File extensions that make a word a file name.
const FILE_EXTENSIONS: [&str; 24] = [
    "rs", "ts", "tsx", "js", "jsx", "py", "go", "md", "json", "toml", "yaml", "yml", "sh", "txt",
    "lock", "html", "css", "swift", "kt", "java", "c", "h", "cpp", "sql",
];

fn has_path(text: &str) -> bool {
    text.split_whitespace().any(|word| {
        let word = word.trim_matches(|c: char| "\"'()[]{}<>,;:!?".contains(c));
        if word.starts_with('/')
            || word.starts_with("~/")
            || word.starts_with("./")
            || word.starts_with("../")
            || word.contains('\\')
        {
            return true;
        }
        // "src/main", "a/b/c": a slash between two non-empty parts.
        if let Some((left, right)) = word.split_once('/')
            && !left.is_empty()
            && !right.is_empty()
        {
            return true;
        }
        match word.rsplit_once('.') {
            Some((stem, ext)) if !stem.is_empty() => {
                let ext = ext.to_ascii_lowercase();
                FILE_EXTENSIONS.contains(&ext.as_str())
            }
            _ => false,
        }
    })
}

/// English whole-words that ask for work: coding, files, tools, routines, searches, sending,
/// settings, connections, or host lookups. Matched on alphanumeric word boundaries so short
/// tokens like `ip` or `ssh` never match inside words like `description`.
const WORK_WORDS: &[&str] = &[
    "fix",
    "build",
    "run",
    "deploy",
    "write",
    "create",
    "make",
    "implement",
    "refactor",
    "test",
    "tests",
    "debug",
    "install",
    "update",
    "upgrade",
    "delete",
    "remove",
    "search",
    "find",
    "lookup",
    "check",
    "open",
    "send",
    "email",
    "mail",
    "schedule",
    "remind",
    "reminder",
    "routine",
    "daily",
    "weekly",
    "every",
    "cron",
    "review",
    "merge",
    "push",
    "commit",
    "branch",
    "pr",
    "issue",
    "repo",
    "code",
    "coding",
    "script",
    "file",
    "files",
    "folder",
    "download",
    "upload",
    "research",
    "summarize",
    "summarise",
    "analyze",
    "analyse",
    "generate",
    "draft",
    "translate",
    "compare",
    "investigate",
    "inspect",
    "explore",
    "diff",
    "plan",
    "browse",
    "screenshot",
    "terminal",
    "command",
    "docs",
    "release",
    "migrate",
    "configure",
    "setup",
    "start",
    "stop",
    "restart",
    "kill",
    "weather",
    "news",
    "price",
    "github",
    // Action / mutation / host-lookup / settings / export words (whole-word only):
    "add",
    "append",
    "include",
    "extract",
    "export",
    "copy",
    "move",
    "save",
    "apply",
    "remember",
    "rule",
    "rules",
    "instruction",
    "instructions",
    "setting",
    "settings",
    "connect",
    "pair",
    "pairing",
    "machine",
    "machines",
    "computer",
    "host",
    "log",
    "logs",
    "transcript",
    "report",
    "feedback",
    "bug",
    "diagnostic",
    "diagnostics",
    "continue",
    "proceed",
    "ssh",
    "port",
    "ip",
];

/// Korean stems that ask for work (matched inside words, since Korean attaches endings).
/// Avoids overly broad substrings like `지금` or `로그` (which matches `블로그`/`로그인`).
const WORK_STEMS_KO: &[&str] = &[
    "고쳐",
    "고치",
    "수정",
    "만들",
    "만드",
    "구현",
    "실행",
    "돌려",
    "배포",
    "빌드",
    "테스트",
    "설치",
    "업데이트",
    "삭제",
    "지워",
    "검색",
    "찾아",
    "알아봐",
    "알아와",
    "알려줘",
    "확인",
    "보내",
    "예약",
    "리마인드",
    "알림",
    "리뷰",
    "검토",
    "머지",
    "푸시",
    "커밋",
    "브랜치",
    "조사",
    "요약",
    "분석",
    "생성",
    "작성",
    "써줘",
    "써달",
    "코드",
    "코딩",
    "다운로드",
    "업로드",
    "열어",
    "읽어",
    "정리",
    "번역",
    "비교",
    "봐봐",
    "봐줘",
    "살펴",
    "보고서",
    "들여다",
    "계획",
    "루틴",
    "매일",
    "매주",
    "해줘",
    "해 줘",
    "레포",
    "깃헙",
    "날씨",
    "뉴스",
    "주가",
    // Action / mutation / settings / host-lookup / export stems:
    "진행",
    "반영",
    "넣어",
    "넣으",
    "추출",
    "저장",
    "기억해",
    "규칙",
    "지침",
    "설정",
    "연결",
    "페어링",
    "내보내",
    "채팅 로그",
    "대화 로그",
    "대화 기록",
    "바꿔",
    "변경",
    "복사",
    "옮겨",
    "꺼내",
    "가져와",
    "보완",
    "채워",
    "적용",
    "호스트",
    "포트번호",
    "포트 번호",
    "포트가",
    "포트를",
    "원문",
    "긁어",
];

/// Returns true when the person's message asks for a lookup, file edit, tool run, or setup action.
pub fn asks_for_work(text: &str) -> bool {
    let lower = text.to_lowercase();
    if WORK_STEMS_KO.iter().any(|stem| lower.contains(stem)) {
        return true;
    }
    if lower.contains("do it") || lower.contains("go ahead") {
        return true;
    }
    lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .any(|word| {
            WORK_WORDS.contains(&word)
                || (word == "look" && (lower.contains("look up") || lower.contains("look into")))
        })
}

/// The engine text of a fast-tier turn: the hint, then the message as the person sent it (what
/// `bot::frame_turn` builds with `EngineInput::prepend_context`).
pub fn with_hint(text: &str) -> String {
    format!("{FAST_TIER_HINT}\n\n{text}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fast_input(text: &str) -> FastTierInput<'_> {
        FastTierInput {
            text,
            attachments: 0,
            from_person: true,
            prior_turn_used_tools: false,
            context_usage_ratio: Some(0.1),
            used_tokens: Some(1_000),
        }
    }

    #[test]
    fn real_user_korean_action_requests_never_route_to_fast_tier() {
        for msg in [
            "영구 반영까지 진행",
            "각 스레드에 넣어",
            "알아와달라고",
            "그니까 넣으라고 지금",
            "추출해서 넣어",
            "ssh 호스트 또는 별칭 이랑 이름이랑 포트",
            "이 기기가 뭔지 확인해서 연결해줘",
            "우선 채팅 로그 긁어서 md로 만들어줘",
            "바탕에 설치",
            "아니 출처 고트 대화를 써달라고",
        ] {
            assert_eq!(
                classify_fast_tier(&fast_input(msg)),
                TurnTier::Standard,
                "expected Standard for: {msg}"
            );
        }
    }

    #[test]
    fn non_work_chat_and_substrings_stay_fast_tier() {
        for msg in [
            "ㅎㅇ",
            "안녕!",
            "고마워",
            "thanks!",
            "what is the description of that?",
            "내 블로그 어때?",
            "로그인 화면이 뭐야?",
            "이 리포트 괜찮아?",
            "내 포트폴리오 어때?",
        ] {
            assert_eq!(
                classify_fast_tier(&fast_input(msg)),
                TurnTier::FastTier,
                "expected FastTier for: {msg}"
            );
        }
    }

    #[test]
    fn whole_word_ascii_ip_and_ssh_trigger_standard_without_substring_false_positives() {
        assert_eq!(
            classify_fast_tier(&fast_input("what is my ip")),
            TurnTier::Standard
        );
        assert_eq!(
            classify_fast_tier(&fast_input("how do I use ssh here")),
            TurnTier::Standard
        );
        assert_eq!(
            classify_fast_tier(&fast_input("nice description")),
            TurnTier::FastTier
        );
    }
}
