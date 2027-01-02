use super::*;

#[test]
fn detects_repeated_internal_context_tags_promptly_across_arbitrary_chunks() {
    let payload = "Sure, here is the status.\n\
        <goat_memory>\nPrefers Rust\n</goat_memory>\n\
        <goat_memory>\nPrefers Rust\n</goat_memory>\n\
        <goat_memory>\nPrefers Rust\n</goat_memory>\n\
        trailing text";

    // Whole chunk triggers immediately and returns the healthy prefix before the 3rd tag.
    let mut breaker = EchoLoopBreaker::default();
    let (decision, safe_prefix) = breaker.feed_delta_with_prefix(payload);
    assert_eq!(
        decision,
        EchoLoopDecision::TerminateResponse(EchoLoopReason::InternalContextTagEcho {
            tag: "goat_memory".into(),
            count: DEFAULT_INTERNAL_TAG_ECHO_THRESHOLD,
        })
    );
    assert!(payload[..safe_prefix].contains("Sure, here is the status."));
    assert!(!payload[..safe_prefix].contains("trailing text"));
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
fn detects_long_and_oversized_identical_non_fenced_lines_and_ignores_short_lines() {
    let long_line =
        "The verification pipeline completed without unexpected regressions on the active branch.";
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

    // Oversized (>8192B) repeated non-fenced lines split across chunks must still be fingerprinted.
    let huge_line = "x".repeat(9000);
    let mut huge_breaker = EchoLoopBreaker::default();
    for i in 0..DEFAULT_REPEATED_LINE_THRESHOLD {
        let d1 = huge_breaker.feed_delta(&huge_line[..4500]);
        assert_eq!(d1, EchoLoopDecision::Continue);
        let d2 = huge_breaker.feed_delta(&format!("{}\n", &huge_line[4500..]));
        if i + 1 < DEFAULT_REPEATED_LINE_THRESHOLD {
            assert_eq!(d2, EchoLoopDecision::Continue);
        } else {
            assert_eq!(
                d2,
                EchoLoopDecision::TerminateResponse(EchoLoopReason::IdenticalLineEcho {
                    count: DEFAULT_REPEATED_LINE_THRESHOLD,
                    line_chars: 9000,
                })
            );
        }
    }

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
fn fenced_code_blocks_including_quoted_list_nested_and_wide_closers_never_false_trigger() {
    let long_code_line =
        "    assert_eq!(engine.process_stream_delta(chunk), EchoLoopDecision::Continue);";
    let wide_spaces = " ".repeat(9000);
    let samples = [
        // Standard backtick fence.
        format!(
            "Fixture:\n```xml\n\
             <goat_memory>one</goat_memory>\n<goat_memory>two</goat_memory>\n\
             <goat_memory>three</goat_memory>\n<USER_REQUEST>four</USER_REQUEST>\n\
             {long_code_line}\n{long_code_line}\n{long_code_line}\n{long_code_line}\n\
             ```\nDone.\n"
        ),
        // Nested shorter ``` fence inside longer ```` fence.
        format!(
            "Outer:\n````markdown\n```\n\
             <goat_memory>a</goat_memory>\n<goat_memory>b</goat_memory>\n<goat_memory>c</goat_memory>\n\
             ```\n{long_code_line}\n{long_code_line}\n{long_code_line}\n{long_code_line}\n````\nOk.\n"
        ),
        // Quoted fence (> ~~~xml) and list-item fence (- ```xml).
        format!(
            "> ~~~xml\n> <goat_memory>1</goat_memory>\n> <goat_memory>2</goat_memory>\n\
             > <goat_memory>3</goat_memory>\n> {long_code_line}\n> {long_code_line}\n\
             > {long_code_line}\n> {long_code_line}\n> ~~~\nAfter quote.\n\
             - ```xml\n  <goat_memory>1</goat_memory>\n  <goat_memory>2</goat_memory>\n\
             \x20 <goat_memory>3</goat_memory>\n  ```\nAfter list.\n"
        ),
        // Oversized (>8192B) trailing spaces on a closing fence still close cleanly.
        format!(
            "Wide closer:\n~~~\n<goat_memory>1</goat_memory>\n<goat_memory>2</goat_memory>\n\
             <goat_memory>3</goat_memory>\n~~~{wide_spaces}\r\nAfter wide closer.\r\n"
        ),
    ];

    for sample in &samples {
        let mut whole = EchoLoopBreaker::default();
        assert_eq!(whole.feed_delta(sample), EchoLoopDecision::Continue);
        assert_eq!(whole.finish(), EchoLoopDecision::Continue);
        assert!(!whole.in_code_fence(), "fence must close cleanly");

        // Chunked streaming (step size 7 bytes on char boundaries).
        let mut chunked = EchoLoopBreaker::default();
        let mut idx = 0;
        while idx < sample.len() {
            let mut next = (idx + 7).min(sample.len());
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
    let four_space = "    ```\n\
        <goat_memory>1</goat_memory>\n<goat_memory>2</goat_memory>\n<goat_memory>3</goat_memory>\n";
    assert!(
        EchoLoopBreaker::default()
            .feed_delta(four_space)
            .should_terminate()
    );

    let inline_backtick = "```foo`bar\n\
        <goat_memory>1</goat_memory>\n<goat_memory>2</goat_memory>\n<goat_memory>3</goat_memory>\n";
    assert!(
        EchoLoopBreaker::default()
            .feed_delta(inline_backtick)
            .should_terminate()
    );
}

#[test]
fn tag_matching_requires_exact_delimiter_and_respects_extra_tags() {
    let mut breaker = EchoLoopBreaker::default();
    for _ in 0..5 {
        assert_eq!(
            breaker.feed_delta("<goat_memory_extra>ok</goat_memory_extra>\n"),
            EchoLoopDecision::Continue
        );
    }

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
fn compaction_stripping_preserves_fences_even_after_unclosed_tag_and_is_idempotent() {
    let repeated =
        "This exact status sentence was echoed repeatedly outside any fenced code block.";
    let fenced_block = "```xml\n\
        <goat_memory>\nKeep this documentation example intact.\n</goat_memory>\n\
        This exact status sentence was echoed repeatedly outside any fenced code block.\n\
        This exact status sentence was echoed repeatedly outside any fenced code block.\n\
        This exact status sentence was echoed repeatedly outside any fenced code block.\n\
        This exact status sentence was echoed repeatedly outside any fenced code block.\n\
        ```";
    // Unclosed <USER_REQUEST> right before a real fenced code block must NOT swallow the fence!
    let input = format!(
        "Useful opening summary.\n\
         <goat_memory>\nInjected memory leaked by model.\n</goat_memory>\n\
         <USER_REQUEST>\nUnclosed echoed prompt before fence\n\
         {fenced_block}\n\
         {repeated}\n{repeated}\n{repeated}\n{repeated}\n"
    );

    let config = EchoLoopConfig::default();
    let first = strip_echoed_blocks_for_compaction(&input, &config);
    assert!(first.modified);
    assert_eq!(first.stripped_tag_blocks, 2);
    assert_eq!(first.stripped_repeated_lines, 3);
    assert!(first.text.contains("Useful opening summary."));
    assert!(first.text.contains(fenced_block));
    assert!(!first.text.contains("Injected memory leaked by model."));
    assert!(!first.text.contains("Unclosed echoed prompt before fence"));
    assert_eq!(first.text.matches(repeated).count(), 5);

    // Idempotency: second pass is a strict no-op.
    let second = strip_echoed_blocks_for_compaction(&first.text, &config);
    assert!(!second.modified);
    assert_eq!(second.stripped_tag_blocks, 0);
    assert_eq!(second.stripped_repeated_lines, 0);
    assert_eq!(second.text, first.text);

    // sanitize_messages_for_compaction aggregates cleanly across a message slice.
    let (batch, tags, lines) = sanitize_messages_for_compaction([input.as_str(), "clean"], &config);
    assert_eq!(batch.len(), 2);
    assert_eq!(batch[1], "clean");
    assert_eq!(tags, 2);
    assert_eq!(lines, 3);
}

#[test]
fn failure_message_is_fixed_retryable_and_typed() {
    let failure = echo_loop_failure("Pi");
    assert_eq!(failure.code.as_deref(), Some(ECHO_LOOP_BROKEN));
    assert_eq!(failure.retryable, Some(true));
    assert!(failure.message.contains("Pi"));
    assert!(failure.message.contains("session is still open"));
}

#[test]
fn regression_standalone_markers_literal_quoted_fence_long_backticks_and_unmatched_lt() {
    // Standalone marker deltas & multibyte chars must never panic.
    let mut b = EchoLoopBreaker::default();
    for piece in ["-", "*", "+", "*한", "1.", "1.한", "\n"] {
        assert_eq!(b.feed_delta(piece), EchoLoopDecision::Continue);
    }

    // Literal `> ~~~` inside an outer non-quoted `~~~` fence must NOT close the fence early.
    let literal_quote_in_fence = "~~~\n> ~~~\n<goat_memory>1</goat_memory>\n\
        <goat_memory>2</goat_memory>\n<goat_memory>3</goat_memory>\n~~~\nDone.\n";
    let mut b2 = EchoLoopBreaker::default();
    assert_eq!(
        b2.feed_delta(literal_quote_in_fence),
        EchoLoopDecision::Continue
    );
    assert!(!b2.in_code_fence());

    // >64 backticks fence opens and closes accurately without misclassifying as info string.
    let fence70 = "`".repeat(70);
    let long_fence = format!(
        "{fence70}\n<goat_memory>1</goat_memory>\n<goat_memory>2</goat_memory>\n\
         <goat_memory>3</goat_memory>\n{fence70}\nAfter.\n"
    );
    let mut b3 = EchoLoopBreaker::default();
    assert_eq!(b3.feed_delta(&long_fence), EchoLoopDecision::Continue);
    assert!(!b3.in_code_fence());

    // An unmatched `<` >256 bytes earlier must not discard a later split `<goat_` + `memory>`.
    let mut b4 = EchoLoopBreaker::default();
    let filler = "a".repeat(300);
    assert_eq!(
        b4.feed_delta("<goat_memory>1</goat_memory><goat_memory>2</goat_memory>"),
        EchoLoopDecision::Continue
    );
    assert_eq!(
        b4.feed_delta(&format!("<unmatched {filler} <goat_")),
        EchoLoopDecision::Continue
    );
    assert!(b4.feed_delta("memory>3</goat_memory>").should_terminate());

    // List continuation indented fence (including after implicit quote exit and inside quotes).
    let list_fence = "10. Example\n\n    ~~~xml\n    <goat_memory>1</goat_memory>\n\
        \x20   <goat_memory>2</goat_memory>\n    <goat_memory>3</goat_memory>\n    ~~~\n";
    let combined_quote_then_list = format!("> ~~~\n> example\n{list_fence}");
    let quoted_list_fence = "> 10. Example\n>\n>     ~~~xml\n>     <goat_memory>1</goat_memory>\n\
        >     <goat_memory>2</goat_memory>\n>     <goat_memory>3</goat_memory>\n>     ~~~\n";
    let list_nested_quote = "- Example\n\n  > ~~~xml\n  > <goat_memory>1</goat_memory>\n\
        \x20 > <goat_memory>2</goat_memory>\n  > <goat_memory>3</goat_memory>\n  > ~~~\n";
    let ordered_list_nested_quote = "10. Example\n\n    > ~~~xml\n    > <goat_memory>1</goat_memory>\n\
        \x20   > <goat_memory>2</goat_memory>\n    > <goat_memory>3</goat_memory>\n    > ~~~\n";
    let inner_quote_exit_keeps_list = "10. Example\n\n    > ~~~xml\n    > code\n\n\
        \x20   ~~~xml\n    <goat_memory>1</goat_memory>\n    <goat_memory>2</goat_memory>\n\
        \x20   <goat_memory>3</goat_memory>\n    ~~~\n";
    for sample in [
        list_fence,
        combined_quote_then_list.as_str(),
        quoted_list_fence,
        list_nested_quote,
        ordered_list_nested_quote,
        inner_quote_exit_keeps_list,
    ] {
        let mut bx = EchoLoopBreaker::default();
        assert_eq!(
            bx.feed_delta(sample),
            EchoLoopDecision::Continue,
            "{sample}"
        );
        assert!(!bx.in_code_fence());
        let cleaned = strip_echoed_blocks_for_compaction(sample, &EchoLoopConfig::default());
        assert!(!cleaned.modified && cleaned.text == sample, "{sample}");
    }

    // Unindented top-level `>` after an indented list-nested quote exits the inner fence.
    let mut b_top_quote = EchoLoopBreaker::default();
    assert_eq!(
        b_top_quote.feed_delta("10. Example\n\n    > ~~~xml\n    > code\n"),
        EchoLoopDecision::Continue
    );
    assert!(
        b_top_quote
            .feed_delta(
                "> <goat_memory>1</goat_memory><goat_memory>2</goat_memory><goat_memory>3</goat_memory>\n"
            )
            .should_terminate()
    );

    // First unquoted line after implicitly closed quoted fence must trip on split delta AND strip.
    let mut b6 = EchoLoopBreaker::default();
    assert_eq!(
        b6.feed_delta("> ~~~\n> example\n"),
        EchoLoopDecision::Continue
    );
    let tags3 =
        "<goat_memory>1</goat_memory><goat_memory>2</goat_memory><goat_memory>3</goat_memory>";
    assert!(b6.feed_delta(tags3).should_terminate());
    let strip_unquoted = strip_echoed_blocks_for_compaction(
        &format!("> ~~~\n> example\n{tags3}\n"),
        &EchoLoopConfig::default(),
    );
    assert!(strip_unquoted.modified && !strip_unquoted.text.contains("<goat_memory>1"));

    // Valid internal opening tag >256B split immediately before `>` still trips identically.
    let mut b7 = EchoLoopBreaker::default();
    let long_attr = "x".repeat(300);
    for i in 0..3 {
        assert_eq!(
            b7.feed_delta(&format!("<goat_memory id=\"{long_attr}\"")),
            EchoLoopDecision::Continue
        );
        let d = b7.feed_delta(">");
        if i < 2 {
            assert_eq!(d, EchoLoopDecision::Continue);
        } else {
            assert!(d.should_terminate());
        }
    }
}
