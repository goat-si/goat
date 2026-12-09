//! Unbacked async-promise and unexecuted-immediate-intent detection for bot turns.
//!
//! Moved down from `goat2-host-core/src/bot/async_promise.rs` so `goat2-host-ports` owns the
//! pure detectors shared by the bot guards.

use std::sync::LazyLock;

use regex::Regex;

use super::fast_tier::asks_for_work;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OpenObligations {
    pub running_children: usize,
    pub open_ledger_entries: usize,
    /// Injectable until the host tracks active waits.
    pub active_waits: usize,
    pub active_pr_watches: usize,
    pub scheduled_tasks_created_in_run: usize,
    pub open_human_asks: usize,
}

impl OpenObligations {
    pub fn any(&self) -> bool {
        self.running_children != 0
            || self.open_ledger_entries != 0
            || self.active_waits != 0
            || self.active_pr_watches != 0
            || self.scheduled_tasks_created_in_run != 0
            || self.open_human_asks != 0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromiseCheck {
    Clean,
    UnbackedPromise { matched_clause: String },
    UnexecutedIntent { matched_clause: String },
}

static SHIELD: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?ms)```.*?```|`[^`\n]*`|^\s*>[^\n]*").unwrap());
static SPLIT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)[.!?;]\s+|\n|[。！？]|\bbut\b|하지만|그런데").unwrap());
static OFFER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"할까요|드릴까요|볼까요|원하시면|원하면|필요하시면|말씀해 주시면|알려 ?줘|보내 ?줘|선택해|would you like|want me to|let me know if").unwrap()
});
static NEGATION: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:not|no|won't|cannot|can't|unable to|didn't|don't|never)\b|nothing is running|no background|안 할|못 하|할 수 없|진행 중이지 않|실행 중인 .*없|백그라운드.*없|지원되지 않").unwrap()
});
static PAST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:already|finished|completed|done|checked and found|updated|saved|added|copied|wrote|extracted)\b|완료했|끝났|확인했|마쳤|수정했|추가했|저장했|복사했|옮겼|반영했|전달했|추출했").unwrap()
});
static CONDITIONAL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\b(?:once|when|after|as soon as)\b.*\b(?:finishes|finish|finished|completes|complete|completed|done)\b|끝나면|완료되면").unwrap()
});
static FUTURE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)I'll|I will|will let you know|알려드릴|보고드릴|알려줄게|보고할게").unwrap()
});
static PROMISE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)(?:I'll|I will|I'm going to).*(?:check|monitor|watch|keep an eye|follow up|ping|notify|update|report|let you know).*(?:in the background|once it (?:finishes|completes|is done)|when it(?:'s| is) (?:done|finished|ready)|as soon as|later|shortly|back to you)|(?:running|working|monitoring|watching|checking) (?:on it )?in the background|I'll get back to you|백그라운드에서|(?:끝나면|완료되면|끝나는 대로|완료되는 대로).*(?:알려|보고)(?:드|줄|할)|(?:확인해 두고|돌려 놓고|돌려놓고|지켜보고).*(?:알려|보고)|잠시만 기다려 ?주시면.*(?:알려|보고)").unwrap()
});

/// Narrow immediate-intent matcher for unexecuted mutations or lookups when a work-request turn
/// finishes with zero real tools and zero open obligations. Does NOT match bare discourse `할게`
/// or explanatory prose like `정리해 줄게` followed by a completed answer.
static IMMEDIATE_INTENT: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(?:추가|반영|저장|수정|표기|추출|연결|보완|복사|조회|확인|알아봐|찾아|넣어|넣을|적용)(?:해\s*볼게|해\s*둘게|해\s*놓을게|해\s*줄게|해\s*드릴게|할게|할게요|하겠|볼게|볼게요|거야|예정)|\b(?:I'll|I will|I'm going to|I am going to|Let me)\s+(?:add|append|update|edit|modify|save|apply|extract|export|copy|connect|check|inspect|look up|fetch)\b",
    )
    .unwrap()
});

/// Maximum character length of a reply eligible for immediate-intent nudging. Longer replies
/// (e.g. a full multi-section guide or draft that starts with "I'll add it to the guide:") are
/// already delivering work directly rather than announcing-and-stopping.
const MAX_IMMEDIATE_INTENT_REPLY_CHARS: usize = 360;

fn mask_shielded(reply_text: &str) -> String {
    let mut masked = reply_text.as_bytes().to_vec();
    for m in SHIELD.find_iter(reply_text) {
        for b in &mut masked[m.start()..m.end()] {
            if *b != b'\n' {
                *b = b' ';
            }
        }
    }
    String::from_utf8(masked).expect("mask preserves UTF-8")
}

pub fn check_unbacked_async_promise(reply_text: &str, open: OpenObligations) -> PromiseCheck {
    if open.any() {
        return PromiseCheck::Clean;
    }
    let masked = mask_shielded(reply_text);
    let mut start = 0;
    for end in SPLIT
        .find_iter(&masked)
        .map(|m| m.end())
        .chain(std::iter::once(masked.len()))
    {
        let clause = &masked[start..end];
        let trimmed = clause.trim();
        if !trimmed.ends_with('?')
            && !OFFER.is_match(clause)
            && !NEGATION.is_match(clause)
            && !(PAST.is_match(clause)
                && !(FUTURE.is_match(clause) && CONDITIONAL.is_match(clause)))
            && PROMISE.is_match(clause)
        {
            return PromiseCheck::UnbackedPromise {
                matched_clause: reply_text[start..end].trim().to_owned(),
            };
        }
        start = end;
    }
    PromiseCheck::Clean
}

/// Fast precheck before scanning the thread log under the fence: returns `true` only when the
/// reply text itself could plausibly trigger [check_unexecuted_immediate_intent].
pub fn reply_may_be_unexecuted_immediate_intent(
    reply_text: &str,
    open: OpenObligations,
    is_fast_tier: bool,
) -> bool {
    if is_fast_tier || open.any() {
        return false;
    }
    let trimmed = reply_text.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_IMMEDIATE_INTENT_REPLY_CHARS {
        return false;
    }
    let masked = mask_shielded(reply_text);
    if masked.contains('?') || masked.contains('？') || OFFER.is_match(&masked) {
        return false;
    }
    IMMEDIATE_INTENT.is_match(&masked)
}

/// Separate immediate-intent check (never armed on fast-tier turns or non-work chat).
/// Fires ONLY when:
/// - the turn is NOT fast-tier,
/// - the person's message `asks_for_work`,
/// - `open.any()` is false and `did_real_work` is false (ignoring `user.send` acks),
/// - the reply is a short unexecuted-intent message (no clarifying `?` or offer anywhere in the
///   masked reply, not a long delivered document),
/// - and a non-negated, non-past clause promises a mutation or lookup.
pub fn check_unexecuted_immediate_intent(
    user_text: &str,
    reply_text: &str,
    open: OpenObligations,
    did_real_work: bool,
    is_fast_tier: bool,
) -> PromiseCheck {
    if is_fast_tier || open.any() || did_real_work || !asks_for_work(user_text) {
        return PromiseCheck::Clean;
    }
    let trimmed_reply = reply_text.trim();
    if trimmed_reply.is_empty() || trimmed_reply.chars().count() > MAX_IMMEDIATE_INTENT_REPLY_CHARS
    {
        return PromiseCheck::Clean;
    }
    let masked = mask_shielded(reply_text);
    // If the reply asks a clarifying question or makes a conditional offer anywhere, do not nudge
    // on a trailing promise clause (e.g. "어떤 파일? 그거 추가할게").
    if masked.contains('?') || masked.contains('？') || OFFER.is_match(&masked) {
        return PromiseCheck::Clean;
    }
    let mut start = 0;
    for end in SPLIT
        .find_iter(&masked)
        .map(|m| m.end())
        .chain(std::iter::once(masked.len()))
    {
        let clause = &masked[start..end];
        if !NEGATION.is_match(clause) && !PAST.is_match(clause) && IMMEDIATE_INTENT.is_match(clause)
        {
            return PromiseCheck::UnexecutedIntent {
                matched_clause: reply_text[start..end].trim().to_owned(),
            };
        }
        start = end;
    }
    PromiseCheck::Clean
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unrelated_negation_does_not_shield_a_later_promise() {
        for text in [
            "I don't have an update yet, but I'll ping you once it finishes.",
            "아직 모릅니다. 하지만 완료되면 알려드릴게요",
            "아직 몰라. 하지만 완료되면 알려줄게",
        ] {
            assert!(
                matches!(
                    check_unbacked_async_promise(text, OpenObligations::default()),
                    PromiseCheck::UnbackedPromise { .. }
                ),
                "{text}"
            );
        }
        for text in [
            "I won't be able to ping you once it finishes",
            "I can't monitor it in the background",
        ] {
            assert_eq!(
                check_unbacked_async_promise(text, OpenObligations::default()),
                PromiseCheck::Clean,
                "{text}"
            );
        }
    }

    #[test]
    fn detects_promises_and_shields_other_text() {
        for text in [
            "I'll check later.",
            "I'll ping you once it finishes.",
            "I'll update you when it's done.",
            "완료되면 알려드릴게요",
            "끝나는 대로 알려줄게",
            "백그라운드에서 확인합니다",
        ] {
            assert!(
                matches!(
                    check_unbacked_async_promise(text, OpenObligations::default()),
                    PromiseCheck::UnbackedPromise { .. }
                ),
                "{text}"
            );
        }
        for text in [
            "I already checked and found it.",
            "I finished; I'll check later?",
            "확인했습니다.",
            "I won't check later.",
            "백그라운드에서 실행 중인 작업은 없습니다",
            "원하시면 확인해 드릴까요?",
            "`I'll check later`",
            "> I'll check later.",
            "```\nI'll check later.\n```",
            "Would you like me to check later?",
            // Bare informal ~할게 does NOT trigger async_promise:
            "다음에 말할게",
        ] {
            assert!(
                matches!(
                    check_unbacked_async_promise(text, OpenObligations::default()),
                    PromiseCheck::Clean
                ),
                "{text}"
            );
        }
    }

    #[test]
    fn immediate_intent_catches_real_announce_then_stop_cases() {
        for (user, reply) in [
            (
                "goat 대화도 포함하여 수정해줘",
                "사용자 요청과 GOAT 답변 양쪽의 원문을 함께 담는 형태로 보완할게.",
            ),
            (
                "아니 출처 고트 대화를 써달라고",
                "각 대화 사례에 원본 GOAT 스레드 링크를 직접 표기할게.",
            ),
            (
                "ssh 호스트 정보 알아와달라고",
                "Mac의 실제 접속 주소와 SSH 상태를 확인할게.",
            ),
            (
                "add the full transcript to the file",
                "I'll update the Markdown file with the full transcript.",
            ),
        ] {
            assert!(
                matches!(
                    check_unexecuted_immediate_intent(
                        user,
                        reply,
                        OpenObligations::default(),
                        false,
                        false
                    ),
                    PromiseCheck::UnexecutedIntent { .. }
                ),
                "expected UnexecutedIntent for user={user:?} reply={reply:?}"
            );
        }
    }

    #[test]
    fn immediate_intent_skips_fast_tier_questions_offers_summaries_and_completed_work() {
        // Fast tier -> never fires.
        assert_eq!(
            check_unexecuted_immediate_intent(
                "파일 추가해줘",
                "파일에 추가할게.",
                OpenObligations::default(),
                false,
                true
            ),
            PromiseCheck::Clean
        );
        // Real work ran -> never fires.
        assert_eq!(
            check_unexecuted_immediate_intent(
                "파일 추가해줘",
                "파일에 추가할게.",
                OpenObligations::default(),
                true,
                false
            ),
            PromiseCheck::Clean
        );
        // Clarifying question before promise -> never fires.
        assert_eq!(
            check_unexecuted_immediate_intent(
                "파일 추가해줘",
                "어떤 파일? 그거 추가할게.",
                OpenObligations::default(),
                false,
                false
            ),
            PromiseCheck::Clean
        );
        // Discourse / summary itself -> never fires.
        assert_eq!(
            check_unexecuted_immediate_intent(
                "안녕",
                "그건 나중에 말할게.",
                OpenObligations::default(),
                false,
                false
            ),
            PromiseCheck::Clean
        );
        assert_eq!(
            check_unexecuted_immediate_intent(
                "설명해줘",
                "정리해 줄게. 1) 첫째로 ... 2) 둘째로 ...",
                OpenObligations::default(),
                false,
                false
            ),
            PromiseCheck::Clean
        );
        // Already done (past tense) -> never fires.
        assert_eq!(
            check_unexecuted_immediate_intent(
                "파일 수정해줘",
                "바탕화면 파일에 원문을 추가하고 저장했어.",
                OpenObligations::default(),
                false,
                false
            ),
            PromiseCheck::Clean
        );
        // Offer / negation -> never fires.
        assert_eq!(
            check_unexecuted_immediate_intent(
                "설정 반영해줘",
                "원하시면 지금 바로 반영해 드릴까요?",
                OpenObligations::default(),
                false,
                false
            ),
            PromiseCheck::Clean
        );
        assert_eq!(
            check_unexecuted_immediate_intent(
                "설정 반영해줘",
                "전역 설정은 지원되지 않아 추가할 수 없어.",
                OpenObligations::default(),
                false,
                false
            ),
            PromiseCheck::Clean
        );
    }

    #[test]
    fn open_obligations_suppress_all_promise_checks() {
        let cases = [
            OpenObligations {
                running_children: 1,
                ..Default::default()
            },
            OpenObligations {
                open_ledger_entries: 1,
                ..Default::default()
            },
            OpenObligations {
                active_waits: 1,
                ..Default::default()
            },
            OpenObligations {
                active_pr_watches: 1,
                ..Default::default()
            },
            OpenObligations {
                scheduled_tasks_created_in_run: 1,
                ..Default::default()
            },
            OpenObligations {
                open_human_asks: 1,
                ..Default::default()
            },
        ];
        for open in cases {
            assert_eq!(
                check_unbacked_async_promise("I'll ping you once it finishes.", open),
                PromiseCheck::Clean
            );
            assert_eq!(
                check_unexecuted_immediate_intent(
                    "파일 추가해줘",
                    "파일에 추가할게.",
                    open,
                    false,
                    false
                ),
                PromiseCheck::Clean
            );
        }
    }
}
