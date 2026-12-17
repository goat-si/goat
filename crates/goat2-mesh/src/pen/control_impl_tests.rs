//! The same-connection implementation check of `connect` and the typed `impl_unverified` refusal (Phase 0 blueprint,
//! "One implementation check, on the connection that carries the request" and "On the default path"). Fake daemons
//! answer as Go (status without `impl`, then close) or as Rust (`impl` first, then one more request line).

use super::*;
use tokio::io::{AsyncReadExt as _, DuplexStream};

const GO_STATUS: &str = r#"{"nodeId":"aaaaaaaaaaaaaaaaaaaaaaaaaa","version":"1.21.0","pid":42,"features":["service.dial/1"]}"#;
const RUST_STATUS: &str =
    r#"{"impl":"rust","version":"pen dev","pid":7,"features":["service.dial/1"]}"#;
const REFUSED: &str = r#"{"error":"pen impl: unverified client","code":"impl_unverified"}"#;

/// A fake daemon on the other end of a duplex: records every byte it gets until the client hangs up, answering each
/// request line with the next of `answers` (it closes after the last, as Go does after a one-shot op).
fn fake(answers: Vec<String>) -> (DuplexStream, tokio::task::JoinHandle<Vec<u8>>) {
    let (client, daemon) = tokio::io::duplex(1 << 20);
    let h = tokio::spawn(async move {
        let mut r = BufReader::new(daemon);
        let mut seen = Vec::new();
        for answer in answers {
            let mut line = Vec::new();
            if r.read_until(b'\n', &mut line).await.unwrap() == 0 {
                return seen;
            }
            seen.extend_from_slice(&line);
            r.get_mut().write_all(answer.as_bytes()).await.unwrap();
        }
        // after its last answer it closes its writing half and keeps recording until the client hangs up
        r.get_mut().shutdown().await.unwrap();
        r.read_to_end(&mut seen).await.unwrap();
        seen
    });
    (client, h)
}

#[tokio::test]
async fn a_rust_daemon_passes_and_the_request_follows_on_the_same_connection() {
    let (mut s, h) = fake(vec![
        format!("{RUST_STATUS}\n"),
        "{\"t\":\"counted\"}\n".into(),
    ]);
    let status = check_impl(&mut s, IMPL_CHECK_DEADLINE).await.unwrap();
    assert_eq!(
        status,
        NodeStatus {
            version: Some("pen dev".into()),
            pid: Some(7),
            features: Some(vec!["service.dial/1".into()]),
        }
    );
    s.write_all(b"{\"op\":\"x\"}\n").await.unwrap();
    let mut r = BufReader::new(s);
    let mut answer = String::new();
    r.read_line(&mut answer).await.unwrap();
    assert_eq!(answer, "{\"t\":\"counted\"}\n");
    drop(r);
    assert_eq!(
        h.await.unwrap(),
        [IMPL_CHECK_LINE, b"{\"op\":\"x\"}\n"].concat()
    );
}

#[tokio::test]
async fn a_go_daemon_is_a_mismatch_and_receives_only_the_check_line() {
    for go in [
        GO_STATUS.to_owned(),
        r#"{"impl":"go","nodeId":"x"}"#.to_owned(),
        "not json".into(),
    ] {
        let (mut s, h) = fake(vec![format!("{go}\n")]);
        let err = check_impl(&mut s, IMPL_CHECK_DEADLINE).await.unwrap_err();
        assert!(matches!(err, ControlError::ImplMismatch), "{go}: {err:?}");
        assert_eq!(err.to_string(), IMPL_MISMATCH_GO);
        drop(s);
        assert_eq!(h.await.unwrap(), IMPL_CHECK_LINE, "{go}");
    }
}

