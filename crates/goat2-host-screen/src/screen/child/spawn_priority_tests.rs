use super::ScreenChild;

#[tokio::test]
async fn a_cell_runs_ten_below_the_spawning_thread_in_its_own_group() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("protocol-child");
    let body = "#!/bin/sh\necho '{\"t\":\"hello\",\"version\":1}'\nread boot\necho '{\"t\":\"ready\",\"version\":1}'\nread end\n";
    std::fs::write(&path, body).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut child = ScreenChild::spawn(&path).await.unwrap();
    let pid = child.child.id().unwrap() as libc::pid_t;
    // SAFETY: querying the live child and this thread does not change process state.
    let (group, priority, host) = unsafe {
        (
            libc::getpgid(pid),
            libc::getpriority(libc::PRIO_PROCESS, pid as libc::id_t),
            libc::getpriority(libc::PRIO_PROCESS, 0),
        )
    };
    child.kill().await;
    assert_eq!(group, pid);
    assert_eq!(priority, (host + 10).min(19).max(host));
}

/// macOS goes one step below 19, to 20, and nice stops there from wherever this test runs. The test above has to hold
/// there too.
#[cfg(target_os = "macos")]
#[test]
fn a_cell_starts_from_a_host_at_the_lowest_priority() {
    let above = "a_cell_runs_ten_below_the_spawning_thread_in_its_own_group";
    let mut lowest = std::process::Command::new("nice");
    lowest
        .args(["-n", "40"])
        .arg(std::env::current_exe().unwrap())
        .arg(above);
    let run = lowest.output().unwrap();
    let said = String::from_utf8_lossy(&run.stdout);
    assert!(run.status.success() && said.contains("1 passed"), "{said}");
}

thread_local! {
    static FORKS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

extern "C" fn count_fork() {
    FORKS.with(|forks| forks.set(forks.get() + 1));
}

/// How many times this thread has called `fork` since the counter was installed.
/// `pthread_atfork`'s prepare handler runs in the thread that forks, before the fork;
/// `posix_spawn` runs no handler (macOS: one syscall; glibc: a `CLONE_VFORK` clone that
/// skips them).
fn forks_on_this_thread() -> u64 {
    static INSTALL: std::sync::Once = std::sync::Once::new();
    INSTALL.call_once(|| {
        let prepare: unsafe extern "C" fn() = count_fork;
        // SAFETY: the handler only bumps a const-initialized thread local without a destructor.
        assert_eq!(
            unsafe { libc::pthread_atfork(Some(prepare), None, None) },
            0
        );
    });
    FORKS.with(std::cell::Cell::get)
}

/// std starts the real cell with `posix_spawn`. A `pre_exec` hook, and other `Command`
/// options such as `uid`, `gid` or `groups`, make std fork and exec instead, and on macOS
/// a fork can abort the child in `_notify_fork_child` (docs/backlog/P1.md). On Linux the
/// cell also gets piped stdin/stdout, /dev/null stderr and none of the host's close-on-exec
/// files.
#[tokio::test]
async fn the_real_cell_starts_without_fork() {
    let helper = crate::screen::test_support::ensure_helper();
    // Opened close-on-exec by std, before the spawn: the child must not hold it.
    #[cfg(target_os = "linux")]
    let held = tempfile::NamedTempFile::new().unwrap();
    let forks_before = forks_on_this_thread();
    let mut child = ScreenChild::spawn(&helper).await.unwrap();
    let forks = forks_on_this_thread() - forks_before;
    #[cfg(target_os = "linux")]
    let (stdio, open) = {
        let pid = child.child.id().unwrap();
        let target = |entry: std::path::PathBuf| {
            std::fs::read_link(entry).map_or_else(
                |error| format!("unreadable: {error}"),
                |path| path.to_string_lossy().into_owned(),
            )
        };
        let fds = std::path::PathBuf::from(format!("/proc/{pid}/fd"));
        let stdio = ["0", "1", "2"].map(|fd| target(fds.join(fd)));
        let open: Vec<String> = std::fs::read_dir(&fds)
            .unwrap()
            .map(|entry| target(entry.unwrap().path()))
            .collect();
        (stdio, open)
    };
    child.kill().await;
    assert_eq!(forks, 0, "std forked to start the screen cell");
    #[cfg(target_os = "linux")]
    {
        assert!(stdio[0].starts_with("pipe:"), "stdin: {}", stdio[0]);
        assert!(stdio[1].starts_with("pipe:"), "stdout: {}", stdio[1]);
        assert_eq!(stdio[2], "/dev/null", "stderr");
        let held = held.path().to_string_lossy().into_owned();
        assert!(!open.contains(&held), "the child inherited a host file");
    }
}
