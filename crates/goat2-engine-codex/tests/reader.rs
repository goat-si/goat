//! Items of threads no session runs for (src/reader.rs, owner decision ac9b0022), against
//! goat2-fake-codex: a short-lived app-server answers thread/items/read, the item is mapped and
//! redacted as the live session's read_item, and the reader is reused, closed when idle, and
//! killed with the factory.

mod support;

use std::time::Duration;

use goat2_contracts::{
    EngineDriver, EngineItemLocator, EngineRef, ProviderInstanceId, ThreadId, TurnItemBody,
};
use goat2_engine_api::{EngineFactory, ItemRead, ProviderTarget};
use goat2_engine_codex::process::group_exists;
use goat2_engine_codex::transcript::{Entry, Transcript};
use goat2_engine_codex::{CodexEngineFactory, CodexEngineOptions};
use serde_json::{Value, json};
use support::fake::{load, write_temp};

fn emit(frame: Value) -> Entry {
    Entry::EmitInbound {
        label: None,
        frame,
        after_ms: None,
    }
}

fn expect(frame: Value) -> Entry {
    Entry::ExpectOutbound {
        label: None,
        frame,
        wildcards: Vec::new(),
    }
}

/// initialize + initialized as recorded from codex 0.167.0, then one thread/items/read per item.
fn factory(items: &[(&str, Value)], idle: Duration) -> CodexEngineFactory {
    let items: Vec<(&str, &str, Value)> = items
        .iter()
        .map(|(turn, item)| (*turn, item["id"].as_str().unwrap(), item.clone()))
        .collect();
    factory_asked(&items, idle)
}

/// As [factory], each read asking for an item id that may differ from the answered item's.
fn factory_asked(items: &[(&str, &str, Value)], idle: Duration) -> CodexEngineFactory {
    let t = load("codex-0.167.0/basic.json");
    let mut entries: Vec<Entry> = t.entries[..3].to_vec();
    for (n, (turn, asked, item)) in items.iter().enumerate() {
        let id = 100 + n as u64;
        entries.push(expect(json!({"id": id, "method": "thread/items/read",
            "params": {"threadId": "native-thread", "turnId": turn, "itemIds": [asked]}})));
        entries.push(emit(json!({"id": id, "result": {"data": [
            {"turnId": turn, "item": item, "startedAtMs": 1, "completedAtMs": 2}]}})));
    }
    let mut transcript = Transcript::new("reader");
    transcript.entries = entries;
    let path = write_temp(&transcript);
    CodexEngineFactory::new(CodexEngineOptions {
        program: env!("CARGO_BIN_EXE_goat2-fake-codex").into(),
        env_set: vec![("GOAT2_FAKE_CODEX_TRANSCRIPT".into(), path.into_os_string())],
        kill_grace: Duration::from_millis(500),
        client_version: "0.0.0".into(),
        reader_idle: idle,
        ..CodexEngineOptions::default()
    })
}

fn target() -> ProviderTarget {
    ProviderTarget {
        instance_id: ProviderInstanceId::new("codex"),
        launch: None,
        home: None,
        shared_home: None,
    }
}

fn read(turn: &str, item: &str) -> ItemRead {
    ItemRead {
        thread_id: ThreadId::from("thread"),
        engine_ref: EngineRef {
            driver: EngineDriver::Codex,
            id: "native-thread".into(),
        },
        locator: EngineItemLocator {
            turn_id: turn.into(),
            item_id: item.into(),
        },
        cwd: Some("/repo".into()),
    }
}

fn goat_call(id: &str) -> Value {
    json!({"type": "mcpToolCall", "id": id, "server": "goat", "tool": "goat_call", "status": "completed",
        "arguments": {"path": "html.render", "args": {"apiKey": "sk-live-0123456789abcdef", "title": "Report"}},
        "result": {"content": [{"type": "text", "text": "rendered"}]}})
}

async fn gone(pgid: u32) -> bool {
    for _ in 0..200 {
        if !group_exists(pgid) {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

/// A thread with no session: its item is read through a short-lived reader and comes back with
/// the full args and output, the args through the credential ruleset, as the live session's
/// read_item gives them.
#[tokio::test]
async fn an_item_of_a_thread_without_a_session_is_read_back() {
    let f = factory(&[("t1", goat_call("call-1"))], Duration::from_secs(30));
    let item = f.read_item(&target(), read("t1", "call-1")).await.unwrap();
    let TurnItemBody::DynamicTool { input, output, .. } = item.body else {
        panic!("not a tool call");
    };
    assert_eq!(input["path"], "html.render");
    assert_eq!(input["args"]["title"], "Report");
    assert_eq!(
        input["args"]["apiKey"],
        goat2_secret_redaction::replacement()
    );
    assert_eq!(output, Some(json!([{"type": "text", "text": "rendered"}])));
}

/// The next read within the idle time goes to the same process (a second one would replay the
/// recording from its start and refuse the second item); an unknown item is Unavailable.
#[tokio::test]
async fn a_second_read_reuses_the_reader() {
    let f = factory_asked(
        &[
            ("t1", "call-1", goat_call("call-1")),
            ("t2", "call-2", goat_call("call-2")),
            ("t3", "call-x", goat_call("other")),
        ],
        Duration::from_secs(30),
    );
    f.read_item(&target(), read("t1", "call-1")).await.unwrap();
    let first = f.reader_process_groups();
    assert_eq!(first.len(), 1);
    f.read_item(&target(), read("t2", "call-2")).await.unwrap();
    assert_eq!(f.reader_process_groups(), first);
    let err = f
        .read_item(&target(), read("t3", "call-x"))
        .await
        .unwrap_err();
    assert!(
        matches!(err, goat2_engine_api::EngineError::Unavailable(_)),
        "{err:?}"
    );
}

/// A reader goes after its idle time, process group included.
#[tokio::test]
async fn an_idle_reader_goes() {
    let f = factory(&[("t1", goat_call("call-1"))], Duration::from_millis(200));
    // The answered read proves the process started before the idle time is measured.
    f.read_item(&target(), read("t1", "call-1")).await.unwrap();
    let pgid = f.reader_process_groups()[0];
    assert!(gone(pgid).await, "the idle reader's group is still there");
    for _ in 0..100 {
        if f.reader_process_groups().is_empty() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the idle reader is still kept");
}

/// Dropping the factory kills its readers' process groups.
#[tokio::test]
async fn dropping_the_factory_kills_its_readers() {
    let f = factory(&[("t1", goat_call("call-1"))], Duration::from_secs(30));
    f.read_item(&target(), read("t1", "call-1")).await.unwrap();
    let pgid = f.reader_process_groups()[0];
    assert!(group_exists(pgid));
    drop(f);
    assert!(gone(pgid).await, "the reader outlived its factory");
}