#[tokio::test]
async fn a_long_status_or_bytes_after_it_are_a_mismatch() {
    // over 64 KiB without its LF, even when it starts like a Rust status
    let long = format!(
        "{{\"impl\":\"rust\",\"x\":\"{}\"}}\n",
        "a".repeat(70 * 1024)
    );
    let (mut s, h) = fake(vec![long]);
    assert!(matches!(
        check_impl(&mut s, IMPL_CHECK_DEADLINE).await,
        Err(ControlError::ImplMismatch)
    ));
    drop(s);
    assert_eq!(h.await.unwrap(), IMPL_CHECK_LINE);
    // a Rust status followed by more bytes before any request: no Rust daemon does that
    let (mut s, _h) = fake(vec![format!("{RUST_STATUS}\n{{\"t\":\"x\"}}\n")]);
    assert!(matches!(
        check_impl(&mut s, IMPL_CHECK_DEADLINE).await,
        Err(ControlError::ImplMismatch)
    ));
    // a socket that ends inside the line
    let (mut s, _h) = fake(vec![r#"{"impl":"rust""#.into()]);
    assert!(matches!(
        check_impl(&mut s, IMPL_CHECK_DEADLINE).await,
        Err(ControlError::ImplMismatch)
    ));
    // a socket that ends before any answer
    let (mut s, _h) = fake(vec![String::new()]);
    assert!(matches!(
        check_impl(&mut s, IMPL_CHECK_DEADLINE).await,
        Err(ControlError::Unexpected(_))
    ));
}

#[tokio::test(start_paused = true)]
async fn no_answer_in_time_is_unverified() {
    let (mut client, mut daemon) = tokio::io::duplex(1 << 16);
    let err = check_impl(&mut client, IMPL_CHECK_DEADLINE)
        .await
        .unwrap_err();
    assert!(matches!(err, ControlError::ImplUnverified), "{err:?}");
    drop(client);
    let mut seen = Vec::new();
    daemon.read_to_end(&mut seen).await.unwrap();
    assert_eq!(seen, IMPL_CHECK_LINE);
}

fn key() -> ServiceKey {
    ServiceKey::random()
}

/// The default path sends the caller's request alone and turns a Rust daemon's refusal into a typed error.
#[tokio::test]
async fn the_default_path_sends_the_request_alone_and_types_the_refusal() {
    let (s, h) = fake(vec![format!("{REFUSED}\n")]);
    let err = register_on_as(s, "goat2", 4000, &key(), PenImpl::Go)
        .await
        .err()
        .unwrap();
    assert!(matches!(err, ControlError::ImplRefused), "{err:?}");
    let seen = String::from_utf8(h.await.unwrap()).unwrap();
    assert!(seen.starts_with("{\"op\":\"service.register\""), "{seen}");
    assert_eq!(seen.lines().count(), 1, "{seen}");

    let (s, _h) = fake(vec![format!("{REFUSED}\n")]);
    let deadline = Instant::now() + Duration::from_secs(1);
    let report = TrafficReport {
        node: "n".into(),
        relay: "r".into(),
        bytes_in: 1,
        bytes_out: 2,
    };
    assert!(matches!(
        report_on(s, &report, deadline).await,
        Err(ReportError::NotCounted(ControlError::ImplRefused))
    ));
    let (s, _h) = fake(vec![format!("{REFUSED}\n")]);
    assert!(matches!(
        set_direct_on(
            s,
            goat2_contracts::DirectMode::Off,
            Instant::now() + Duration::from_secs(5)
        )
        .await,
        Err(ControlError::ImplRefused)
    ));
}

/// A `t=registered` that carries the marker is refused on the default path (the registration is dropped with the
/// connection) and accepted on a verified Rust connection.
#[tokio::test]
async fn a_marked_registration_is_refused_by_default_and_taken_on_the_rust_path() {
    let registered = r#"{"impl":"rust","t":"registered","name":"goat2","port":4000,"id":"r1"}"#;
    let (s, _h) = fake(vec![format!("{registered}\n")]);
    assert!(matches!(
        register_on_as(s, "goat2", 4000, &key(), PenImpl::Go).await,
        Err(ControlError::ImplRefused)
    ));
    let (s, _h) = fake(vec![format!("{registered}\n")]);
    let reg = register_on_as(s, "goat2", 4000, &key(), PenImpl::Rust)
        .await
        .unwrap();
    assert_eq!(reg.id, "r1");
    // and a Go answer on the default path is today's
    let (s, _h) = fake(vec![
        r#"{"t":"registered","name":"goat2","port":4000,"id":"g1"}"#.to_owned() + "\n",
    ]);
    let reg = register_on_as(s, "goat2", 4000, &key(), PenImpl::Go)
        .await
        .unwrap();
    assert_eq!(reg.id, "g1");
}

/// Review r1 finding 4: a status whose LF lands past the cap in the last chunk, and bytes queued right after a line
/// that ends on a 4 KiB read boundary, are both refused.
#[tokio::test]
async fn the_cap_counts_the_lf_and_queued_bytes_after_a_chunk_boundary_are_a_mismatch() {
    // 65,559 bytes with the LF in the last chunk read
    let pad = 65_559 - r#"{"impl":"rust","x":""}"#.len() - 1;
    let long = format!("{{\"impl\":\"rust\",\"x\":\"{}\"}}\n", "a".repeat(pad));
    assert_eq!(long.len(), 65_559);
    let (mut s, _h) = fake(vec![long]);
    assert!(matches!(
        check_impl(&mut s, IMPL_CHECK_DEADLINE).await,
        Err(ControlError::ImplMismatch)
    ));
    // review r2: 65,537 bytes with the LF is one over Go's 64 KiB line limit (pen/internal/daemon/control.go)
    let pad = 65_537 - r#"{"impl":"rust","x":""}"#.len() - 1;
    let over = format!("{{\"impl\":\"rust\",\"x\":\"{}\"}}\n", "a".repeat(pad));
    assert_eq!(over.len(), 65_537);
    let (mut s, _h) = fake(vec![over, "{}\n".into()]);
    assert!(matches!(
        check_impl(&mut s, IMPL_CHECK_DEADLINE).await,
        Err(ControlError::ImplMismatch)
    ));
    // a line of exactly 64 KiB including its LF still passes
    let pad = 65_536 - r#"{"impl":"rust","x":""}"#.len() - 1;
    let max = format!("{{\"impl\":\"rust\",\"x\":\"{}\"}}\n", "a".repeat(pad));
    assert_eq!(max.len(), 65_536);
    // (the fake keeps the connection open for the request, as a Rust daemon does)
    let (mut s, _h) = fake(vec![max, "{}\n".into()]);
    assert!(check_impl(&mut s, IMPL_CHECK_DEADLINE).await.is_ok());
    // a status of exactly 4096 bytes, then more bytes queued before any request
    let pad = 4096 - r#"{"impl":"rust","x":""}"#.len() - 1;
    let edge = format!(
        "{{\"impl\":\"rust\",\"x\":\"{}\"}}\n{{\"t\":\"extra\"}}\n",
        "a".repeat(pad)
    );
    let (mut s, _h) = fake(vec![edge]);
    assert!(matches!(
        check_impl(&mut s, IMPL_CHECK_DEADLINE).await,
        Err(ControlError::ImplMismatch)
    ));
}

#[cfg(unix)]
mod socket {
    use super::super::super::home::PenChannel;
    use super::*;
    use tokio::net::UnixListener;

    fn scratch() -> (tempfile::TempDir, PenNode) {
        let dir = tempfile::Builder::new()
            .prefix("pimpl")
            .tempdir_in("/tmp")
            .unwrap();
        std::fs::write(dir.path().join("channel"), "release\n").unwrap();
        let node = PenNode {
            dir: dir.path().to_path_buf(),
            channel: PenChannel::Release,
        };
        (dir, node)
    }

    /// One fake daemon on the node's socket: answers each line of its one connection, then records the rest.
    fn serve(listener: UnixListener, answers: Vec<String>) -> tokio::task::JoinHandle<Vec<u8>> {
        tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            let mut r = BufReader::new(stream);
            let mut seen = Vec::new();
            for answer in answers {
                let mut line = Vec::new();
                if r.read_until(b'\n', &mut line).await.unwrap() == 0 {
                    return seen;
                }
                seen.extend_from_slice(&line);
                r.get_mut().write_all(answer.as_bytes()).await.unwrap();
            }
            r.get_mut().shutdown().await.unwrap();
            r.read_to_end(&mut seen).await.unwrap();
            seen
        })
    }

    #[tokio::test]
    async fn default_connect_sends_nothing_of_its_own() {
        let (_dir, node) = scratch();
        let h = serve(
            UnixListener::bind(node.socket_path()).unwrap(),
            vec![format!("{GO_STATUS}\n")],
        );
        let (mut s, status) = connect_with(&node, PenImpl::Go).await.unwrap();
        assert_eq!(status, None);
        s.write_all(b"{\"op\":\"status\"}\n").await.unwrap();
        let mut answer = String::new();
        BufReader::new(&mut s).read_line(&mut answer).await.unwrap();
        assert_eq!(answer.trim_end(), GO_STATUS);
        drop(s);
        assert_eq!(h.await.unwrap(), b"{\"op\":\"status\"}\n");
    }

    #[tokio::test]
    async fn rust_connect_to_a_go_daemon_sends_only_the_check() {
        let (_dir, node) = scratch();
        let h = serve(
            UnixListener::bind(node.socket_path()).unwrap(),
            vec![format!("{GO_STATUS}\n")],
        );
        let err = connect_with(&node, PenImpl::Rust).await.err().unwrap();
        assert!(matches!(err, ControlError::ImplMismatch), "{err:?}");
        assert_eq!(h.await.unwrap(), IMPL_CHECK_LINE);
    }

    /// The daemon that passed the check is replaced (its socket file removed and a newcomer bound at the same path)
    /// before the request goes out: the request reaches the daemon that passed, and the newcomer gets no connection.
    #[tokio::test]
    async fn a_daemon_replaced_after_the_check_never_sees_the_request() {
        let (_dir, node) = scratch();
        let first = serve(
            UnixListener::bind(node.socket_path()).unwrap(),
            vec![format!("{RUST_STATUS}\n"), "{\"t\":\"ok\"}\n".into()],
        );
        let (mut s, status) = connect_with(&node, PenImpl::Rust).await.unwrap();
        assert_eq!(status.unwrap().pid, Some(7));
        std::fs::remove_file(node.socket_path()).unwrap();
        let newcomer = UnixListener::bind(node.socket_path()).unwrap();
        s.write_all(b"{\"op\":\"service.register\"}\n")
            .await
            .unwrap();
        let mut answer = String::new();
        BufReader::new(&mut s).read_line(&mut answer).await.unwrap();
        assert_eq!(answer, "{\"t\":\"ok\"}\n");
        drop(s);
        assert_eq!(
            first.await.unwrap(),
            [IMPL_CHECK_LINE, b"{\"op\":\"service.register\"}\n"].concat()
        );
        // nothing is queued on the newcomer: a non-blocking accept finds no connection
        let std_listener = newcomer.into_std().unwrap();
        std_listener.set_nonblocking(true).unwrap();
        assert_eq!(
            std_listener.accept().err().map(|e| e.kind()),
            Some(std::io::ErrorKind::WouldBlock)
        );
    }

    #[tokio::test]
    async fn no_socket_is_no_node_on_both_paths() {
        let (_dir, node) = scratch();
        for implementation in [PenImpl::Go, PenImpl::Rust] {
            assert!(matches!(
                connect_with(&node, implementation).await,
                Err(ControlError::NoNode(_))
            ));
        }
    }
}
