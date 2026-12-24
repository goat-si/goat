use super::*;
use crate::cua::live_frames::shm_ring::write_test_ring;

fn advertised() -> Vec<String> {
    [TWO_LANE, SHM_RING].map(str::to_owned).to_vec()
}

#[test]
fn a_driver_that_advertises_nothing_is_asked_nothing_new() {
    let dir = tempfile::tempdir().unwrap();
    write_test_ring(dir.path(), 4, b"picture");
    // The same names without a version, or with another one, are not this contract.
    for names in [
        &[][..],
        &["two_lane", "shm_ring_8mib"],
        &["two_lane/2", "shm_ring_8mib/2"],
    ] {
        let names: Vec<String> = names.iter().map(|n| (*n).to_owned()).collect();
        let reads = WindowReads::new(&names, dir.path());
        assert!(!reads.two_lane && !reads.shm());
        assert_eq!(reads.ask(&json!({"include_screenshot": true})), None);
    }
}

#[test]
fn an_advertised_ring_without_its_file_stays_off() {
    let dir = tempfile::tempdir().unwrap();
    assert!(!WindowReads::new(&advertised(), dir.path()).shm());
}

#[test]
fn only_a_picture_is_asked_for_through_the_frame_file() {
    let dir = tempfile::tempdir().unwrap();
    write_test_ring(dir.path(), 4, b"picture");
    let reads = WindowReads::new(&advertised(), dir.path());
    let asked = reads.ask(&json!({"window_id": 2, "include_screenshot": true}));
    assert_eq!(
        asked,
        Some(json!({"window_id": 2, "include_screenshot": true, "frame_transport": "shm"}))
    );
    assert_eq!(reads.ask(&json!({"include_screenshot": false})), None);
    assert_eq!(reads.ask(&json!({"window_id": 2})), None);
}

#[cfg(unix)]
mod lanes {
    use super::super::super::{DaemonExchangeError, DaemonRequest, EmbeddedDaemonClient};
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;
    use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _};

    /// Answers every request on path, or reads it and hangs up. Counts the requests it read.
    fn serve(path: &str, answers: bool) -> Arc<AtomicUsize> {
        let listener = tokio::net::UnixListener::bind(path).unwrap();
        let seen = Arc::new(AtomicUsize::new(0));
        let count = seen.clone();
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let mut stream = tokio::io::BufReader::new(stream);
                let mut line = String::new();
                let _ = stream.read_line(&mut line).await;
                count.fetch_add(1, Ordering::SeqCst);
                if answers {
                    let _ = stream.get_mut().write_all(b"{\"ok\":true}\n").await;
                }
            }
        });
        seen
    }

    async fn send(two_lane: bool, dir: &std::path::Path) -> Result<bool, DaemonExchangeError> {
        let endpoint = dir.join("d.sock").to_str().unwrap().to_owned();
        let names: &[String] = if two_lane {
            &[TWO_LANE.to_owned()]
        } else {
            &[]
        };
        let (eof_tx, mut eof_rx) = tokio::sync::watch::channel(false);
        let (_abort_tx, mut abort_rx) = tokio::sync::watch::channel(false);
        let daemon = EmbeddedDaemonClient {
            endpoint,
            liveness_stdin: Default::default(),
            child: Default::default(),
            closed: Default::default(),
            eof_rx: eof_tx.subscribe(),
            eof_tx,
            reads: WindowReads::new(names, dir),
        };
        let request = DaemonRequest {
            method: "host_cursor_forget".into(),
            name: None,
            args: None,
            session_id: None,
            observation_origin: None,
        };
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        daemon
            .exchange_control(&request, deadline, &mut abort_rx, &mut eof_rx)
            .await
            .map(|r| r.ok)
    }

    #[tokio::test]
    async fn control_calls_use_their_own_socket_and_are_never_sent_twice() {
        for (two_lane, control, expected) in [
            (true, Some(true), (1, 0, true)),
            (true, None, (0, 1, true)),
            (false, Some(true), (0, 1, true)),
            // Read and then dropped: it may have run, so the data socket must not get it too.
            (true, Some(false), (1, 0, false)),
        ] {
            let dir = tempfile::Builder::new()
                .prefix("cua-lane-")
                .tempdir_in("/tmp")
                .unwrap();
            let endpoint = dir.path().join("d.sock").to_str().unwrap().to_owned();
            let data = serve(&endpoint, true);
            let ctl = control.map(|answers| serve(&control_endpoint(&endpoint), answers));
            let ok = send(two_lane, dir.path()).await.unwrap_or(false);
            let ctl = ctl.map_or(0, |c| c.load(Ordering::SeqCst));
            assert_eq!((ctl, data.load(Ordering::SeqCst), ok), expected);
        }
    }
}
