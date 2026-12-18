//! Host RSS: the outbound `client_ws.zstd/1` encoder keeps a small bounded set of zstd
//! compression contexts for the whole process. Before, every runtime and blocking-pool thread
//! that ever compressed a frame kept two contexts (raw and dictionary) for the life of the
//! thread. One test in its own binary: the context count is process-wide.

use std::sync::mpsc;
use std::time::Duration;

use goat2_contracts::limits;
use goat2_host_testkit as _;
use goat2_host_ws::ws::client_compression::{
    ClientWsZstdMode, POOL_IDLE_MAX, decode_binary_envelope, encode_outbound, live_compressors,
};

fn frame(kind: &str, bytes: usize) -> String {
    serde_json::json!({
        "type": kind,
        "threadId": "t",
        "patch": "+a line of a diff that compresses well\n".repeat(bytes / 40 + 1),
    })
    .to_string()
}

#[test]
fn compressors_are_bounded_whatever_the_number_of_threads() {
    const THREADS: usize = 24;
    let baseline = live_compressors();
    // Every thread compresses in both modes, then stays alive (as runtime and blocking-pool
    // threads do) while the count is read. Channels, not barriers: a worker that fails drops its
    // sender and the test fails instead of hanging.
    let (done_tx, done) = mpsc::channel::<()>();
    let mut releases = Vec::new();
    let workers: Vec<_> = (0..THREADS)
        .map(|n| {
            let done_tx = done_tx.clone();
            let (release_tx, release) = mpsc::channel::<()>();
            releases.push(release_tx);
            std::thread::spawn(move || {
                for mode in [ClientWsZstdMode::Raw, ClientWsZstdMode::Dict] {
                    let text = frame("vcs_diff", 4096 + n * 512);
                    let packed = encode_outbound(&text, mode).expect("a diff compresses");
                    let back = decode_binary_envelope(&packed, mode, limits::HOST_FRAME_MAX_BYTES)
                        .unwrap();
                    assert_eq!(back, text);
                }
                done_tx.send(()).unwrap();
                let _ = release.recv_timeout(Duration::from_secs(60));
            })
        })
        .collect();
    drop(done_tx);
    for _ in 0..THREADS {
        done.recv_timeout(Duration::from_secs(60))
            .expect("every worker compressed its frames");
    }
    let held = live_compressors() - baseline;
    drop(releases);
    for w in workers {
        w.join().unwrap();
    }
    assert!(
        held <= 2 * POOL_IDLE_MAX,
        "{held} zstd contexts held by {THREADS} idle threads (at most {POOL_IDLE_MAX} raw + {POOL_IDLE_MAX} dictionary)"
    );

    // A frame over 4 MiB needs the full 8 MiB window (log 23): it compresses and decodes, and the
    // context it used (an idle one: each pool kept at least one above) is dropped instead of
    // going back to the pool.
    let big = frame("vcs_diff", 5 * 1024 * 1024);
    assert!(big.len() > 4 * 1024 * 1024 && big.len() <= limits::HOST_FRAME_MAX_BYTES);
    let before = live_compressors();
    for mode in [ClientWsZstdMode::Raw, ClientWsZstdMode::Dict] {
        let packed = encode_outbound(&big, mode).expect("a large diff compresses");
        assert_eq!(
            decode_binary_envelope(&packed, mode, limits::HOST_FRAME_MAX_BYTES).unwrap(),
            big
        );
    }
    assert_eq!(
        live_compressors(),
        before - 2,
        "each large-window context was dropped, not pooled"
    );
}
