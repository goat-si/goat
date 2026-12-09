use super::*;

fn person(text: &str) -> FastTierInput<'_> {
    FastTierInput {
        text,
        attachments: 0,
        from_person: true,
        prior_turn_used_tools: false,
        context_usage_ratio: Some(0.2),
        used_tokens: Some(20_000),
    }
}

#[test]
fn greetings_and_quick_questions_in_english_and_korean_are_fast_tier() {
    for text in [
        "hi",
        "Hello!",
        "thanks",
        "thank you so much :)",
        "how are you?",
        "who are you?",
        "good morning",
        "안녕",
        "하이",
        "고마워",
        "지금 뭐해?",
        "잘 지냈어?",
        "ㅋㅋ 좋네",
    ] {
        assert_eq!(
            classify_fast_tier(&person(text)),
            TurnTier::FastTier,
            "{text:?}"
        );
    }
    // Unknown context usage is no reason to slow down; exactly 60% and exactly the token bound
    // still are fast.
    for (ratio, used) in [
        (None, None),
        (Some(MAX_CONTEXT_RATIO), None),
        (None, Some(MAX_CONTEXT_TOKENS)),
    ] {
        let input = FastTierInput {
            context_usage_ratio: ratio,
            used_tokens: used,
            ..person("hi")
        };
        assert_eq!(
            classify_fast_tier(&input),
            TurnTier::FastTier,
            "{ratio:?} {used:?}"
        );
    }
}

#[test]
fn code_paths_urls_and_work_requests_are_standard() {
    for text in [
        "```rust\nfn main() {}\n```",
        "look at crates/goat2-host/src/lib.rs",
        "what is in ~/notes",
        "open main.rs",
        "is notes.md there?",
        "C:\\Users\\jun",
        "see https://example.com",
        "www.example.com is down?",
        "fix the tests",
        "can you check the build",
        "please review my PR",
        "remind me every day at 9",
        "search the web for rust news",
        "send an email to Kim",
        "look up the weather",
        "테스트 고쳐줘",
        "이 코드 리뷰해줘",
        "날씨 알려줘",
        "매일 아침 9시에 알림 해줘",
        "레포 정리 좀",
        "깃헙 PR 머지해",
    ] {
        assert_eq!(
            classify_fast_tier(&person(text)),
            TurnTier::Standard,
            "{text:?}"
        );
    }
}

/// Short Korean greetings and their jamo shorthand (real-device repro 2026-12-06: "하이",
/// "ㅎㅇㅎㅇ") are fast tier, so they get the direct-reply hint.
#[test]
fn short_korean_greetings_and_jamo_shorthand_are_fast_tier() {
    for text in [
        "하이",
        "ㅎㅇ",
        "ㅎㅇㅎㅇ",
        "안녕",
        "안뇽",
        "안녕하세요",
        "ㅎㅇㅎㅇ!",
        "하이 ㅋㅋ",
    ] {
        assert_eq!(
            classify_fast_tier(&person(text)),
            TurnTier::FastTier,
            "{text:?}"
        );
    }
}

/// Live bot log 2026-12-07: requests to look at, inspect or compare something ran as quick
/// replies; chat that only shares a syllable with them stays quick.
#[test]
fn look_inspect_and_compare_requests_are_standard_and_chat_stays_quick() {
    for text in [
        "이거 봐봐",
        "코드 좀 봐줘",
        "로그 살펴볼래?",
        "보고서 만들어",
        "이 함수 분석",
        "두 브랜치 비교",
        "investigate the crash",
        "inspect the logs",
        "diff these two",
        "can you look into the flaky one",
    ] {
        assert_eq!(
            classify_fast_tier(&person(text)),
            TurnTier::Standard,
            "{text:?}"
        );
    }
    for text in [
        "보고 싶어",
        "잘 봤어 고마워",
        "봐서 좋네",
        "looks good",
        "nice to see you",
    ] {
        assert_eq!(
            classify_fast_tier(&person(text)),
            TurnTier::FastTier,
            "{text:?}"
        );
    }
}

#[test]
fn long_or_many_lines_are_standard() {
    let long = "a".repeat(MAX_CHARS + 1);
    assert_eq!(classify_fast_tier(&person(&long)), TurnTier::Standard);
    // Characters, not bytes: 280 Hangul syllables are still short enough.
    let at_limit = "가".repeat(MAX_CHARS);
    assert_eq!(classify_fast_tier(&person(&at_limit)), TurnTier::FastTier);
    assert_eq!(
        classify_fast_tier(&person("hi\nthere\nhow\nare\nyou")),
        TurnTier::Standard
    );
    assert_eq!(
        classify_fast_tier(&person("hi\nthere\nhow\nare")),
        TurnTier::FastTier
    );
    assert_eq!(classify_fast_tier(&person("   ")), TurnTier::Standard);
}

#[test]
fn attachments_tools_last_turn_full_context_and_other_senders_are_standard() {
    let cases = [
        FastTierInput {
            attachments: 1,
            ..person("hi")
        },
        FastTierInput {
            prior_turn_used_tools: true,
            ..person("thanks")
        },
        FastTierInput {
            context_usage_ratio: Some(0.61),
            ..person("안녕")
        },
        FastTierInput {
            from_person: false,
            ..person("hi")
        },
        // A 1M-token window at 15% still holds more than the bot's fast-tier bound.
        FastTierInput {
            context_usage_ratio: Some(0.15),
            used_tokens: Some(MAX_CONTEXT_TOKENS + 1),
            ..person("hi")
        },
        // An unknown window: the token bound alone decides.
        FastTierInput {
            context_usage_ratio: None,
            used_tokens: Some(MAX_CONTEXT_TOKENS + 1),
            ..person("hi")
        },
    ];
    for case in cases {
        assert_eq!(classify_fast_tier(&case), TurnTier::Standard, "{case:?}");
    }
}

#[test]
fn the_hint_goes_before_the_persons_words_and_asks_for_a_direct_reply_with_no_tool_call() {
    let text = with_hint("안녕");
    assert!(text.starts_with(FAST_TIER_HINT));
    assert!(text.ends_with("\n\n안녕"));
    // A tool call costs a second model round trip and a filler line ("전송했습니다."): the
    // quick reply is the final message itself, which GOAT delivers.
    assert!(
        FAST_TIER_HINT.contains("as your final message"),
        "{FAST_TIER_HINT}"
    );
    assert!(FAST_TIER_HINT.contains("no tool calls"), "{FAST_TIER_HINT}");
    assert!(
        FAST_TIER_HINT.contains("do not call goat_send_to_user"),
        "{FAST_TIER_HINT}"
    );
    assert!(
        !FAST_TIER_HINT.contains("goat_send_to_user {kind"),
        "the hint must not ask for a goat_send_to_user call: {FAST_TIER_HINT}"
    );
    // The hint never names a model or asks for a cheaper one (S5c-C1a, no silent downgrade).
    for word in ["model", "mini", "cheaper", "smaller"] {
        assert!(!FAST_TIER_HINT.to_lowercase().contains(word), "{word}");
    }
}
