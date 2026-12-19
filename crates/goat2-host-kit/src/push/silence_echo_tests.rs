//! Leaked no-reply markers (bug report 2026-12-18, bot-host-noreply-harden): a bot ended a turn
//! with `NO_REPLY` and its agent went on writing the next prompt as its template renders it
//! (`user`, `<USER_REQUEST>`, a GOAT watchdog wake). None of it may reach the person.

use super::*;

/// The payload of the bug report, as the bot chat showed it.
const LEAKED: &str = "NO_REPLY\nuser\n<USER_REQUEST>\n[GOAT watchdog: SILENT_DEATH] Your worker for \"fix ci\" (thr_1) stopped at 2026-12-18T01:02:03Z without reporting a result. Treat that work as failed: read its log, then retry it or tell the person.\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nThe current local time is: 2026-12-18T10:02:03+09:00.\n</ADDITIONAL_METADATA>";

#[test]
fn leaked_no_reply_with_echoed_watchdog_prompt_is_silent_as_a_whole() {
    assert!(is_no_reply_placeholder(LEAKED));
    assert!(is_silent_reply(LEAKED));
    for variant in [
        "NO_REPLY\n<USER_REQUEST>\nhi\n</USER_REQUEST>",
        "NO_REPLY\n<ADDITIONAL_METADATA>x</ADDITIONAL_METADATA>",
        "NO_REPLY\n[GOAT watchdog: SILENT_DEATH] Your worker ...",
        "  NO_REPLY  \n\nuser:\n<USER_REQUEST>\n",
        "[SILENT]\nuser\n<USER_REQUEST>\n",
        "\u{60}NO_REPLY\u{60}\nuser\n<USER_REQUEST>\n",
        "No response.\nmodel\n<user_query>\n",
        "NO_REPLY\nuser\n \n<USER_REQUEST>",
    ] {
        assert!(is_no_reply_placeholder(variant), "{variant:?}");
    }
}

#[test]
fn wrapped_standalone_markers_are_placeholders() {
    for wrapped in [
        "\u{60}NO_REPLY\u{60}",
        "\u{60}\u{60}\u{60}\nNO_REPLY\n\u{60}\u{60}\u{60}",
        "\u{60}\u{60}\u{60}text\nNO_REPLY\n\u{60}\u{60}\u{60}",
        "\"NO_REPLY\"",
        "'NO_REPLY'",
        "\u{201c}NO_REPLY\u{201d}",
        "NO_REPLY!",
        "NO_REPLY.",
        " \n NO_REPLY \n ",
        "\u{60}[SILENT]\u{60}",
        "[SILENT].",
        "**[SILENT]**",
        "\"[SILENT]\"",
        "\u{60}NO_REPORT\u{60}",
        "nothing_to_do.",
    ] {
        assert!(is_no_reply_placeholder(wrapped), "{wrapped:?}");
    }
}

#[test]
fn answers_around_markers_stay_answers() {
    for answer in [
        "NO_REPLY\nActually, here is the answer: the build passed.",
        "NO_REPLY: actually here is the answer",
        "Use \u{60}NO_REPLY\u{60} when there is nothing to say.",
        "The user asked for a summary. Here it is.",
        "user\nnames are case-sensitive",
        "NO_REPLY\nusername is jun",
        "NO_REPLY\nThe <USER_REQUEST> tag is Antigravity's.",
        "[silent]",
        "(NO_REPORT)",
        "No.",
        // A role line alone after a marker is no echo: it needs the template's tag after it.
        "No response.\nUser:\nPlease retry",
        "NO_REPLY\nuser",
        // Text after a closed envelope, and a tag in prose (verifier findings on #6384).
        "NO_REPLY\n<USER_REQUEST>hi</USER_REQUEST>\n정상 답변입니다.",
        "NO_REPLY\n<USER_REQUEST> is the tag used for input.\nHere is the explanation.",
    ] {
        assert!(!is_no_reply_placeholder(answer), "{answer:?}");
    }
    // The routine grammar keeps quoted markers as text.
    assert!(!is_silent_reply("\u{60}NO_REPLY\u{60}"));
    assert!(!is_silent_reply("NO_REPLY\nActually, three checks failed."));
}

