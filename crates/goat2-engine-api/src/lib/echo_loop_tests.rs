use super::*;

#[test]
fn detects_repeated_internal_context_tags_promptly_across_arbitrary_chunks() {
    let payload = "Sure, here is the status.\n\
        <goat_memory>\nPrefers Rust\n</goat_memory>\n\
        <goat_memory>\nPrefers Rust\n</goat_memory>\n\
        <goat_memory>\nPrefers Rust\n</goat_memory>\n\
        trailing text";

    // Whole chunk triggers immediately and returns AlreadyTerminated for later deltas.
    let mut breaker = EchoLoopBreaker::default();
    let decision = breaker.feed_delta(payload);
    assert_eq!(
        decision,
        EchoLoopDecision::TerminateResponse(EchoLoopReason::InternalContextTagEcho {
            tag: "goat_memory".into(),
            count: DEFAULT_INTERNAL_TAG_ECHO_THRESHOLD,
        })
    );
    assert!(breaker.is_terminated());
    assert_eq!(
        breaker.feed_delta("more echoed text"),
        EchoLoopDecision::AlreadyTerminated
    );

    // Character-by-character streaming terminates at the exact third tag before trailing text.
    let mut char_breaker = EchoLoopBreaker::default();
    let mut triggered_at = None;
    for (idx, ch) in payload.char_indices() {
        let piece = &payload[idx..idx + ch.len_utf8()];
        let d = char_breaker.feed_delta(piece);
        if d.should_terminate() {
            triggered_at = Some((idx, d));
            break;
        }
    }
    let (at, decision) = triggered_at.expect("char-by-char stream must trigger");
    assert!(
        at < payload.find("trailing text").unwrap(),
        "must stop before trailing text (stopped at {at})"
    );
    assert_eq!(
        decision,
        EchoLoopDecision::TerminateResponse(EchoLoopReason::InternalContextTagEcho {
            tag: "goat_memory".into(),
            count: DEFAULT_INTERNAL_TAG_ECHO_THRESHOLD,
        })
    );

    // Resetting for the next turn keeps the session reusable.
    char_breaker.reset();
    assert!(!char_breaker.is_terminated());
    assert_eq!(
        char_breaker.feed_delta("Fresh healthy answer on the same live session.\n"),
        EchoLoopDecision::Continue
    );
}

#[test]
fn detects_single_line_tag_echo_without_newlines_and_case_insensitively() {
    let mut breaker = EchoLoopBreaker::default();
    assert_eq!(
        breaker.feed_delta("<RECALLED_MEMORIES id=\"1\">a</RECALLED_MEMORIES>"),
        EchoLoopDecision::Continue
    );
    assert_eq!(
        breaker.feed_delta("<recalled_memories id=\"2\">b</recalled_memories>"),
        EchoLoopDecision::Continue
    );
    assert_eq!(
        breaker.feed_delta("<Recalled_Memories id=\"3\">c"),
        EchoLoopDecision::TerminateResponse(EchoLoopReason::InternalContextTagEcho {
            tag: "recalled_memories".into(),
            count: 3,
        })
    );
}

#[test]
fn detects_long_identical_non_fenced_lines_and_ignores_short_lines() {
    let long_line =
        "The verification pipeline completed without unexpected regressions on the active branch.";
    assert!(long_line.chars().count() >= DEFAULT_MIN_IDENTICAL_LINE_CHARS);

    let mut breaker = EchoLoopBreaker::default();
    for _ in 0..DEFAULT_REPEATED_LINE_THRESHOLD - 1 {
        assert_eq!(
            breaker.feed_delta(&format!("{long_line}\n")),
            EchoLoopDecision::Continue
        );
    }
    let decision = breaker.feed_delta(&format!("  {long_line}  \r\n"));
    assert_eq!(
        decision,
        EchoLoopDecision::TerminateResponse(EchoLoopReason::IdenticalLineEcho {
            count: DEFAULT_REPEATED_LINE_THRESHOLD,
            line_chars: long_line.chars().count(),
        })
    );

    // Short repeated lines (dividers, braces, short bullets) must never false-trigger.
    let mut short_breaker = EchoLoopBreaker::default();
    for _ in 0..20 {
        assert_eq!(
            short_breaker.feed_delta("---\n- ok\nreturn Ok(());\n"),
            EchoLoopDecision::Continue
        );
    }
    assert_eq!(short_breaker.finish(), EchoLoopDecision::Continue);
}

