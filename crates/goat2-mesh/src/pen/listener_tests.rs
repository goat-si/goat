use std::time::Duration;

use hmac::{Hmac, Mac as _};
use sha2::Sha256;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader};

use super::*;
use crate::pen::{PenChannel, ServiceClient, ServiceFrom, ServiceKey, decode_key32, encode_key32};

const MESH: &str = "mmmmmmmmmmmmmmmmmmmmmmmmmm";
const SELF: &str = "ssssssssssssssssssssssssss";
const KEY_PUB: &str = "REREREREREREREREREREREREREREREREREREREREREQ";

fn pin() -> DeliveryPin {
    DeliveryPin {
        channel: PenChannel::Release,
        key: ServiceKey::from_bytes([7; 32]),
        name: "goat2".into(),
        mesh: MESH.into(),
        self_id: SELF.into(),
    }
}

/// The node's side of one delivery for caller `node` (26 lowercase letters): returns the connection
/// after line 3, or None when the program closed it first.
async fn deliver(port: u16, node: &str) -> Option<BufReader<TcpStream>> {
    deliver_hook(port, node, || {}).await
}

/// As deliver, running `between` after line 2 arrived and before line 3 is written.
async fn deliver_hook(
    port: u16,
    node: &str,
    between: impl FnOnce(),
) -> Option<BufReader<TcpStream>> {
    let from = format!(
        r#""caller":{{"nodeId":"{node}","signPub":"{KEY_PUB}","noisePub":"{KEY_PUB}","name":"n1"}}"#
    );
    deliver_from(port, &from, between).await
}

