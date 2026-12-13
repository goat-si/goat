use super::*;
use serde_json::json;

fn step(value: Value) -> Step {
    serde_json::from_value(value).unwrap()
}
fn frame(value: Value) -> TerminalFrame {
    let threads = BTreeMap::from([("main".to_owned(), ThreadId::from("thr-main"))]);
    terminal_frame(&step(value), &threads, "/work/")
        .unwrap()
        .unwrap()
}

#[test]
fn terminal_steps_become_frames_with_malformed_fields_replaced() {
    let input = frame(
        json!({"do": "terminal_input", "id": "a", "thread": "main", "terminal": "t1", "data": "\u{1F600}", "repeat": 3}),
    );
    assert_eq!(
        input.value,
        json!({"type": "terminal_input", "terminalId": "t1", "data": "\u{1F600}\u{1F600}\u{1F600}"})
    );
    assert_eq!((input.req_id, input.sub_id), (None, None));
    let resize = frame(
        json!({"do": "terminal_resize", "id": "b", "thread": "main", "terminal": "t1", "cols": 80, "rows": 24, "malformed": {"cols": "80"}}),
    );
    assert_eq!(
        resize.value,
        json!({"type": "terminal_resize", "terminalId": "t1", "cols": "80", "rows": 24})
    );
    let subscribe = frame(
        json!({"do": "terminal_subscribe", "id": "c", "thread": "main", "terminal": "t1", "cols": 0, "rows": 24}),
    );
    assert_eq!(subscribe.sub_id.as_deref(), Some("term:c"));
    assert_eq!(subscribe.value["type"], "subscribe_terminal");
    let open = frame(
        json!({"do": "terminal_open", "id": "d", "thread": "main", "cols": 1000, "rows": 500, "cwd": "missing"}),
    );
    assert_eq!(open.req_id.as_deref(), Some("term:d"));
    assert_eq!(open.value["clientRequestId"], "d");
    assert_eq!(open.value["threadId"], "thr-main");
    assert_eq!(open.value["cwd"], "/work/missing");
    // An open's thread must have started; other steps are not terminal frames.
    let unstarted =
        step(json!({"do": "terminal_open", "id": "d", "thread": "other", "cols": 1, "rows": 1}));
    assert!(terminal_frame(&unstarted, &BTreeMap::new(), "/w").is_err());
    let archive = step(json!({"do": "archive", "id": "x", "thread": "main", "archived": true}));
    assert_eq!(terminal_frame(&archive, &BTreeMap::new(), "/w"), Ok(None));
}

#[test]
fn host_replies_map_to_refusals_and_anything_else_is_other() {
    let input = frame(
        json!({"do": "terminal_input", "id": "a", "thread": "main", "terminal": "t1", "data": "x"}),
    );
    let err =
        |code: &str, message: &str| json!({"type": "error", "code": code, "message": message});
    let cases = [
        (
            err("terminal_error", "t1: terminal input is empty"),
            TerminalRefusal::InputEmpty,
            Some("t1"),
        ),
        (
            err(
                "terminal_error",
                "t1: terminal input is longer than 65536 characters; send it in parts",
            ),
            TerminalRefusal::InputTooLong,
            Some("t1"),
        ),
        (
            err("terminal_error", "t1: cols and rows must be at least 1"),
            TerminalRefusal::GridOutOfRange,
            Some("t1"),
        ),
        (
            err(
                "terminal_error",
                "t1: cols must be at most 1000 and rows at most 500",
            ),
            TerminalRefusal::GridOutOfRange,
            Some("t1"),
        ),
        (
            err("terminal_error", "t1: terminal t1 is not attached"),
            TerminalRefusal::UnknownTerminal,
            Some("t1"),
        ),
        // The name in the message is what the trace carries, so a wrong one fails the comparison.
        (
            err("terminal_error", "t2: terminal input is empty"),
            TerminalRefusal::InputEmpty,
            Some("t2"),
        ),
        (
            err("terminal_error", "t1: terminal t2 is not attached"),
            TerminalRefusal::Other,
            Some("t1"),
        ),
        (
            err("terminal_error", "t1: input dropped"),
            TerminalRefusal::Other,
            Some("t1"),
        ),
        (
            err("terminal_error", "no terminal named"),
            TerminalRefusal::Other,
            None,
        ),
        (
            err("bad_frame", "not a valid terminal_input frame"),
            TerminalRefusal::BadFrame,
            None,
        ),
        (
            err("bad_frame", "not a valid terminal_resize frame"),
            TerminalRefusal::Other,
            None,
        ),
        (
            err("not_available", "t1: terminals are not available"),
            TerminalRefusal::Other,
            None,
        ),
    ];
    for (reply, code, terminal) in cases {
        assert_eq!(
            terminal_refusal(&input, &reply),
            (code, terminal.map(str::to_owned)),
            "{reply}"
        );
    }
    let subscribe = frame(
        json!({"do": "terminal_subscribe", "id": "c", "thread": "main", "terminal": "t1", "cols": 0, "rows": 1}),
    );
    let sub_err = |sub: &str| json!({"type": "error", "subId": sub, "code": "terminal_error", "message": "t1: cols and rows must be at least 1"});
    assert_eq!(
        terminal_refusal(&subscribe, &sub_err("term:c")).0,
        TerminalRefusal::GridOutOfRange
    );
    assert_eq!(
        terminal_refusal(&subscribe, &sub_err("term:other")).0,
        TerminalRefusal::Other
    );
    let open =
        frame(json!({"do": "terminal_open", "id": "d", "thread": "main", "cols": 1, "rows": 1}));
    let result = |req: &str, ok: bool, reason: &str, message: &str| json!({"type": "command_result", "reqId": req, "ok": ok, "error": {"reason": reason, "message": message}});
    let open_cases = [
        (
            result(
                "term:d",
                false,
                "invalid_request",
                "cols and rows must be at least 1",
            ),
            TerminalRefusal::GridOutOfRange,
        ),
        (
            result(
                "term:d",
                false,
                "invalid_request",
                "Terminal folder does not exist: /w/m. Restore the folder at this path before retrying.",
            ),
            TerminalRefusal::CwdNotFound,
        ),
        (
            result(
                "term:d",
                false,
                "not_available",
                "the terminal core is not running",
            ),
            TerminalRefusal::Other,
        ),
        (
            result("term:d", false, "thread_not_found", "thread not found"),
            TerminalRefusal::Other,
        ),
        (
            result(
                "term:e",
                false,
                "invalid_request",
                "cols and rows must be at least 1",
            ),
            TerminalRefusal::Other,
        ),
        (
            json!({"type": "command_result", "reqId": "term:d", "ok": true}),
            TerminalRefusal::Other,
        ),
    ];
    for (reply, code) in open_cases {
        assert_eq!(terminal_refusal(&open, &reply), (code, None), "{reply}");
    }
}
