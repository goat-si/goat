use super::*;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

fn host_with_thread(dir: &std::path::Path, id: &ThreadId) -> Host {
    let store: Arc<dyn crate::store::ThreadStore> =
        Arc::new(LaneAStore::open(dir).expect("store").0);
    let created = serde_json::from_value(serde_json::json!({
        "kind": "user", "title": "t", "followUpMode": "steer",
        "engine": {
            "providerInstanceId": "codex",
            "modelSelection": {"instanceId": "codex", "model": "test"},
            "runtimeMode": "full-access",
            "cwd": "/"
        }
    }))
    .expect("thread");
    store.create(id, created).expect("create");
    let opts = HostOptions::new(
        dir.to_path_buf(),
        1,
        "ui-token".into(),
        dir.display().to_string(),
    );
    let engine = Arc::new(FakeEngine::new(FakeScript::default()));
    Host::open(
        opts,
        store,
        engine,
        StallRecorder::open(dir).expect("stall"),
    )
    .expect("host")
}

#[test]
fn a_file_is_written_only_into_a_thread_that_exists() {
    let dir = tempfile::tempdir().expect("tempdir");
    let id = ThreadId::from("thr_files");
    let host = host_with_thread(dir.path(), &id);
    let path = host
        .write_tool_output(&id, "mcp-1.json", "{\"한\": \"🚀\"}")
        .expect("written");
    assert_eq!(
        path,
        dir.path()
            .join("threads/thr_files/scratch/tool-output/mcp-1.json")
    );
    assert_eq!(
        std::fs::read_to_string(path).expect("read"),
        "{\"한\": \"🚀\"}"
    );
    let gone = ThreadId::from("thr_gone");
    assert_eq!(host.write_tool_output(&gone, "a.json", "x"), None);
    assert!(!dir.path().join("threads/thr_gone").exists());
}

#[test]
fn the_engines_sink_removes_secrets_no_rule_knows() {
    let dir = tempfile::tempdir().expect("tempdir");
    let id = ThreadId::from("thr_sink");
    let host = host_with_thread(dir.path(), &id);
    let secret = "plain-looking-approval-value";
    let _live = host
        .secrets_state()
        .approval_values()
        .register(secret)
        .expect("registered");
    let sink = host.tool_output_sink();
    let path = sink(&id, "command-1.log", format!("before {secret} after")).expect("written");
    let text = std::fs::read_to_string(path).expect("read");
    assert!(!text.contains(secret));
    assert!(text.starts_with("before ") && text.ends_with(" after"));
    drop(host);
    assert_eq!(sink(&id, "command-2.log", "x".into()), None);
}