#[test]
fn stream_hold_drops_a_marker_followed_by_a_leaked_echo() {
    let mut hold = BotNoReplyStreamHold::new();
    for chunk in [
        "NO_RE",
        "PLY",
        "\nus",
        "er\n<USER_",
        "REQUEST>\n[GOAT watchdog: SILENT_DEATH] Your worker for ",
        &"x".repeat(400),
        "\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\nlocal time\n</ADDITIONAL_METADATA>",
    ] {
        assert_eq!(hold.push(chunk), StreamHoldAction::Holding, "{chunk:?}");
    }
    assert_eq!(hold.finish(), None);

    // The whole leaked payload in one chunk.
    let mut one = BotNoReplyStreamHold::new();
    assert_eq!(one.push(LEAKED), StreamHoldAction::Holding);
    assert_eq!(one.finish(), None);

    for (chunks, expected) in [
        (vec!["NO_REPLY\n<USER_RE", "QUEST>\nhi"], None),
        (vec!["NO_REPLY\n[GO", "AT watchdog: STALLED] x"], None),
        (vec!["\u{60}NO_REPLY\u{60}"], None),
        // Split whitespace between the role line and the tag (C-gate review P2).
        (vec!["NO_REPLY\nuser\n ", "<USER_REQUEST>\nhi"], None),
        // Wrapped markers arriving in pieces (C-gate review P1-3: a first backtick released them).
        (vec!["\u{60}", "NO_", "REPLY\u{60}"], None),
        (
            vec!["\u{60}\u{60}\u{60}", "\nNO_REPLY\n", "\u{60}\u{60}\u{60}"],
            None,
        ),
        (
            vec![
                "\u{60}\u{60}\u{60}text\nNO_RE",
                "PLY\n\u{60}\u{60}",
                "\u{60}",
            ],
            None,
        ),
    ] {
        let mut hold = BotNoReplyStreamHold::new();
        for chunk in chunks {
            assert_eq!(hold.push(chunk), StreamHoldAction::Holding, "{chunk:?}");
        }
        assert_eq!(hold.finish(), expected);
    }
}

#[test]
fn stream_hold_releases_a_marker_line_followed_by_a_real_answer_without_loss() {
    let mut hold = BotNoReplyStreamHold::new();
    assert_eq!(hold.push("NO_REPLY\nuser"), StreamHoldAction::Holding);
    assert_eq!(
        hold.push("name is jun"),
        StreamHoldAction::Emit("NO_REPLY\nusername is jun".into())
    );
    assert_eq!(hold.finish(), Some(String::new()));

    let mut answer = BotNoReplyStreamHold::new();
    assert_eq!(answer.push("NO_REPLY\n\n"), StreamHoldAction::Holding);
    assert_eq!(
        answer.push("Here"),
        StreamHoldAction::Emit("NO_REPLY\n\nHere".into())
    );

    let mut role_then_answer = BotNoReplyStreamHold::new();
    assert_eq!(
        role_then_answer.push("No response.\nUser:\n"),
        StreamHoldAction::Holding
    );
    assert_eq!(
        role_then_answer.push("Please retry"),
        StreamHoldAction::Emit("No response.\nUser:\nPlease retry".into())
    );

    let mut code = BotNoReplyStreamHold::new();
    assert_eq!(code.push("\u{60}"), StreamHoldAction::Holding);
    assert_eq!(
        code.push("cargo test\u{60} passes"),
        StreamHoldAction::Emit("\u{60}cargo test\u{60} passes".into())
    );
}

#[test]
fn prefix_check_holds_marker_then_echo_prefixes_only() {
    for (input, expected) in [
        ("NO_REPLY\n", true),
        ("NO_REPLY\nu", true),
        ("NO_REPLY\nuser", true),
        ("NO_REPLY\nuser\n", true),
        ("NO_REPLY\n<", true),
        ("NO_REPLY\n</USER_REQ", true),
        ("NO_REPLY\n[GOAT", true),
        (LEAKED, true),
        ("NO_REPLY\nHi", false),
        ("NO_REPLY\nusers", false),
        ("NO_REPLY\n<div>", false),
        ("NO_REPLY\nuser\nHello", false),
        ("\u{60}", true),
        ("\u{60}\u{60}\u{60}", true),
        ("\u{60}\u{60}\u{60}rust", true),
        ("\u{60}NO_REP", true),
        ("\u{60}Hello", false),
        ("\u{60}\u{60}\u{60}rust\nfn main() {}", false),
    ] {
        assert_eq!(
            could_be_no_reply_placeholder_prefix(input),
            expected,
            "{input:?}"
        );
    }
}

/// The vectors `@goat2/client` runs too (packages/goat2-client/src/botNotifyDedup.test.ts): Rust
/// and TypeScript answer the same for every one.
#[test]
fn shared_rust_ts_parity_vectors() {
    let vectors: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../packages/goat2-client/src/botNotifyDedup.parity.json"
    ))
    .expect("parity vectors");
    type Check = fn(&str) -> bool;
    let checks: [(&str, Check); 2] = [
        ("placeholder", is_no_reply_placeholder),
        ("holdPrefix", could_be_no_reply_placeholder_prefix),
    ];
    for (key, check) in checks {
        let cases = vectors[key].as_array().expect("cases");
        assert!(cases.len() > 50, "{key}");
        for case in cases {
            let text = case[0].as_str().expect("text");
            let want = case[1].as_bool().expect("expected");
            assert_eq!(check(text), want, "{key} {text:?}");
        }
    }
    // Where a live stream starts showing a reply that opens with a placeholder and a leaked echo
    // before its answer (TypeScript: stripLeadingNoReplyEcho).
    let cases = vectors["answerAfterEcho"]
        .as_array()
        .expect("answerAfterEcho");
    assert!(cases.len() > 10);
    for case in cases {
        let text = case[0].as_str().expect("text");
        let want = case[1].as_str().expect("visible text");
        assert_eq!(&text[stream_visible_start(text)..], want, "{text:?}");
    }
}

