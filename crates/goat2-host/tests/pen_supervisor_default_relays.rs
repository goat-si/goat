//! The host's Pen node starts with the channel's default relays (P0 2026-12-09: a fresh install never opened a relay
//! uplink and "Connect device" found no relay a phone may dial). The supervisor sets GOAT2_PEN_DEFAULT_RELAYS on its
//! `goat2-pen up`, which seeds an empty config.json with this build's relays (pen/internal/cli/startconfig.go).

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt as _;
#[cfg(unix)]
use std::sync::Arc;
#[cfg(unix)]
use std::time::Duration;

#[cfg(unix)]
use goat2_host::pen_supervisor::{PenSupervisor, RealProcessSpawner, SupervisorConfig};
use goat2_host_testkit as _;
#[cfg(unix)]
use goat2_mesh::pen::PenChannel;

#[cfg(unix)]
#[tokio::test]
async fn the_pen_node_starts_with_the_channels_default_relays() {
    let dir = tempfile::tempdir().unwrap();
    let calls = dir.path().join("calls");
    let fake = dir.path().join("goat2-pen");
    // Every call appends its arguments and the variable; the supervisor asks `version` before it starts `up`.
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\necho \"$* | $GOAT2_PEN_DEFAULT_RELAYS\" >> '{}'\n[ \"$1\" = up ] || exit 0\ntrap 'exit 0' TERM INT\nwhile true; do sleep 1; done\n",
            calls.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut cfg = SupervisorConfig::new(fake, dir.path().join("pen"), PenChannel::Release);
    cfg.graceful_stop_timeout = Duration::from_secs(2);
    let sup = PenSupervisor::start_with_spawner(cfg, Arc::new(RealProcessSpawner::pen()));
    let up_call = || {
        std::fs::read_to_string(&calls)
            .unwrap_or_default()
            .lines()
            .find(|l| l.starts_with("up "))
            .map(str::to_owned)
    };
    // Bounded wait for the child's proof that it started, before anything else.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let up = loop {
        if let Some(up) = up_call() {
            break up;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the fake goat2-pen never started as up"
        );
        // discipline-allow: test-fixed-sleep bounded poll for the fake child's proof (its call file), never a fixed wait
        tokio::time::sleep(Duration::from_millis(15)).await;
    };
    tokio::time::timeout(Duration::from_secs(5), sup.stop())
        .await
        .expect("supervisor stop completes within deadline");
    assert_eq!(up, "up --foreground --service --zero-relay-anonymous | 1");
}

/// Windows: a fake goat2-pen.cmd that records every call (its arguments and the variable) and, as `up`, blocks in a
/// `ping` grandchild, so a leak of the child or of what it started shows as a process that outlives the supervisor.
#[cfg(windows)]
mod windows {
    use std::path::{Path, PathBuf};
    use std::sync::Arc;
    use std::time::Duration;

