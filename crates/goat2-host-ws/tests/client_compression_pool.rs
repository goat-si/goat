//! Host RSS: the outbound `client_ws.zstd/1` encoder keeps a small bounded set of zstd
//! compression contexts for the whole process. Before, every runtime and blocking-pool thread
//! that ever compressed a frame kept two contexts (raw and dictionary) for the life of the
//! thread. One test in its own binary: the context count is process-wide.

use std::sync::{Arc, Barrier};

use goat2_contracts::limits;
use goat2_host_ws::ws::client_compression::{
    ClientWsZstdMode, decode_binary_envelope, encode_outbound, live_compressors,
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
    // threads do) while the count is read.
    let done = Arc::new(Barrier::new(THREADS + 1));
    let release = Arc::new(Barrier::new(THREADS + 1));
    let workers: Vec<_> = (0..THREADS)
        .map(|n| {
            let (done, release) = (done.clone(), release.clone());
            std::thread::spawn(move || {
                for mode in [ClientWsZstdMode::Raw, ClientWsZstdMode::Dict] {
                    let text = frame("vcs_diff", 4096 + n * 512);
                    let packed = encode_outbound(&text, mode).expect("a diff compresses");
                    let back = decode_binary_envelope(&packed, mode, limits::HOST_FRAME_MAX_BYTES)
                        .unwrap();
                    assert_eq!(back, text);
                }
                done.wait();
                release.wait();
            })
        })
        .collect();
    done.wait();
    let held = live_compressors() - baseline;
    release.wait();
    for w in workers {
        w.join().unwrap();
    }
    assert!(
        held <= 8,
        "{held} zstd contexts held by {THREADS} idle threads (at most 4 raw + 4 dictionary)"
    );

    // A frame that needs the full 8 MiB window is compressed and decodes, and its context is
    // not kept for later frames.
    let before = live_compressors();
    let big = frame("vcs_diff", 3 * 1024 * 1024);
    for mode in [ClientWsZstdMode::Raw, ClientWsZstdMode::Dict] {
        let packed = encode_outbound(&big, mode).expect("a large diff compresses");
        assert_eq!(
            decode_binary_envelope(&packed, mode, limits::HOST_FRAME_MAX_BYTES).unwrap(),
            big
        );
    }
    assert!(
        live_compressors() <= before,
        "a large-window context was kept: {} > {before}",
        live_compressors()
    );
}
