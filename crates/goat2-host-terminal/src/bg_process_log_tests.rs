//! A background process's log is closed when the process is reported as ended, so its thread can be
//! deleted on Windows (#7234).

#![cfg(windows)]

use std::sync::Arc;

use super::supervisor::end_output;

/// A task that never ends (its pipe was kept open by a process that got away) lets go of the log.
#[tokio::test]
async fn an_output_task_that_never_ends_is_ended_with_its_log_closed() {
    let log = Arc::new(());
    let held = Arc::clone(&log);
    let task = tokio::spawn(async move {
        std::future::pending::<()>().await;
        drop(held);
    });
    end_output(Some(task)).await;
    assert_eq!(Arc::strong_count(&log), 1, "the log is still open");
}

/// Ending a thread's running process, as a delete does, leaves nothing open in the thread's folder.
#[tokio::test]
async fn the_folder_of_a_thread_can_be_moved_once_its_process_was_ended() {
    use super::{BgProcessManager, BgProcessStartParams, BgProcessWakeSink, WakeFuture};
    use goat2_contracts::ThreadId;
    use goat2_host_kit::process_bg::{ProcessMode, ProcessWakeMode};

    struct Quiet;
    impl BgProcessWakeSink for Quiet {
        fn deliver_wake(
            &self,
            _: ThreadId,
            _: String,
            _: String,
            _: ProcessWakeMode,
        ) -> WakeFuture {
            Box::pin(async { Ok(()) })
        }
        fn notify_changed(&self, _: &ThreadId) {}
    }

    let data = tempfile::tempdir().unwrap();
    let thread = ThreadId::new("thr_1");
    let manager = BgProcessManager::new();
    let started = manager
        .start(
            Arc::new(Quiet),
            BgProcessStartParams {
                thread_id: thread.clone(),
                data_dir: data.path().to_path_buf(),
                command: "echo ready& ping -n 60 127.0.0.1".into(),
                cwd: data.path().to_path_buf(),
                label: None,
                wait_ms: Some(0),
                timeout_ms: None,
                mode: ProcessMode::Completion,
                match_pattern: None,
                wake_mode: ProcessWakeMode::Followup,
                client_request_id: "k".into(),
            },
        )
        .await
        .unwrap();
    assert!(started.log_path.is_some(), "no log");
    let (folder, moved) = (data.path().join("threads/thr_1"), data.path().join("gone"));
    assert!(
        std::fs::rename(&folder, &moved).is_err(),
        "control: the running process's log keeps the folder"
    );
    assert_eq!(manager.end_thread(&thread).await, 1);
    std::fs::rename(&folder, &moved).unwrap();
}
