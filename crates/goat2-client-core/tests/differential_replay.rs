//! Differential replay of the shared golden vectors (`tests/fixtures/thread-stream.json`): the same
//! steps `packages/goat2-client/src/threadSync.test.ts` replays through threadSync.ts. Every step's
//! decision and the state after it must match what the TypeScript reducer produced, and a consumer
//! fed the drained change batches must hold the same state.

mod support;

use goat2_client_core::{
    AppendOutcome, ClientCore, DEFAULT_LINE_WINDOW, LogEvent, StreamKind, TextAppendInput,
    ThreadCursor,
};
use serde_json::{Map, Value, json};
use support::{Consumer, core_view, thread_scope};

const SOURCE: &str = "t1";
/// Drain budgets cycled across steps: tiny ones force splits at character boundaries (the 64K-unit
/// steps of the tail vector land on the large ones; tests/bounded_changes.rs covers splits in depth).
const BUDGETS: [u64; 5] = [1, 4096, 70, 1 << 20, 200];

fn golden() -> Value {
    let path =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/thread-stream.json");
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let golden: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(golden["schema"], "goat2-golden/1");
    assert_eq!(golden["domain"], "thread-stream");
    assert!(!golden["vectors"].as_array().unwrap().is_empty());
    golden
}

fn decode_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Array(parts) => parts
            .iter()
            .map(|part| match part {
                Value::String(s) => s.clone(),
                run => run["repeat"]
                    .as_str()
                    .unwrap()
                    .repeat(run["times"].as_u64().unwrap() as usize),
            })
            .collect(),
        other => panic!("not a text value: {other}"),
    }
}

fn str_of<'a>(step: &'a Value, field: &str) -> &'a str {
    step[field]
        .as_str()
        .unwrap_or_else(|| panic!("{field} missing in {step}"))
}

fn outcome_name(outcome: &AppendOutcome) -> &'static str {
    match outcome {
        AppendOutcome::Ignored => "ignored",
        AppendOutcome::Noop => "noop",
        AppendOutcome::Resync => "resync",
        AppendOutcome::ToolOutput { .. } => "tool_output",
        AppendOutcome::Streaming { .. } => "streaming",
    }
}

/// The state in the fixture's shape: `streaming`/`streamKinds` by id, `toolOutput` as JS entries.
fn state_of(core: &ClientCore) -> Value {
    let scope = thread_scope(SOURCE);
    let mut streaming = Map::new();
    let mut kinds = Map::new();
    for text in core.texts(&scope, SOURCE) {
        streaming.insert(text.item.item_id.clone(), json!(text.text));
        kinds.insert(text.item.item_id, json!(text.kind.as_wire()));
    }
    let outputs: Vec<Value> = core
        .tool_outputs(&scope, SOURCE)
        .into_iter()
        .map(|o| {
            let mut value = Map::new();
            value.insert("kind".into(), json!(o.kind.as_wire()));
            value.insert("text".into(), json!(o.text));
            if o.base > 0 {
                value.insert("base".into(), json!(o.base));
            }
            if o.rev > 0 {
                value.insert("rev".into(), json!(o.rev));
            }
            if let Some(run) = o.finished_run_id {
                value.insert("finishedRunId".into(), json!(run));
            }
            json!([o.item.item_id, value])
        })
        .collect();
    json!({ "streaming": streaming, "streamKinds": kinds, "toolOutput": outputs })
}

/// The fixture's expected state with every text value decoded.
fn expected_state(state: &Value) -> Value {
    let streaming: Map<String, Value> = state["streaming"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(id, text)| (id.clone(), json!(decode_text(text))))
        .collect();
    let outputs: Vec<Value> = state["toolOutput"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| {
            let mut value = entry[1].clone();
            value["text"] = json!(decode_text(&entry[1]["text"]));
            json!([entry[0], value])
        })
        .collect();
    json!({ "streaming": streaming, "streamKinds": state["streamKinds"], "toolOutput": outputs })
}

