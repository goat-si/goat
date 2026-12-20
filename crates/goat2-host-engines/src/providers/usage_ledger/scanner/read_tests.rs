//! The JSONL peek: lines the Codex and Claude parsers ignore are never parsed into a `Value`, and
//! the scan's events, parser state and malformed-line count match parsing every line in full.

use std::cell::Cell;

use super::*;
use crate::providers::usage_ledger::archive::InMemoryHooks;

thread_local! {
    static FULL_PARSES: Cell<usize> = const { Cell::new(0) };
}

/// Counts one full `Value` parse in `scan_file` (test builds only).
pub(super) fn note_full_parse() {
    FULL_PARSES.with(|count| count.set(count.get() + 1));
}

fn take_full_parses() -> usize {
    FULL_PARSES.with(|count| count.replace(0))
}

/// Scans `contents` as one `provider` JSONL file: the file's cursor, the stats and the number
/// of lines that took the full parse.
fn scan(provider: UsageProvider, contents: &str) -> (FileCursor, ScanStats, usize) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("rollout-peek.jsonl");
    std::fs::write(&path, contents).unwrap();
    let config = UsageLedgerConfig::new(dir.path(), None);
    let mut store = CursorStore::default();
    let mut stats = ScanStats::default();
    take_full_parses();
    let mut hooks = InMemoryHooks;
    let mut ctx = ScanContext {
        store: &mut store,
        stats: &mut stats,
        hooks: &mut hooks,
        cancel: &super::super::NEVER_CANCELLED,
    };
    scan_file("peek", &path, provider, &config, &mut ctx).unwrap();
    let parses = take_full_parses();
    (store.files.remove("peek").unwrap(), stats, parses)
}

/// What the scanner produced before the peek: every line parsed in full and given to the parser.
fn reference(provider: UsageProvider, contents: &str) -> (Vec<UsageEvent>, FileParserState, usize) {
    let mut cursor = FileCursor::default();
    let mut malformed = 0;
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            malformed += 1;
            continue;
        };
        let event = match provider {
            UsageProvider::Codex => {
                parse_codex_line(&value, &mut cursor.parser, "rollout-peek", None)
            }
            UsageProvider::Claude => {
                parse_claude_line(&value, &mut cursor.parser, "rollout-peek", None)
            }
            other => panic!("no reference for {other:?}"),
        };
        if let Some(event) = event {
            cursor.upsert_event(event);
        }
    }
    (cursor.events, cursor.parser, malformed)
}

fn codex_usage(input: u64, output: u64) -> String {
    format!(
        r#"{{"input_tokens":{input},"cached_input_tokens":10,"output_tokens":{output},"reasoning_output_tokens":5,"total_tokens":{}}}"#,
        input + output
    )
}

