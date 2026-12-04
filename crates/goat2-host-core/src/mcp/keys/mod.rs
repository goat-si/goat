//! Moved to goat2-host-ports (PART_HOT Wave 2 W2-ports): the keyed-record store is the shared MCP
//! model core and the MCP router both use. `crate::mcp::keys::...` keeps resolving; the test
//! that opens a whole `Host` stays here.

pub use goat2_host_ports::mcp::keys::*;

#[cfg(all(test, not(windows)))]
mod handle_tests {
    use std::sync::Arc;
    use std::time::Duration;

    use super::{KeyStore, Keys};
    use crate::core::{Host, HostOptions};
    use crate::engine::fake::{FakeEngine, FakeScript};

    /// The hourly prune starts at the first use inside a runtime, also when the store was
    /// opened outside one, and only once (review P2).
    #[test]
    fn pruning_starts_once_a_runtime_is_there() {
        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(KeyStore::open(dir.path(), 0).unwrap());
        assert!(!store.ensure_pruning(), "no runtime: not started");
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            assert!(store.ensure_pruning(), "started in the runtime");
            assert!(store.ensure_pruning(), "already running");
        });
    }

    /// A store that cannot be opened is refused, and opened on a later use once it can be;
    /// a working one is kept (review P2).
    #[tokio::test]
    async fn an_unavailable_store_is_opened_again_once_it_can_be() {
        let dir = crate::server::test_support::private_tempdir();
        let path = dir.path().to_path_buf();
        let opts = HostOptions {
            memory_sample: Duration::from_secs(3600),
            ..HostOptions::new(path.clone(), 1, "ui-token".into(), "/tmp".into())
        };
        let (store, _) = crate::store::LaneAStore::open(&path).unwrap();
        let stall = crate::stall::StallRecorder::open(&path).unwrap();
        let fake = FakeEngine::new(FakeScript::default());
        let host = Host::open(opts, Arc::new(store), Arc::new(fake), stall).unwrap();
        // A file where the store's folder goes: the open fails.
        let blocker = path.join("mcp-keys");
        std::fs::write(&blocker, b"not a folder").unwrap();
        assert!(matches!(host.keys().0, Keys::Unavailable));
        std::fs::remove_file(&blocker).unwrap();
        let opened = host.keys();
        let store = opened.durable().expect("opened once it can be").clone();
        let again = host.keys();
        assert!(
            Arc::ptr_eq(&store, again.durable().unwrap()),
            "kept, not reopened"
        );
    }
}
