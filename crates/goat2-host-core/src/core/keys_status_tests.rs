use super::*;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::mcp::keys::Keys;
use crate::stall::StallRecorder;
use crate::store::LaneAStore;

fn test_host(dir: &std::path::Path) -> Host {
    let store: Arc<dyn crate::store::ThreadStore> = Arc::new(LaneAStore::open(dir).unwrap().0);
    let opts = HostOptions::new(
        dir.to_path_buf(),
        1,
        "ui-token".into(),
        dir.display().to_string(),
    );
    Host::open(
        opts,
        store,
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap()
}

#[test]
fn an_untrusted_keys_store_is_refused_and_reported_once() {
    let dir = tempfile::tempdir().unwrap();
    let host = test_host(dir.path());
    assert!(host.keys().durable().is_some());
    // Closed (its pins released), as a stopped host's is; reopened on the next use.
    host.inner.mcp.keys.lock().unwrap().take();
    use goat2_engine_api::spawn_guard::NoConsoleWindow;
    let out = std::process::Command::new("icacls")
        .no_console_window()
        .arg(dir.path().join("mcp-keys"))
        .args(["/grant", "*S-1-1-0:(OI)(CI)R"])
        .output()
        .unwrap();
    assert!(out.status.success(), "icacls failed");
    for _ in 0..4 {
        assert!(matches!(host.keys().0, Keys::Unavailable));
    }
    let warns = host.diagnostics().expect("diagnostics").host_log().recent(
        100,
        Some(crate::diagnostics::HostLogLevel::Warn),
        Some("mcp_keys"),
    );
    // Each reason once: the first refusal (permissions, recorded in mcp-keys.refused), then
    // the recorded refusal on every later try.
    assert_eq!(warns.len(), 2, "each reason once: {warns:?}");
    let first = format!("{} {:?}", warns[0].message, warns[0].fields);
    let later = format!("{} {:?}", warns[1].message, warns[1].fields);
    assert!(first.contains("not owner-only"), "{first}");
    assert!(
        later.contains("a refusal of the key store is recorded"),
        "{later}"
    );
    for text in [first, later] {
        assert!(text.contains("refused"), "{text}");
        assert!(text.contains("quit GOAT"), "{text}");
        assert!(text.contains("mcp-keys.refused"), "{text}");
        assert!(text.contains("not carried over"), "{text}");
        let lower = text.to_lowercase();
        assert!(
            !lower.contains("restore") && !lower.contains("retry"),
            "{text}"
        );
    }
}
