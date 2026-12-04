//! Sandboxed project scripts: a thread stopped while its script's sandbox is still starting stops
//! that script too (it is registered before the launcher answers).
#![cfg(unix)]

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use goat2_contracts::ThreadId;
use goat2_host::projects::scripts::ProjectScripts;
use goat2_host::sandbox::{HostSandboxConfig, SandboxExecutionMode};

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_a_thread_while_its_sandboxed_script_starts_leaves_nothing_running() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let (data, worktree) = (dir.path().join("data"), dir.path().join("wt"));
    std::fs::create_dir_all(&data).unwrap();
    std::fs::create_dir_all(&worktree).unwrap();
    let (ready, go) = (dir.path().join("ready"), dir.path().join("go"));
    // The fake launcher proves it started (its pid in `ready`), waits (bounded) for `go`, answers
    // `exec` and becomes a long-running program, closing the status descriptor as an exec would.
    let launcher = dir.path().join("fake-launcher");
    std::fs::write(
        &launcher,
        format!(
            "#!/bin/sh\necho $$ > '{r}.tmp' && mv '{r}.tmp' '{r}'\ni=0\n\
             while [ ! -e '{g}' ] && [ $i -lt 1000 ]; do sleep 0.01; i=$((i+1)); done\n\
             printf 'exec\\n' >&4\nexec sleep 30 4>&-\n",
            r = ready.display(),
            g = go.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&launcher, std::fs::Permissions::from_mode(0o755)).unwrap();
    let scripts = Arc::new(ProjectScripts::open(&data).with_sandbox(HostSandboxConfig {
        mode: SandboxExecutionMode::Enforce,
        launcher_bin: Some(launcher),
        ..Default::default()
    }));
    let thread = ThreadId::new("t1");
    let start = tokio::spawn({
        let (scripts, thread, worktree) = (scripts.clone(), thread.clone(), worktree.clone());
        async move {
            let path = worktree.display().to_string();
            let shell = Path::new("/bin/sh");
            scripts
                .spawn_tracked_script(thread, path, "dev", shell, "exit 0", &worktree, false)
                .await
        }
    });
    let started = std::time::Instant::now();
    while !ready.exists() {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "fake launcher never started"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let pid: libc::pid_t = std::fs::read_to_string(&ready)
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert_eq!(
        scripts.stop_all_for_thread(&thread).await,
        1,
        "the starting script was not tracked"
    );
    std::fs::write(&go, "").unwrap();
    let Err(error) = start.await.unwrap() else {
        panic!("a script stopped while starting was reported as started");
    };
    assert!(
        error.to_string().contains("sandbox did not start"),
        "{error}"
    );
    assert!(scripts.running_scripts().is_empty());
    // SAFETY: signal 0 only asks whether the (reaped) launcher's pid is still in use.
    assert_eq!(
        unsafe { libc::kill(pid, 0) },
        -1,
        "the script outlived the stop"
    );
}
