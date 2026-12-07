use std::os::windows::io::{AsRawHandle, BorrowedHandle, FromRawHandle, OwnedHandle};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use goat2_engine_api::spawn_guard::NoConsoleWindow;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use windows_sys::Win32::Foundation::{WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows_sys::Win32::System::Threading::{
    OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
};

use super::{PenNode, ServiceStream, ServiceTarget, open_service};
use crate::pen::PenChannel;

const STUBBORN: &str = ":read\r\nset /p line=\r\ngoto read\r\n";

fn target() -> ServiceTarget {
    ServiceTarget {
        node_id: "bbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
        noise_pub: "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVU".into(),
    }
}

async fn open_fixture(folder: &Path, first: &str, body: &str) -> ServiceStream {
    let target = target();
    std::fs::write(folder.join("channel"), "release\n").unwrap();
    std::fs::write(
        folder.join("ready"),
        format!("pen-ready v1 {} {}\n", target.node_id, target.noise_pub),
    )
    .unwrap();
    let binary = folder.join("pen.cmd");
    std::fs::write(
        &binary,
        format!("@echo off\r\n{first}\r\ntype \"%~dp0ready\" 1>&2\r\n{body}"),
    )
    .unwrap();
    let node = PenNode {
        dir: folder.into(),
        channel: PenChannel::Release,
    };
    open_service(&node, &binary, &target, "goat2")
        .await
        .unwrap()
}

fn process_handle(stream: &ServiceStream) -> OwnedHandle {
    // SAFETY: the stream owns the live process handle for the duration of duplication.
    unsafe { BorrowedHandle::borrow_raw(stream.child.raw_handle().unwrap()) }
        .try_clone_to_owned()
        .unwrap()
}

fn assert_exited(handle: &OwnedHandle) {
    // SAFETY: the owned handle identifies only the fixture process, even if its PID is reused.
    let result = unsafe { WaitForSingleObject(handle.as_raw_handle(), 2000) };
    if result == WAIT_TIMEOUT {
        unsafe {
            TerminateProcess(handle.as_raw_handle(), 1);
            WaitForSingleObject(handle.as_raw_handle(), 5000);
        }
    }
    assert_eq!(result, WAIT_OBJECT_0, "ready pipe survived its owner");
}

#[tokio::test]
async fn repeated_ready_pipe_drops_reap_each_process() {
    let dir = tempfile::tempdir().unwrap();
    for _ in 0..3 {
        let stream = open_fixture(dir.path(), "", STUBBORN).await;
        let handle = process_handle(&stream);
        drop(stream);
        assert_exited(&handle);
    }
}

#[tokio::test]
async fn half_close_still_delivers_the_reply() {
    let dir = tempfile::tempdir().unwrap();
    let mut stream = open_fixture(
        dir.path(),
        "",
        "set /p line=\r\necho final reply\r\nexit /b 0\r\n",
    )
    .await;
    stream.shutdown().await.unwrap();
    let mut reply = String::new();
    stream.read_to_string(&mut reply).await.unwrap();
    assert_eq!(reply.trim(), "final reply");
    assert!(stream.wait().await.unwrap().success());
}

#[tokio::test]
async fn abrupt_owner_exit_reaps_its_pipe_only() {
    const FIXTURE: &str = "GOAT_TEST_PEN_PIPE_OWNER_DIR";
    if let Some(folder) = std::env::var_os(FIXTURE) {
        let folder = Path::new(&folder);
        // The pipe starts its descendant as its first command, before sending the ready line.
        let first = concat!(
            r#"start "" /b "%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -Command ""#,
            "$d=$env:GOAT_TEST_PEN_PIPE_OWNER_DIR; ",
            "[IO.File]::WriteAllText((Join-Path $d 'pid.tmp'),[string]$PID); ",
            "[IO.File]::Move((Join-Path $d 'pid.tmp'),(Join-Path $d 'descendant')); ",
            r#"[Threading.Thread]::Sleep(-1)""#
        );
        let stream = open_fixture(folder, first, STUBBORN).await;
        println!("owned-pipe={}", stream.child.id().unwrap());
        std::future::pending::<()>().await;
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let mut independent = open_fixture(other.path(), "", STUBBORN).await;
    let mut cmd = tokio::process::Command::new(std::env::current_exe().unwrap());
    goat2_engine_api::process::scrub_host_runtime_env(cmd.as_std_mut());
    cmd.no_console_window()
        .env(FIXTURE, dir.path())
        .args([
            "--exact",
            "pen::dial::windows_tests::abrupt_owner_exit_reaps_its_pipe_only",
            "--nocapture",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut owner = cmd.spawn().unwrap();
    let mut lines = BufReader::new(owner.stdout.take().unwrap()).lines();
    let pid: u32 = tokio::time::timeout(Duration::from_secs(15), async {
        while let Some(line) = lines.next_line().await.unwrap() {
            if let Some((_, number)) = line.split_once("owned-pipe=") {
                return number.trim().parse().unwrap();
            }
        }
        panic!("owner exited before its ready pipe");
    })
    .await
    .unwrap();
    let open_process = |pid| {
        // SAFETY: the fixture remains alive until we hold both handles and terminate its owner.
        let raw = unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, 0, pid) };
        assert!(!raw.is_null());
        unsafe { OwnedHandle::from_raw_handle(raw) }
    };
    let owned = open_process(pid);
    let pid_file = dir.path().join("descendant");
    let descendant = tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if let Ok(pid) = std::fs::read_to_string(&pid_file) {
                break open_process(pid.trim().parse().unwrap());
            }
            // discipline-allow: test-fixed-sleep bounded polling for the descendant's atomic PID marker
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    owner.kill().await.unwrap();
    assert_exited(&owned);
    assert_exited(&descendant);
    assert!(independent.child.try_wait().unwrap().is_none());
    let survivor = process_handle(&independent);
    drop(independent);
    assert_exited(&survivor);
}

#[tokio::test]
async fn cancelling_before_ready_releases_the_childs_file_handle() {
    use std::os::windows::fs::OpenOptionsExt;
    let folder = tempfile::tempdir().unwrap();
    let dir = folder.path().to_path_buf();
    let binary = dir.join("pen.cmd");
    let held = dir.join("held");
    let started = dir.join("started");
    std::fs::write(dir.join("channel"), "release\n").unwrap();
    // fd 9 stays open for the waiting batch subroutine; "started" is written after acquisition.
    std::fs::write(&binary, format!("@echo off\r\ncall :hold 9>\"%~dp0held\"\r\nexit /b\r\n:hold\r\necho ready>\"%~dp0started\"\r\n{STUBBORN}")).unwrap();
    let node = PenNode {
        dir,
        channel: PenChannel::Release,
    };
    let opener = tokio::spawn(async move {
        super::open_with_gate(
            &node,
            &binary,
            &target(),
            "goat2",
            Duration::from_secs(10),
            std::future::pending(),
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        while !started.exists() {
            // discipline-allow: test-fixed-sleep bounded polling of a child-owned marker or OS handle
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let exclusive = || {
        std::fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&held)
    };
    assert_eq!(exclusive().unwrap_err().raw_os_error(), Some(32));
    opener.abort();
    assert!(matches!(opener.await, Err(err) if err.is_cancelled()));
    tokio::time::timeout(Duration::from_secs(5), async {
        while exclusive().is_err() {
            // discipline-allow: test-fixed-sleep bounded polling of a child-owned marker or OS handle
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}