    use goat2_host::pen_supervisor::{PenSupervisor, RealProcessSpawner, SupervisorConfig};
    use goat2_mesh::pen::PenChannel;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE, STILL_ACTIVE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
        TerminateProcess,
    };

    fn fake_pen(dir: &Path) -> PathBuf {
        let fake = dir.join("goat2-pen.cmd");
        std::fs::write(
            &fake,
            "@echo off\r\n>>\"%~dp0calls\" echo %* ^| %GOAT2_PEN_DEFAULT_RELAYS%\r\nif not \"%1\"==\"up\" exit /b 0\r\n:loop\r\nping -n 3600 127.0.0.1 >nul\r\ngoto loop\r\n",
        )
        .unwrap();
        fake
    }

    fn up_calls(calls: &Path) -> Vec<String> {
        std::fs::read_to_string(calls)
            .unwrap_or_default()
            .lines()
            .filter(|l| l.starts_with("up "))
            .map(|l| l.trim_end().to_owned())
            .collect()
    }

    /// Bounded poll (10 s) for the fake child's proof that it started, never a fixed wait.
    async fn until<T>(what: &str, mut ready: impl FnMut() -> Option<T>) -> T {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(v) = ready() {
                return v;
            }
            // discipline-allow: test-wall-clock bounds the wait for the fake child's proof, not a deadline under test
            assert!(tokio::time::Instant::now() < deadline, "{what}");
            // discipline-allow: test-fixed-sleep bounded poll for the fake child's proof, never a fixed wait
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn alive(pid: u32) -> bool {
        // SAFETY: a query-only handle, closed below.
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return false;
            }
            let mut code = 0u32;
            let ok = GetExitCodeProcess(h, &mut code);
            CloseHandle(h);
            ok != 0 && code == STILL_ACTIVE as u32
        }
    }

    /// Live child processes of `parent` with their executable names.
    fn children(parent: u32) -> Vec<(u32, String)> {
        let mut out = Vec::new();
        // SAFETY: a process snapshot read with a correctly sized entry, closed below.
        unsafe {
            let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            assert_ne!(snap, INVALID_HANDLE_VALUE);
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut ok = Process32FirstW(snap, &mut e);
            while ok != 0 {
                if e.th32ParentProcessID == parent {
                    let len = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(0);
                    out.push((
                        e.th32ProcessID,
                        String::from_utf16_lossy(&e.szExeFile[..len]),
                    ));
                }
                ok = Process32NextW(snap, &mut e);
            }
            CloseHandle(snap);
        }
        out
    }

    /// The supervised child and all its live children (conhost and the fake's ping), once ping runs.
    async fn tree(pid: u32) -> Vec<u32> {
        let kids = until(
            "the fake goat2-pen never started its ping grandchild",
            || {
                let kids: Vec<(u32, String)> = children(pid)
                    .into_iter()
                    .filter(|(p, _)| alive(*p))
                    .collect();
                kids.iter()
                    .any(|(_, exe)| exe.eq_ignore_ascii_case("ping.exe"))
                    .then_some(kids)
            },
        )
        .await;
        std::iter::once(pid)
            .chain(kids.into_iter().map(|(p, _)| p))
            .collect()
    }

    fn kill(pid: u32) {
        // SAFETY: terminates the supervised child this test started (a crash), handle closed below.
        unsafe {
            let h = OpenProcess(PROCESS_TERMINATE, 0, pid);
            assert!(!h.is_null(), "open the supervised child");
            assert_ne!(TerminateProcess(h, 9), 0);
            CloseHandle(h);
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_windows_pen_node_starts_with_the_channels_default_relays() {
        let dir = tempfile::tempdir().unwrap();
        let calls = dir.path().join("calls");
        let mut cfg = SupervisorConfig::new(
            fake_pen(dir.path()),
            dir.path().join("pen"),
            PenChannel::Release,
        );
        cfg.graceful_stop_timeout = Duration::from_secs(2);
        let sup = PenSupervisor::start_with_spawner(cfg, Arc::new(RealProcessSpawner::pen()));
        let up = until("the fake goat2-pen never started as up", || {
            up_calls(&calls).into_iter().next()
        })
        .await;
        tokio::time::timeout(Duration::from_secs(10), sup.stop())
            .await
            .expect("supervisor stop completes within deadline");
        assert_eq!(up, "up --foreground --service --zero-relay-anonymous | 1");
    }

    /// Start, a crash (the child killed from outside), the supervisor's restart, then stop: every goat2-pen it
    /// started and everything those started ends; no generation is left running.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn no_supervised_pen_process_outlives_a_crash_restart_and_stop() {
        let dir = tempfile::tempdir().unwrap();
        let calls = dir.path().join("calls");
        let mut cfg = SupervisorConfig::new(
            fake_pen(dir.path()),
            dir.path().join("pen"),
            PenChannel::Release,
        );
        cfg.initial_backoff = Duration::from_millis(50);
        cfg.max_backoff = Duration::from_millis(200);
        cfg.health_probe_interval = Duration::from_millis(50);
        cfg.graceful_stop_timeout = Duration::from_secs(2);
        let sup = PenSupervisor::start_with_spawner(cfg, Arc::new(RealProcessSpawner::pen()));

        let first = until("no first child", || sup.snapshot().pid).await;
        let first_tree = tree(first).await;
        kill(first);
        let second = until("the supervisor never restarted the crashed child", || {
            sup.snapshot().pid.filter(|p| *p != first)
        })
        .await;
        let second_tree = tree(second).await;
        until("the crashed child's grandchild outlived it", || {
            first_tree.iter().all(|p| !alive(*p)).then_some(())
        })
        .await;
        assert_eq!(up_calls(&calls).len(), 2, "one up per generation");

        tokio::time::timeout(Duration::from_secs(10), sup.stop())
            .await
            .expect("supervisor stop completes within deadline");
        let left: Vec<u32> = second_tree.iter().copied().filter(|p| alive(*p)).collect();
        assert!(
            left.is_empty(),
            "supervised processes left after stop: {left:?}"
        );
        assert_eq!(up_calls(&calls).len(), 2, "nothing started after stop");
    }
}
