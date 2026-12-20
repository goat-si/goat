//! #6572: SIGTERM while a usage-ledger scan is running in the blocking pool cancels the scan
//! cooperatively, unwinds `Host::shutdown` cleanly without hanging runtime teardown, and leaves
//! persisted SQLite ledger state intact. Its own test binary: the test signals itself.
#![cfg(unix)]

// Links goat2-host-testkit: its pre-main constructor runs every git of this binary with the test config.
use goat2_host_testkit as _;

use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_host::config::HostOwner;
use goat2_host::core::{Host, HostOptions};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use goat2_host::lifecycle::Lifecycle;
use goat2_host::providers::usage_ledger::scanner::scan_hook;
use goat2_host::providers::usage_ledger::{UsageLedger, UsageLedgerConfig};
use goat2_host::server::{HostJson, HostJsonSnapshots};
use goat2_host::stall::StallRecorder;
use goat2_host::store::LaneAStore;

fn write_codex_session(home: &Path, name: &str, input: u64, output: u64) {
    let dir = home.join(".codex").join("sessions").join("2026").join("12");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{name}.jsonl"));
    let lines = format!(
        "{{\"type\":\"turn_context\",\"timestamp\":\"2026-12-20T10:00:00Z\",\"payload\":{{\"model\":\"gpt-5.4\"}}}}\n\
         {{\"type\":\"event_msg\",\"timestamp\":\"2026-12-20T10:00:01Z\",\"payload\":{{\"type\":\"token_count\",\"info\":{{\"last_token_usage\":{{\"input_tokens\":{input},\"cached_input_tokens\":0,\"output_tokens\":{output},\"reasoning_output_tokens\":0,\"total_tokens\":{}}}}}}}}}\n",
        input + output
    );
    std::fs::write(path, lines).unwrap();
}

#[test]
fn sigterm_mid_usage_ledger_scan_cancels_and_exits_runtime_cleanly() {
    let home = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    write_codex_session(home.path(), "sess-0-initial", 400, 100);

    // Seed an existing committed SQLite ledger snapshot before starting the host.
    let ledger_cfg = UsageLedgerConfig::new(home.path(), Some(data.path().to_path_buf()));
    {
        let mut seed = UsageLedger::open(ledger_cfg.clone());
        seed.scan().unwrap();
        assert_eq!(seed.events().len(), 1);
    }

    // Write two new session logs so the next host scan traverses multiple files.
    write_codex_session(home.path(), "sess-1-mid", 200, 50);
    write_codex_session(home.path(), "sess-2-after", 300, 100);

    let (entered_tx, entered_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let release_rx = Arc::new(Mutex::new(release_rx));
    let visited_after = Arc::new(AtomicUsize::new(0));
    let visited_after_hook = visited_after.clone();
    let hook = scan_hook::install(home.path(), move |path| {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name == "sess-1-mid.jsonl" {
            let _ = entered_tx.send(());
            let _ = release_rx
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .recv_timeout(Duration::from_secs(10));
        } else if name == "sess-2-after.jsonl" {
            visited_after_hook.fetch_add(1, Ordering::SeqCst);
        }
    });

    // Mirror goat2-host `main`: multi-threaded Tokio runtime + `stop_on_signals` + shutdown.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("tokio runtime");

    let stop_reason = runtime.block_on(async {
        let mut opts = HostOptions::new(
            data.path().to_path_buf(),
            1,
            "ui-secret".into(),
            "/tmp".into(),
        );
        opts.usage_ledger_config = Some(ledger_cfg.clone());
        let (store, _) = LaneAStore::open(data.path()).unwrap();
        let stall = StallRecorder::open(data.path()).unwrap();
        let host = Host::open(
            opts,
            Arc::new(store),
            Arc::new(FakeEngine::new(FakeScript::default())),
            stall,
        )
        .unwrap();
        host.start(&[]).await.unwrap();

        let snapshots = Arc::new(HostJsonSnapshots::new(
            data.path().join("host.json"),
            HostJson::default(),
        ));
        let lifecycle = Lifecycle::new(snapshots, HostOwner::App);
        let (stop_tx, mut stop_rx) = tokio::sync::mpsc::unbounded_channel();
        goat2_host::lifecycle::stop_on_signals(lifecycle.clone(), stop_tx);

        // Trigger a usage-ledger background scan and wait deterministically until it is mid-flight.
        let _usage_rx = host.usage_ledger().subscribe();
        tokio::task::spawn_blocking(move || entered_rx.recv_timeout(Duration::from_secs(10)))
            .await
            .unwrap()
            .expect("usage-ledger scan reached sess-1-mid.jsonl");

        let shutdown_host = host.clone();
        let shutdown_task = tokio::spawn(async move {
            let why = stop_rx.recv().await;
            shutdown_host.shutdown().await;
            why
        });

        // Deliver real SIGTERM while `UsageLedger::scan_with_mode` is active in the blocking pool.
        // SAFETY: signals this isolated test binary; `stop_on_signals` installed the handler above.
        unsafe {
            libc::kill(libc::getpid(), libc::SIGTERM);
        }

        // Wait deterministically until SIGTERM drove `Host::shutdown` into `usage_ledger.shutdown_and_wait`.
        tokio::time::timeout(Duration::from_secs(10), async {
            lifecycle.stopped().await;
            while !host.usage_ledger().is_shutting_down() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("SIGTERM triggered usage-ledger shutdown cancellation");
        release_tx.send(()).unwrap();

        let why = tokio::time::timeout(Duration::from_secs(10), shutdown_task)
            .await
            .expect("host.shutdown() completed promptly after SIGTERM")
            .unwrap();
        drop(host);
        why
    });

    // Dropping the runtime directly (no timeout needed) proves zero blocking scan threads remain.
    drop(runtime);
    assert_eq!(stop_reason, Some("terminate"));
    assert_eq!(
        visited_after.load(Ordering::SeqCst),
        0,
        "cancelled scan must not scan later files after SIGTERM"
    );

    // Persisted SQLite ledger must be cleanly rolled back to the prior committed scan.
    drop(hook);
    let mut reopened = UsageLedger::open(ledger_cfg);
    assert_eq!(reopened.events().len(), 1);
    assert_eq!(reopened.snapshot().all.totals.total_tokens, 500);
    reopened.scan().unwrap();
    assert_eq!(reopened.events().len(), 3);
    assert_eq!(reopened.snapshot().all.totals.total_tokens, 1150);
}
