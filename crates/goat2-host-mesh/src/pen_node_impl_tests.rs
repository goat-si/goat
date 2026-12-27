//! The `GOAT_PEN_IMPL=rust` guards of pen_node: no service refresh (D6), and the Windows logon task lookup of row 6 of
//! the supervisor precedence (pen/internal/cli/service_task.go:41-64, service.go:107).

use std::ffi::OsString;
use std::sync::Mutex;

use goat2_mesh::pen::{ImplSelection, PenChannel};

use super::*;

/// Go's taskName for these accounts; the hashes are the first 4 bytes of SHA-256 of the lowercased account.
#[test]
fn task_names_follow_go() {
    for (account, release) in [
        (r"DESKTOP-AB12\Jun Kim", "goat2-pen-jun-kim-f4a7d597"),
        (r"CORP\j.doe_2", "goat2-pen-j.doe_2-23aede06"),
        ("solo", "goat2-pen-solo-5364f2f2"),
        (r"MACHINE\User--Name!!", "goat2-pen-user--name--f0189cca"),
        ("PC\\\u{dc}n\u{ef}code", "goat2-pen--n-code-f974c99d"),
    ] {
        assert_eq!(
            task_name(PenChannel::Release, account),
            release,
            "{account}"
        );
        assert_eq!(
            task_name(PenChannel::Dev, account),
            release.replacen("goat2-pen-", "goat2-dev-pen-", 1),
            "{account}"
        );
    }
}

struct Schtasks {
    exists: bool,
    calls: Mutex<Vec<(String, Vec<OsString>)>>,
}

impl ServiceCommands for Schtasks {
    fn run<'a>(
        &'a self,
        program: &'a str,
        args: Vec<OsString>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, String>> + Send + 'a>>
    {
        self.calls.lock().unwrap().push((program.to_owned(), args));
        let exists = self.exists;
        Box::pin(async move {
            if exists {
                Ok(String::new())
            } else {
                Err("ERROR: The system cannot find the file specified.".into())
            }
        })
    }
}

#[tokio::test]
async fn the_task_lookup_queries_this_accounts_task_and_nothing_else() {
    for exists in [true, false] {
        let commands = Schtasks {
            exists,
            calls: Mutex::new(Vec::new()),
        };
        assert_eq!(
            windows_task_installed(PenChannel::Release, r"CORP\j.doe_2", &commands).await,
            exists
        );
        let calls = commands.calls.into_inner().unwrap();
        assert_eq!(
            calls,
            vec![(
                "schtasks".to_owned(),
                ["/Query", "/TN", "goat2-pen-j.doe_2-23aede06"]
                    .map(OsString::from)
                    .to_vec()
            )]
        );
    }
}

#[test]
fn phase4_service_refresh_is_allowed_for_both_go_and_rust() {
    assert_eq!(refresh_refused(&ImplSelection::GO), None);
    assert_eq!(
        refresh_refused(&ImplSelection::from_value(Some("other".as_ref()))),
        None
    );
    assert_eq!(refresh_refused(&ImplSelection::RUST), None);
}

