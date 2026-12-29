//! Commands, downloads, receipts and messages of the managed installs.

use super::managed::numeric_compare;
use super::receipt::decode_receipt;
use super::*;
use tokio::io::AsyncWriteExt;

#[test]
fn uri_components_and_numeric_version_order() {
    assert_eq!(encode_uri_component("1.2.3+build"), "1.2.3%2Bbuild");
    let mut versions = vec!["1.10.0", "1.9.0", "1.2.0"];
    versions.sort_by(|a, b| numeric_compare(b, a));
    assert_eq!(versions, ["1.10.0", "1.9.0", "1.2.0"]);
}

/// Yields some output, then a read error.
#[derive(Default)]
struct FailingRead {
    sent: bool,
}
impl tokio::io::AsyncRead for FailingRead {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<io::Result<()>> {
        if self.sent {
            return std::task::Poll::Ready(Err(io::Error::other("read failed")));
        }
        self.sent = true;
        buf.put_slice(b"partial");
        std::task::Poll::Ready(Ok(()))
    }
}

/// A failed read of a command's output is a failure, never a truncated success (v1
/// AcpRegistrySupport.ts:742-758 fails the command when a stream fails; final review
/// finding 13).
#[tokio::test]
async fn command_output_read_errors_fail() {
    assert!(
        read_capped(&mut FailingRead::default(), 1024)
            .await
            .is_err()
    );
    assert!(read_tail(&mut FailingRead::default()).await.is_err());
}

/// A redirect the policy stops (here: away from HTTPS) is not a download: only a 2xx final
/// response is (v1 AcpRegistrySupport.ts:1313-1315 `filterStatusOk`; final review finding 6).
/// The failure must be the 302 itself: a connection that never reached the server fails here
/// at once instead of passing and then waiting forever for the server's accept.
#[tokio::test]
async fn a_stopped_redirect_is_not_a_download() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") {
            assert_eq!(socket.read(&mut byte).await.unwrap(), 1);
            head.push(byte[0]);
        }
        let body = "#!/bin/sh\n";
        let reply = format!(
            "HTTP/1.1 302 Found\r\nLocation: http://{addr}/agent\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        socket.write_all(reply.as_bytes()).await.unwrap();
    });
    let download = HttpsDownload::new().unwrap();
    let opened = http_stream(&download.client, &format!("http://{addr}/start")).await;
    let Err(error) = opened else {
        panic!("a 302 body was accepted as the download")
    };
    assert!(error.contains("302"), "{error}");
    server.await.unwrap();
}

#[test]
fn receipts_use_v1_field_names_and_bounds() {
    let r = PackageInstallReceipt {
        agent_id: "a".into(),
        agent_version: "1.0.0".into(),
        distribution: PackageKind::Uvx,
        package_spec: "a==1.0.0".into(),
        manager_path: "/bin/uv".into(),
        bin_directory: "/t/bin".into(),
        executable_path: "/t/bin/a".into(),
        package_root: None,
        package_version: Some("1.0.0".into()),
    };
    let text = serde_json::to_string(&r).unwrap();
    assert_eq!(
        text,
        r#"{"agentId":"a","agentVersion":"1.0.0","distribution":"uvx","packageSpec":"a==1.0.0","managerPath":"/bin/uv","binDirectory":"/t/bin","executablePath":"/t/bin/a","packageVersion":"1.0.0"}"#
    );
    assert_eq!(decode_receipt(&text), Some(r));
    assert!(decode_receipt(&text.replace("\"a\"", "\"../a\"")).is_none());
}

