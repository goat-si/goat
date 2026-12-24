use super::*;
use crate::cua::live_frames::shm_ring::write_test_ring;

fn advertised() -> Vec<String> {
    [TWO_LANE, SHM_RING, DSL_DIFF].map(str::to_owned).to_vec()
}

fn tree_request() -> Value {
    json!({"pid": 1, "window_id": 2, "include_accessibility_tree": true, "include_screenshot": false})
}

fn reply(state: Value) -> EnvelopeReply {
    EnvelopeReply {
        envelope: json!({"result": {"isError": false, "structuredContent": state}}),
        images: Vec::new(),
    }
}

fn base() -> Value {
    json!({"pid": 1, "window_id": 2, "snapshot_id": "s1", "tree_markdown": "a\nb\nc",
        "elements": [{"element_index": 0}, {"element_index": 1}]})
}

/// The reply a driver sends after line b became x and element 1 went away.
fn diff(change: impl FnOnce(&mut Value)) -> EnvelopeReply {
    let mut hash = Sha256::new();
    hash.update(b"a\nx\nc\0");
    hash.update(br#"[{"element_index":0}]"#);
    let sha: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    let mut state = json!({"pid": 1, "window_id": 2, "snapshot_id": "s2", "ax_dsl_diff": {
        "since": "s1", "sha256": sha,
        "lines": [{"at": 1, "remove": 1, "insert": ["x"]}],
        "elements": [{"at": 1, "remove": 1, "insert": []}],
    }});
    change(&mut state);
    reply(state)
}

fn remembering() -> (tempfile::TempDir, WindowReads) {
    let dir = tempfile::tempdir().unwrap();
    let reads = WindowReads::new(&advertised(), dir.path());
    reads.remember(&tree_request(), &reply(base()));
    (dir, reads)
}

#[test]
fn a_driver_that_advertises_nothing_is_asked_nothing_new() {
    let dir = tempfile::tempdir().unwrap();
    write_test_ring(dir.path(), 4, b"picture");
    let reads = WindowReads::new(&[], dir.path());
    assert!(!reads.two_lane && !reads.shm() && !reads.dsl_diff);
    reads.remember(&tree_request(), &reply(base()));
    assert_eq!(reads.ask(&tree_request(), false), None);
    assert_eq!(reads.ask(&json!({"include_screenshot": true}), false), None);
}

#[test]
fn an_advertised_ring_without_its_file_stays_off() {
    let dir = tempfile::tempdir().unwrap();
    assert!(!WindowReads::new(&advertised(), dir.path()).shm());
}

#[test]
fn a_difference_becomes_the_whole_tree() {
    let (_dir, reads) = remembering();
    let asked = reads.ask(&tree_request(), true).unwrap();
    assert_eq!(asked["since_snapshot_id"], "s1");
    let whole = reads.expand(&tree_request(), diff(|_| {})).unwrap();
    let state = &whole.envelope["result"]["structuredContent"];
    assert_eq!(state["tree_markdown"], "a\nx\nc");
    assert_eq!(state["elements"], json!([{"element_index": 0}]));
    assert_eq!(state["snapshot_id"], "s2");
    assert!(state.get("ax_dsl_diff").is_none());
}

#[test]
fn a_difference_that_does_not_fit_is_read_again() {
    let bad: [fn(&mut Value); 6] = [
        |s| s["ax_dsl_diff"]["since"] = json!("s0"),
        |s| s["ax_dsl_diff"]["sha256"] = json!("00"),
        |s| s["window_id"] = json!(3),
        |s| s["ax_dsl_diff"]["lines"][0]["at"] = json!(9),
        |s| s["ax_dsl_diff"]["lines"][0]["remove"] = json!(u64::MAX),
        |s| s["ax_dsl_diff"]["elements"] = json!("all"),
    ];
    for change in bad {
        let (_dir, reads) = remembering();
        assert!(reads.expand(&tree_request(), diff(change)).is_none());
        assert_eq!(
            reads.ask(&tree_request(), true),
            None,
            "the base is dropped"
        );
    }
}

#[test]
fn only_whole_trees_are_compared_with() {
    let (_dir, reads) = remembering();
    let mut searched = tree_request();
    searched["query"] = json!("Save");
    assert_eq!(reads.ask(&searched, true), None);
    let mut cut = base();
    cut["truncated"] = json!(true);
    reads.remember(&tree_request(), &reply(cut));
    assert_eq!(reads.ask(&tree_request(), true), None);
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
