//! Whole-reply grammar, triage decisions and the stream holds of [super] (moved out of silence.rs).

use super::*;

#[test]
fn silent_reply_matches_exact_markers_and_silent_prefix_only() {
    assert!(is_silent_reply("[SILENT]"));
    assert!(is_silent_reply("  [SILENT] no changes today  "));
    assert!(is_silent_reply("[SILENT]\nno changes"));
    assert!(is_silent_reply("nothing_to_do"));
    assert!(is_silent_reply("[NOTHING_TO_DO]"));
    assert!(is_silent_reply("NO_REPORT"));
    assert!(is_silent_reply("no_reply"));

    // Prose and code blocks quoting markers are NEVER suppressed.
    assert!(!is_silent_reply("```\nNO_REPLY\n```"));
    assert!(!is_silent_reply("`NO_REPORT`"));
    assert!(!is_silent_reply("  HEARTBEAT_OK  "));
    assert!(!is_silent_reply("`HEARTBEAT_OK`"));
    assert!(!is_silent_reply(
        "I checked and will not send NO_REPLY here."
    ));
    assert!(!is_silent_reply("Status: [SILENT]"));
    assert!(!is_silent_reply("[SILENT]ly done"));
}

#[test]
fn triage_decision_ignores_code_blocks_and_matches_standalone_final_line() {
    assert_eq!(
        parse_triage_decision("<decision>DONT_NOTIFY</decision>"),
        Some(TriageDecision::DontNotify)
    );
    assert_eq!(
        parse_triage_decision("Summary line.\n<decision>NOTIFY</decision>\n"),
        Some(TriageDecision::Notify)
    );
    assert_eq!(
        parse_triage_decision("```xml\n<decision>DONT_NOTIFY</decision>\n```"),
        None
    );
    assert_eq!(
        parse_triage_decision("Mentioned `<decision>DONT_NOTIFY</decision>` in prose"),
        None
    );
}

#[test]
fn stream_hold_suppresses_complete_silent_and_releases_on_divergence() {
    let mut hold = SilenceMarkerStreamHold::new();
    assert_eq!(hold.push("NO_"), StreamHoldAction::Holding);
    assert_eq!(hold.push("REPLY"), StreamHoldAction::Holding);
    assert_eq!(hold.finish(), None);

    let mut prose = SilenceMarkerStreamHold::new();
    assert_eq!(prose.push("NO_"), StreamHoldAction::Holding);
    assert_eq!(
        prose.push("actually real reply"),
        StreamHoldAction::Emit("NO_actually real reply".into())
    );
    assert_eq!(prose.push("!"), StreamHoldAction::Emit("!".into()));
    assert_eq!(prose.finish(), Some(String::new()));
}

#[test]
fn no_reply_placeholders_match_whole_replies_only() {
    for placeholder in [
        "NO_REPLY",
        "No response.",
        "(no response)",
        "*No reply.*",
        "[no_response]",
        "No final message.",
        "  no-reply  ",
        "[SILENT]",
        "nothing_to_do",
        "(응답 없음)",
        // A marker alone in backticks or a code fence is no answer either (bug report
        // 2026-12-18: wrapped markers reached the bot chat).
        "```\nNO_REPLY\n```",
        "`NO_REPLY`",
    ] {
        assert!(is_no_reply_placeholder(placeholder), "{placeholder:?}");
    }
    for answer in [
        "",
        "No response from the staging server yet.",
        "No.",
        "None.",
        "I sent no reply because the thread was closed.",
        "```\nNO_REPLY\nand more\n```",
    ] {
        assert!(!is_no_reply_placeholder(answer), "{answer:?}");
    }
}

