//! P2-E: PENSVC/1 local delivery through `Services::serve_stream` (the entry lane P2-D's accept dispatch calls): the
//! mutual HMAC proof and the identity line, a wrong key refused before the caller is named, a caller who is no
//! longer a member, no program (4404), the delivery slot cap (4429), and a registration's end closing its deliveries.
#![cfg(unix)]

#[path = "p2e_support.rs"]
mod support;

use std::sync::{Arc, Mutex};

use goat2_pen_node::services::{ServiceLimits, ServicesConfig, ServicesLane};
use goat2_pen_proto::wire::close_code;
use support::*;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

fn logged(o: &mut goat2_pen_node::Options) -> Arc<Mutex<Vec<String>>> {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&lines);
    o.log = Arc::new(move |l: &str| sink.lock().unwrap().push(l.to_owned()));
    lines
}

#[tokio::test]
async fn a_delivery_proves_both_sides_and_names_the_caller() {
    let s = scratch(&[]);
    let peer = s.add_peer(21, "node-b", None);
    let lane = ServicesLane::default();
    let d = start(s.options(|_| {}), &[&lane]).await;
    let program = Program::bind().await;
    let (_holder, _) = register(&s, "echo", program.port).await;
    let (link, remote) = link_pair();
    let (svc, core, noise) = (lane.services(), Arc::clone(&d.core), peer.noise_pub_b64());
    let serving = tokio::spawn(async move { svc.serve_stream(&core, "echo", &noise, link).await });
    let (mut c, nd, ng) = program.answer(&KEY_BYTES, "echo").await;
    let j = Program::identity(&mut c, &nd, &ng).await;
    let mesh = d.core.view().mesh_id.clone();
    assert_eq!(
        j,
        format!(
            "{{\"v\":1,\"mesh\":\"{mesh}\",\"self\":\"{}\",\"caller\":{{\"nodeId\":\"{}\",\"signPub\":\"{}\",\"noisePub\":\"{}\",\"name\":\"node-b\"}},\"stream\":\"echo\"}}",
            s.id.node_id(),
            peer.node_id(),
            peer.sign_pub_b64(),
            peer.noise_pub_b64()
        )
    );
    assert_eq!(
        lane.services().free_deliveries(),
        512,
        "the slot is held only for the proof"
    );
    let (mut member, task) = member_side(remote);
    member.write_all(b"ping").await.unwrap();
    let mut b = [0u8; 4];
    c.read_exact(&mut b).await.unwrap();
    assert_eq!(&b, b"ping");
    c.write_all(b"pong").await.unwrap();
    member.read_exact(&mut b).await.unwrap();
    assert_eq!(&b, b"pong");
    member.shutdown().await.unwrap();
    assert!(
        read_all(&mut c).await.is_empty(),
        "the member's FIN half-closes the program's socket"
    );
    c.shutdown().await.unwrap();
    assert!(read_all(&mut member).await.is_empty());
    assert_eq!(close_code(task).await, 0);
    tokio::time::timeout(WAIT, serving).await.unwrap().unwrap();
}

#[tokio::test]
async fn a_wrong_proof_is_refused_before_the_caller_is_named() {
    let s = scratch(&[]);
    let peer = s.add_peer(21, "node-b", None);
    let lane = ServicesLane::default();
    let mut o = s.options(|_| {});
    let log = logged(&mut o);
    let d = start(o, &[&lane]).await;
    let program = Program::bind().await;
    let (_holder, _) = register(&s, "echo", program.port).await;
    let (link, remote) = link_pair();
    let (_member, task) = member_side(remote);
    let (svc, core, noise) = (lane.services(), Arc::clone(&d.core), peer.noise_pub_b64());
    tokio::spawn(async move { svc.serve_stream(&core, "echo", &noise, link).await });
    let (mut c, _, _) = program.answer(&[8u8; 32], "echo").await;
    assert!(
        read_all(&mut c).await.is_empty(),
        "no identity line after a wrong proof"
    );
    assert_eq!(close_code(task).await, close_code::OFFLINE);
    until(|| {
        log.lock()
            .unwrap()
            .iter()
            .any(|l| l.contains("delivery failed (proof: "))
    })
    .await;
}

#[tokio::test]
async fn a_caller_that_is_no_member_gets_no_identity_line() {
    let s = scratch(&[]);
    let lane = ServicesLane::default();
    let d = start(s.options(|_| {}), &[&lane]).await;
    let program = Program::bind().await;
    let (_holder, _) = register(&s, "echo", program.port).await;
    let (link, remote) = link_pair();
    let (_member, task) = member_side(remote);
    let (svc, core) = (lane.services(), Arc::clone(&d.core));
    let stranger = goat2_pen_proto::identity::encode_b64url(&[4u8; 32]);
    tokio::spawn(async move { svc.serve_stream(&core, "echo", &stranger, link).await });
    let (mut c, _, _) = program.answer(&KEY_BYTES, "echo").await;
    assert!(read_all(&mut c).await.is_empty());
    assert_eq!(close_code(task).await, close_code::OFFLINE);
}