#[cfg(unix)]
mod socket {
    use super::*;
    use goat2_mesh::pen::{IMPL_CHECK_LINE, IMPL_YIELD_LINE, PenChannel, PenImpl, PenNode};
    use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};
    use tokio::net::UnixListener;

    fn scratch() -> (tempfile::TempDir, PenNode) {
        let dir = tempfile::Builder::new()
            .prefix("pnode")
            .tempdir_in("/tmp")
            .unwrap();
        std::fs::write(dir.path().join("channel"), "release\n").unwrap();
        let node = PenNode {
            dir: dir.path().to_path_buf(),
            channel: PenChannel::Release,
        };
        (dir, node)
    }

    /// One connection: reads one line, answers §answer§ (raw), records everything until the client hangs up.
    fn daemon(node: &PenNode, answer: Vec<u8>) -> tokio::task::JoinHandle<Vec<u8>> {
        let listener = UnixListener::bind(node.socket_path()).unwrap();
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut r = BufReader::new(stream);
            let mut seen = Vec::new();
            r.read_until(b'\n', &mut seen).await.unwrap();
            let _ = r.get_mut().write_all(&answer).await;
            let _ = r.get_mut().shutdown().await;
            let _ = r.read_to_end(&mut seen).await;
            seen
        })
    }

    const T: Duration = Duration::from_secs(2);

    #[tokio::test]
    async fn the_default_probe_reads_go_and_tells_a_marked_rust_status() {
        let (_d, node) = scratch();
        let seen = daemon(
            &node,
            br#"{"nodeId":"n","version":"1.2.0","pid":9,"features":["service.dial/1"]}
"#
            .to_vec(),
        );
        let answer = probe_node(&node, PenImpl::Go, T).await;
        assert_eq!(
            answer,
            NodeAnswer::Go(NodeStatus {
                version: Some("1.2.0".into()),
                pid: Some(9),
                features: Some(vec!["service.dial/1".into()]),
            })
        );
        assert_eq!(
            seen.await.unwrap(),
            b"{\"op\":\"status\"}\n",
            "the request is today's, alone"
        );
        let (_d, node) = scratch();
        let _seen = daemon(
            &node,
            br#"{"impl":"rust","version":"pen dev","pid":5}
"#
            .to_vec(),
        );
        assert!(
            matches!(probe_node(&node, PenImpl::Go, T).await, NodeAnswer::Rust(s) if s.pid == Some(5))
        );
    }

    /// A Rust status over the 64 KiB cap is still a Rust daemon (no competing spawn); a Go one fails as before.
    #[tokio::test]
    async fn a_status_over_the_cap_is_rust_only_with_the_rust_prefix() {
        let filler = "x".repeat(70 * 1024);
        let (_d, node) = scratch();
        let _seen = daemon(
            &node,
            format!("{{\"impl\":\"rust\",\"sessions\":\"{filler}\"}}\n").into_bytes(),
        );
        assert!(matches!(
            probe_node(&node, PenImpl::Go, T).await,
            NodeAnswer::Rust(_)
        ));
        let (_d, node) = scratch();
        let _seen = daemon(
            &node,
            format!("{{\"nodeId\":\"n\",\"sessions\":\"{filler}\"}}\n").into_bytes(),
        );
        match probe_node(&node, PenImpl::Go, T).await {
            NodeAnswer::Unverified(e) => assert!(
                e.starts_with("control socket status reply invalid JSON"),
                "{e}"
            ),
            other => panic!("{other:?}"),
        }
    }

    #[tokio::test]
    async fn the_rust_probe_sends_a_go_daemon_only_the_check() {
        let (_d, node) = scratch();
        let seen = daemon(
            &node,
            b"{\"nodeId\":\"n\",\"version\":\"1.2.0\"}\n".to_vec(),
        );
        assert_eq!(
            probe_node(&node, PenImpl::Rust, T).await,
            NodeAnswer::Go(NodeStatus::default())
        );
        assert_eq!(seen.await.unwrap(), IMPL_CHECK_LINE);
        let (_d, node) = scratch();
        assert!(matches!(
            probe_node(&node, PenImpl::Rust, T).await,
            NodeAnswer::Absent(_)
        ));
        assert!(matches!(
            probe_node(&node, PenImpl::Go, T).await,
            NodeAnswer::Absent(_)
        ));
    }

    /// Review r2 finding 2: only a missing socket, a socket nothing accepts on, or a fresh folder (no record, no socket)
    /// is absence. A record of the other channel, an unreadable record or a socket file in a folder whose record went
    /// away prove nothing about the daemon there.
    #[tokio::test]
    async fn only_proven_absence_is_absent_on_both_paths() {
        for implementation in [PenImpl::Go, PenImpl::Rust] {
            // fresh: no record, no socket
            let dir = tempfile::Builder::new()
                .prefix("pnode")
                .tempdir_in("/tmp")
                .unwrap();
            let node = PenNode {
                dir: dir.path().to_path_buf(),
                channel: PenChannel::Release,
            };
            assert!(matches!(
                probe_node(&node, implementation, T).await,
                NodeAnswer::Absent(_)
            ));
            // a listener bound, then the record changed to the other channel
            let _l = UnixListener::bind(node.socket_path()).unwrap();
            std::fs::write(dir.path().join("channel"), "dev\n").unwrap();
            assert!(
                matches!(
                    probe_node(&node, implementation, T).await,
                    NodeAnswer::Unverified(_)
                ),
                "{implementation:?}"
            );
            // the record is a folder (unreadable as a record)
            std::fs::remove_file(dir.path().join("channel")).unwrap();
            std::fs::create_dir(dir.path().join("channel")).unwrap();
            assert!(
                matches!(
                    probe_node(&node, implementation, T).await,
                    NodeAnswer::Unverified(_)
                ),
                "{implementation:?}"
            );
            // no record but a socket file
            std::fs::remove_dir(dir.path().join("channel")).unwrap();
            assert!(
                matches!(
                    probe_node(&node, implementation, T).await,
                    NodeAnswer::Unverified(_)
                ),
                "{implementation:?}"
            );
            // review r3 P3: a socket path whose metadata cannot be read (a symlink loop) is not proof of absence
            drop(_l);
            std::fs::remove_file(node.socket_path()).unwrap();
            std::os::unix::fs::symlink(node.socket_path(), node.socket_path()).unwrap();
            assert!(
                matches!(
                    probe_node(&node, implementation, T).await,
                    NodeAnswer::Unverified(_)
                ),
                "{implementation:?}"
            );
            std::fs::remove_file(node.socket_path()).unwrap();
            let _l = UnixListener::bind(node.socket_path()).unwrap();
            // a record of this channel and a socket nothing accepts on (the listener is gone): absent
            drop(_l);
            std::fs::write(dir.path().join("channel"), "release\n").unwrap();
            assert!(
                matches!(
                    probe_node(&node, implementation, T).await,
                    NodeAnswer::Absent(_)
                ),
                "{implementation:?}"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_rust_probe_of_a_silent_socket_is_unverified() {
        let (_d, node) = scratch();
        let listener = UnixListener::bind(node.socket_path()).unwrap();
        let held = tokio::spawn(async move {
            let (s, _) = listener.accept().await.unwrap();
            let mut seen = Vec::new();
            let _ = BufReader::new(s).read_to_end(&mut seen).await;
            seen
        });
        assert!(matches!(
            probe_node(&node, PenImpl::Rust, Duration::from_secs(5)).await,
            NodeAnswer::Unverified(_)
        ));
        assert_eq!(held.await.unwrap(), IMPL_CHECK_LINE);
    }

    #[tokio::test]
    async fn yield_sends_impl_yield_alone_and_reads_its_answer() {
        let (_d, node) = scratch();
        let seen = daemon(&node, b"{\"t\":\"yielding\"}\n".to_vec());
        assert_eq!(yield_node(&node, T).await, Ok(()));
        assert_eq!(seen.await.unwrap(), IMPL_YIELD_LINE);
        // Go does not know it; a refusal or a close is an error, never a success
        for answer in [&b"{\"error\":\"unknown op \\\"impl.yield\\\"\"}\n"[..], b""] {
            let (_d, node) = scratch();
            let _seen = daemon(&node, answer.to_vec());
            assert!(yield_node(&node, T).await.is_err());
        }
    }
}

/// Row 1: §rust§ without its executable keeps Pen off and says so; the default never is, and an ignored value is said.
#[tokio::test]
async fn row1_rust_without_its_executable_keeps_pen_off() {
    let dir = tempfile::tempdir().unwrap();
    let d = goat2_host_diagnostics::HostDiagnostics::open(dir.path().to_path_buf(), "env".into())
        .unwrap();
    let start = impl_start_with(&ImplSelection::RUST, PenChannel::Release, Some(&d), |_| {
        None
    });
    assert!(start.pen_off);
    let snap = d
        .collect_snapshot(Default::default(), None, None, None, None)
        .await;
    let report = snap.pen_impl.unwrap();
    assert_eq!(report.selected, "rust");
    assert_eq!(
        report.problem,
        Some(goat2_mesh::pen::rust_binary_missing(PenChannel::Release))
    );

    let found = std::path::PathBuf::from("/x/goat2-pen-rust");
    let start = impl_start_with(&ImplSelection::RUST, PenChannel::Release, None, |_| {
        Some(found.clone())
    });
    assert!(!start.pen_off);
    // the default with no executable is not off here (no supervisor starts, as before), and reports nothing
    let d2 = goat2_host_diagnostics::HostDiagnostics::open(dir.path().to_path_buf(), "env".into())
        .unwrap();
    let start = impl_start_with(&ImplSelection::GO, PenChannel::Release, Some(&d2), |_| None);
    assert!(!start.pen_off);
    let snap = d2
        .collect_snapshot(Default::default(), None, None, None, None)
        .await;
    assert!(snap.pen_impl.is_none());
    let ignored = ImplSelection::from_value(Some("Rust".as_ref()));
    let start = impl_start_with(&ignored, PenChannel::Release, Some(&d2), |_| None);
    assert!(!start.pen_off);
    let snap = d2
        .collect_snapshot(Default::default(), None, None, None, None)
        .await;
    assert_eq!(snap.pen_impl.unwrap().ignored.as_deref(), Some("Rust"));
}

#[test]
fn only_this_channels_go_program_may_be_ended_for_a_rust_node() {
    for (image, release, dev) in [
        (
            r"C:\Users\jun\AppData\Local\GOAT\goat2-pen.exe",
            true,
            false,
        ),
        (r"C:\g\GOAT2-PEN.EXE", true, false),
        (r"C:\g\goat2-dev-pen.exe", false, true),
        (r"C:\g\goat2-pen-rust.exe", false, false),
        (r"C:\goat2-pen.exe\other.exe", false, false),
        (r"C:\g\goat2-pen", false, false),
        ("", false, false),
    ] {
        let image = Path::new(image);
        assert_eq!(
            is_go_program(PenChannel::Release, image),
            release,
            "{image:?}"
        );
        assert_eq!(is_go_program(PenChannel::Dev, image), dev, "{image:?}");
    }
}
