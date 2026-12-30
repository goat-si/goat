use super::process::{GitProcess, run_clone};
use super::*;
use goat2_contracts::ProjectCloneInput;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

fn pinned_destination(root: &Path) -> (PathBuf, PinnedFolder) {
    let destination = root.join("dest");
    std::fs::create_dir(&destination).unwrap();
    let (folder, _) = PinnedFolder::open(&destination).unwrap();
    (destination, folder)
}

fn fake_git_options(git: PathBuf) -> CloneOptions {
    // No deadline: the fake exits by itself.
    CloneOptions {
        timeout: None,
        stall_timeout: None,
        git: Some(git),
        on_progress: None,
        stall_arm: None,
    }
}

/// git starts in the pinned folder even after its path was renamed and replaced, with the clone environment, its
/// own process group, /dev/null on stdin and stdout, and its stderr read back as the failure text (posix_spawn
/// with an fchdir action).
#[tokio::test]
async fn git_starts_in_the_pinned_folder_after_a_rename() {
    let dir = tempfile::tempdir().unwrap();
    let (destination, folder) = pinned_destination(dir.path());
    std::fs::rename(&destination, dir.path().join("moved")).unwrap();
    std::fs::create_dir(&destination).unwrap();
    let git = dir.path().join("fake-git");
    let script = "#!/bin/sh\n[ -c /dev/fd/0 ] && [ -c /dev/fd/1 ] && n=null-stdio\n\
        { echo \"$GIT_PROGRESS_DELAY $GIT_TERMINAL_PROMPT $LANGUAGE\"\necho $n\n\
        [ \"$(ps -o pgid= -p $$ | tr -d ' ')\" = $$ ] && echo own-group\necho \"$@\"; } > report\n\
        echo 'fatal: stub failure' >&2\nexit 1\n";
    std::fs::write(&git, script).unwrap();
    std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
    let options = fake_git_options(git);
    let claim = std::sync::Arc::new(Claim(u64::MAX));
    let mut process = GitProcess { child: None, claim };
    let failed = run_clone(
        &folder,
        "https://example.com/o/r.git",
        &options,
        &mut process,
        None,
    )
    .await
    .unwrap_err();
    assert_eq!(failed.detail, "fatal: stub failure");
    assert!(!destination.join("report").exists());
    let report = std::fs::read_to_string(dir.path().join("moved/report")).unwrap();
    assert_eq!(
        report,
        "0 0 C\nnull-stdio\nown-group\n-c protocol.ext.allow=never -c protocol.fd.allow=never clone \
         --progress -- https://example.com/o/r.git .\n"
    );
    let missing = CloneOptions {
        git: Some(dir.path().join("no-such-git")),
        ..options
    };
    let error = run_clone(
        &folder,
        "https://example.com/o/r.git",
        &missing,
        &mut process,
        None,
    )
    .await
    .unwrap_err();
    assert_eq!(error.reason, ProjectCloneFailureReason::GitUnavailable);
}

#[tokio::test]
async fn spawn_git_sets_non_interactive_askpass_and_gcm_env() {
    let dir = tempfile::tempdir().unwrap();
    let (destination, folder) = pinned_destination(dir.path());
    let git = dir.path().join("fake-git");
    let script = "#!/bin/sh\n\
        printf 'GCM=%s\\nGIT_ASKPASS=%s:%s\\nSSH_ASKPASS=%s:%s\\nSSH_ASKPASS_REQUIRE=%s\\nGIT_TERMINAL_PROMPT=%s\\n' \
        \"${GCM_INTERACTIVE:-<unset>}\" \
        \"${GIT_ASKPASS+set}\" \"${GIT_ASKPASS:-}\" \
        \"${SSH_ASKPASS+set}\" \"${SSH_ASKPASS:-}\" \
        \"${SSH_ASKPASS_REQUIRE:-<unset>}\" \
        \"${GIT_TERMINAL_PROMPT:-<unset>}\" > env.txt\n\
        exit 0\n";
    std::fs::write(&git, script).unwrap();
    std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
    let options = fake_git_options(git);
    let claim = std::sync::Arc::new(Claim(u64::MAX - 10));
    let mut process = GitProcess { child: None, claim };
    run_clone(
        &folder,
        "https://example.com/o/r.git",
        &options,
        &mut process,
        None,
    )
    .await
    .unwrap();
    let report = std::fs::read_to_string(destination.join("env.txt")).unwrap();
    assert_eq!(
        report,
        "GCM=never\nGIT_ASKPASS=set:\nSSH_ASKPASS=set:\nSSH_ASKPASS_REQUIRE=never\nGIT_TERMINAL_PROMPT=0\n"
    );
}