#[tokio::test]
async fn no_program_is_4404_and_a_full_delivery_pool_is_4429() {
    let s = scratch(&[]);
    let peer = s.add_peer(21, "node-b", None);
    let lane = ServicesLane::new(ServicesConfig {
        limits: ServiceLimits {
            max_deliveries: 1,
            delivery_answer: std::time::Duration::from_secs(2),
            ..ServiceLimits::default()
        },
        ..ServicesConfig::default()
    });
    let d = start(s.options(|_| {}), &[&lane]).await;
    let (link, remote) = link_pair();
    let (_m, task) = member_side(remote);
    lane.services()
        .serve_stream(&d.core, "echo", &peer.noise_pub_b64(), link)
        .await;
    assert_eq!(
        close_code(task).await,
        close_code::OFFLINE,
        "nobody holds the name"
    );
    // a program that accepts and never answers holds the one slot
    let program = Program::bind().await;
    let (_holder, _) = register(&s, "echo", program.port).await;
    let (link, remote) = link_pair();
    let (_m1, first) = member_side(remote);
    let (svc, core, noise) = (lane.services(), Arc::clone(&d.core), peer.noise_pub_b64());
    tokio::spawn(async move { svc.serve_stream(&core, "echo", &noise, link).await });
    let (_stalled, _) = tokio::time::timeout(WAIT, program.listener.accept())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(lane.services().free_deliveries(), 0);
    let (link, remote) = link_pair();
    let (_m2, second) = member_side(remote);
    lane.services()
        .serve_stream(&d.core, "echo", &peer.noise_pub_b64(), link)
        .await;
    assert_eq!(close_code(second).await, close_code::CAPS);
    // the stalled proof hits its deadline and frees the slot
    assert_eq!(close_code(first).await, close_code::OFFLINE);
    until(|| lane.services().free_deliveries() == 1).await;
}

#[tokio::test]
async fn the_end_of_a_registration_closes_its_deliveries() {
    let s = scratch(&[]);
    let peer = s.add_peer(21, "node-b", None);
    let lane = ServicesLane::default();
    let d = start(s.options(|_| {}), &[&lane]).await;
    let program = Program::bind().await;
    let (holder, _) = register(&s, "echo", program.port).await;
    let mut live = Vec::new();
    for _ in 0..40 {
        let (link, remote) = link_pair();
        let (member, task) = member_side(remote);
        let (svc, core, noise) = (lane.services(), Arc::clone(&d.core), peer.noise_pub_b64());
        let serving =
            tokio::spawn(async move { svc.serve_stream(&core, "echo", &noise, link).await });
        let (mut c, nd, ng) = program.answer(&KEY_BYTES, "echo").await;
        Program::identity(&mut c, &nd, &ng).await;
        live.push((c, member, task, serving));
    }
    // a newer registration replaces it: the delivery committed to the old one closes
    let (_newer, j) = register(&s, "echo", program.port).await;
    assert_eq!(j["t"], "registered");
    // what the member sends once the replacement answered never reaches the retired program
    for (_, member, _, _) in live.iter_mut().skip(1) {
        let _ = member.write_all(b"late").await;
    }
    for (i, (mut c, _member, task, serving)) in live.into_iter().enumerate() {
        let code = close_code(task).await;
        if i == 0 {
            assert_eq!(code, close_code::OFFLINE);
        }
        assert!(
            read_all(&mut c).await.is_empty(),
            "the program's socket closes with nothing after the end"
        );
        tokio::time::timeout(WAIT, serving).await.unwrap().unwrap();
    }
    drop(holder);
}

#[tokio::test]
async fn the_fail_closed_state_closes_live_deliveries() {
    let s = scratch(&[]);
    let peer = s.add_peer(21, "node-b", None);
    let lane = ServicesLane::default();
    let mut o = s.options(|_| {});
    o.signout_every = std::time::Duration::from_millis(20);
    let d = start(o, &[&lane]).await;
    let program = Program::bind().await;
    let (_holder, _) = register(&s, "echo", program.port).await;
    let (link, remote) = link_pair();
    let (mut member, task) = member_side(remote);
    let (svc, core, noise) = (lane.services(), Arc::clone(&d.core), peer.noise_pub_b64());
    tokio::spawn(async move { svc.serve_stream(&core, "echo", &noise, link).await });
    let (mut c, nd, ng) = program.answer(&KEY_BYTES, "echo").await;
    Program::identity(&mut c, &nd, &ng).await;
    std::fs::write(s.home.path("signout.pending"), b"1\n").unwrap();
    until(|| d.core.fail_closed().is_some()).await;
    assert_eq!(
        lane.services().registrations(),
        0,
        "the gate's sweep ended the registration"
    );
    let _ = member.write_all(b"late").await;
    assert_eq!(close_code(task).await, close_code::OFFLINE);
    assert!(
        read_all(&mut c).await.is_empty(),
        "nothing reaches the program after the transition"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_replacement_inside_a_running_splice_poll_delivers_nothing() {
    let s = scratch(&[]);
    let peer = s.add_peer(21, "node-b", None);
    let lane = ServicesLane::default();
    let d = start(s.options(|_| {}), &[&lane]).await;
    let program = Program::bind().await;
    let (_holder, _) = register(&s, "echo", program.port).await;
    let (ours, remote) = goat2_pen_net::conn::pipe();
    let (link, pause) = PausingLink::new(ours);
    let (svc, core, noise, l) = (
        lane.services(),
        Arc::clone(&d.core),
        peer.noise_pub_b64(),
        Arc::clone(&link),
    );
    tokio::spawn(async move { svc.serve_stream(&core, "echo", &noise, l).await });
    let (mut c, nd, ng) = program.answer(&KEY_BYTES, "echo").await;
    Program::identity(&mut c, &nd, &ng).await;
    link.wake.notify_one();
    let release = paused(pause).await;
    let (_newer, j) = register(&s, "echo", program.port).await;
    assert_eq!(j["t"], "registered");
    remote
        .send(&[goat2_pen_net::splice::TYPE_DATA, 42])
        .await
        .unwrap();
    release.send(()).unwrap();
    assert!(
        read_all(&mut c).await.is_empty(),
        "no byte reaches the retired program"
    );
}
