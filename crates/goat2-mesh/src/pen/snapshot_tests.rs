use super::super::home::{NodeError, PenChannel, PenNode};
use super::*;
use tokio::io::BufReader;

const M: &str = "mmmmmmmmmmmmmmmmmmmmmmmmmm";
const S: &str = "ssssssssssssssssssssssssss";

fn line(g: u64) -> String {
    format!(
        r#"{{"t":"snapshot","gen":{g},"mesh":"{M}","self":"{S}","members":[{{"nodeId":"{S}","signPub":"x","noisePub":"k","name":"a","user":"","hostKeys":[],"online":true}},{{"nodeId":"bbbbbbbbbbbbbbbbbbbbbbbbbb","noisePub":"k2","name":"b","future":1}}],"revoked":[],"relays":[{{"url":"https://r","uplink":"up"}}]}}"#
    )
}

#[test]
fn a_snapshot_reads_members_relays_and_a_missing_online_as_false() {
    let s = parse_snapshot(&line(7)).unwrap();
    assert_eq!(s.generation, 7);
    assert_eq!((s.mesh.as_str(), s.self_id.as_str()), (M, S));
    assert_eq!(s.members.len(), 2);
    assert!(s.members[0].online && !s.members[1].online);
    assert_eq!(
        s.relays,
        vec![SnapshotRelay {
            url: "https://r".into(),
            uplink: "up".into()
        }]
    );
    // a v1.2 node sends no relays
    let old = line(1).replace(r#","relays":[{"url":"https://r","uplink":"up"}]"#, "");
    assert!(parse_snapshot(&old).unwrap().relays.is_empty());
    for bad in [
        line(1).replace(M, "MESH"),
        line(1).replace("\"gen\":1", "\"gen\":-1"),
        line(1).replace("snapshot", "view"),
        "{".into(),
    ] {
        assert_eq!(parse_snapshot(&bad), None, "{bad}");
    }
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
async fn consecutive_generations_flow_and_a_gap_ends_the_watch_as_stale() {
    let (s, h) = node(vec![line(4), line(5), line(7)]).await;
    let (tx, mut rx) = mpsc::channel(16);
    let reason = run_watch(s, tx).await;
    assert_eq!(h.await.unwrap(), "{\"op\":\"watch.snapshot\"}\n");
    assert_eq!(rx.recv().await.unwrap().generation, 4);
    assert_eq!(rx.recv().await.unwrap().generation, 5);
    assert_eq!(rx.try_recv().ok(), None);
    assert_eq!(reason, WatchStale::Gap { after: 5, got: 7 });
}

#[tokio::test]
async fn a_refusal_a_bad_line_and_a_close_each_end_the_watch_with_their_reason() {
    let (s, _h) = node(vec![r#"{"error":"9 watchers"}"#.into()]).await;
    assert_eq!(
        run_watch(s, mpsc::channel(16).0).await,
        WatchStale::Refused("9 watchers".into())
    );
    let (s, _h) = node(vec!["{\"t\":\"snapshot\"}".into()]).await;
    assert_eq!(run_watch(s, mpsc::channel(16).0).await, WatchStale::Line);
    let (s, h) = node(vec![line(1)]).await;
    let (tx, _rx) = mpsc::channel(16);
    let w = tokio::spawn(run_watch(s, tx));
    h.await.unwrap(); // the node side drops its socket
    assert_eq!(w.await.unwrap(), WatchStale::Closed);
}

/// Lane D G1c (200 members): a consumer busy for a while (the host registering) used to lose the watch 16 lines
/// behind. Every snapshot is the whole state, so the reader keeps draining the node and hands the busy consumer the
/// queued ones and then only the newest; the watch never lags (this replaces v1's Lagged rule, review of 211cd9fa2b9).
#[tokio::test]
async fn a_busy_consumer_gets_the_newest_snapshot_and_the_watch_never_lags() {
    let (s, _h) = node((1..=40).map(line).collect()).await;
    let (tx, mut rx) = mpsc::channel(16);
    // nobody reads while the node sends 40 lines and then closes
    let w = tokio::spawn(run_watch(s, tx));
    while !w.is_finished() && rx.len() < 16 {
        tokio::task::yield_now().await;
    }
    let mut got = Vec::new();
    while let Some(snapshot) = rx.recv().await {
        got.push(snapshot.generation);
    }
    assert_eq!(
        w.await.unwrap(),
        WatchStale::Closed,
        "ended by the close, never Lagged"
    );
    assert_eq!(&got[..16], &(1..=16).collect::<Vec<_>>()[..]);
    assert_eq!(got.last(), Some(&40), "the newest arrives: {got:?}");
    assert!(got.windows(2).all(|p| p[0] < p[1]), "in order: {got:?}");
}

#[tokio::test]
async fn a_watch_on_the_other_channels_folder_is_refused_before_connecting() {
    let dir = std::env::temp_dir().join(format!(
        "goat2-mesh-snap-{}-{}",
        std::process::id(),
        rand::random::<u64>()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("channel"), "release\n").unwrap();
    let dev = PenNode {
        dir: dir.clone(),
        channel: PenChannel::Dev,
    };
    assert!(matches!(
        watch_snapshots(&dev).await.err(),
        Some(ControlError::Node(NodeError::OtherChannel { .. }))
    ));
    std::fs::remove_dir_all(&dir).unwrap();
}

fn sized(g: u64, len: usize) -> String {
    let l = line(g);
    let pad = len - 1 - l.len(); // the LF is the last byte
    l.replacen(
        "\"members\"",
        &format!("\"pad\":\"{}\",\"members\"", "x".repeat(pad - 9)),
        1,
    )
}

#[tokio::test]
async fn the_1_mib_cap_counts_the_lf() {
    let at = sized(1, SNAPSHOT_LINE_CAP);
    assert_eq!(at.len() + 1, SNAPSHOT_LINE_CAP);
    let (s, _h) = node(vec![at]).await;
    let (tx, mut rx) = mpsc::channel(16);
    assert_eq!(run_watch(s, tx).await, WatchStale::Closed);
    assert_eq!(rx.recv().await.unwrap().generation, 1);
    let (s, _h) = node(vec![sized(1, SNAPSHOT_LINE_CAP + 1)]).await;
    let (tx, mut rx) = mpsc::channel(16);
    assert_eq!(run_watch(s, tx).await, WatchStale::Line);
    assert!(rx.try_recv().is_err());
}

#[test]
fn entry_counts_and_text_lengths_hold_their_v1_limits() {
    let member = |i: usize| {
        format!(
            r#"{{"nodeId":"{}","noisePub":"k","name":"m"}}"#,
            format!("{i:a>26}").replace(|c: char| c.is_ascii_digit(), "b")
        )
    };
    let with = |n: usize| {
        let list = (0..n).map(member).collect::<Vec<_>>().join(",");
        format!(
            r#"{{"t":"snapshot","gen":1,"mesh":"{M}","self":"{S}","members":[{list}],"revoked":[]}}"#
        )
    };
    assert_eq!(parse_snapshot(&with(4096)).unwrap().members.len(), 4096);
    assert_eq!(parse_snapshot(&with(4097)), None);
    // 32 emoji are 64 UTF-16 units (v1's limit), 33 are 66
    let named =
        |n: usize| line(1).replace(r#""name":"a""#, &format!(r#""name":"{}""#, "😀".repeat(n)));
    assert!(parse_snapshot(&named(32)).is_some());
    assert_eq!(parse_snapshot(&named(33)), None);
}

#[cfg(unix)]
#[tokio::test]
async fn the_public_watch_delivers_ends_stale_on_close_and_closes_its_socket_when_dropped() {
    use tokio::net::UnixListener;
    // a short folder: a Unix socket path must fit in 104 bytes (macOS temp_dir is longer); removed below
    let dir = std::path::Path::new("/tmp").join(format!("g2w{}", rand::random::<u32>()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("channel"), "release\n").unwrap();
    let node_dir = PenNode {
        dir: dir.clone(),
        channel: PenChannel::Release,
    };
    let listener = UnixListener::bind(node_dir.socket_path()).unwrap();

    // 1: two snapshots, then the node closes: both arrive, then stale = Closed
    let mut w = watch_snapshots(&node_dir).await.unwrap();
    let (peer, _) = listener.accept().await.unwrap();
    let mut peer = BufReader::new(peer);
    let mut req = String::new();
    peer.read_line(&mut req).await.unwrap();
    assert_eq!(req, "{\"op\":\"watch.snapshot\"}\n");
    peer.get_mut()
        .write_all(format!("{}\n{}\n", line(1), line(2)).as_bytes())
        .await
        .unwrap();
    drop(peer);
    assert_eq!(w.snapshots.recv().await.unwrap().generation, 1);
    assert_eq!(w.snapshots.recv().await.unwrap().generation, 2);
    assert_eq!((&mut w.stale).await.unwrap(), WatchStale::Closed);

    // 2: dropping a live watch closes its socket, freeing the node's watcher place
    let w = watch_snapshots(&node_dir).await.unwrap();
    let (mut peer, _) = listener.accept().await.unwrap();
    let mut first = vec![0u8; 24];
    peer.read_exact(&mut first).await.unwrap();
    drop(w);
    let mut rest = Vec::new();
    let n = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        peer.read_to_end(&mut rest),
    )
    .await
    .expect("the watch socket closes when the watch is dropped")
    .unwrap();
    assert_eq!(n, 0);
    std::fs::remove_dir_all(&dir).unwrap();
}
