//! P2-2b: lane P2-H's clients connected to P2-E's live registrations, P2-D's member sessions and P2-F's direct
//! answer, in a daemon in this process (`p2h2_support.rs`). Go references: `pen/internal/daemon/clients.go`,
//! `clientops.go`, `directaddrs.go`, `revocation.go:602-629`, `account.go:2364-2420`.
//!
//! Each test names, in its doc comment, what it fails on without the wiring it covers.
#![cfg(unix)]

#[path = "p2h2_support.rs"]
mod support;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use goat2_pen_node::clients::DirectAnswer;
use goat2_pen_node::clients::revocation::Event;
use goat2_pen_node::discovery::{DiscoveryLane, DiscoveryOptions};
use goat2_pen_proto::identity::{PenIdentity, encode_b64url};
use goat2_pen_proto::noise::{KIND_JOIN, KIND_SESSION, SessionPayload, pair_sas};
use goat2_pen_proto::pen::wire::compiled_relays;
use goat2_pen_proto::wire::{ChannelTag, close_code};
use support::*;

fn goat2() -> SessionPayload {
    SessionPayload::service("goat2", true)
}

/// A phone listed through a real `service.register` holder reaches the program with its `J` line; a list that drops it
/// closes its session (4401) before the `clients` answer is written (`clientops.go:369-383`), and the program's
/// connection ends. Fails without `ClientEvents::clients_changed` (the session is still registered at the answer).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_list_drop_closes_the_phone_before_the_answer() {
    let h = H2::start(None).await;
    let mut holder = h.register().await;
    let phone = PenIdentity::generate().unwrap();
    let entry = H::entry(&phone);
    assert_eq!(
        holder.list(1, std::slice::from_ref(&entry)).await,
        serde_json::json!({"t": "clients", "gen": 1})
    );
    let s = h.open(&phone, KIND_SESSION, &goat2(), None).await.unwrap();
    let j = h.program.line(0).await;
    assert_eq!(j["client"]["id"], entry.id.as_str());
    assert_eq!(j["client"]["noisePub"], phone.noise_pub_b64().as_str());
    assert_eq!(j["self"], h.node.core.keys().node_id.as_str());
    assert_eq!(j["mesh"], h.node.mesh_id().as_str());
    assert_eq!(j["stream"], "goat2");
    s.send_data(b"hello").await.unwrap();
    assert_eq!(s.recv_data().await.unwrap(), b"hello");

    assert_eq!(
        holder.list(2, &[]).await,
        serde_json::json!({"t": "clients", "gen": 2})
    );
    assert!(
        h.clients.client_sessions().is_empty(),
        "closed before the answer"
    );
    assert_eq!(s.closed().await, close_code::NOT_ADMITTED);
    let ended = Arc::clone(&h.program.ended);
    until("the delivery ended", || ended.load(Ordering::SeqCst) == 1).await;
    assert_eq!(h.clients.phone_slots().total(), 0);
    // A list nobody vouched for refuses plainly; once vouched, the dropped phone reads "unlisted".
    assert_eq!(
        h.open(&phone, KIND_SESSION, &goat2(), None).await.err(),
        Some(Refused::Code(4401))
    );
    assert_eq!(
        holder.vouch(2).await,
        serde_json::json!({"t": "vouched", "gen": 2})
    );
    assert_eq!(
        h.open(&phone, KIND_SESSION, &goat2(), None).await.err(),
        Some(Refused::Explained("unlisted".into()))
    );
    h.node.stop().await;
}