#[test]
fn fenced_code_blocks_never_false_trigger_under_any_chunking_or_nesting() {
    let long_code_line =
        "    assert_eq!(engine.process_stream_delta(chunk), EchoLoopDecision::Continue);";
    let samples = [
        // Backtick fence with repeated internal context tags and repeated long lines.
        format!(
            "Here is the test fixture:\n```xml\n\
             <goat_memory>one</goat_memory>\n\
             <goat_memory>two</goat_memory>\n\
             <goat_memory>three</goat_memory>\n\
             <USER_REQUEST>four</USER_REQUEST>\n\
             <USER_REQUEST>five</USER_REQUEST>\n\
             <USER_REQUEST>six</USER_REQUEST>\n\
             {long_code_line}\n{long_code_line}\n{long_code_line}\n{long_code_line}\n{long_code_line}\n\
             ```\nDone.\n"
        ),
        // Nested shorter ``` fence inside longer ```` fence.
        format!(
            "Outer example:\n````markdown\n```\n\
             <goat_memory>a</goat_memory>\n\
             <goat_memory>b</goat_memory>\n\
             <goat_memory>c</goat_memory>\n\
             <goat_memory>d</goat_memory>\n\
             ```\n\
             {long_code_line}\n{long_code_line}\n{long_code_line}\n{long_code_line}\n\
             ````\nAll good.\n"
        ),
        // Tilde fence with backtick lines inside and trailing spaces on closer.
        format!(
            "Tilde fence:\n   ~~~rust\n```\n\
             <system-reminder>x</system-reminder>\n\
             <system-reminder>y</system-reminder>\n\
             <system-reminder>z</system-reminder>\n\
             {long_code_line}\n{long_code_line}\n{long_code_line}\n{long_code_line}\n\
             ~~~                                        \r\nAfter fence.\r\n"
        ),
    ];

    for sample in &samples {
        let mut whole = EchoLoopBreaker::default();
        assert_eq!(
            whole.feed_delta(sample),
            EchoLoopDecision::Continue,
            "{sample}"
        );
        assert_eq!(whole.finish(), EchoLoopDecision::Continue);
        assert!(!whole.in_code_fence(), "fence must close cleanly: {sample}");

        // Stream 3 bytes at a time (on UTF-8 boundaries) to test split fence markers and tags.
        let mut chunked = EchoLoopBreaker::default();
        let mut idx = 0;
        while idx < sample.len() {
            let mut next = (idx + 3).min(sample.len());
            while next < sample.len() && !sample.is_char_boundary(next) {
                next += 1;
            }
            assert_eq!(
                chunked.feed_delta(&sample[idx..next]),
                EchoLoopDecision::Continue,
                "chunked false trigger at byte {idx}"
            );
            idx = next;
        }
        assert_eq!(chunked.finish(), EchoLoopDecision::Continue);
        assert!(!chunked.in_code_fence());
    }
}

#[test]
fn commonmark_non_fences_cannot_suppress_echo_detection() {
    // 4-space indented ``` is NOT a CommonMark code fence; repeated echoes after it still trigger.
    let four_space = "    ```\n\
        <goat_memory>1</goat_memory>\n\
        <goat_memory>2</goat_memory>\n\
        <goat_memory>3</goat_memory>\n";
    let mut b1 = EchoLoopBreaker::default();
    assert!(b1.feed_delta(four_space).should_terminate());

    // Backtick fence info string containing a backtick is inline code, NOT a fence.
    let inline_backtick = "```foo`bar\n\
        <goat_memory>1</goat_memory>\n\
        <goat_memory>2</goat_memory>\n\
        <goat_memory>3</goat_memory>\n";
    let mut b2 = EchoLoopBreaker::default();
    assert!(b2.feed_delta(inline_backtick).should_terminate());
}

