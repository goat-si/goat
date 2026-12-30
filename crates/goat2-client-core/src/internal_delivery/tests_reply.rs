//! Wave 21-R R4: answers after a silent echo and half-streamed internal envelopes.

use super::*;

const PARITY: &str =
    include_str!("../../../../packages/goat2-client/src/botNotifyDedup.parity.json");

fn answer_after_echo() -> Vec<(String, String)> {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Vectors {
        answer_after_echo: Vec<(String, String)>,
    }
    let vectors: Vectors = serde_json::from_str(PARITY).expect("parity vectors");
    assert!(vectors.answer_after_echo.len() > 20);
    vectors.answer_after_echo
}

fn clean_view(text: &str, streaming: bool) -> BotChatCleanViewDecision {
    evaluate_bot_chat_clean_view(&BotChatCleanViewInput {
        is_bot_chat: true,
        item_kind: BotChatItemKind::AssistantMessage,
        text: text.to_owned(),
        streaming,
        has_attachments: false,
        tool_name: None,
        message_id: None,
        created_by: None,
        sender_thread_id: None,
        creation_source: None,
        scheduled_task_id: None,
        has_guest: false,
        sender_bot_id: None,
        sender_bot_name: None,
    })
}

#[test]
fn internal_delivery_answers_after_an_echo_stay_visible() {
    for (text, answer) in answer_after_echo()
        .iter()
        .filter(|(text, answer)| text != answer)
    {
        assert!(
            !is_suppressed_assistant_message(text, false),
            "settled {text:?}"
        );
        assert!(
            !is_suppressed_assistant_message(text, true),
            "streaming {text:?}"
        );
        let decision = clean_view(text, false);
        assert!(!decision.hidden, "{text:?}");
        assert_eq!(
            decision.sanitized_text.as_deref(),
            Some(answer.as_str()),
            "{text:?}"
        );
    }
}

#[test]
fn internal_delivery_marker_followed_by_prose_about_a_tag_stays_visible() {
    let text = "NO_REPLY\n<USER_REQUEST> is the tag used for input.\nHere is the explanation.";
    assert!(!is_suppressed_assistant_message(text, false));
    let decision = clean_view(text, false);
    assert!(!decision.hidden);
    assert_eq!(decision.sanitized_text, None);
}

#[test]
fn internal_delivery_formatted_silent_words_are_answers() {
    for text in [
        "* [SILENT] Build failed.",
        "**[SILENT] flag** explained in one line.",
    ] {
        assert!(!is_suppressed_assistant_message(text, false), "{text:?}");
        assert!(!clean_view(text, false).hidden, "{text:?}");
    }
    for text in [
        "[SILENT] nothing to say",
        "**[SILENT]**",
        "[SILENT]\nreason",
    ] {
        assert!(is_suppressed_assistant_message(text, false), "{text:?}");
    }
}

#[test]
fn internal_delivery_half_streamed_envelope_never_shows() {
    let answer = "빌드 확인 완료했습니다.";
    let tail = "\nuser\n<USER_REQUEST>\n[GOAT watchdog: STALLED] internal\n</USER_REQUEST>\n<ADDITIONAL_METADATA>now</ADDITIONAL_METADATA>";
    let opened = "\nuser\n<U".len();
    for (end, _) in tail.char_indices().skip(opened) {
        let text = format!("{answer}{}", &tail[..end]);
        let decision = clean_view(&text, true);
        assert!(!decision.hidden, "{text:?}");
        assert_eq!(decision.sanitized_text.as_deref(), Some(answer), "{text:?}");
    }
}

#[test]
fn internal_delivery_strips_only_the_leading_echo() {
    for (text, answer) in answer_after_echo() {
        assert_eq!(strip_leading_no_reply_echo(&text), answer, "{text:?}");
    }
    let bare = "NO_REPLY\n[GOAT watchdog: STALLED] x\nSilent worker recap is a feature.";
    assert_eq!(
        strip_leading_no_reply_echo(bare),
        "Silent worker recap is a feature."
    );
}

