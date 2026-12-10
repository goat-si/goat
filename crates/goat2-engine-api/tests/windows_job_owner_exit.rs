//! A9 zero-orphan quit on Windows: when the process that owns a ProcessTree dies abruptly (the host crashed or
//! was killed, so no shutdown code ran), Windows closes its job handle and the kill-on-close job ends the child
//! and the grandchild the child started. The test binary plays all three roles (owner, child, leaf) by re-running
//! its ignored role test, so no shell and no quoting is involved.
#![cfg(windows)]

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
};

const ROLE: &str = "GOAT2_TEST_JOB_ROLE";
const OUT: &str = "GOAT2_TEST_JOB_OUT";
const ROLE_TEST: &str = "job_tree_role";

fn rerun(role: &str, out: &Path) -> Command {
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args([
        ROLE_TEST,
        "--exact",
        "--ignored",
        "--nocapture",
        "--test-threads=1",
    ])
    .env(ROLE, role)
    .env(OUT, out)
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::null());
    cmd
}

fn open(pid: u32) -> OwnedHandle {
    // SAFETY: OpenProcess has no pointer arguments; a non-null result is an owned handle.
    let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, 0, pid) };
    assert!(
        !raw.is_null(),
        "pid {pid} could not be opened: {}",
        std::io::Error::last_os_error()
    );
    unsafe { OwnedHandle::from_raw_handle(raw) }
}

fn exited_within(process: &OwnedHandle, wait: Duration) -> bool {
    // SAFETY: the handle is live and owned.
    match unsafe { WaitForSingleObject(process.as_raw_handle(), wait.as_millis() as u32) } {
        WAIT_OBJECT_0 => true,
        WAIT_TIMEOUT => false,
        other => panic!("WaitForSingleObject returned {other}"),
    }
}

/// Helper role run in the processes this test starts; it does nothing in a normal test run.
#[test]
#[ignore = "a role of owner_killed_abruptly_ends_its_whole_tree, run in its child processes"]
fn job_tree_role() {
    let out = PathBuf::from(std::env::var_os(OUT).expect("GOAT2_TEST_JOB_OUT"));
    match std::env::var(ROLE).as_deref() {
        Ok("owner") => {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .unwrap();
            runtime.block_on(async {
                let mut cmd = tokio::process::Command::from(rerun("child", &out));
                let (_child, _tree) =
                    goat2_engine_api::spawn_guard::ProcessTree::spawn(&mut cmd, |c| c.spawn())
                        .unwrap();
                std::fs::write(out.join("owner-ready"), b"").unwrap();
                // discipline-allow: test-fixed-sleep the owner only has to stay alive until the test kills it
                tokio::time::sleep(Duration::from_secs(120)).await;
            });
        }
        Ok("child") => {
            // Started by plain CreateProcess: only the job it inherits can end it.
            let mut leaf = rerun("leaf", &out).spawn().unwrap();
            let pids = format!("{} {}", std::process::id(), leaf.id());
            std::fs::write(out.join("pids.tmp"), pids).unwrap();
            std::fs::rename(out.join("pids.tmp"), out.join("pids")).unwrap();
            // Runs as long as the leaf (120 s) unless the job ends both first.
            let _ = leaf.wait();
        }
        // discipline-allow: test-fixed-sleep the leaf only has to stay alive until its job ends it
        Ok("leaf") => std::thread::sleep(Duration::from_secs(120)),
        other => panic!("unknown role {other:?}"),
    }
}

#[test]
fn owner_killed_abruptly_ends_its_whole_tree() {
    let dir = tempfile::tempdir().unwrap();
    let mut owner = rerun("owner", dir.path()).spawn().unwrap();
    // The child proves it started (and started the leaf) before anything is timed.
    let started = Instant::now();
    let pids = loop {
        if let Ok(text) = std::fs::read_to_string(dir.path().join("pids")) {
            break text;
        }
        if started.elapsed() > Duration::from_secs(30) || owner.try_wait().unwrap().is_some() {
            let _ = owner.kill();
            panic!("the owner's child never reported its pids");
        }
        // discipline-allow: test-fixed-sleep poll interval of the bounded wait for the child's start proof
        std::thread::sleep(Duration::from_millis(20));
    };
    let pids: Vec<u32> = pids.split(' ').map(|p| p.parse().unwrap()).collect();
    let tree: Vec<OwnedHandle> = pids.iter().map(|&pid| open(pid)).collect();
    for process in &tree {
        assert!(
            !exited_within(process, Duration::ZERO),
            "the tree runs before its owner dies"
        );
    }

    // TerminateProcess: no destructor, no shutdown path, exactly what a crash or a hard kill leaves.
    owner.kill().unwrap();
    owner.wait().unwrap();

    let ended: Vec<bool> = tree
        .iter()
        .map(|p| exited_within(p, Duration::from_secs(10)))
        .collect();
    if ended.iter().any(|e| !e) {
        for &pid in &pids {
            let _ = Command::new("taskkill")
                .args(["/F", "/PID", &pid.to_string()])
                .output();
        }
    }
    assert_eq!(
        ended,
        [true, true],
        "child {} and grandchild {} must end with their owner",
        pids[0],
        pids[1]
    );
}
