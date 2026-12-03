#![cfg(unix)]

use std::{path::Path, sync::Arc, time::Duration};

use goat2_host::worktree::setup_script::{
    ProjectScriptSpec, SetupScriptEnvOptions, run_setup_script_cancellable,
};

#[tokio::test]
async fn cancel_during_drain_kills_same_group_worker() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_owned();
    let ready = root.join("ready");
    let script = ProjectScriptSpec {
        id: "test".into(),
        name: "test".into(),
        command: "sleep 30 & echo \"$$ $!\" > ready; exit 0".into(),
        run_on_worktree_create: true,
        run_async: Some(false),
    };
    let (cancel, receiver) = tokio::sync::watch::channel(false);
    let run = tokio::spawn(async move {
        run_setup_script_cancellable(
            Path::new("/bin/sh"),
            &script,
            &root,
            &root,
            &SetupScriptEnvOptions::default(),
            Arc::new(|_| {}),
            Some(receiver),
        )
        .await
    });
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let (shell, worker) = loop {
        if let Ok(text) = std::fs::read_to_string(&ready) {
            let ids: Vec<i32> = text
                .split_whitespace()
                .filter_map(|s| s.parse().ok())
                .collect();
            if ids.len() == 2 {
                break (ids[0], ids[1]);
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "worker did not start"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    };
    // Observe shell exit without consuming its status; ECHILD also covers the old implementation
    // which reaps immediately. The worker is still holding the output pipe open.
    loop {
        let mut info = unsafe { std::mem::zeroed::<libc::siginfo_t>() };
        let rc = unsafe {
            libc::waitid(
                libc::P_PID,
                shell as libc::id_t,
                &mut info,
                libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
            )
        };
        if (rc == 0 && unsafe { info.si_pid() } == shell)
            || (rc < 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::ECHILD))
        {
            break;
        }
        assert!(tokio::time::Instant::now() < deadline, "shell did not exit");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    cancel.send(true).unwrap();
    let result = run.await.unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        let exists = unsafe { libc::kill(worker, 0) == 0 };
        #[cfg(target_os = "linux")]
        let zombie = std::fs::read_to_string(format!("/proc/{worker}/stat")).is_ok_and(|s| {
            s.rsplit_once(')')
                .is_some_and(|(_, rest)| rest.trim_start().starts_with('Z'))
        });
        #[cfg(not(target_os = "linux"))]
        let zombie = false;
        if !exists || zombie {
            break;
        }
        if tokio::time::Instant::now() >= deadline {
            // Clean up the test worker even when testing the broken implementation.
            unsafe {
                libc::kill(worker, libc::SIGKILL);
            }
            panic!("worker survived cancellation: {result:?}");
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(result.unwrap_err().kind(), std::io::ErrorKind::Interrupted);
}