#[test]
fn internal_delivery_streamed_echo_never_shows_internal_text() {
    for answer in ["The result is ready.", "NO_REPLY"] {
        let full = format!(
            "NO_REPLY\nuser\n<USER_REQUEST>\n[GOAT watchdog: STALLED] PrivateMarker\n</USER_REQUEST>\n{answer}"
        );
        for (end, _) in full.char_indices().skip(1) {
            let prefix = &full[..end];
            if is_suppressed_assistant_message(prefix, true) {
                continue;
            }
            let shown = sanitize_assistant_reply(prefix, true);
            assert!(answer.starts_with(&shown), "{prefix:?} shows {shown:?}");
            assert_ne!(answer, "NO_REPLY", "{prefix:?}");
        }
        assert_eq!(
            is_suppressed_assistant_message(&full, false),
            answer == "NO_REPLY"
        );
    }
}

#[test]
fn internal_delivery_reply_sanitizer_keeps_prose_and_code() {
    let fence = "```";
    let kept = [
        "<USER_REQUEST> is the element that wraps your input.\nHere is how it works.".to_owned(),
        "The closing tag is </remote_reports>".to_owned(),
        "<USER_REQUEST>a</USER_REQUEST> <ADDITIONAL_METADATA> are the two tags.\nMore.".to_owned(),
        "Compare a < b\n\n\nand c.\r\nDone <".to_owned(),
        format!("Example:\n{fence}xml\n<USER_REQUEST>\nhello\n</USER_REQUEST>\n<USER_RE\n{fence}"),
        format!("Streaming example:\n{fence}xml\n<USER_RE"),
        // The closing tag is only in the code, so the sentence before it stays an answer.
        format!("<USER_REQUEST> wraps input.\n{fence}xml\n</USER_REQUEST>\n{fence}\nEnd."),
    ];
    for text in &kept {
        assert_eq!(&sanitize_assistant_reply(text, false), text);
        assert_eq!(&sanitize_assistant_reply(text, true), text);
        assert!(!is_suppressed_assistant_message(text, false), "{text:?}");
    }
    let after_block =
        "<remote_reports>x</remote_reports>\nAnswer.\n<remote_reports> is the wrapper.\nMore.";
    assert_eq!(
        sanitize_assistant_reply(after_block, false),
        "Answer.\n<remote_reports> is the wrapper.\nMore."
    );
}

#[test]
fn internal_delivery_reply_sanitizer_strips_leaks() {
    for (text, shown) in [
        ("Done.\n<USER_REQUEST> fix it\n</USER_REQUEST>", "Done."),
        ("Done.\n<USER_REQUEST> [GOAT watchdog: STALLED] x", "Done."),
        (
            "Done.\n<remote_reports>\nThread a (completed): ok</remote_reports>\nMore.",
            "Done.\nMore.",
        ),
        ("Done.\n</remote_reports>", "Done."),
        (
            "Done.\n<USER_REQUEST>a</USER_REQUEST> <ADDITIONAL_METADATA>\ntime: now\n</ADDITIONAL_METADATA>",
            "Done.",
        ),
        ("<USER_REQUEST>\n```\nlog\n</USER_REQUEST>\nMore.", "More."),
        (
            "Done.\nuser\n<USER_REQUEST>\nx\n</USER_REQUEST>\nuser\n<ADDIT",
            "Done.",
        ),
        (
            "<remote_reports>\nThread a (completed): ok\n</remote_reports>",
            "",
        ),
    ] {
        assert_eq!(sanitize_assistant_reply(text, false), shown, "{text:?}");
        assert_eq!(
            is_suppressed_assistant_message(text, false),
            shown.is_empty(),
            "{text:?}"
        );
    }
    // A first half tag is hidden only while more text may come.
    assert_eq!(sanitize_assistant_reply("Done.\n<USER_RE", true), "Done.");
    assert_eq!(
        sanitize_assistant_reply("Done.\n<USER_RE", false),
        "Done.\n<USER_RE"
    );
}

#[test]
fn internal_delivery_many_unclosed_tags_scan_each_line_once() {
    // 40,000 lines: a scan to the end for every tag would read 800 million lines.
    let text = "<USER_REQUEST> is a tag.\n".repeat(40_000) + "End.";
    assert_eq!(sanitize_assistant_reply(&text, false), text);
    let closed = "<USER_REQUEST>x</USER_REQUEST>\n".repeat(40_000) + "End.";
    assert_eq!(sanitize_assistant_reply(&closed, false), "End.");
}

