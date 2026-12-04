//! A dedicated binary so unrelated tests cannot affect the fork counter.
#![cfg(unix)]

#[path = "../../goat2-engine-acp/tests/support/script.rs"]
mod test_script;

use goat2_engine_claude::process::{ChildProcess, Launch};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

static FORKS: AtomicUsize = AtomicUsize::new(0);
extern "C" fn count_fork() {
    FORKS.fetch_add(1, Ordering::SeqCst);
}

#[tokio::test]
async fn child_process_never_forks() {
    // Prepare the executable before registering the fork counter.
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target")
        .join(format!("no-fork-claude-{}", std::process::id()));
    std::fs::create_dir_all(root.join("bin")).unwrap();
    let agent = root.join("bin/agent");
    test_script::write_script(&agent, "#!/bin/sh\nexit 0\n");
    // SAFETY: the prepare handler only updates an atomic counter.
    assert_eq!(
        unsafe { libc::pthread_atfork(Some(count_fork), None, None) },
        0
    );
    let mut absolute = Launch::new("/bin/sh").arg("-c").arg("exit 0");
    absolute
        .env_set
        .push(("PATH".into(), "/bin:/usr/bin:/goat2-no-fork-test".into()));
    let mut child = ChildProcess::spawn(&absolute).expect("absolute shell");
    child.shutdown().await;
    let absolute_count = FORKS.load(Ordering::SeqCst);
    let mut bare = Launch::new("sh").arg("-c").arg("exit 0");
    bare.env_set
        .push(("PATH".into(), "/bin:/usr/bin:/goat2-no-fork-test".into()));
    let mut child = ChildProcess::spawn(&bare).expect("bare shell");
    child.shutdown().await;
    let bare_count = FORKS.load(Ordering::SeqCst) - absolute_count;
    let mut cleared = Launch::new("sh").arg("-c").arg("exit 0");
    cleared.env_remove_prefixes.push(String::new());
    cleared
        .env_set
        .push(("PATH".into(), "/bin:/usr/bin:/goat2-no-fork-test".into()));
    let mut child =
        ChildProcess::spawn(&cleared).expect("shell with cleared inherited environment");
    child.shutdown().await;
    let cleared_count = FORKS.load(Ordering::SeqCst) - absolute_count - bare_count;
    let mut missing = Launch::new("goat2-no-such-agent-binary");
    missing
        .env_set
        .push(("PATH".into(), "/bin:/usr/bin:/goat2-no-fork-test".into()));
    let error = ChildProcess::spawn(&missing)
        .err()
        .expect("missing program");
    assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    let missing_count = FORKS.load(Ordering::SeqCst) - absolute_count - bare_count - cleared_count;
    let mut relative = Launch::new("./bin/agent");
    relative.cwd = Some(root.clone());
    let relative_spawn = ChildProcess::spawn(&relative);
    let relative_ok = match relative_spawn {
        Ok(mut child) => {
            child.shutdown().await;
            true
        }
        Err(_) => false,
    };
    let relative_count =
        FORKS.load(Ordering::SeqCst) - absolute_count - bare_count - cleared_count - missing_count;
    let mut relative_path = Launch::new("agent");
    relative_path.cwd = Some(root.clone());
    relative_path.env_set.push(("PATH".into(), "bin".into()));
    let path_spawn = ChildProcess::spawn(&relative_path);
    let path_ok = match path_spawn {
        Ok(mut child) => {
            child.shutdown().await;
            true
        }
        Err(_) => false,
    };
    let path_count = FORKS.load(Ordering::SeqCst)
        - absolute_count
        - bare_count
        - cleared_count
        - missing_count
        - relative_count;
    std::fs::remove_dir_all(root).unwrap();
    assert!(
        relative_ok && path_ok,
        "spawn success: relative={relative_ok}, relative PATH={path_ok}"
    );
    assert_eq!(
        (relative_count, path_count),
        (0, 0),
        "fork counts: relative program, relative PATH"
    );
    assert_eq!(
        (absolute_count, bare_count, cleared_count, missing_count),
        (0, 0, 0, 0),
        "fork counts: absolute, changed PATH, cleared, missing"
    );
}
