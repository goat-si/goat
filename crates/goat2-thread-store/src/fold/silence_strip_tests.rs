//! [strip_leaked_turn_echo]: the cut a real answer gets when its agent went on writing the next
//! prompt after it (bug report 2026-12-18, bot-host-noreply-harden).

use super::*;

#[test]
fn strip_cuts_a_leaked_turn_echo_off_a_real_answer() {
    let leaked = "Done: the PR is open.\n\nuser\n<USER_REQUEST>\n[GOAT watchdog: SILENT_DEATH] x\n</USER_REQUEST>\n<ADDITIONAL_METADATA>t</ADDITIONAL_METADATA>";
    assert_eq!(strip_leaked_turn_echo(leaked), "Done: the PR is open.");
    assert_eq!(
        strip_leaked_turn_echo("Done.\n<USER_REQUEST>\nnext\n</USER_REQUEST>"),
        "Done."
    );
    assert_eq!(
        strip_leaked_turn_echo("Done.\nuser\n\n[GOAT work queue] A lane is free"),
        "Done."
    );
    assert_eq!(strip_leaked_turn_echo("user\n<USER_REQUEST>\nhi"), "");
    // The text after an echo is kept (verifier finding on #6384).
    assert_eq!(
        strip_leaked_turn_echo("Done.\nuser\n<USER_REQUEST>hi</USER_REQUEST>\nMore answer."),
        "Done.\nMore answer."
    );
    assert_eq!(
        strip_leaked_turn_echo("NO_REPLY\n<USER_REQUEST>hi</USER_REQUEST>\n정상 답변입니다."),
        "NO_REPLY\n정상 답변입니다."
    );
}

#[test]
fn strip_keeps_answers_that_only_mention_roles_or_tags() {
    for answer in [
        "The user asked for a summary.",
        "user\nnames are case-sensitive",
        "Antigravity wraps a prompt in <USER_REQUEST> tags.",
        "\u{60}\u{60}\u{60}\nuser\n<USER_REQUEST>\nhi\n</USER_REQUEST>\n\u{60}\u{60}\u{60}\nThat is the template.",
        "[GOAT watchdog: SILENT_DEATH] fired for your worker; I restarted it.",
        "assistant\nHello",
        // A lone tag that is not Antigravity's envelope is ordinary XML (C-gate review P2).
        "Here is the request:\n<user_query id=\"1\">hi</user_query>",
        // A tag with prose after it is no envelope (verifier finding on #6384).
        "<USER_REQUEST> is the tag used for input.\nHere is the explanation.",
        // A longer outer fence keeps a shorter inner one as code (C-gate review P2).
        "\u{60}\u{60}\u{60}\u{60}\n\u{60}\u{60}\u{60}\nuser\n<USER_REQUEST>\nhi\n\u{60}\u{60}\u{60}\n\u{60}\u{60}\u{60}\u{60}\nThat is the template.",
    ] {
        assert_eq!(strip_leaked_turn_echo(answer), answer, "{answer:?}");
    }
}