#[test]
fn internal_delivery_note_or_recap_after_a_marker_hides_its_whole_body() {
    let note = "NO_REPLY\nuser\n[GOAT: the agent in GOAT thread \"thr_1\" sent this message, not the user.]\n\nPlease rebase your branch and report back.";
    let recap = "NO_REPLY\n[GOAT watchdog: SILENT_DEATH] Your worker stopped.\nSilent worker recap (thr_1, completed silently): 5 command(s).\nRecent steps: ran command (exit 0).";
    for text in [note, recap] {
        for (end, _) in text.char_indices().skip(1) {
            assert!(
                is_suppressed_assistant_message(&text[..end], true),
                "{:?}",
                &text[..end]
            );
        }
        assert!(is_suppressed_assistant_message(text, false), "{text:?}");
        assert!(clean_view(text, false).hidden, "{text:?}");
    }
    // Inside an envelope the closing tag ends the note, and an answer may follow.
    let enclosed = "NO_REPLY\n<USER_REQUEST>\n[GOAT: this message came through GOAT's tools, not from the user typing in this chat.]\nSilent worker recap (thr_1): 5 command(s).\n</USER_REQUEST>\nThe build passed.";
    assert_eq!(
        sanitize_assistant_reply(enclosed, false),
        "The build passed."
    );
    assert!(!is_suppressed_assistant_message(enclosed, false));
}

#[test]
fn internal_delivery_space_after_a_tag_is_no_prose_in_an_echo() {
    for text in [
        "NO_REPLY\nuser\n<USER_REQUEST> Fix the bug in auth",
        "NO_REPLY\n<USER_REQUEST>x</USER_REQUEST>\n<ADDITIONAL_METADATA> INTERNAL time",
    ] {
        assert!(is_suppressed_assistant_message(text, false), "{text:?}");
        assert!(is_suppressed_assistant_message(text, true), "{text:?}");
    }
    for text in [
        "Done.\nuser\n<USER_REQUEST> INTERNAL words",
        "Done.\n<USER_REQUEST>\na\n</USER_REQUEST>\n<ADDITIONAL_METADATA> INTERNAL time",
        "Done.\n<USER_REQUEST>a</USER_REQUEST>\n\nuser\n<ADDITIONAL_METADATA> INTERNAL",
    ] {
        assert_eq!(sanitize_assistant_reply(text, false), "Done.", "{text:?}");
        assert_eq!(sanitize_assistant_reply(text, true), "Done.", "{text:?}");
    }
}

#[test]
fn internal_delivery_quoted_closing_tag_does_not_end_a_block() {
    for text in [
        "Answer.\n<USER_REQUEST>\nfix the </USER_REQUEST> parser INTERNAL\n</USER_REQUEST>".to_owned(),
        "Answer.\n<USER_REQUEST>\nExample:\n@xml\n</USER_REQUEST>\n@\nINTERNAL rest\n</USER_REQUEST>".replace('@', "```"),
    ] {
        assert_eq!(sanitize_assistant_reply(&text, false), "Answer.", "{text:?}");
    }
    // The fence belongs to the answer after the block, not to the block.
    let answer = "Run this:\n```\nmake\n```";
    let text = format!("<USER_REQUEST>\n```\nlog\n</USER_REQUEST>\n{answer}");
    assert_eq!(sanitize_assistant_reply(&text, false), answer);
}

#[test]
fn internal_delivery_many_fences_in_blocks_scan_each_line_once() {
    let unclosed = "<USER_REQUEST>\n```xml\nx\n</USER_REQUEST>\n".repeat(20_000) + "End.";
    assert_eq!(sanitize_assistant_reply(&unclosed, false), "End.");
    let open = "Start.\n<USER_REQUEST>\n".to_owned() + &"```\nx\n```\n".repeat(20_000);
    assert_eq!(sanitize_assistant_reply(&open, false), "Start.");
    let closed = format!("{open}</USER_REQUEST>\nAnswer");
    assert_eq!(sanitize_assistant_reply(&closed, false), "Start.\nAnswer");
}

