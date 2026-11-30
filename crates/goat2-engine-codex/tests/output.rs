//! Live command output never shows GOAT's secrets, also split across chunks, and stays bounded
//! (src/output.rs).

use goat2_engine_codex::output::{
    CommandOutput, LIMIT_NOTICE, LIVE_OUTPUT_LIMIT, OutputRedaction, REDACTED_CREDENTIAL,
};

const TOKEN: &str = "goat-mcp-token-0123456789abcdefghij";
const HOME: &str = "/Users/someone/Library/Application Support/goat2/provider-homes/codex-2";

fn redaction() -> OutputRedaction {
    OutputRedaction::new(TOKEN, &[HOME.to_string()])
}

/// Stream `chunks`, then complete: everything shown, in order.
fn stream(chunks: &[&str]) -> String {
    let r = redaction();
    let mut out = CommandOutput::default();
    let mut shown = String::new();
    for chunk in chunks {
        shown.extend(out.push(&r, chunk));
    }
    shown.extend(out.finish(&r));
    shown
}

#[test]
fn a_token_split_anywhere_is_never_shown() {
    let line = format!("GOAT_TOKEN={TOKEN} done\n");
    for a in 1..line.len() {
        for b in a + 1..line.len() {
            let shown = stream(&[&line[..a], &line[a..b], &line[b..]]);
            assert_eq!(
                shown,
                format!("GOAT_TOKEN={REDACTED_CREDENTIAL} done\n"),
                "cut at {a},{b}"
            );
        }
    }
}

#[test]
fn a_private_home_split_across_chunks_is_never_shown() {
    let line = format!("ls {HOME}/sessions\n");
    for a in 1..line.len() {
        let shown = stream(&[&line[..a], &line[a..]]);
        assert_eq!(shown, "ls <instance home>/sessions\n", "cut at {a}");
        assert!(!shown.contains("provider-homes"));
    }
}

#[test]
fn ordinary_output_streams_at_once() {
    let r = redaction();
    let mut out = CommandOutput::default();
    assert_eq!(
        out.push(&r, "compiling 3 crates\n").as_deref(),
        Some("compiling 3 crates\n")
    );
    assert_eq!(
        out.push(&r, "héllo wörld ✓\n").as_deref(),
        Some("héllo wörld ✓\n")
    );
    // Nothing to hide: no needles, nothing held.
    let mut plain = CommandOutput::default();
    let none = OutputRedaction::new("", &[]);
    assert_eq!(plain.push(&none, "/").as_deref(), Some("/"));
}

#[test]
fn what_could_still_be_a_secret_waits_and_completes_safely() {
    let r = redaction();
    let mut out = CommandOutput::default();
    // "/" could start the private home: held until more arrives.
    assert_eq!(out.push(&r, "cd /").as_deref(), Some("cd "));
    assert_eq!(out.push(&r, "tmp\n").as_deref(), Some("/tmp\n"));
    // A short tail at completion is shown; a long one (most of the token) is not.
    assert_eq!(out.push(&r, "path /U"), Some(String::from("path ")));
    assert_eq!(out.finish(&r).as_deref(), Some("/U"));
    let mut out = CommandOutput::default();
    assert_eq!(
        out.push(&r, &format!("x {}", &TOKEN[..20])).as_deref(),
        Some("x ")
    );
    assert_eq!(out.finish(&r).as_deref(), Some(REDACTED_CREDENTIAL));
}

#[test]
fn the_live_stream_stops_after_its_limit_and_says_so() {
    let r = redaction();
    let mut out = CommandOutput::default();
    let line = "y".repeat(1000) + "\n";
    let mut shown = 0;
    let mut last = String::new();
    while let Some(text) = out.push(&r, &line) {
        shown += text.len();
        last = text;
        assert!(shown <= LIVE_OUTPUT_LIMIT + LIMIT_NOTICE.len());
    }
    assert!(last.ends_with(LIMIT_NOTICE));
    assert_eq!(shown, LIVE_OUTPUT_LIMIT + LIMIT_NOTICE.len());
    assert_eq!(out.push(&r, "more\n"), None);
    assert_eq!(out.finish(&r), None);
}

#[test]
fn the_limit_never_cuts_a_character() {
    let r = OutputRedaction::new("", &[]);
    let mut out = CommandOutput::default();
    let filler = "a".repeat(LIVE_OUTPUT_LIMIT - 1);
    assert!(out.push(&r, &filler).is_some());
    let last = out.push(&r, "✓✓").unwrap();
    assert_eq!(last, LIMIT_NOTICE);
}

