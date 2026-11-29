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

#[tokio::test]
async fn a_reader_that_falls_16_lines_behind_ends_the_watch_as_lagged() {
    let (s, _h) = node((1..=20).map(line).collect()).await;
    let (tx, _rx) = mpsc::channel(16); // nobody reads
    assert_eq!(run_watch(s, tx).await, WatchStale::Lagged);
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