#[test]
fn bot_no_reply_prefix_matches_shared_rust_ts_parity_vectors() {
    let long_silent = format!("[SILENT] {}", "x".repeat(120));
    let utf8_63 = format!("{}응", " ".repeat(60));
    let utf8_66 = format!("{}응", " ".repeat(63));
    let spaces_64 = " ".repeat(BOT_NO_REPLY_HOLD_MAX_BYTES);
    let spaces_65 = " ".repeat(BOT_NO_REPLY_HOLD_MAX_BYTES + 1);
    let cases: [(&str, bool); 66] = [
        ("", true),
        (" ", true),
        ("\n  \t", true),
        ("N", true),
        ("NO", true),
        ("NO_", true),
        ("NO_REP", true),
        ("NO_REPLY", true),
        ("  \nNO_REPLY  ", true),
        ("no_reply", true),
        ("no-reply", true),
        ("**NO_REPLY**", true),
        ("(NO_REPLY)", true),
        ("NO_REPLY.", true),
        ("No", true),
        ("No ", true),
        ("No_", true),
        ("No-", true),
        ("No response", true),
        ("No response.", true),
        ("(no response)", true),
        ("[no_response]", true),
        ("*No reply.*", true),
        ("No final message.", true),
        ("no further response", true),
        ("no reply needed", true),
        ("no response needed", true),
        ("No reply  ", true),
        ("응", true),
        ("응답", true),
        ("응답 ", true),
        ("(응답 없음)", true),
        ("답변 없음.", true),
        ("[", true),
        ("[SIL", true),
        ("[SILENT]", true),
        ("[SILENT] no changes today", true),
        (long_silent.as_str(), true),
        ("nothing_to", true),
        ("nothing_to_do", true),
        ("[NOTHING_TO_DO]", true),
        ("NO_REPORT", true),
        ("(", true),
        ("**", true),
        (utf8_63.as_str(), true),
        (utf8_66.as_str(), false),
        (spaces_64.as_str(), true),
        (spaces_65.as_str(), false),
        ("No.", false),
        ("No!", false),
        ("No. ", false),
        ("Noted", false),
        ("Now", false),
        ("NO_PROBLEM", false),
        ("NO_REPLY: actually here is the answer", false),
        ("NO_REPLY actually", false),
        ("No response. More", false),
        ("No response from the staging server yet.", false),
        // Wrapped markers are whole placeholders since 2026-12-18 (bot-host-noreply-harden).
        ("```\nNO_REPLY\n```", true),
        ("`NO_REPLY`", true),
        ("Status: [SILENT]", false),
        ("[SILENT]ly done", false),
        ("[silent]", false),
        ("(NO_REPORT)", false),
        ("응답이 왔어요", false),
        ("답변 드릴게요", false),
    ];
    for (input, expected) in cases {
        assert_eq!(
            could_be_no_reply_placeholder_prefix(input),
            expected,
            "parity mismatch for {input:?}"
        );
    }
}

#[test]
fn bot_no_reply_stream_hold_handles_chunks_divergence_short_replies_and_long_silent() {
    let mut hold = BotNoReplyStreamHold::new();
    assert_eq!(hold.push("  \nNO"), StreamHoldAction::Holding);
    assert_eq!(hold.push("_REP"), StreamHoldAction::Holding);
    assert_eq!(hold.push("LY  "), StreamHoldAction::Holding);
    assert!(hold.is_holding());
    assert_eq!(hold.finish(), None);

    let mut diverged = BotNoReplyStreamHold::new();
    assert_eq!(diverged.push("NO_REPLY"), StreamHoldAction::Holding);
    assert_eq!(
        diverged.push(": actually"),
        StreamHoldAction::Emit("NO_REPLY: actually".into())
    );
    assert!(!diverged.is_holding());
    assert_eq!(diverged.push("!"), StreamHoldAction::Emit("!".into()));
    assert_eq!(diverged.finish(), Some(String::new()));

    let mut short_real = BotNoReplyStreamHold::new();
    assert_eq!(short_real.push("No"), StreamHoldAction::Holding);
    assert_eq!(short_real.finish(), Some("No".into()));

    let mut long_silent = BotNoReplyStreamHold::new();
    assert_eq!(long_silent.push("[SIL"), StreamHoldAction::Holding);
    assert_eq!(long_silent.push("ENT] "), StreamHoldAction::Holding);
    assert!(long_silent.confirmed_silent);
    assert!(long_silent.buffer.is_empty());
    assert_eq!(
        long_silent.push(&"reason ".repeat(100)),
        StreamHoldAction::Holding
    );
    assert!(long_silent.buffer.is_empty());
    assert_eq!(long_silent.finish(), None);
}

#[test]
fn bot_controls_with_directives_and_mixed_wrappers_stay_silent() {
    for text in [
        "NO_REPLY\n::browser-complete{title=\"Done\"}",
        ":mark[NO_REPLY]{rank=1}",
        "- `NO_REPLY`",
        "(`HEARTBEAT_OK`)",
    ] {
        assert!(visible_bot_reply(text).is_none(), "{text}");
        let mut hold = BotNoReplyStreamHold::new();
        for c in text.chars() {
            assert_eq!(
                hold.push(&c.to_string()),
                StreamHoldAction::Holding,
                "{text}"
            );
        }
        assert_eq!(hold.finish(), None);
    }
}
