//! Fail-first tests proving cancellable `git push` terminates hung child + descendant processes
//! promptly on cancellation without leaking zombies, never spawns on a pre-cancelled token, and
//! succeeds normally when uncancelled.

use std::path::Path;
#[cfg(unix)]
use std::sync::{Arc, Mutex};
#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
use tokio::sync::Notify;

use super::{CancellationToken, Git, GitFailureReason, GitOptions, GitPushRequest};

#[cfg(unix)]
fn pid_exists(pid: u32) -> bool {
    let Ok(raw) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: signal 0 only probes process existence (includes zombies).
    unsafe { libc::kill(raw, 0) == 0 }
}

#[cfg(target_os = "linux")]
fn is_zombie(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|s| s.rsplit_once(')').map(|(_, rest)| rest.trim().to_owned()))
        .is_some_and(|rest| rest.starts_with('Z'))
}

#[tokio::test]
async fn pre_cancelled_push_returns_cancelled_without_spawning_child() {
    let dir = tempfile::tempdir().expect("tempdir");
    let marker = dir.path().join("should-not-exist");
    let cancel = CancellationToken::new();
    cancel.cancel();

    let err = Git::new("sh")
        .run(
            "git.push",
            dir.path(),
            &["-c", &format!("touch '{}'", marker.display())],
            GitOptions {
                cancel: Some(cancel),
                ..Default::default()
            },
        )
        .await
        .expect_err("pre-cancelled command must fail");
    assert_eq!(err.reason, GitFailureReason::Cancelled);
    assert!(
        !marker.exists(),
        "child process must never spawn when token is already cancelled"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn cancelling_hung_push_terminates_process_group_promptly_without_zombies() {
    use std::os::unix::fs::PermissionsExt;

    let dir = tempfile::tempdir().expect("tempdir");
    let script = dir.path().join("fake-git-push.sh");
    // Simulate a hung `git push` that spawns a descendant (e.g. `ssh`) in the same process group,
    // announces both PIDs on stderr, and blocks indefinitely.
    std::fs::write(
        &script,
        "#!/bin/sh\nsleep 60 &\ngrandchild=$!\necho \"READY $$ $grandchild\" >&2\nwait\n",
    )
    .expect("write fake push script");
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
        .expect("chmod fake push script");

    let cancel = CancellationToken::new();
    let ready = Arc::new(Notify::new());
    let pids: Arc<Mutex<Option<(u32, u32)>>> = Arc::new(Mutex::new(None));

    let ready_sink = Arc::clone(&ready);
    let pids_sink = Arc::clone(&pids);
    let git = Git::new(&script);
    let cwd = dir.path().to_path_buf();
    let run_cancel = cancel.clone();

    let task = tokio::spawn(async move {
        let on_line = |line: &str| {
            if let Some(rest) = line.strip_prefix("READY ") {
                let mut parts = rest.split_whitespace();
                if let (Some(c), Some(g)) = (
                    parts.next().and_then(|s| s.parse::<u32>().ok()),
                    parts.next().and_then(|s| s.parse::<u32>().ok()),
                ) {
                    *pids_sink.lock().expect("pids") = Some((c, g));
                    ready_sink.notify_one();
                }
            }
        };
        git.run(
            "git.push",
            &cwd,
            &["push", "--", "origin", "HEAD:refs/heads/main"],
            GitOptions {
                timeout: Some(Duration::from_secs(60)),
                on_line: Some(&on_line),
                cancel: Some(run_cancel),
                ..Default::default()
            },
        )
        .await
    });

    tokio::time::timeout(Duration::from_secs(5), ready.notified())
        .await
        .expect("fake push script should signal READY");
    let (child_pid, grandchild_pid) = pids.lock().expect("pids").expect("recorded PIDs");
    assert!(pid_exists(child_pid), "child must be alive before cancel");
    assert!(
        pid_exists(grandchild_pid),
        "grandchild must be alive before cancel"
    );

    cancel.cancel();

    let result = tokio::time::timeout(Duration::from_secs(3), task)
        .await
        .expect("cancelled git push must terminate promptly")
        .expect("join task");
    let err = result.expect_err("cancelled push must return Err");
    assert_eq!(err.reason, GitFailureReason::Cancelled);

    // Direct child was synchronously reaped before `run` returned: neither alive nor zombie.
    assert!(
        !pid_exists(child_pid),
        "child pid {child_pid} must be reaped with no zombie left behind"
    );
    #[cfg(target_os = "linux")]
    assert!(
        !is_zombie(child_pid),
        "child pid {child_pid} must not be a zombie"
    );

    // Grandchild received SIGKILL via process group; allow init/subreaper a brief window to reap it.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while pid_exists(grandchild_pid) && tokio::time::Instant::now() < deadline {
        tokio::task::yield_now().await;
    }
    assert!(
        !pid_exists(grandchild_pid),
        "grandchild pid {grandchild_pid} in process group must also be terminated"
    );
}

#[tokio::test]
async fn push_cancellable_succeeds_to_local_bare_repo_when_uncancelled() {
    let dir = tempfile::tempdir().expect("tempdir");
    let bare = dir.path().join("origin.git");
    let work = dir.path().join("work");
    std::fs::create_dir_all(&bare).expect("bare");
    std::fs::create_dir_all(&work).expect("work");

    let git = Git::default();
    let run_ok = |cwd: &Path, args: &[&str]| {
        let git = git.clone();
        let cwd = cwd.to_path_buf();
        let args: Vec<String> = args.iter().map(|s| (*s).to_owned()).collect();
        async move {
            git.run("test.setup", &cwd, &args, GitOptions::default())
                .await
                .expect("git setup command")
        }
    };

    run_ok(&bare, &["init", "--bare", "-b", "main"]).await;
    run_ok(&work, &["init", "-b", "main"]).await;
    run_ok(&work, &["config", "user.name", "Test"]).await;
    run_ok(&work, &["config", "user.email", "test@example.com"]).await;
    std::fs::write(work.join("hello.txt"), "hello\n").expect("write");
    run_ok(&work, &["add", "hello.txt"]).await;
    run_ok(&work, &["commit", "-m", "initial"]).await;
    run_ok(&work, &["remote", "add", "origin", &bare.to_string_lossy()]).await;

    let cancel = CancellationToken::new();
    let mut req = GitPushRequest::new("origin", "HEAD:refs/heads/main");
    req.set_upstream = true;
    let out = git
        .push_cancellable(&work, req, cancel)
        .await
        .expect("uncancelled push should succeed");
    assert!(out.success());

    let remote_head = git
        .for_bare_repo(&bare)
        .stdout("test.verify", &bare, &["rev-parse", "refs/heads/main"])
        .await
        .expect("remote head");
    let local_head = git
        .stdout("test.verify", &work, &["rev-parse", "HEAD"])
        .await
        .expect("local head");
    assert_eq!(remote_head, local_head);
}