#[test]
fn a_secret_that_starts_another_is_replaced_the_same_however_chunks_fall() {
    // The private home is a prefix of the token here: each is replaced whole at every split.
    let r = OutputRedaction::new("abcdefgh12", &["abcdef".to_string()]);
    for (line, want) in [
        ("x abcdefgh12 y\n", "x [redacted] y\n"),
        ("x abcdef y\n", "x <instance home> y\n"),
    ] {
        for a in 1..line.len() {
            let mut out = CommandOutput::default();
            let mut shown = String::new();
            shown.extend(out.push(&r, &line[..a]));
            shown.extend(out.push(&r, &line[a..]));
            shown.extend(out.finish(&r));
            assert_eq!(shown, want, "{line:?} cut at {a}");
        }
    }
}

#[test]
fn a_complete_short_secret_held_at_completion_is_still_replaced() {
    // "abc" could still grow into the token when the command completes: held, then replaced.
    let r = OutputRedaction::new("abcxyz-token", &["abc".to_string()]);
    let mut out = CommandOutput::default();
    assert_eq!(out.push(&r, "q abc").as_deref(), Some("q "));
    assert_eq!(out.finish(&r).as_deref(), Some("<instance home>"));
}

/// A tool output re-read whole (get_turn_item) obeys the same rule in every string and key.
#[test]
fn a_reread_value_hides_the_token_and_home_everywhere() {
    let mut value = serde_json::json!({
        "output": format!("token={TOKEN} at {HOME}/x"),
        "nested": [format!("{HOME}"), 3, null],
        format!("{HOME}/key"): TOKEN,
    });
    redaction().value_in_place(&mut value);
    let text = value.to_string();
    assert!(!text.contains(TOKEN), "{text}");
    assert!(!text.contains(HOME), "{text}");
    assert!(text.contains(REDACTED_CREDENTIAL), "{text}");
    assert_eq!(value["nested"][1], 3);
}

/// A credential-named key's whole value is replaced, an object or a list included, also below
/// other keys (pen-cc-03 review of 11fdd7c: {"password": {"value": ...}} kept the password).
#[test]
fn a_credential_named_value_is_replaced_whole_at_any_depth() {
    let marker = goat2_secret_redaction::replacement();
    let mut value = serde_json::json!({
        "password": {"value": "hunter2-hunter2"},
        "nested": [{"token": ["abc", "def"]}, {"title": "kept"}],
        "apiKey": null
    });
    goat2_engine_codex::output::redact_credentials(&mut value);
    assert_eq!(
        value,
        serde_json::json!({
            "password": marker,
            "nested": [{"token": marker}, {"title": "kept"}],
            "apiKey": null
        })
    );
}
/// Scrubbed metadata stays within the contract's bound: a credential-named value shorter than
/// the replacement marker grows, and a result pushed over 8,192 bytes is no metadata
/// (pen-cc-03 round 2).
#[test]
fn scrubbed_metadata_over_the_bound_is_dropped() {
    use goat2_contracts::{
        COMPACT_TOOL_OUTPUT_MAX_BYTES, CompactToolOutput, compact_tool_output_bytes,
    };
    use goat2_engine_codex::output::{OutputRedaction, scrub_output_meta};
    let redaction = OutputRedaction::new("session-token-0123456789", &[]);
    let growth = goat2_secret_redaction::replacement().len() - 1;
    let meta = |pad: usize| -> Option<Box<CompactToolOutput>> {
        let value = serde_json::json!({"threadId": "thr-1", "token": "x", "pad": "a".repeat(pad)});
        Some(Box::new(serde_json::from_value(value).unwrap()))
    };
    let base = compact_tool_output_bytes(&meta(0).unwrap());
    // Exactly at the bound after the marker replaces "x": kept, with the marker.
    let mut at = meta(COMPACT_TOOL_OUTPUT_MAX_BYTES - base - growth);
    scrub_output_meta(&mut at, &redaction);
    let at = at.expect("kept at the bound");
    assert_eq!(
        compact_tool_output_bytes(&at),
        COMPACT_TOOL_OUTPUT_MAX_BYTES
    );
    assert_eq!(at.extra["token"], goat2_secret_redaction::replacement());
    // One byte more: over the bound once scrubbed, so dropped.
    let mut over = meta(COMPACT_TOOL_OUTPUT_MAX_BYTES - base - growth + 1);
    scrub_output_meta(&mut over, &redaction);
    assert!(over.is_none());
    // Nothing to scrub: unchanged.
    let mut clean: Option<Box<CompactToolOutput>> = Some(Box::new(
        serde_json::from_value(serde_json::json!({"threadId": "thr-1"})).unwrap(),
    ));
    scrub_output_meta(&mut clean, &redaction);
    assert_eq!(clean.unwrap().thread_id.as_deref(), Some("thr-1"));
}
/// Credential-shaped keys pass the text rules as values do; two keys redacted alike stay apart
/// (pen-cc-02 final review of b657833).
#[test]
fn a_credential_shaped_key_is_redacted_and_keys_never_merge() {
    let marker = goat2_secret_redaction::replacement();
    let a = "ghp_0123456789abcdefABCDEF0123456789abcd";
    let b = "ghp_ABCDEFabcdef0123456789ABCDEFabcdef01";
    let mut value = serde_json::json!({"outer": {a: 1, b: 2, "plain": 3}});
    goat2_engine_codex::output::redact_credentials(&mut value);
    let outer = value["outer"].as_object().unwrap();
    assert_eq!(outer.len(), 3, "{value}");
    assert_eq!(outer["plain"], 3);
    assert!(!value.to_string().contains("ghp_"), "{value}");
    let mut numbers: Vec<i64> = outer
        .iter()
        .filter(|(k, _)| k.starts_with(marker))
        .map(|(_, v)| v.as_i64().unwrap())
        .collect();
    numbers.sort();
    assert_eq!(numbers, [1, 2]);
}
/// The live rule replaces secrets in keys too, and two keys it makes alike stay apart: the
/// session token as one key and its marker as another keep both values (pen-cc-01 and the
/// final review of 13b).
#[test]
fn keys_the_live_rule_makes_alike_keep_both_values() {
    use goat2_engine_codex::output::OutputRedaction;
    let token = "session-token-0123456789";
    let redaction = OutputRedaction::new(token, &["/Users/someone/private".to_string()]);
    let mut value = serde_json::json!({"outer": {
        token: 1,
        "[redacted]": 2,
        "/Users/someone/private": 3,
        "plain": 4
    }});
    redaction.value_in_place(&mut value);
    let outer = value["outer"].as_object().unwrap();
    assert_eq!(outer.len(), 4, "{value}");
    assert!(
        !value.to_string().contains(token) && !value.to_string().contains("someone"),
        "{value}"
    );
    let mut values: Vec<i64> = outer.values().map(|v| v.as_i64().unwrap()).collect();
    values.sort();
    assert_eq!(values, [1, 2, 3, 4]);
}