#[test]
fn tag_matching_requires_exact_delimiter_and_respects_extra_tags() {
    // Similar-prefix tag names must not false-trigger built-in tags.
    let mut breaker = EchoLoopBreaker::default();
    for _ in 0..5 {
        assert_eq!(
            breaker.feed_delta("<goat_memory_extra>ok</goat_memory_extra>\n"),
            EchoLoopDecision::Continue
        );
    }

    // Custom extra_tags trigger as configured.
    let mut custom = EchoLoopBreaker::new(EchoLoopConfig {
        internal_tag_threshold: 2,
        extra_tags: vec!["custom_ctx".into()],
        ..Default::default()
    });
    assert_eq!(
        custom.feed_delta("<custom_ctx>a</custom_ctx>\n"),
        EchoLoopDecision::Continue
    );
    assert_eq!(
        custom.feed_delta("<CUSTOM_CTX>b</CUSTOM_CTX>\n"),
        EchoLoopDecision::TerminateResponse(EchoLoopReason::InternalContextTagEcho {
            tag: "custom_ctx".into(),
            count: 2,
        })
    );
}

#[test]
fn compaction_stripping_removes_echoed_blocks_preserves_fences_and_is_idempotent() {
    let repeated =
        "This exact status sentence was echoed repeatedly outside any fenced code block.";
    let fenced_block = "```xml\n\
        <goat_memory>\nKeep this documentation example intact.\n</goat_memory>\n\
        This exact status sentence was echoed repeatedly outside any fenced code block.\n\
        This exact status sentence was echoed repeatedly outside any fenced code block.\n\
        This exact status sentence was echoed repeatedly outside any fenced code block.\n\
        This exact status sentence was echoed repeatedly outside any fenced code block.\n\
        ```";
    let input = format!(
        "Useful opening summary.\n\
         <goat_memory>\nInjected memory leaked by model.\n</goat_memory>\n\
         {fenced_block}\n\
         {repeated}\n\
         {repeated}\n\
         {repeated}\n\
         {repeated}\n\
         <USER_REQUEST>\nUnclosed trailing echo leaked before abort"
    );

    let config = EchoLoopConfig::default();
    let first = strip_echoed_blocks_for_compaction(&input, &config);
    assert!(first.modified);
    assert_eq!(first.stripped_tag_blocks, 2);
    assert_eq!(first.stripped_repeated_lines, 3);
    assert!(first.text.contains("Useful opening summary."));
    assert!(
        first.text.contains(fenced_block),
        "fenced code block must survive byte-for-byte:\n{}",
        first.text
    );
    assert!(!first.text.contains("Injected memory leaked by model."));
    assert!(
        !first
            .text
            .contains("Unclosed trailing echo leaked before abort")
    );
    // Repeated line kept once outside fence plus 4 times inside fence = 5 total.
    assert_eq!(first.text.matches(repeated).count(), 5);

    // Idempotency: second pass is a strict no-op.
    let second = strip_echoed_blocks_for_compaction(&first.text, &config);
    assert!(!second.modified);
    assert_eq!(second.stripped_tag_blocks, 0);
    assert_eq!(second.stripped_repeated_lines, 0);
    assert_eq!(second.text, first.text);
}

#[test]
fn failure_message_is_fixed_retryable_and_typed() {
    let failure = echo_loop_failure("Pi");
    assert_eq!(failure.code.as_deref(), Some(ECHO_LOOP_BROKEN));
    assert_eq!(failure.retryable, Some(true));
    assert!(failure.message.contains("Pi"));
    assert!(failure.message.contains("session is still open"));
}