#[test]
fn package_manager_paths_must_be_one_absolute_line() {
    // An absolute folder on this OS (`/x/...` has no drive, so it is relative on Windows).
    let root = if cfg!(windows) { r"C:\x" } else { "/x" };
    assert_eq!(
        Installer::parse_package_manager_path("npm", &format!("\n{root}/lib/node_modules\r\n"))
            .unwrap(),
        PathBuf::from(format!("{root}/lib/node_modules"))
    );
    for bad in ["relative\n", "/a\n/b\n", ""] {
        assert_eq!(
            Installer::parse_package_manager_path("npm", bad)
                .unwrap_err()
                .detail,
            "ACP Registry package manager 'npm' returned an invalid global path."
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn run_command_reports_exit_tail_truncation_and_timeout() {
    let sh = |script: &str| vec!["-c".to_string(), script.to_string()];
    let out = run_command("/bin/sh", &sh("printf ok"), RunOptions::default())
        .await
        .unwrap();
    assert_eq!(out, "ok");
    let long = "x".repeat(1_500);
    let failed = run_command(
        "/bin/sh",
        &sh(&format!("printf '{long}END' >&2; exit 3")),
        RunOptions::default(),
    )
    .await
    .unwrap_err();
    assert_eq!(failed.reason, Reason::InstallFailed);
    let prefix = "ACP Registry install command '/bin/sh' exited with code 3: ";
    assert!(failed.detail.starts_with(prefix));
    assert_eq!(
        failed.detail.len() - prefix.len(),
        MAX_COMMAND_ERROR_TAIL_CHARS
    );
    assert!(failed.detail.ends_with("END"));
    let truncated = run_command(
        "/bin/sh",
        &sh("printf 0123456789"),
        RunOptions {
            max_stdout: 4,
            ..RunOptions::default()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(truncated.reason, Reason::ArchiveInvalid);
    assert_eq!(
        truncated.detail,
        "ACP Registry install command '/bin/sh' produced more output than expected."
    );
    let missing = run_command("/nonexistent/npm", &[], RunOptions::default())
        .await
        .unwrap_err();
    assert_eq!(
        missing.detail,
        "Could not run ACP Registry install command '/nonexistent/npm'."
    );
}

/// Round 7 part 6a.1: the lock timeout writes the home directory as ~.
#[test]
fn the_lock_timeout_hides_the_home_directory() {
    assert_eq!(
        lock_timeout_message(
            Path::new("/Users/alice/.goat2/acp/tools/a/1/darwin.lock"),
            &["/Users/alice".to_owned()]
        ),
        "Timed out waiting for ACP Registry install lock ~/.goat2/acp/tools/a/1/darwin.lock."
    );
}

/// Round 7 part 6a.2: when the install command is dropped (a timeout or a caller cancel), its
/// whole process group ends, the children npm or uv started included (v1 kills the detached
/// group on release, @effect/platform-node-shared NodeChildProcessSpawner.js:372,384,497).
/// The grandchild holds the write end of FIFO `held` and reports through FIFO `ready` once it
/// does; `held` reads to end of file only when it has died. The 10 s limit only bounds a hang.
#[cfg(unix)]
#[tokio::test]
async fn dropping_a_command_kills_its_process_group() {
    let dir = tempfile::tempdir().unwrap();
    let (ready, held) = (dir.path().join("ready"), dir.path().join("held"));
    for fifo in [&ready, &held] {
        let path = std::ffi::CString::new(fifo.display().to_string()).unwrap();
        // SAFETY: a valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(path.as_ptr(), 0o600) }, 0);
    }
    // The grandchild opens `held` for writing, then reports its pid on `ready` and sleeps.
    let script = format!(
        "sh -c 'exec 3>\"$1\"; echo $$ > \"$2\"; exec sleep 1000' sh '{}' '{}' & wait",
        held.display(),
        ready.display()
    );
    let run = tokio::spawn(async move {
        run_command(
            "/bin/sh",
            &["-c".to_string(), script],
            RunOptions {
                timeout: Some(Duration::from_secs(600)),
                ..RunOptions::default()
            },
        )
        .await
    });
    let reader = {
        let held = held.clone();
        tokio::task::spawn_blocking(move || std::fs::File::open(held).unwrap())
    };
    let said = tokio::task::spawn_blocking(move || std::fs::read_to_string(ready).unwrap())
        .await
        .unwrap();
    let pid: i32 = said.trim().parse().unwrap();
    let mut reader = reader.await.unwrap();
    run.abort();
    assert!(run.await.unwrap_err().is_cancelled());
    let gone = tokio::task::spawn_blocking(move || {
        let mut rest = Vec::new();
        std::io::Read::read_to_end(&mut reader, &mut rest).unwrap();
    });
    if tokio::time::timeout(Duration::from_secs(10), gone)
        .await
        .is_err()
    {
        // SAFETY: plain syscall; ends the grandchild so the blocked reader returns.
        unsafe { libc::kill(pid, libc::SIGKILL) };
        panic!("the grandchild {pid} kept running after the command was dropped");
    }
}

/// Round 7 part 6a.3: a command that keeps running past its timeout fails with the timeout
/// (`exec sleep` keeps it running; `read never` exited at once on the null stdin).
#[cfg(unix)]
#[tokio::test(start_paused = true)]
async fn run_command_timeout_reports_the_timeout() {
    let timed_out = run_command(
        "/bin/sh",
        &["-c".to_string(), "exec sleep 1000".to_string()],
        RunOptions {
            timeout: Some(PACKAGE_QUERY_TIMEOUT),
            ..RunOptions::default()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(
        timed_out.detail,
        "Timed out running ACP Registry install command '/bin/sh'."
    );
}

/// [read_clean_tail] with the host's home directories.
async fn read_tail<R: tokio::io::AsyncRead + Unpin>(reader: &mut R) -> io::Result<String> {
    read_clean_tail(reader, &crate::stderr::home_directories()).await
}
