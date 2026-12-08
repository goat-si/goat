//! Integration tests for memory safety & storage budgets through `goat2-host`:
//! - Per-file caps (8 KiB L1, 64 KiB page)
//! - Secret refusal (`memory_secret_refused`) without echoing secret values
//! - Shrink gate (>50% drop on >4 KiB file refused unless `allowShrink: true`)
//! - Delete-safe FTS5 index rebuild (`memory_rebuild_index`)
//! - Compaction (`memory_compact`) and budget telemetry (`memory.status`)

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::limits::{MEMORY_L1_FILE_MAX_BYTES, MEMORY_PAGE_MAX_BYTES};
use goat2_contracts::{ClientFrame, MemoryIndexState};
use goat2_host::api::WsHost;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

async fn setup_host() -> (Host, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    let opts = HostOptions {
        memory_sample: Duration::from_secs(3600),
        ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
    };
    let (store, _) = LaneAStore::open(&path).unwrap();
    let stall = StallRecorder::open(&path).unwrap();
    let fake = FakeEngine::new(FakeScript::default());
    let host = Host::open(opts, Arc::new(store), Arc::new(fake), stall).unwrap();
    host.start(&[]).await.unwrap();
    (host, dir)
}

#[tokio::test]
async fn caps_secret_refusal_shrink_gate_and_index_rebuild() {
    let (host, dir) = setup_host().await;

    // 1. L1 8 KiB cap refused cleanly.
    let err_l1 = host
        .command(ClientFrame::MemoryWriteFile {
            machine: None,
            req_id: "b1".into(),
            client_request_id: "b1".into(),
            path: "MEMORY.md".into(),
            content: "a".repeat(MEMORY_L1_FILE_MAX_BYTES + 1),
            base_revision: None,
            allow_shrink: None,
        })
        .await
        .unwrap_err();
    assert_eq!(err_l1.reason, "memory_cap_exceeded");

    // 2. Topic page 64 KiB cap refused cleanly.
    let err_page = host
        .command(ClientFrame::MemoryWriteFile {
            machine: None,
            req_id: "b2".into(),
            client_request_id: "b2".into(),
            path: "concepts/huge.md".into(),
            content: "b".repeat(MEMORY_PAGE_MAX_BYTES + 1),
            base_revision: None,
            allow_shrink: None,
        })
        .await
        .unwrap_err();
    assert_eq!(err_page.reason, "memory_cap_exceeded");

    // 3. Secret refusal never echoes secret value.
    let fake_token = ["ghp", "_1234567890abcdef1234567890abcdef1234"].concat();
    let err_secret = host
        .command(ClientFrame::MemoryWriteFile {
            machine: None,
            req_id: "b3".into(),
            client_request_id: "b3".into(),
            path: "concepts/token.md".into(),
            content: format!("token = {fake_token}\n"),
            base_revision: None,
            allow_shrink: None,
        })
        .await
        .unwrap_err();
    assert_eq!(err_secret.reason, "memory_secret_refused");
    assert!(!err_secret.message.contains(fake_token.as_str()));

    // 4. Shrink gate (>50% drop on >4 KiB file refused unless allowShrink: true).
    let large_body = format!("# Notes\n{}\n", "line of durable context\n".repeat(250));
    assert!(large_body.len() > 4 * 1024);
    let initial = host
        .command(ClientFrame::MemoryWriteFile {
            machine: None,
            req_id: "b4".into(),
            client_request_id: "b4".into(),
            path: "concepts/shrink.md".into(),
            content: large_body,
            base_revision: None,
            allow_shrink: None,
        })
        .await
        .unwrap();
    let rev = initial.memory_edit.unwrap().revision;

    let err_shrink = host
        .command(ClientFrame::MemoryWriteFile {
            machine: None,
            req_id: "b5".into(),
            client_request_id: "b5".into(),
            path: "concepts/shrink.md".into(),
            content: "# Notes\nTiny.\n".into(),
            base_revision: Some(rev.clone()),
            allow_shrink: Some(false),
        })
        .await
        .unwrap_err();
    assert_eq!(err_shrink.reason, "memory_shrink_refused");

    let ok_shrink = host
        .command(ClientFrame::MemoryWriteFile {
            machine: None,
            req_id: "b6".into(),
            client_request_id: "b6".into(),
            path: "concepts/shrink.md".into(),
            content: "# Notes\nTiny.\n".into(),
            base_revision: Some(rev),
            allow_shrink: Some(true),
        })
        .await
        .unwrap();
    assert!(ok_shrink.memory_edit.is_some());

    // 5. Delete `.index/fts.sqlite` on disk, then rebuild via `memory_rebuild_index` cleanly.
    let fts_path = dir.path().join("memory/.index/fts.sqlite");
    if fts_path.exists() {
        std::fs::remove_file(&fts_path).unwrap();
    }
    let rebuilt = host
        .command(ClientFrame::MemoryRebuildIndex {
            machine: None,
            req_id: "b7".into(),
            client_request_id: "b7".into(),
        })
        .await
        .unwrap()
        .memory_rebuild_index
        .unwrap();
    assert_eq!(rebuilt.index_state, MemoryIndexState::Ready);
    assert!(rebuilt.indexed_files >= 1);

    let search = host
        .command(ClientFrame::MemorySearch {
            machine: None,
            req_id: "b8".into(),
            client_request_id: "b8".into(),
            query: "Tiny".into(),
            scope: None,
            project_key: None,
            thread_id: None,
            limit: Some(10),
        })
        .await
        .unwrap()
        .memory_search
        .unwrap();
    assert!(
        search.hits.iter().any(|h| h.path == "concepts/shrink.md"),
        "rebuilt FTS5 index should find concepts/shrink.md: {search:?}"
    );

    // 6. Compact succeeds and returns live budget telemetry.
    let compact = host
        .command(ClientFrame::MemoryCompact {
            machine: None,
            req_id: "b9".into(),
            client_request_id: "b9".into(),
        })
        .await
        .unwrap()
        .memory_compact
        .unwrap();
    assert!(compact.budget.files_bytes > 0);
    assert!(!compact.budget.over_hard_cap);
}