/// A browser listed by the `goat2-chrome` registration reaches that service alone, by its listing alone: the phones'
/// list and the browsers' list never admit each other's keys, no credential or invite opens another way in,
/// every refusal is the plain 4401, and a dropped browser is closed without reaching the phones' push revocation.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_browser_reaches_its_own_service_by_its_listing_only() {
    let h = H2::start(None).await;
    let chrome = SessionPayload::service("goat2-chrome", true);
    let phone = PenIdentity::generate().unwrap();
    let browser = PenIdentity::generate().unwrap();
    let plain = Some(Refused::Code(4401));
    let dial = async || h.open(&browser, KIND_SESSION, &chrome, None).await;
    // Nobody holds the name: plain, where goat2 explains `unregistered`.
    assert_eq!(dial().await.err(), plain);

    let program = Program::start("goat2-chrome").await;
    let (mut browsers, _) = Holder::register(&h.node, program.port, "goat2-chrome").await;
    let entry = [H::entry(&browser)];
    // No list yet: whether a browser is paired is unknown, so the mesh is not replaced.
    assert!(h.services.has_solo_blocker(now_ms()) && !h.services.phone_reachable(now_ms()));
    assert_eq!(browsers.list(1, &[]).await["t"], "clients");
    assert!(!h.services.has_solo_blocker(now_ms()), "no browser paired");
    assert_eq!(browsers.list(2, &entry).await["t"], "clients");
    // Remote use needs the relays, also with no phone paired.
    assert!(h.services.phone_reachable(now_ms()) && h.services.has_solo_blocker(now_ms()));
    assert_eq!(h.services.client_by_id(&entry[0].id), None);
    let id = encode_b64url(&[7u8; 12]);
    assert_eq!(browsers.vouch(2).await["t"], "refused");
    assert_eq!(
        browsers.invite(&id, &[7; 32], now_ms() + 300_000).await["t"],
        "refused"
    );

    let mut phones = h.register().await;
    phones.list(1, &[H::entry(&phone)]).await;
    let mut asserted = chrome.clone();
    asserted.assertion = Some(h.login.assertion(
        &goat2_pen_proto::tokens::service::decode_key32(&browser.noise_pub_b64()).unwrap(),
        &browser.sign_pub_b64(),
    ));
    let pair = SessionPayload::service_pair(&id, "goat2-chrome");
    for (who, kind, payload, psk) in [
        (&phone, KIND_SESSION, &chrome, None),
        (&browser, KIND_SESSION, &goat2(), None),
        (&browser, KIND_SESSION, &asserted, None),
        (&browser, KIND_JOIN, &pair, Some([7; 32])),
    ] {
        assert_eq!(
            h.open(who, kind, payload, psk).await.err(),
            plain,
            "{payload:?}"
        );
    }

    let s = dial().await.unwrap();
    let j = program.line(0).await;
    assert_eq!(j["stream"], "goat2-chrome");
    assert_eq!(j["client"]["id"], entry[0].id.as_str());
    s.send_data(b"hello").await.unwrap();
    assert_eq!(s.recv_data().await.unwrap(), b"hello");
    // A browser's third session takes the place of its first: its budget is not the phones'.
    let _second = dial().await.unwrap();
    let third = dial().await.unwrap();
    assert_eq!(s.closed().await, close_code::REPLACED);
    program.line(2).await;
    assert_eq!(browsers.list(3, &[]).await["t"], "clients");
    assert_eq!(third.closed().await, close_code::NOT_ADMITTED);
    assert!(h.account.push_revoked.lock().unwrap().is_empty());

    // An account deletion clears both lists and names the phone alone as a push device.
    browsers.list(4, &entry).await;
    let s = dial().await.unwrap();
    program.line(3).await;
    let deleted = h.services.revoke_all_service_clients_with_ids().await;
    assert_eq!(deleted, (2, 1, vec![H::entry(&phone).id]));
    assert_eq!(s.closed().await, close_code::NOT_ADMITTED);
    assert_eq!(dial().await.err(), plain);
    h.node.stop().await;
}

/// A replaced registration and an ended one close the phones they admitted (4401), and the program's connection
/// (`endRegistration`, `clients.go:442-480`). Fails without `ClientEvents::registration_ended`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_registration_end_and_a_replacement_close_their_phones() {
    let h = H2::start(None).await;
    let phone = PenIdentity::generate().unwrap();
    let mut first = h.register().await;
    first.list(1, &[H::entry(&phone)]).await;
    let s = h.open(&phone, KIND_SESSION, &goat2(), None).await.unwrap();
    s.send_data(b"one").await.unwrap();
    assert_eq!(s.recv_data().await.unwrap(), b"one");

    // A new holder of goat2 replaces the first: the old registration's phone closes.
    let mut second = h.register().await;
    assert_eq!(first.json().await["t"], "replaced");
    assert_eq!(s.closed().await, close_code::NOT_ADMITTED);
    let c = Arc::clone(&h.clients);
    until("the replaced session ended", || {
        c.client_sessions().is_empty()
    })
    .await;

    second.list(1, &[H::entry(&phone)]).await;
    let s = h.open(&phone, KIND_SESSION, &goat2(), None).await.unwrap();
    s.send_data(b"two").await.unwrap();
    assert_eq!(s.recv_data().await.unwrap(), b"two");
    // The holder's connection ends: so does the registration and its phone.
    drop(second);
    assert_eq!(s.closed().await, close_code::NOT_ADMITTED);
    until("the ended session left", || c.client_sessions().is_empty()).await;
    let ended = Arc::clone(&h.program.ended);
    until("both deliveries ended", || {
        ended.load(Ordering::SeqCst) == 2
    })
    .await;
    assert_eq!(
        h.open(&phone, KIND_SESSION, &goat2(), None).await.err(),
        Some(Refused::Explained("unregistered".into()))
    );
    h.node.stop().await;
}