/// Verifier finding on #6384: an opening envelope is no irrevocable silence. Text after a closed
/// envelope goes out whole, at once, in any chunking; an echo with nothing after it stays held.
#[test]
fn stream_hold_releases_text_after_a_closed_envelope_without_loss() {
    let answer = "NO_REPLY\n<USER_REQUEST>hi</USER_REQUEST>\n정상 답변입니다.";
    for split in 1..answer.len() {
        if !answer.is_char_boundary(split) {
            continue;
        }
        let mut hold = BotNoReplyStreamHold::new();
        let mut out = String::new();
        for chunk in [&answer[..split], &answer[split..]] {
            if let StreamHoldAction::Emit(text) = hold.push(chunk) {
                out.push_str(&text);
            }
        }
        out.push_str(&hold.finish().expect("an answer"));
        assert_eq!(out, answer, "split at {split}");
    }
    let mut echo = BotNoReplyStreamHold::new();
    for chunk in [
        "NO_REPLY\n<USER_REQUEST>hi</USER_REQUEST>",
        "\n",
        "<ADDITIONAL_METADATA>t</ADDITIONAL_METADATA>",
    ] {
        assert_eq!(echo.push(chunk), StreamHoldAction::Holding, "{chunk:?}");
    }
    assert_eq!(echo.finish(), None);
}

/// Verifier findings on #6384 (stream leaks): a GOAT wake after a space behind the tag, and an echo
/// longer than 16 KiB, are held to the end, byte by byte; a held echo before an answer releases the
/// answer, and [stream_visible_start] says where it starts (Slack streams from there).
#[test]
fn stream_hold_never_lets_an_echo_out() {
    let spaced = "NO_REPLY\n<USER_REQUEST> [GOAT watchdog: STALLED] internal</USER_REQUEST>";
    assert!(is_no_reply_placeholder(spaced));
    let mut hold = BotNoReplyStreamHold::new();
    for ch in spaced.chars() {
        assert_eq!(
            hold.push(&ch.to_string()),
            StreamHoldAction::Holding,
            "{ch:?}"
        );
    }
    assert_eq!(hold.finish(), None);

    let mut long = BotNoReplyStreamHold::new();
    assert_eq!(
        long.push("NO_REPLY\n<USER_REQUEST>\n[GOAT watchdog: STALLED] "),
        StreamHoldAction::Holding
    );
    for _ in 0..40 {
        assert_eq!(long.push(&"x".repeat(1024)), StreamHoldAction::Holding);
    }
    assert_eq!(long.push("\n</USER_REQUEST>"), StreamHoldAction::Holding);
    assert_eq!(long.finish(), None);

    let answered = "NO_REPLY\n<USER_REQUEST>\n[GOAT watchdog: STALLED] internal\n</USER_REQUEST>\nThe result is ready.";
    assert!(!is_no_reply_placeholder(answered));
    assert_eq!(
        &answered[stream_visible_start(answered)..],
        "The result is ready."
    );
    let after_close = "NO_REPLY\nuser\n<USER_REQUEST>\nhi\n</USER_REQUEST> The result is ready.";
    assert_eq!(
        &after_close[stream_visible_start(after_close)..],
        "The result is ready."
    );
    // v4 re-audit: a whole envelope with the answer after it on one line.
    for one_line in [
        "NO_REPLY\n<remote_reports>PrivateMarker</remote_reports> 정상 응답입니다.",
        "NO_REPLY\nuser\n<USER_REQUEST>PrivateMarker</USER_REQUEST> 정상 응답입니다.",
    ] {
        assert!(!is_no_reply_placeholder(one_line), "{one_line:?}");
        assert_eq!(
            &one_line[stream_visible_start(one_line)..],
            "정상 응답입니다.",
            "{one_line:?}"
        );
        let mut hold = BotNoReplyStreamHold::new();
        let mut released = None;
        for (at, ch) in one_line.char_indices() {
            if let StreamHoldAction::Emit(_) = hold.push(&ch.to_string()) {
                released = Some(at + ch.len_utf8());
                break;
            }
        }
        let shown = &one_line[..released.expect("the answer is released")];
        assert!(
            !shown[stream_visible_start(shown)..].contains("PrivateMarker"),
            "{shown:?}"
        );
    }
    for whole in [
        "Hello",
        "NO_REPLY\nActually, the build passed.",
        "NO_REPLY",
        "NO_REPLY\n<USER_REQUEST>\nstill open",
        // A whole tag with text after it on its line is prose without a marker before it.
        "<remote_reports>x</remote_reports> is the block that carries reports.",
        "The <USER_REQUEST> tag.\nuser\n<USER_REQUEST>x</USER_REQUEST>\nmore",
    ] {
        assert_eq!(stream_visible_start(whole), 0, "{whole:?}");
    }
}
