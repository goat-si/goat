//! Engines redact tool output before the store sees it (P2-B's ACP driver: `[redacted]`,
//! `<instance home>`; the shared ruleset's `[REDACTED]`) and may already have kept only its end
//! (ACP's and Codex's markers). The store's own redaction and cap (owner 2026-12-01, slice 1) must
//! leave those outputs as they are, so a kept output reads back the way the engine sent it.

mod common;

use common::*;
use goat2_contracts::limits::{TOOL_OUTPUT_BLOB_MAX_BYTES, TOOL_OUTPUT_EARLIER_MARKER};
use goat2_thread_store::contract::*;
use serde_json::json;

/// ACP's cut marker (goat2-engine-acp items.rs TOOL_OUTPUT_TRUNCATION_MARKER).
const ACP_MARKER: &str = "[Earlier output truncated]\n\n";

/// Lines of `row <n>` that fill at most `bytes`.
fn rows(bytes: usize) -> String {
    let mut out = String::new();
    for n in 0.. {
        let line = format!("row {n} ok\n");
        if out.len() + line.len() > bytes {
            break;
        }
        out.push_str(&line);
    }
    out
}

fn kept(dir: &std::path::Path, lines: &[LogLine], id: &str) -> String {
    let done = lines
        .iter()
        .find_map(|l| match &l.event {
            LogEvent::ItemCompleted(c) if c.item.id.as_str() == id => Some(c),
            _ => None,
        })
        .expect("item line");
    let blob = done.blob.as_ref().expect("blob");
    String::from_utf8(std::fs::read(dir.join("threads/t").join(&blob.path)).unwrap()).unwrap()
}

#[test]
fn engine_redacted_and_engine_cut_outputs_are_kept_as_sent() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = open(dir.path());
    let t = tid("t");
    store
        .create_thread(Some(t.clone()), created("t", "/w"))
        .unwrap();
    // What an engine hands over: its own placeholders, then the shared ruleset already applied
    // (P2-B's ACP driver runs goat2_secret_redaction::redact_text itself).
    let placeholders = goat2_secret_redaction::redact_text(
        "t=[redacted] at <instance home>/.config\n\
         Authorization: Bearer abcdefghijklmnop.qrstuvwx\n\
         OPENAI_API_KEY=sk-proj-ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789\n\
         {\"password\": \"hunter2hunter2\"}\n",
    );
    assert!(!placeholders.contains("hunter2") && !placeholders.contains("abcdefghijklmnop"));
    let acp = format!(
        "{ACP_MARKER}{}",
        rows(TOOL_OUTPUT_BLOB_MAX_BYTES - ACP_MARKER.len())
    );
    let codex = format!(
        "{TOOL_OUTPUT_EARLIER_MARKER}{}",
        rows(TOOL_OUTPUT_BLOB_MAX_BYTES - TOOL_OUTPUT_EARLIER_MARKER.len())
    );
    let command =
        |output: &str| json!({"type": "command_execution", "input": "x", "output": output});
    let out = store
        .append(
            &t,
            vec![
                input("i1", "q"),
                started("r1", &["i1"]),
                item("r1", "p", command(&placeholders)),
                item("r1", "acp", command(&acp)),
                item("r1", "codex", command(&codex)),
                item("r1", "d", json!({"type": "dynamic_tool", "toolName": "t", "input": {},
                    "output": {"text": "t=[redacted] at <instance home>/x", "token": "[REDACTED]"}})),
            ],
        )
        .unwrap();
    assert_eq!(kept(dir.path(), &out.lines, "p"), placeholders);
    assert_eq!(kept(dir.path(), &out.lines, "acp"), acp);
    assert_eq!(kept(dir.path(), &out.lines, "codex"), codex);
    let d: serde_json::Value = serde_json::from_str(&kept(dir.path(), &out.lines, "d")).unwrap();
    assert_eq!(
        d,
        json!({"text": "t=[redacted] at <instance home>/x", "token": "[REDACTED]"})
    );
}

/// Text that is not the ruleset's own output can still change: a hand-written
/// `Authorization: Bearer [REDACTED]` becomes the ruleset's `Authorization: [REDACTED]`. It stays
/// redacted; engines that use the shared ruleset never write the first form.
#[test]
fn a_hand_written_bearer_placeholder_takes_the_rulesets_form() {
    let mut body: TurnItemBody = serde_json::from_value(json!({
        "type": "command_execution", "input": "x", "output": "Authorization: Bearer [REDACTED]\n"
    }))
    .unwrap();
    goat2_thread_store::seal_tool_output(&mut body);
    let TurnItemBody::CommandExecution {
        output: Some(output),
        ..
    } = &body
    else {
        panic!("{body:?}")
    };
    assert_eq!(output, "Authorization: [REDACTED]\n");
}

/// A value under a credential-named key is replaced whole with the shared marker, also when an
/// engine already wrote its own placeholder there: `[redacted]` reads back as `[REDACTED]`.
/// Same meaning; the store does not special-case existing placeholders (a skip list would be one
/// more thing a real value could match to stay unredacted).
#[test]
fn a_credential_named_value_reads_back_as_the_shared_marker() {
    let mut body: TurnItemBody = serde_json::from_value(json!({
        "type": "dynamic_tool", "toolName": "t", "input": {},
        "output": {"password": "[redacted]", "note": "[redacted]"}
    }))
    .unwrap();
    goat2_thread_store::seal_tool_output(&mut body);
    let TurnItemBody::DynamicTool {
        output: Some(output),
        ..
    } = &body
    else {
        panic!("{body:?}")
    };
    assert_eq!(
        output,
        &json!({"password": "[REDACTED]", "note": "[redacted]"})
    );
    // Sealing again changes nothing.
    let once = body.clone();
    goat2_thread_store::seal_tool_output(&mut body);
    assert_eq!(body, once);
}