/// A pairing through a real registration invite: three wrong PSKs spend three answers, the fourth (right) one
/// exhausts the budget and burns the invite, each told to the program in order (`clients.go:279-284,321-326`); the
/// pairing's `J` carries the handshake's SAS, and the burned invite admits nobody.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pairing_spends_and_burns_a_real_invite() {
    let h = H2::start(None).await;
    let mut holder = h.register().await;
    let id = encode_b64url(&[7u8; 12]);
    let psk: [u8; 32] = rand::random();
    let ans = holder.invite(&id, &psk, now_ms() + 300_000).await;
    assert_eq!(
        ans,
        serde_json::json!({"t": "invite", "id": id, "direct": []})
    );
    let pair = SessionPayload::service_pair(&id, "goat2");
    for _ in 0..3 {
        let wrong = PenIdentity::generate().unwrap();
        assert_eq!(
            h.open(&wrong, KIND_JOIN, &pair, Some([1; 32])).await.err(),
            Some(Refused::BadMessage2)
        );
    }
    let phone = PenIdentity::generate().unwrap();
    let s = h.open(&phone, KIND_JOIN, &pair, Some(psk)).await.unwrap();
    assert_eq!(
        holder.json().await,
        serde_json::json!({"t": "invite-exhausted", "id": id})
    );
    assert_eq!(
        holder.json().await,
        serde_json::json!({"t": "invite-burned", "id": id})
    );
    let j = h.program.line(0).await;
    assert_eq!(j["pairing"]["invite"], id.as_str());
    assert_eq!(j["pairing"]["noisePub"], phone.noise_pub_b64().as_str());
    assert_eq!(
        j["pairing"]["sas"],
        encode_b64url(&pair_sas(&s.handshake_hash)).as_str()
    );
    s.send_data(b"pair").await.unwrap();
    assert_eq!(s.recv_data().await.unwrap(), b"pair");
    let late = PenIdentity::generate().unwrap();
    assert_eq!(
        h.open(&late, KIND_JOIN, &pair, Some(psk)).await.err(),
        Some(Refused::Code(4401))
    );
    h.node.stop().await;
}

/// The `addrs` desk (`directaddrs.go:16-80`): a listed phone gets one record (P2-F's candidates, none here without a
/// listener, and only the relays this build allows) and a 1000 close, holding a phone slot meanwhile; an unlisted key
/// and a member get 4401. Fails without the desk (P2-D's default answers the listed phone 4401).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_addrs_desk_answers_a_listed_phone_only() {
    let allowed = compiled_relays(ChannelTag::Release)[0].clone();
    let offered = vec!["wss://not-on-the-list.example".to_owned(), allowed.clone()];
    let discovery = DiscoveryLane::new(DiscoveryOptions::new(ChannelTag::Release));
    let answer = DirectAnswer::new(
        Arc::clone(discovery.direct()),
        Arc::new(move |_core: &goat2_pen_node::runtime::Core| offered.clone()),
    );
    let h = H2::start(Some(Arc::new(answer))).await;
    let mut holder = h.register().await;
    let phone = PenIdentity::generate().unwrap();
    holder.list(1, &[H::entry(&phone)]).await;
    let mut ask = SessionPayload::tcp(1);
    ask.stream = "addrs".into();
    ask.port = None;

    let s = h.open(&phone, KIND_SESSION, &ask, None).await.unwrap();
    let rec = s.recv_raw().await.unwrap();
    assert_eq!(
        rec,
        goat2_pen_discovery::directaddrs::encode_with_relays::<&str, _>(&[], &[allowed]).unwrap()
    );
    assert_eq!(s.closed().await, close_code::NORMAL);
    let c = Arc::clone(&h.clients);
    until("the slot returned", || c.phone_slots().total() == 0).await;

    // Listed as a browser, which is no phone.
    let stranger = PenIdentity::generate().unwrap();
    let (mut browsers, _) = Holder::register(&h.node, h.program.port, "goat2-chrome").await;
    let listed = browsers.list(1, &[H::entry(&stranger)]).await;
    assert_eq!(listed["t"], "clients");
    assert_eq!(
        h.open(&stranger, KIND_SESSION, &ask, None).await.err(),
        Some(Refused::Code(4401))
    );
    let member = PenIdentity::generate().unwrap();
    h.node.admit(p2d::card(
        &member,
        &h.node.mesh_id(),
        &h.node.core.keys().node_id,
        "b",
    ));
    assert_eq!(
        h.open(&member, KIND_SESSION, &ask, None).await.err(),
        Some(Refused::Code(4401))
    );
    h.node.stop().await;
}

