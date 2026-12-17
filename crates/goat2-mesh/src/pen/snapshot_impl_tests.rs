//! The default-path marker check of `run_watch` (Phase 0 blueprint, "On the default path"): a frame that carries the
//! Rust marker ends a Go-selected watch before it is parsed or published; Go frames flow exactly as before.

use super::*;
use tokio::io::BufReader;

const M: &str = "mmmmmmmmmmmmmmmmmmmmmmmmmm";
const S: &str = "ssssssssssssssssssssssssss";

fn frame(g: u64, extra: &str) -> String {
    format!(
        r#"{{{extra}"t":"snapshot","gen":{g},"mesh":"{M}","self":"{S}","members":[{{"nodeId":"{S}","noisePub":"k","name":"impl","online":true}}],"revoked":[]}}"#
    )
}

async fn node(lines: Vec<String>) -> (tokio::io::DuplexStream, tokio::task::JoinHandle<String>) {
    let (a, b) = tokio::io::duplex(1 << 16);
    let h = tokio::spawn(async move {
        let mut r = BufReader::new(b);
        let mut req = String::new();
        r.read_line(&mut req).await.unwrap();
        for l in lines {
            r.get_mut()
                .write_all(format!("{l}\n").as_bytes())
                .await
                .unwrap();
        }
        req
    });
    (a, h)
}

#[tokio::test]
async fn a_marked_first_frame_ends_a_go_watch_unpublished() {
    for marker in [r#""impl":"rust","#, r#""impl":"zig","#, r#""impl":null,"#] {
        let (s, h) = node(vec![frame(1, marker)]).await;
        let (tx, mut rx) = mpsc::channel(16);
        assert_eq!(
            run_watch_as(s, tx, PenImpl::Go).await,
            WatchStale::ImplMismatch,
            "{marker}"
        );
        // the request is today's, alone
        assert_eq!(h.await.unwrap(), "{\"op\":\"watch.snapshot\"}\n");
        assert_eq!(rx.recv().await, None, "nothing was published");
    }
}

#[tokio::test]
async fn a_marked_frame_after_go_frames_ends_the_watch_and_only_the_go_frames_were_published() {
    let (s, _h) = node(vec![
        frame(1, ""),
        frame(2, ""),
        frame(3, r#""impl":"rust","#),
        frame(4, ""),
    ])
    .await;
    let (tx, mut rx) = mpsc::channel(16);
    assert_eq!(
        run_watch_as(s, tx, PenImpl::Go).await,
        WatchStale::ImplMismatch
    );
    assert_eq!(rx.recv().await.unwrap().generation, 1);
    assert_eq!(rx.recv().await.unwrap().generation, 2);
    assert_eq!(rx.recv().await, None);
}

/// A Go frame whose bytes hold "impl" (a member named so) and an explicit impl of go are not the marker.
#[tokio::test]
async fn go_frames_and_impl_go_flow_unchanged() {
    let (s, _h) = node(vec![frame(1, ""), frame(2, r#""impl":"go","#)]).await;
    let (tx, mut rx) = mpsc::channel(16);
    assert_eq!(run_watch_as(s, tx, PenImpl::Go).await, WatchStale::Closed);
    let first = rx.recv().await.unwrap();
    assert_eq!(first.members[0].name, "impl");
    assert_eq!(rx.recv().await.unwrap().generation, 2);
}

/// A Rust-selected watch runs on a verified connection, where every frame carries the marker: published as usual.
#[tokio::test]
async fn a_rust_watch_publishes_marked_frames() {
    let (s, _h) = node(vec![
        frame(1, r#""impl":"rust","#),
        frame(2, r#""impl":"rust","#),
    ])
    .await;
    let (tx, mut rx) = mpsc::channel(16);
    assert_eq!(run_watch_as(s, tx, PenImpl::Rust).await, WatchStale::Closed);
    assert_eq!(rx.recv().await.unwrap().generation, 1);
    assert_eq!(rx.recv().await.unwrap().generation, 2);
}

#[test]
fn the_raw_frame_check() {
    assert!(!frame_marked_rust(frame(1, "").as_bytes()));
    assert!(frame_marked_rust(frame(1, r#""impl":"rust","#).as_bytes()));
    assert!(!frame_marked_rust(frame(1, r#""impl":"go","#).as_bytes()));
    // a member's own "impl" key is not the frame's
    assert!(!frame_marked_rust(
        frame(1, "")
            .replace(r#""online":true"#, r#""impl":"rust""#)
            .as_bytes()
    ));
    assert!(!frame_marked_rust(b"{\"impl\""));
}
