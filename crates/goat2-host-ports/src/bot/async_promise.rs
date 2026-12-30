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
