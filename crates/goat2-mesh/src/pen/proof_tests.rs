use super::*;
use crate::pen::service::tests::{k, vectors};

fn pin(channel: PenChannel) -> DeliveryPin {
    let v = vectors();
    DeliveryPin {
        channel,
        key: ServiceKey::from_bytes(k(&v, "key")),
        name: v["name"].as_str().unwrap().to_owned(),
        mesh: v["mesh"].as_str().unwrap().to_owned(),
        self_id: v["self"].as_str().unwrap().to_owned(),
    }
}

#[tokio::test]
async fn a_delivery_proves_both_ways_and_keeps_the_callers_first_bytes() {
    let v = vectors();
    let (mut node, mut program) = tokio::io::duplex(4096);
    let node_side = async {
        node.write_all(v["line1"].as_str().unwrap().as_bytes())
            .await
            .unwrap();
        let mut line2 = vec![0u8; v["line2"].as_str().unwrap().len()];
        node.read_exact(&mut line2).await.unwrap();
        assert_eq!(line2, v["line2"].as_str().unwrap().as_bytes());
        let mut line3 = v["line3"].as_str().unwrap().as_bytes().to_vec();
        line3.extend_from_slice(b"GET / HTTP/1.1\r\n");
        node.write_all(&line3).await.unwrap();
        node
    };
    let release = pin(PenChannel::Release);
    let (proved, _node) = tokio::join!(
        prove_with_nonce(&mut program, &release, k(&v, "ng")),
        node_side
    );
    let proved = proved.unwrap();
    assert_eq!(proved.identity.caller.name, "caller-1");
    assert_eq!(proved.rest, b"GET / HTTP/1.1\r\n");
}

#[tokio::test]
async fn a_line_over_its_cap_or_a_close_refuses_and_line2_waits_for_a_valid_line1() {
    let (mut node, mut program) = tokio::io::duplex(4096);
    node.write_all(&[b'P'; 200]).await.unwrap();
    let e = prove_with_nonce(&mut program, &pin(PenChannel::Release), [0; 32]).await;
    assert!(
        matches!(e, Err(ProofError::Line(ServiceLineError::OverCap))),
        "{e:?}"
    );

    let (mut node, mut program) = tokio::io::duplex(4096);
    node.write_all(b"PENSVC/1 x\n").await.unwrap();
    let e = prove_with_nonce(&mut program, &pin(PenChannel::Release), [0; 32]).await;
    assert!(
        matches!(e, Err(ProofError::Line(ServiceLineError::BadHello))),
        "{e:?}"
    );
    drop(program);
    let mut answered = Vec::new();
    node.read_to_end(&mut answered).await.unwrap();
    assert!(answered.is_empty(), "no line 2 after a bad line 1");

    let (node, mut program) = tokio::io::duplex(4096);
    drop(node);
    let e = prove_with_nonce(&mut program, &pin(PenChannel::Release), [0; 32]).await;
    assert!(matches!(e, Err(ProofError::Closed)), "{e:?}");
}

#[tokio::test(start_paused = true)]
async fn a_silent_node_is_refused_at_3_s() {
    let (_node, mut program) = tokio::io::duplex(4096);
    let start = tokio::time::Instant::now();
    let e = prove_with_nonce(&mut program, &pin(PenChannel::Release), [0; 32]).await;
    assert!(matches!(e, Err(ProofError::Deadline)), "{e:?}");
    assert_eq!(start.elapsed(), DELIVERY_DEADLINE);
}
