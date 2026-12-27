//! A replay batch never mixes a line that carries a secret marker with other lines (SN-H4a), so the marker
//! costs one uncompressed line and no longer the whole batch.

use super::replay_gap::{make_sized_item, read_replay};
use super::*;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;

use crate::ws::client_compression::{
    ClientWsZstdMode, contains_secret_marker, decode_binary_envelope,
};

fn batches(frames: &[Value]) -> Vec<&Value> {
    frames
        .iter()
        .filter(|f| f["type"] == "thread_event_batch")
        .collect()
}

fn seqs(batch: &Value) -> Vec<u64> {
    batch["lines"]
        .as_array()
        .unwrap()
        .iter()
        .map(|line| line["seq"].as_u64().unwrap())
        .collect()
}

fn append(host: &Fake, texts: impl Iterator<Item = String>) {
    let events = texts
        .enumerate()
        .map(|(n, text)| make_sized_item("r", &format!("i{n}"), text))
        .collect();
    host.store.append(&ThreadId::from("t"), events).unwrap();
}

/// Lines 2..=12 with a pairing code in lines 6 and 7 and at the end.
fn with_markers(n: usize) -> String {
    match n {
        4 | 5 | 10 => format!("Pair with goat2pen1_{}", "q".repeat(40)),
        _ => format!("Ordinary answer {n}: {}", "words and words ".repeat(40)),
    }
}

#[tokio::test]
async fn a_line_with_a_secret_marker_gets_its_own_batch() {
    let (_dir, host, url) = setup().await;
    append(&host, (0..11).map(with_markers));
    let mut ws = connect(&url).await;
    let frames = read_replay(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t","acceptBatches":true}),
    )
    .await;
    let batches = batches(&frames);
    let split: Vec<Vec<u64>> = batches.iter().map(|b| seqs(b)).collect();
    assert_eq!(
        split,
        [
            vec![1, 2, 3, 4, 5],
            vec![6],
            vec![7],
            vec![8, 9, 10, 11],
            vec![12]
        ]
    );
    for batch in batches {
        let marked = contains_secret_marker(&batch.to_string());
        assert_eq!(marked, matches!(seqs(batch)[0], 6 | 7 | 12), "{batch}");
    }
}

#[tokio::test]
async fn on_a_compressed_connection_only_the_marked_line_stays_plain_text() {
    let (_dir, host, url) = setup().await;
    append(&host, (0..11).map(with_markers));
    // A browser on another device: this computer's own window gets no compression.
    let mut request = format!("{url}?token=secret").into_client_request().unwrap();
    request
        .headers_mut()
        .insert("x-forwarded-for", "100.64.0.2".parse().unwrap());
    let mut ws = tokio_tungstenite::connect_async(request).await.unwrap().0;
    write(
        &mut ws,
        json!({"type":"transport_negotiate","reqId":"n","offer":["client_ws.zstd/1"]}),
    )
    .await;
    let mut asked = false;
    let (mut packed, mut plain) = (Vec::new(), Vec::new());
    loop {
        let message = tokio::time::timeout(Duration::from_secs(10), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let (text, compressed) = match message {
            ClientMessage::Binary(bytes) => (
                decode_binary_envelope(&bytes, ClientWsZstdMode::Raw, limits::HOST_FRAME_MAX_BYTES)
                    .unwrap(),
                true,
            ),
            other => (other.into_text().unwrap().to_string(), false),
        };
        let frame: Value = serde_json::from_str(&text).unwrap();
        match frame["type"].as_str().unwrap() {
            "transport_negotiated" => {
                assert_eq!(frame["granted"], json!(["client_ws.zstd/1"]));
                assert!(!std::mem::replace(&mut asked, true));
                write(
                    &mut ws,
                    json!({"type":"subscribe_thread","subId":"s","threadId":"t","acceptBatches":true}),
                )
                .await;
            }
            "thread_event_batch" if compressed => packed.extend(seqs(&frame)),
            "thread_event_batch" => plain.extend(seqs(&frame)),
            "thread_caught_up" => break,
            _ => {}
        }
    }
    assert_eq!(plain, [6, 7, 12], "a marked line is never compressed");
    assert_eq!(packed, [1, 2, 3, 4, 5, 8, 9, 10, 11]);
}

/// Without markers the batches are what they were, and the marker in a subscription id (which is on every
/// frame) splits nothing.
#[tokio::test]
async fn unmarked_lines_keep_their_batches() {
    let (_dir, host, url) = setup().await;
    append(&host, (0..150).map(|n| format!("line {n}")));
    let mut ws = connect(&url).await;
    for sub in ["s", "goat2pen1_sub"] {
        let frames = read_replay(
            &mut ws,
            json!({"type":"subscribe_thread","subId":sub,"threadId":"t","acceptBatches":true}),
        )
        .await;
        let sizes: Vec<usize> = batches(&frames).iter().map(|b| seqs(b).len()).collect();
        assert_eq!(sizes, [limits::REPLAY_BATCH_MAX_EVENTS, 151 - 128], "{sub}");
        write(&mut ws, json!({"type":"unsubscribe","subId":sub})).await;
    }
}

/// The limit on unconfirmed bytes (SN-H2a) is for phones: this machine's own window gets a long replay in one
/// go, with no extra pings, whether or not it answers any.
#[tokio::test]
async fn the_local_window_has_no_limit_on_unconfirmed_bytes() {
    let (_dir, host, url) = setup().await;
    append(&host, (0..40).map(|_| "x".repeat(16_000)));
    let mut ws = connect(&url).await;
    write(
        &mut ws,
        json!({"type":"subscribe_thread","subId":"s","threadId":"t","acceptBatches":true}),
    )
    .await;
    let mut bytes = 0;
    loop {
        let frame = read_with_pings(&mut ws).await;
        assert_ne!(frame["type"], "ping");
        bytes += frame.to_string().len();
        if frame["type"] == "thread_caught_up" {
            break;
        }
    }
    assert!(bytes > 600_000, "{bytes}");
}