/// A finished command's output is redacted whole and then kept whole or omitted, never cut (lane
/// E): no part of a token can be left at a cut, and a replacement that makes the text longer than
/// the bound omits it.
#[test]
fn a_finished_commands_output_is_redacted_whole_and_never_cut() {
    use goat2_contracts::{TurnItem, TurnItemBody};
    use goat2_engine_codex::items::OUTPUT_KEEP_BYTES;
    let item = |text: String| -> TurnItem {
        serde_json::from_value(serde_json::json!({
            "id": "c", "threadId": "t", "runId": null, "providerThreadId": null, "providerTurnId": null,
            "nativeItemRef": null, "parentItemId": null, "ordinal": 0, "status": "completed",
            "title": null, "startedAt": null, "completedAt": null, "updatedAt": "2026-12-01T00:00:00.000Z",
            "type": "command_execution", "input": "env", "output": text, "exitCode": 0}))
        .unwrap()
    };
    let output = |item: &TurnItem| match &item.body {
        TurnItemBody::CommandExecution {
            output,
            output_omitted,
            ..
        } => (output.clone(), *output_omitted),
        other => panic!("{other:?}"),
    };
    // Within the bound: whole, the token replaced.
    let mut small = item(format!("{}{TOKEN}{}", "a".repeat(5_000), "z".repeat(5_000)));
    goat2_engine_codex::output::scrub_tool_call(&mut small, &redaction());
    let (kept, omitted) = output(&small);
    let kept = kept.expect("kept");
    assert_eq!(omitted, None);
    assert_eq!(kept.len(), 10_000 + REDACTED_CREDENTIAL.len());
    assert!(!kept.contains(&TOKEN[..8]) && !kept.contains(&TOKEN[TOKEN.len() - 8..]));
    // Past the bound: omitted, never cut.
    let mut big = item(format!("{TOKEN}{}", "z".repeat(OUTPUT_KEEP_BYTES)));
    goat2_engine_codex::output::scrub_tool_call(&mut big, &redaction());
    assert_eq!(output(&big), (None, Some(true)));
}
