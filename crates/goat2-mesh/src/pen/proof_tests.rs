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
        prove_with_nonce(
            &mut program,
            &release,
            k(&v, "ng"),
            tokio::time::Instant::now()
        ),
        node_side
    );
    let proved = proved.unwrap();
    assert_eq!(proved.identity.caller().unwrap().name, "caller-1");
    assert_eq!(proved.rest, b"GET / HTTP/1.1\r\n");
}

#[tokio::test]
async fn a_line_over_its_cap_or_a_close_refuses_and_line2_waits_for_a_valid_line1() {
    let (mut node, mut program) = tokio::io::duplex(4096);
    node.write_all(&[b'P'; 200]).await.unwrap();
    let e = prove_with_nonce(
        &mut program,
        &pin(PenChannel::Release),
        [0; 32],
        tokio::time::Instant::now(),
    )
    .await;
    assert!(
        matches!(e, Err(ProofError::Line(ServiceLineError::OverCap))),
        "{e:?}"
    );

    let (mut node, mut program) = tokio::io::duplex(4096);
    node.write_all(b"PENSVC/1 x\n").await.unwrap();
    let e = prove_with_nonce(
        &mut program,
        &pin(PenChannel::Release),
        [0; 32],
        tokio::time::Instant::now(),
    )
    .await;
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
    let e = prove_with_nonce(
        &mut program,
        &pin(PenChannel::Release),
        [0; 32],
        tokio::time::Instant::now(),
    )
    .await;
    assert!(matches!(e, Err(ProofError::Closed)), "{e:?}");
}

#[tokio::test(start_paused = true)]
async fn a_silent_node_is_refused_at_3_s() {
    let (_node, mut program) = tokio::io::duplex(4096);
    let start = tokio::time::Instant::now();
    let e = prove_with_nonce(
        &mut program,
        &pin(PenChannel::Release),
        [0; 32],
        tokio::time::Instant::now(),
    )
    .await;
    assert!(matches!(e, Err(ProofError::Deadline)), "{e:?}");
    assert_eq!(start.elapsed(), DELIVERY_DEADLINE);
}

#[tokio::test(start_paused = true)]
async fn the_3_s_count_from_accept_even_when_the_proof_starts_late() {
    let v = vectors();
    let (mut node, mut program) = tokio::io::duplex(4096);
    let accepted = tokio::time::Instant::now();
    tokio::time::sleep(std::time::Duration::from_secs(2)).await; // queued 2 s before its first poll
    node.write_all(v["line1"].as_str().unwrap().as_bytes())
        .await
        .unwrap(); // a valid line 1, then silence
    let e = prove_with_nonce(&mut program, &pin(PenChannel::Release), [0; 32], accepted).await;
    assert!(matches!(e, Err(ProofError::Deadline)), "{e:?}");
    assert_eq!(accepted.elapsed(), DELIVERY_DEADLINE);
    let mut line2 = vec![0u8; 88];
    node.read_exact(&mut line2).await.unwrap(); // line 2 went out before the deadline
}

#[tokio::test]
async fn line_1_of_exactly_128_bytes_passes_the_cap_and_129_does_not() {
    // 128 bytes with the LF: the cap holds, then the content is checked (not a PENSVC line)
    for (len, cap_hit) in [(128, false), (129, true)] {
        let (mut node, mut program) = tokio::io::duplex(4096);
        let mut l = vec![b'P'; len - 1];
        l.push(b'\n');
        node.write_all(&l).await.unwrap();
        let e = prove_with_nonce(
            &mut program,
            &pin(PenChannel::Release),
            [0; 32],
            tokio::time::Instant::now(),
        )
        .await;
        assert_eq!(
            matches!(e, Err(ProofError::Line(ServiceLineError::OverCap))),
            cap_hit,
            "{len}: {e:?}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn input_already_waiting_past_the_deadline_is_refused_without_line_2() {
    let v = vectors();
    let (mut node, mut program) = tokio::io::duplex(4096);
    let accepted = tokio::time::Instant::now();
    node.write_all(v["line1"].as_str().unwrap().as_bytes())
        .await
        .unwrap();
    tokio::time::advance(DELIVERY_DEADLINE).await; // line 1 waits in the buffer as the 3 s end
    let e = prove_with_nonce(
        &mut program,
        &pin(PenChannel::Release),
        k(&v, "ng"),
        accepted,
    )
    .await;
    assert!(matches!(e, Err(ProofError::Deadline)), "{e:?}");
    drop(program);
    let mut answered = Vec::new();
    node.read_to_end(&mut answered).await.unwrap();
    assert!(answered.is_empty(), "no line 2 after the deadline");
}

#[tokio::test(start_paused = true)]
async fn a_line_3_that_arrives_ready_but_late_is_refused() {
    let v = vectors();
    let (mut node, mut program) = tokio::io::duplex(4096);
    let accepted = tokio::time::Instant::now();
    let release = pin(PenChannel::Release);
    let node_side = async {
        node.write_all(v["line1"].as_str().unwrap().as_bytes())
            .await
            .unwrap();
        let mut line2 = vec![0u8; 88];
        node.read_exact(&mut line2).await.unwrap();
        tokio::time::advance(DELIVERY_DEADLINE).await;
        node.write_all(v["line3"].as_str().unwrap().as_bytes())
            .await
            .unwrap();
        node
    };
    let (e, _node) = tokio::join!(
        prove_with_nonce(&mut program, &release, k(&v, "ng"), accepted),
        node_side
    );
    assert!(matches!(e, Err(ProofError::Deadline)), "{e:?}");
}