#[tokio::test]
async fn stalled_clone_aborts_kills_helpers_and_releases_claimed_permit() {
    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().join("clones");
    std::fs::create_dir_all(&parent).unwrap();
    let dest = parent.join("hung-app");
    let pid_file = dir.path().join("helper.pid");
    let stub = dir.path().join("git-stub");
    std::fs::write(
        &stub,
        format!(
            "#!/bin/sh\nsleep 30 &\necho $! > '{}'\necho 'Receiving objects:  10% (1/10)' >&2\nwait\n",
            pid_file.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();

    let args: ProjectCloneInput = serde_json::from_value(serde_json::json!({
        "remoteUrl": "https://example.invalid/o/r.git",
        "destinationPath": dest.display().to_string(),
    }))
    .unwrap();
    let permit = admit_clone(&args, None).unwrap();
    let (arm_tx, arm_rx) = tokio::sync::watch::channel(false);
    let options = CloneOptions {
        timeout: None,
        stall_timeout: Some(Duration::from_millis(150)),
        git: Some(stub),
        on_progress: None,
        stall_arm: Some(arm_rx),
    };
    let task = tokio::spawn(execute_admitted_clone(permit, options));

    // Wait (bounded, up to 10s) for fake git + background helper to prove startup before arming deadline.
    let mut waited = 0;
    while !pid_file.exists()
        || std::fs::read_to_string(&pid_file)
            .unwrap_or_default()
            .trim()
            .is_empty()
    {
        assert!(waited < 500, "fake git never started");
        // discipline-allow: test-fixed-sleep bounded poll (at most 500 x 20 ms) for the fake child's start proof
        tokio::time::sleep(Duration::from_millis(20)).await;
        waited += 1;
    }
    let helper: i32 = std::fs::read_to_string(&pid_file)
        .unwrap()
        .trim()
        .parse()
        .unwrap();

    // While running, the destination permit is held in CLAIMED.
    assert_eq!(
        admit_clone(&args, None).unwrap_err().reason,
        ProjectCloneFailureReason::CloneInProgress
    );

    // Arm the short stall deadline now that the child is running and silent.
    arm_tx.send_replace(true);
    let err = task.await.unwrap().unwrap_err();
    assert_eq!(err.reason, ProjectCloneFailureReason::Timeout);
    assert!(
        err.detail.contains("stalled"),
        "expected stall error detail, got: {}",
        err.detail
    );
    // Helper process group is killed before returning.
    // SAFETY: signal 0 only checks whether the process exists.
    assert_ne!(
        unsafe { libc::kill(helper, 0) },
        0,
        "stalled clone left a helper running"
    );
    // CLAIMED permit is released immediately once the stalled clone settles.
    let re_admitted = admit_clone(&args, None).expect("CLAIMED permit must be released");
    drop(re_admitted);
}

#[tokio::test]
async fn active_progress_resets_stall_timeout_and_completes() {
    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().join("clones");
    std::fs::create_dir_all(&parent).unwrap();
    let dest = parent.join("active-app");
    let started_file = dir.path().join("started");
    let tick1_file = dir.path().join("tick1");
    let tick2_file = dir.path().join("tick2");
    let finish_file = dir.path().join("finish");
    let stub = dir.path().join("git-stub");
    std::fs::write(
        &stub,
        format!(
            "#!/bin/sh\n\
             touch '{started}'\n\
             while [ ! -f '{tick1}' ]; do sleep 0.02; done\n\
             echo 'Receiving objects:  33% (1/3)' >&2\n\
             while [ ! -f '{tick2}' ]; do sleep 0.02; done\n\
             echo 'Receiving objects:  66% (2/3)' >&2\n\
             while [ ! -f '{finish}' ]; do sleep 0.02; done\n\
             echo 'Receiving objects: 100% (3/3), done.' >&2\n\
             exit 0\n",
            started = started_file.display(),
            tick1 = tick1_file.display(),
            tick2 = tick2_file.display(),
            finish = finish_file.display(),
        ),
    )
    .unwrap();
    std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();

    let args: ProjectCloneInput = serde_json::from_value(serde_json::json!({
        "remoteUrl": "https://example.invalid/o/r.git",
        "destinationPath": dest.display().to_string(),
    }))
    .unwrap();
    let permit = admit_clone(&args, None).unwrap();
    let (arm_tx, arm_rx) = tokio::sync::watch::channel(false);
    let (progress_tx, mut progress_rx) = tokio::sync::watch::channel(0u32);
    let options = CloneOptions {
        timeout: None,
        stall_timeout: Some(Duration::from_millis(600)),
        git: Some(stub),
        on_progress: Some(std::sync::Arc::new(move |_| {
            progress_tx.send_modify(|n| *n += 1);
        })),
        stall_arm: Some(arm_rx),
    };
    let task = tokio::spawn(execute_admitted_clone(permit, options));

    let mut waited = 0;
    while !started_file.exists() {
        assert!(waited < 500, "fake git never started");
        // discipline-allow: test-fixed-sleep bounded poll (at most 500 x 20 ms) for the fake child's start proof
        tokio::time::sleep(Duration::from_millis(20)).await;
        waited += 1;
    }
    arm_tx.send_replace(true);

    // Emit three progress pulses spaced 220ms apart (> 600ms total runtime, each gap < 600ms).
    for (expected, gate) in [(1, &tick1_file), (2, &tick2_file), (3, &finish_file)] {
        // discipline-allow: test-fixed-sleep paces activity ticks against the stall timer; nothing is read back after it
        tokio::time::sleep(Duration::from_millis(220)).await;
        std::fs::write(gate, "").unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            while *progress_rx.borrow_and_update() < expected {
                progress_rx.changed().await.unwrap();
            }
        })
        .await
        .expect("progress tick observed");
    }

    let result = task.await.unwrap().expect("active clone must not stall");
    assert_eq!(result.cwd.as_str(), dest.display().to_string());
}