#[test]
fn internal_delivery_tag_after_a_bare_marker_is_held_while_streaming() {
    let text = "NO_REPLY\n<ADDITIONAL_METADATA> The current local time is: 2026";
    for (end, _) in text.char_indices().skip(1) {
        assert!(
            is_suppressed_assistant_message(&text[..end], true),
            "{:?}",
            &text[..end]
        );
    }
    assert!(is_suppressed_assistant_message(text, true));
}

#[test]
fn internal_delivery_answer_after_an_echo_keeps_its_own_tags_and_code() {
    let quoted = "The leaked format is:\n<USER_REQUEST>...\nThat is the whole answer.";
    let text = format!("NO_REPLY\n<user_input>x</user_input>\n{quoted}");
    assert_eq!(sanitize_assistant_reply(&text, false), quoted);
    let fenced = "NO_REPLY\n<USER_REQUEST>\n```\ncode\n```</USER_REQUEST>\nFinal answer.";
    assert_eq!(sanitize_assistant_reply(fenced, false), "Final answer.");
    assert!(!is_suppressed_assistant_message(fenced, false));
    let direct = "Start.\n<USER_REQUEST>\n```\ncode\n```</USER_REQUEST>\nFinal answer.";
    assert_eq!(
        sanitize_assistant_reply(direct, false),
        "Start.\nFinal answer."
    );
}

/// Production run_56738d69: raw engine directives showed as a bot's message.
#[test]
fn leaked_directives_never_show() {
    #[derive(serde::Deserialize)]
    struct Vectors {
        settled: Vec<(String, String)>,
        streaming: Vec<(String, String)>,
    }
    let vectors: Vectors = serde_json::from_str(include_str!(
        "../../../goat2-contracts/tests/fixtures/leaf-directives.json"
    ))
    .expect("directive vectors");
    for (cases, streaming) in [(&vectors.settled, false), (&vectors.streaming, true)] {
        for (text, shown) in cases {
            let hidden = is_suppressed_assistant_message(text, streaming);
            assert_eq!(
                hidden,
                shown.trim().is_empty() && !text.trim().is_empty(),
                "{streaming} {text:?}"
            );
            let clean = sanitize_assistant_reply(text, streaming);
            if text == shown {
                assert_eq!(&clean, text);
            } else {
                assert_eq!(clean, shown.trim_end().trim_start_matches(['\n', '\r']));
            }
        }
    }
    let leak = r#"::browser-complete{title="Checked browser availability only"}"#;
    assert!(clean_view(leak, false).hidden);
    assert!(is_suppressed_assistant_message(
        &format!("NO_REPLY\n{leak}"),
        false
    ));
}

#[test]
fn new_silent_controls_have_control_meaning_only_in_bot_chat() {
    for text in [
        "HEARTBEAT_OK",
        " **HEARTBEAT_OK** ",
        "(`HEARTBEAT_OK`)",
        "- `NO_REPORT`",
        ":mark[NO_REPLY]{rank=1}",
        "HEARTBEAT_OK\n::browser-complete{title=\"Done\"}",
    ] {
        assert!(!is_suppressed_assistant_message(text, false), "{text}");
        assert!(clean_view(text, false).hidden, "{text}");
    }
}

#[test]
fn citation_xml_tags_unwrap_while_preserving_code_blocks_and_inline_code() {
    let korea = "필름 가운데에 선이 보여도 바로 떼지 마. <citation refs=\"z59M_JCArcmBhJuGgJBsV\">시간이 지나면 보통 옅어진다</citation>고 삼성이 안내하고 있어.";
    assert_eq!(
        sanitize_assistant_reply(korea, false),
        "필름 가운데에 선이 보여도 바로 떼지 마. 시간이 지나면 보통 옅어진다고 삼성이 안내하고 있어."
    );
    let with_code = "```xml\n<citation refs=\"a\">keep</citation>\n```\ninline `<cite index=\"1\">keep</cite>` and <antml:cite index=\"2\">shown</antml:cite>";
    assert_eq!(
        sanitize_assistant_reply(with_code, false),
        "```xml\n<citation refs=\"a\">keep</citation>\n```\ninline `<cite index=\"1\">keep</cite>` and shown"
    );
}