fn codex_rollout() -> String {
    let ts = |n: usize| format!("2026-12-01T10:{:02}:{:02}.000Z", n / 60, n % 60);
    let mut lines = vec![
        format!(
            r#"{{"timestamp":"{}","type":"session_meta","payload":{{"id":"sess-peek","model":"gpt-5.5"}}}}"#,
            ts(0)
        ),
        format!(
            r#"{{"timestamp":"{}","type":"turn_context","payload":{{"model":"gpt-5.5-codex"}}}}"#,
            ts(1)
        ),
    ];
    let big =
        "cargo test output mentions token_count and \\\"type\\\":\\\"token_count\\\" ".repeat(200);
    for n in 0..40 {
        lines.push(format!(
            r#"{{"timestamp":"{}","type":"response_item","payload":{{"type":"function_call_output","call_id":"c{n}","output":"{big}"}}}}"#,
            ts(2 + n)
        ));
        if n % 2 == 0 {
            lines.push(format!(
                r#"{{"timestamp":"{}","type":"event_msg","payload":{{"type":"agent_message","message":"step {n} \u00e9 token_count"}}}}"#,
                ts(2 + n)
            ));
        }
        if n % 10 == 9 {
            let k = (n as u64 + 1) * 100;
            lines.push(format!(
                r#"{{"timestamp":"{}","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{},"last_token_usage":{}}}}}}}"#,
                ts(2 + n),
                codex_usage(k, k / 4),
                codex_usage(100, 25)
            ));
        }
    }
    // A `type` written with an escape is still read, a broken line is counted, a non-object
    // line is parsed and ignored as before.
    lines.push(format!(
        r#"{{"timestamp":"{}","type":"event_msg","payload":{{"type":"token_\u0063ount","info":{{"total_token_usage":{}}}}}}}"#,
        ts(50),
        codex_usage(9_000, 900)
    ));
    lines.push(r#"{"type":"response_item","payload":{"output":"cut"#.to_owned());
    lines.push("[1, 2, 3]".to_owned());
    lines.join("\n") + "\n"
}

#[test]
fn codex_lines_the_parser_ignores_skip_the_full_parse_with_identical_events() {
    let rollout = codex_rollout();
    let (cursor, stats, parses) = scan(UsageProvider::Codex, &rollout);
    let (events, parser, malformed) = reference(UsageProvider::Codex, &rollout);
    assert_eq!(cursor.events, events);
    assert_eq!(cursor.events.len(), 5, "{:?}", cursor.events);
    assert_eq!(cursor.parser.session_id, parser.session_id);
    assert_eq!(cursor.parser.last_model, parser.last_model);
    assert_eq!(cursor.parser.last_codex_totals, parser.last_codex_totals);
    assert_eq!(stats.malformed_lines_skipped, malformed);
    assert_eq!(stats.malformed_lines_skipped, 1);
    // session_meta, turn_context, five token_count lines (one with an escaped type), the
    // non-object line and the broken line (the full parse decides it is malformed); none of the
    // 40 tool outputs or 20 agent messages.
    assert_eq!(parses, 9, "full parses");
}

fn claude_usage(id: &str, input: u64) -> String {
    format!(
        r#""message":{{"id":"{id}","model":"claude-peek","usage":{{"input_tokens":{input},"output_tokens":5,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}}},"requestId":"req-{id}""#
    )
}

fn claude_transcript() -> String {
    let big = "tool result with \\\"type\\\":\\\"assistant\\\" inside ".repeat(200);
    let mut lines = vec![
        r#"{"type":"user","sessionId":"claude-s-1","timestamp":"2026-12-01T11:00:00Z","message":{"role":"user","content":"hi"}}"#.to_owned(),
        // No session id of its own: inherits claude-s-1 from the skipped line before.
        format!(r#"{{"type":"assistant","timestamp":"2026-12-01T11:00:01Z",{}}}"#, claude_usage("m1", 10)),
        // A null camel-case id hides the snake-case one, as in `get_session_id_field`.
        r#"{"type":"user","sessionId":null,"session_id":"hidden","timestamp":"2026-12-01T11:00:02Z"}"#.to_owned(),
        // A positional array is not a record: it changes nothing (serde alone would read it).
        r#"["user","wrong-session",null]"#.to_owned(),
        // Valid for the peek but rejected by the full parse (number out of range): its session
        // id must not stick.
        r#"{"type":"user","sessionId":"poisoned","timestamp":"2026-12-01T11:00:03Z","x":1e999}"#.to_owned(),
    ];
    for n in 0..30 {
        lines.push(format!(
            r#"{{"type":"user","sessionId":"claude-s-1","timestamp":"2026-12-01T11:01:{n:02}Z","message":{{"role":"user","content":[{{"type":"tool_result","content":"{big}"}}]}}}}"#
        ));
    }
    lines.extend([
        r#"{"type":"system","session_id":"  claude-s-2  ","timestamp":"2026-12-01T11:02:00Z"}"#
            .to_owned(),
        format!(
            r#"{{"type":"assistant","timestamp":"2026-12-01T11:02:01Z",{}}}"#,
            claude_usage("m2", 20)
        ),
        format!(
            r#"{{"type":"\u0061ssistant","timestamp":"2026-12-01T11:02:02Z",{}}}"#,
            claude_usage("m3", 30)
        ),
        r#"{"type":"user","sessionId":"","timestamp":"2026-12-01T11:02:03Z"}"#.to_owned(),
        "{not valid json at all".to_owned(),
    ]);
    lines.join("\n") + "\n"
}

#[test]
fn claude_lines_the_parser_ignores_skip_the_full_parse_and_session_ids_apply_as_before() {
    let transcript = claude_transcript();
    let (cursor, stats, parses) = scan(UsageProvider::Claude, &transcript);
    let (events, parser, malformed) = reference(UsageProvider::Claude, &transcript);
    assert_eq!(cursor.events, events);
    let sessions: Vec<&str> = cursor
        .events
        .iter()
        .map(|e| e.session_id.as_str())
        .collect();
    assert_eq!(sessions, ["claude-s-1", "claude-s-2", "claude-s-2"]);
    assert_eq!(cursor.parser.session_id, parser.session_id);
    assert_eq!(stats.malformed_lines_skipped, malformed);
    assert_eq!(stats.malformed_lines_skipped, 2);
    // The three assistant lines, the three lines that change the session id (to claude-s-1, to
    // the rejected one, to claude-s-2), the array and the broken line; none of the 30 tool results.
    assert_eq!(parses, 8, "full parses");
}

/// A record the peek cannot read (a `payload` that is an array) takes the full parse, which still
/// takes the session id from the top level.
#[test]
fn codex_record_with_an_unexpected_payload_shape_takes_the_full_parse() {
    let rollout = [
        r#"{"timestamp":"2026-12-01T10:00:00.000Z","type":"session_meta","id":"sess-array","payload":["x","y"]}"#.to_owned(),
        format!(
            r#"{{"timestamp":"2026-12-01T10:00:05.000Z","type":"event_msg","payload":{{"type":"token_count","info":{{"total_token_usage":{}}}}}}}"#,
            codex_usage(500, 50)
        ),
    ]
    .join("\n")
        + "\n";
    let (cursor, stats, parses) = scan(UsageProvider::Codex, &rollout);
    let (events, parser, _) = reference(UsageProvider::Codex, &rollout);
    assert_eq!(cursor.events, events);
    assert_eq!(cursor.parser.session_id.as_deref(), Some("sess-array"));
    assert_eq!(cursor.parser.session_id, parser.session_id);
    assert_eq!(cursor.events[0].session_id, "sess-array");
    assert_eq!(stats.malformed_lines_skipped, 0);
    assert_eq!(parses, 2);
}