/// A node revocation from the revocation cache closes the member's live sessions (4401) through P2-D's member book
/// (`kickLiveSessionsByNodeID`, `revocation.go:602-629`); another member's session stays. Fails with lane P2-H's
/// default `NoMemberSessions` (nothing kicked).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_node_revocation_kicks_the_members_sessions() {
    let h = H2::start(None).await;
    let echo = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = echo.local_addr().unwrap().port();
    let echo_task = tokio::spawn(async move {
        while let Ok((mut c, _)) = echo.accept().await {
            tokio::spawn(async move {
                let (mut r, mut w) = c.split();
                let _ = tokio::io::copy(&mut r, &mut w).await;
            });
        }
    });
    let (b, other) = (
        PenIdentity::generate().unwrap(),
        PenIdentity::generate().unwrap(),
    );
    let (mesh, me) = (h.node.mesh_id(), h.node.core.keys().node_id.clone());
    h.node.admit(p2d::card(&b, &mesh, &me, "b"));
    h.node.admit(p2d::card(&other, &mesh, &me, "c"));
    let sb = h
        .open(&b, KIND_SESSION, &SessionPayload::tcp(port), None)
        .await
        .unwrap();
    let so = h
        .open(&other, KIND_SESSION, &SessionPayload::tcp(port), None)
        .await
        .unwrap();
    for s in [&sb, &so] {
        s.send_data(b"ping").await.unwrap();
        assert_eq!(s.recv_data().await.unwrap(), b"ping");
    }
    let (res, kicked) = h.clients.revocations().apply(
        Event {
            node_id: b.node_id(),
            reason: "lost".into(),
            ..Event::default()
        },
        None,
    );
    assert!(res.is_ok());
    assert_eq!(kicked, 1);
    assert_eq!(sb.closed().await, close_code::NOT_ADMITTED);
    so.send_data(b"still").await.unwrap();
    assert_eq!(so.recv_data().await.unwrap(), b"still");
    echo_task.abort();
    h.node.stop().await;
}

/// The account lane's hooks and the account deletion's calls: `closeAccountVerifiedClients` closes a same-account
/// browser (4401); `revokeAllServiceClientsWithIDs` forgets every list and invite, raises the generation as vouched
/// (the phone then reads `unlisted`) and closes every client session before it returns; `clearServiceInvites` counts
/// the invites it dropped (`account.go:2364-2420`).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn account_hooks_and_the_deletion_calls_reach_the_clients() {
    let h = H2::start(None).await;
    let mut holder = h.register().await;
    let phone = PenIdentity::generate().unwrap();
    let entry = H::entry(&phone);
    holder.list(1, std::slice::from_ref(&entry)).await;
    holder.vouch(1).await;

    let browser = PenIdentity::generate().unwrap();
    let mut p = goat2();
    p.assertion = Some(
        h.login
            .assertion(browser.noise_pub(), &browser.sign_pub_b64()),
    );
    let sb = h.open(&browser, KIND_SESSION, &p, None).await.unwrap();
    assert_eq!(h.program.line(0).await["client"]["accountVerified"], true);
    h.clients.account_hooks().close_account_verified_clients();
    assert_eq!(sb.closed().await, close_code::NOT_ADMITTED);

    let sp = h.open(&phone, KIND_SESSION, &goat2(), None).await.unwrap();
    sp.send_data(b"x").await.unwrap();
    assert_eq!(sp.recv_data().await.unwrap(), b"x");
    let id = encode_b64url(&[3u8; 12]);
    holder.invite(&id, &[2; 32], now_ms() + 300_000).await;
    let (revoked, closed, ids) = h.services.revoke_all_service_clients_with_ids().await;
    assert_eq!((revoked, closed, ids), (1, 1, vec![entry.id.clone()]));
    assert!(
        h.clients.client_sessions().is_empty(),
        "closed before it returned"
    );
    assert_eq!(sp.closed().await, close_code::NOT_ADMITTED);
    assert_eq!(
        h.open(&phone, KIND_SESSION, &goat2(), None).await.err(),
        Some(Refused::Explained("unlisted".into()))
    );
    assert_eq!(
        h.services.clear_service_invites(),
        0,
        "the revocation dropped the invite"
    );
    holder.invite(&id, &[2; 32], now_ms() + 300_000).await;
    assert_eq!(h.services.clear_service_invites(), 1);
    let pair = SessionPayload::service_pair(&id, "goat2");
    assert_eq!(
        h.open(
            &PenIdentity::generate().unwrap(),
            KIND_JOIN,
            &pair,
            Some([2; 32])
        )
        .await
        .err(),
        Some(Refused::Code(4401))
    );
    h.node.stop().await;
}