fn apply_step(core: &mut ClientCore, step: &Value) -> Option<&'static str> {
    let scope = thread_scope(SOURCE);
    let seq = || step["seq"].as_u64().unwrap();
    let run_id = || str_of(step, "runId").to_owned();
    match str_of(step, "op") {
        "epoch" => {
            let cursor = ThreadCursor {
                epoch: str_of(step, "epoch").to_owned(),
                seq: 0,
            };
            core.observe_cursor(&scope, SOURCE, cursor);
            None
        }
        "reset" => {
            assert!(core.reset_source(&scope, SOURCE));
            None
        }
        "run_started" => {
            let event = LogEvent::RunStarted {
                seq: seq(),
                run_id: run_id(),
            };
            assert!(core.apply_log_event(&scope, SOURCE, &event));
            None
        }
        "item_completed" => {
            let event = LogEvent::ItemCompleted {
                seq: seq(),
                run_id: run_id(),
                item_id: str_of(step, "item").to_owned(),
                output_persisted: step["persisted"].as_bool().unwrap_or(false),
            };
            assert!(core.apply_log_event(&scope, SOURCE, &event));
            None
        }
        "run_finished" => {
            let event = LogEvent::RunFinished {
                seq: seq(),
                run_id: run_id(),
            };
            assert!(core.apply_log_event(&scope, SOURCE, &event));
            None
        }
        "finish" => {
            assert!(core.finish_tool_outputs(&scope, SOURCE, &run_id(), step["item"].as_str()));
            None
        }
        "append" => {
            let frame = TextAppendInput {
                source_thread: SOURCE.to_owned(),
                item_id: str_of(step, "item").to_owned(),
                offset: step["offset"].as_u64().unwrap(),
                text: decode_text(&step["text"]),
                replace: step["replace"].as_bool().unwrap_or(false),
                stream_kind: step["kind"].as_str().map(StreamKind::from_wire),
            };
            Some(outcome_name(&core.apply_text_append(&scope, &frame)))
        }
        op => panic!("unknown op {op}"),
    }
}

#[test]
fn golden_limits_match_the_contracts() {
    let golden = golden();
    assert_eq!(
        golden["commandOutputTailUtf16"].as_u64(),
        Some(goat2_client_core::COMMAND_OUTPUT_TAIL_UTF16)
    );
    assert_eq!(
        goat2_client_core::COMMAND_OUTPUT_TAIL_UTF16,
        goat2_contracts::limits::COMMAND_OUTPUT_TAIL_UTF16 as u64
    );
    assert_eq!(golden["lineWindow"].as_u64(), Some(DEFAULT_LINE_WINDOW));
}

#[test]
fn golden_vectors_replay_identically_in_rust() {
    let golden = golden();
    let mut names = std::collections::BTreeSet::new();
    let mut checked_states = 0;
    for vector in golden["vectors"].as_array().unwrap() {
        let name = str_of(vector, "name");
        assert!(
            names.insert(name.to_owned()),
            "duplicate vector name {name}"
        );
        let mut core = ClientCore::new();
        let scope = thread_scope(SOURCE);
        assert!(core.open_scope(&scope));
        let mut consumer = Consumer::default();
        for (i, step) in vector["steps"].as_array().unwrap().iter().enumerate() {
            let got = apply_step(&mut core, step);
            assert_eq!(
                got,
                step["expect"].as_str(),
                "{name} step {i}: decision for {step}"
            );
            if let Some(state) = step.get("state") {
                assert_eq!(
                    state_of(&core),
                    expected_state(state),
                    "{name} step {i}: state after {step}"
                );
                checked_states += 1;
            }
            consumer.drain_all(&mut core, BUDGETS[i % BUDGETS.len()]);
            assert_eq!(
                consumer.held,
                core_view(&core),
                "{name} step {i}: consumer view after {step}"
            );
        }
    }
    assert!(checked_states > 100, "only {checked_states} states checked");
}