/// R-FP-8a macos-nonatomic-cloexec-spawn-race: spawn_git takes the host's spawn lock (for its stderr pipe and for
/// the spawn), so on macOS (pipe + a separate FD_CLOEXEC) no other guarded spawn can inherit the pipe's write end
/// and git cannot inherit another site's half-made pipe. This shows spawn_git waits for the lock; it does not tell
/// the pipe's guard from the spawn's (both are visible in spawn_git).
#[test]
fn spawn_git_waits_for_the_spawn_lock() {
    let dir = tempfile::tempdir().unwrap();
    let (_, folder) = pinned_destination(dir.path());
    let git = dir.path().join("fake-git");
    std::fs::write(&git, "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();

    let (held_tx, held_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    let holder = std::thread::spawn(move || {
        goat2_engine_api::spawn_guard::spawn_locked(|| {
            held_tx.send(()).unwrap();
            let _ = release_rx.recv_timeout(Duration::from_secs(30));
        });
    });
    held_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("the holder takes the spawn lock");

    let (started_tx, started_rx) = std::sync::mpsc::channel();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let spawner = std::thread::spawn(move || {
        started_tx.send(()).unwrap();
        let mut attempts = 0u64;
        let result = loop {
            match folder.spawn_git(&git, &[]) {
                Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) && attempts < 10 => {
                    attempts += 1;
                    // discipline-allow: test-fixed-sleep bounded ETXTBSY retry backoff before a spawn, as run_clone does
                    std::thread::sleep(Duration::from_millis(20 * attempts));
                }
                other => break other,
            }
        };
        done_tx.send(result.map(|(child, _)| child.0)).unwrap();
    });
    // The spawner runs before the window is measured (bounded wait), so a late-scheduled thread cannot pass it.
    started_rx
        .recv_timeout(Duration::from_secs(10))
        .expect("the spawner thread starts");
    // While another thread holds the lock, spawn_git must not get past its pipe or its spawn.
    assert!(
        done_rx.recv_timeout(Duration::from_millis(500)).is_err(),
        "spawn_git made its pipe or spawned git while another thread held the spawn lock"
    );
    release_tx.send(()).unwrap();
    let pid = done_rx
        .recv_timeout(Duration::from_secs(30))
        .expect("spawn_git finishes once the lock is free")
        .expect("fake git starts");
    holder.join().unwrap();
    spawner.join().unwrap();
    let mut status = 0;
    // SAFETY: `pid` is our own unreaped child.
    assert_eq!(
        unsafe { libc::waitpid(pid as libc::pid_t, &mut status, 0) },
        pid as libc::pid_t
    );
}

/// R-FP-8a: on macOS posix_spawn runs git with POSIX_SPAWN_CLOEXEC_DEFAULT, so a descriptor another host thread
/// made without close-on-exec (or has not marked yet) never reaches git; only stdin, stdout and stderr do.
#[cfg(target_os = "macos")]
#[tokio::test]
async fn git_inherits_only_stdio_descriptors_on_macos() {
    let dir = tempfile::tempdir().unwrap();
    let (destination, folder) = pinned_destination(dir.path());
    let mut fds = [-1 as libc::c_int; 2];
    // SAFETY: `fds` is a valid 2-element array; plain pipe() leaves both ends inheritable on purpose.
    assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
    // Owned, so both ends close even when an assertion below fails. Another test's child may inherit them while
    // they are open; nothing reads the pipe, so that holds up no one.
    use std::os::fd::{AsRawFd as _, FromRawFd as _, OwnedFd};
    // SAFETY: pipe() just returned these two open descriptors and nothing else owns them.
    let (read_end, write_end) =
        unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
    let leaked = write_end.as_raw_fd();
    let git = dir.path().join("fake-git");
    let script = format!(
        "#!/bin/sh\nif [ -e /dev/fd/{leaked} ]; then echo inherited > report; else echo closed > report; fi\nexit 0\n"
    );
    std::fs::write(&git, script).unwrap();
    std::fs::set_permissions(&git, std::fs::Permissions::from_mode(0o755)).unwrap();
    let options = fake_git_options(git);
    let claim = std::sync::Arc::new(Claim(u64::MAX - 20));
    let mut process = GitProcess { child: None, claim };
    let _ = run_clone(
        &folder,
        "https://example.com/o/r.git",
        &options,
        &mut process,
        None,
    )
    .await;
    drop((read_end, write_end));
    let report = std::fs::read_to_string(destination.join("report")).unwrap();
    assert_eq!(report, "closed\n");
}