/// One delivery whose line 3 names `from` (one of the three identity forms, as JSON members).
async fn deliver_from(
    port: u16,
    from: &str,
    between: impl FnOnce(),
) -> Option<BufReader<TcpStream>> {
    let mut s = BufReader::new(TcpStream::connect(("127.0.0.1", port)).await.unwrap());
    let nd = [9u8; 32];
    s.get_mut()
        .write_all(format!("PENSVC/1 {}\n", encode_key32(&nd)).as_bytes())
        .await
        .ok()?;
    let mut line2 = String::new();
    if s.read_line(&mut line2).await.ok()? == 0 {
        return None;
    }
    let ng = decode_key32(&line2[..43]).unwrap();
    between();
    let j = format!(r#"{{"v":1,"mesh":"{MESH}","self":"{SELF}",{from},"stream":"goat2"}}"#);
    let mut h = <Hmac<Sha256>>::new_from_slice(&[7; 32]).unwrap();
    for p in [b"goat2-pen-svc/1 pen".as_slice(), &nd, &ng, j.as_bytes()] {
        h.update(p);
    }
    let b: [u8; 32] = h.finalize().into_bytes().into();
    s.get_mut()
        .write_all(format!("{j} {}\n", encode_key32(&b)).as_bytes())
        .await
        .ok()?;
    Some(s)
}

async fn closed(s: &mut BufReader<TcpStream>) -> bool {
    let mut b = [0u8; 1];
    matches!(
        tokio::time::timeout(Duration::from_secs(2), s.read(&mut b)).await,
        Ok(Ok(0)) | Ok(Err(_))
    )
}

fn node(c: char) -> String {
    std::iter::repeat_n(c, 26).collect()
}

#[tokio::test]
async fn a_proved_delivery_arrives_with_its_caller_and_frees_its_place_when_dropped() {
    let (_pin_tx, pin_rx) = watch::channel(pin());
    let limits = Limits {
        handshakes: 4,
        per_node: 1,
        total: 4,
    };
    let mut l = listen_with(pin_rx, limits).await.unwrap();
    let _a = deliver(l.port, &node('a')).await.unwrap();
    let d = l.deliveries.recv().await.unwrap();
    assert_eq!(d.identity.caller().unwrap().node_id, node('a'));
    // a second live connection from the same node is over its cap: closed at once
    let mut over = deliver(l.port, &node('a')).await.unwrap();
    assert!(closed(&mut over).await);
    drop(d);
    let _again = deliver(l.port, &node('a')).await.unwrap();
    assert_eq!(
        l.deliveries
            .recv()
            .await
            .unwrap()
            .identity
            .caller()
            .unwrap()
            .node_id,
        node('a')
    );
}

/// A listed phone's delivery (the client form of line 3) arrives as a client, never as a member, and counts under
/// its own cap: a client id is 26 base32 characters like a node id, yet a live member with the same characters
/// takes no place from it (R-D phone design, slice 1).
#[tokio::test]
async fn a_client_delivery_arrives_as_a_client_under_its_own_cap() {
    let (_pin_tx, pin_rx) = watch::channel(pin());
    let limits = Limits {
        handshakes: 4,
        per_node: 1,
        total: 4,
    };
    let mut l = listen_with(pin_rx, limits).await.unwrap();
    let _member = deliver(l.port, &node('a')).await.unwrap();
    let m = l.deliveries.recv().await.unwrap();
    assert!(m.identity.caller().is_some());
    let client = format!(
        r#""client":{{"id":"{}","noisePub":"{KEY_PUB}"}}"#,
        node('a')
    );
    let _phone = deliver_from(l.port, &client, || {}).await.unwrap();
    let d = l.deliveries.recv().await.unwrap();
    assert_eq!(
        d.identity.from,
        ServiceFrom::Client(ServiceClient {
            id: node('a'),
            noise_pub: KEY_PUB.into(),
            account_verified: false,
        })
    );
    assert_eq!(d.identity.caller(), None);
    // the same phone's second live stream is over its own cap
    let mut over = deliver_from(l.port, &client, || {}).await.unwrap();
    assert!(closed(&mut over).await);
    // a delivery nobody serves (the host drops a client or pairing delivery until the phone router exists) frees
    // its place at once: the phone's next stream is admitted (lane E on cfc2dd0d01)
    drop(d);
    let _again = deliver_from(l.port, &client, || {}).await.unwrap();
    let again = l.deliveries.recv().await.unwrap();
    assert!(matches!(again.identity.from, ServiceFrom::Client(_)));
}

#[tokio::test]
async fn the_total_cap_holds_across_callers() {
    let (_pin_tx, pin_rx) = watch::channel(pin());
    let limits = Limits {
        handshakes: 4,
        per_node: 2,
        total: 2,
    };
    let mut l = listen_with(pin_rx, limits).await.unwrap();
    let _a = deliver(l.port, &node('a')).await.unwrap();
    let _b = deliver(l.port, &node('b')).await.unwrap();
    let held = [
        l.deliveries.recv().await.unwrap(),
        l.deliveries.recv().await.unwrap(),
    ];
    let mut over = deliver(l.port, &node('c')).await.unwrap();
    assert!(closed(&mut over).await);
    drop(held);
}

#[tokio::test]
async fn a_connection_past_the_handshake_cap_is_closed_at_accept() {
    let (_pin_tx, pin_rx) = watch::channel(pin());
    let limits = Limits {
        handshakes: 2,
        per_node: 4,
        total: 4,
    };
    let l = listen_with(pin_rx, limits).await.unwrap();
    // two silent nodes hold both handshake places (no line 1 yet); accepts come off the backlog in order,
    // so the third is accepted after both
    let mut waiting = Vec::new();
    for _ in 0..2 {
        waiting.push(BufReader::new(
            TcpStream::connect(("127.0.0.1", l.port)).await.unwrap(),
        ));
    }
    let mut third = BufReader::new(TcpStream::connect(("127.0.0.1", l.port)).await.unwrap());
    assert!(closed(&mut third).await);
    for w in &mut waiting {
        let mut b = [0u8; 1];
        assert!(
            tokio::time::timeout(Duration::from_millis(50), w.read(&mut b))
                .await
                .is_err(),
            "still open"
        );
    }
}

#[tokio::test]
async fn a_wrong_proof_or_another_mesh_never_becomes_a_delivery() {
    let (pin_tx, pin_rx) = watch::channel(pin());
    let mut l = listen_with(pin_rx, LIMITS).await.unwrap();
    // the host followed its node into another mesh: the old mesh's line 3 is refused
    pin_tx.send_modify(|p| p.mesh = node('z'));
    let mut s = deliver(l.port, &node('a')).await.unwrap();
    assert!(closed(&mut s).await);
    assert!(l.deliveries.try_recv().is_err());
}

#[tokio::test]
async fn a_stream_moved_out_of_its_delivery_keeps_its_place_until_the_connection_drops() {
    let (_pin_tx, pin_rx) = watch::channel(pin());
    let limits = Limits {
        handshakes: 4,
        per_node: 1,
        total: 4,
    };
    let mut l = listen_with(pin_rx, limits).await.unwrap();
    let _a = deliver(l.port, &node('a')).await.unwrap();
    let Delivery { stream, .. } = l.deliveries.recv().await.unwrap(); // identity and rest dropped here
    let handed_off = tokio::spawn(async move { stream });
    let stream = handed_off.await.unwrap();
    let mut over = deliver(l.port, &node('a')).await.unwrap();
    assert!(
        closed(&mut over).await,
        "the moved stream still holds the place"
    );
    drop(stream);
    let _again = deliver(l.port, &node('a')).await.unwrap();
    assert!(l.deliveries.recv().await.is_some());
}

#[tokio::test]
async fn a_pin_change_during_the_handshake_drops_the_old_proof() {
    let (pin_tx, pin_rx) = watch::channel(pin());
    let mut l = listen_with(pin_rx, LIMITS).await.unwrap();
    // the node's line 3 still names the old mesh, which the proof (taken at accept) accepts
    let mut s = deliver_hook(l.port, &node('a'), || {
        pin_tx.send_modify(|p| p.mesh = node('z'))
    })
    .await
    .unwrap();
    assert!(closed(&mut s).await);
    assert!(l.deliveries.try_recv().is_err());
    // a send that leaves the pin as it was drops nothing
    pin_tx.send_modify(|p| p.mesh = MESH.into());
    let _s = deliver_hook(l.port, &node('a'), || pin_tx.send_modify(|_| {}))
        .await
        .unwrap();
    assert!(l.deliveries.recv().await.is_some());
}

#[tokio::test]
async fn two_proofs_racing_for_the_last_place_get_exactly_one() {
    let (_pin_tx, pin_rx) = watch::channel(pin());
    let limits = Limits {
        handshakes: 4,
        per_node: 2,
        total: 1,
    };
    let mut l = listen_with(pin_rx, limits).await.unwrap();
    let (na, nb) = (node('a'), node('b'));
    let (a, b) = tokio::join!(deliver(l.port, &na), deliver(l.port, &nb));
    let (mut a, mut b) = (a.unwrap(), b.unwrap());
    let d = l.deliveries.recv().await.unwrap();
    let (a_closed, b_closed) = tokio::join!(closed(&mut a), closed(&mut b));
    assert_ne!(a_closed, b_closed, "exactly one connection is closed");
    assert_eq!(
        d.identity.caller().unwrap().node_id,
        if a_closed { node('b') } else { node('a') }
    );
    assert!(l.deliveries.try_recv().is_err());
}

#[tokio::test]
async fn failed_proofs_give_their_handshake_place_back() {
    let (_pin_tx, pin_rx) = watch::channel(pin());
    let limits = Limits {
        handshakes: 1,
        per_node: 4,
        total: 4,
    };
    let mut l = listen_with(pin_rx, limits).await.unwrap();
    for _ in 0..3 {
        let mut s = BufReader::new(TcpStream::connect(("127.0.0.1", l.port)).await.unwrap());
        s.get_mut().write_all(b"not a hello\n").await.unwrap();
        assert!(closed(&mut s).await);
    }
    let _s = deliver(l.port, &node('a')).await.unwrap();
    assert!(l.deliveries.recv().await.is_some());
}

#[tokio::test]
async fn dropping_the_listener_stops_accepting() {
    let (_pin_tx, pin_rx) = watch::channel(pin());
    let l = listen_with(pin_rx, LIMITS).await.unwrap();
    let port = l.port;
    drop(l);
    for _ in 0..10 {
        tokio::task::yield_now().await;
    }
    match TcpStream::connect(("127.0.0.1", port)).await {
        Err(_) => {}
        Ok(s) => assert!(
            closed(&mut BufReader::new(s)).await,
            "nothing serves the port"
        ),
    }
}

#[test]
fn default_delivery_limits_support_100_machine_scale() {
    assert_eq!(LIMITS.handshakes, 64);
    assert_eq!(LIMITS.per_node, 32);
    assert_eq!(LIMITS.total, 512);
}
