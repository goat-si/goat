//! Code join between two Rust nodes over the direct listener on loopback, and the parts of a bound invite that need
//! a node (`pen/internal/daemon/codejoin_test.go`, `pen/internal/mesh/bound_test.go`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::future::BoxFuture;
use goat2_pen_net::clock::Cancel;
use goat2_pen_net::conn::{BoxConn, Conn, Link, LinkError, close_code};
use goat2_pen_net::pathrace::runtime::Pending as _;
use goat2_pen_net::socket::{NetEnv, dial_direct};
use goat2_pen_proto::identity::{PenIdentity, decode_key_32};
use goat2_pen_proto::mesh::lines::Msg;
use goat2_pen_proto::mesh::record::{Card, RecordFields, TYPE_ADMIT};
use goat2_pen_proto::noise::{PqMode, SessionPayload};
use goat2_pen_store::offers::INVITE_BURNED;

use super::book::terminal;
use super::bound::{create_bound, subject_of};
use super::harness::*;
use super::joins::{CodeJoins, Refused};
use super::lines::Lines;
use super::port::{Change, run};
use super::status::status_of;
use crate::sessions::race::{Initiator, Target};

#[cfg(unix)] // only the tests over the Unix control client use it
fn names(ls: &serde_json::Value) -> Vec<String> {
    let mut v: Vec<String> = ls["members"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| m["name"].as_str().unwrap().to_owned())
        .collect();
    v.sort();
    v
}

#[cfg(unix)]
async fn ls(sock: &std::path::Path) -> serde_json::Value {
    serde_json::from_slice(&call(sock, b"{\"op\":\"ls\"}\n").await).unwrap()
}

/// The member A (sessions lane, direct listener) and the lone joiner B.
#[cfg(unix)] // only the tests over the Unix control client use it
async fn pair(ttl: Option<Duration>) -> (Scratch, Node, Scratch, Node) {
    let a = scratch("member", &[]);
    let mut codes = super::Options::default();
    if let Some(t) = ttl {
        codes.code_join_ttl = t;
    }
    let an = start(
        &a,
        Setup {
            sessions: true,
            direct: true,
            codes: Some(codes),
            ..Setup::default()
        },
    )
    .await;
    let b = scratch("joiner", &[]);
    let bn = start(&b, Setup::default()).await;
    (a, an, b, bn)
}

/// `TestCodeJoinEndToEnd`: both orders of the answer and the confirm join; a decline, a cancel and an expiry join
/// nothing and leave no request.
#[cfg(unix)] // the Unix control client
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn code_join_end_to_end() {
    for order in [
        "accept-first",
        "confirm-first",
        "decline",
        "cancel",
        "expire",
    ] {
        let ttl = (order == "expire").then_some(Duration::from_secs(2));
        let (_a, an, _b, bn) = pair(ttl).await;
        let mut watch = Client::verified(&an.sock).await;
        watch.send(b"{\"op\":\"join.code.watch\"}\n").await;
        assert_eq!(
            watch.line().await,
            b"{\"requests\":[],\"t\":\"code-joins\"}\n"
        );
        let mut join = Client::verified(&bn.sock).await;
        let addr = an.direct.unwrap();
        join.send(
            format!("{{\"op\":\"join.code\",\"address\":\"{addr}\",\"name\":\"joiner\"}}\n")
                .as_bytes(),
        )
        .await;
        let code = join.json().await;
        assert_eq!(code["t"], "code", "{order}: {code}");
        assert_eq!(code["node"], an.core.keys().node_id.as_str());
        assert_eq!(code["path"], "direct");
        let w = watch.json().await;
        let req = &w["requests"][0];
        assert_eq!(
            (req["name"].as_str(), req["code"].as_str()),
            (Some("joiner"), code["code"].as_str()),
            "{w}"
        );
        assert_eq!(req["confirmed"], false);
        assert!(an.acct.has_active_code_joins());
        let id = req["id"].as_str().unwrap().to_owned();
        let answer = |accept: bool| {
            let sock = an.sock.clone();
            let id = id.clone();
            async move {
                call(
                    &sock,
                    format!(
                        "{{\"op\":\"join.code.answer\",\"id\":\"{id}\",\"accept\":{accept}}}\n"
                    )
                    .as_bytes(),
                )
                .await
            }
        };
        match order {
            "accept-first" => {
                let a = answer(true).await;
                assert_eq!(
                    a,
                    format!("{{\"id\":\"{id}\",\"state\":\"accepted\",\"t\":\"code-join\"}}\n")
                        .as_bytes()
                );
                assert!(String::from_utf8_lossy(&answer(true).await).contains("\"absent\""));
                join.send(b"{\"op\":\"confirm\"}\n").await;
            }
            "confirm-first" => {
                join.send(b"{\"op\":\"confirm\"}\n").await;
                let w = watch.json().await;
                assert_eq!(w["requests"][0]["confirmed"], true, "{w}");
                answer(true).await;
            }
            "decline" => {
                let a = answer(false).await;
                assert!(String::from_utf8_lossy(&a).contains("\"declined\""));
            }
            "cancel" => join.send(b"{\"op\":\"cancel\"}\n").await,
            _ => {}
        }
        let end = join.json().await;
        match order {
            "decline" | "cancel" | "expire" => {
                let want = match order {
                    "decline" => "declined: request refused",
                    "cancel" => "cancelled: cancel",
                    _ => "expired: request refused",
                };
                assert_eq!(end["error"], want, "{order}");
                loop {
                    let w = watch.json().await;
                    if w["requests"].as_array().unwrap().is_empty() {
                        break;
                    }
                }
                until("the request is gone", || !an.acct.has_active_code_joins()).await;
                assert_eq!(names(&ls(&an.sock).await), ["member"]);
            }
            _ => {
                assert_eq!(names(&end), ["joiner", "member"], "{order}: {end}");
                assert_eq!(names(&ls(&an.sock).await), ["joiner", "member"]);
                assert_eq!(bn.core.view().mesh_id, an.core.view().mesh_id);
                // the bound invite it was served under is cancelled and forgotten
                until("the invite settled", || an.book.offers().by_id.is_empty()).await;
                until("the request is gone", || !an.acct.has_active_code_joins()).await;
            }
        }
        // the joiner's outgoing-join state ended with the join
        assert!(!bn.m.joining_out());
        an.stop().await;
        bn.stop().await;
    }
}

/// The refusals of `join.code` before any dial, and once the node is in a mesh with others.
#[cfg(unix)] // the Unix control client
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn join_code_refusals() {
    let (_a, an, _b, bn) = pair(None).await;
    for (line, want) in [
        (
            "{\"op\":\"join.code\",\"address\":\"10.0.0.1:1\",\"name\":\"Bad Name\"}\n",
            "invalid name",
        ),
        (
            "{\"op\":\"join.code\",\"address\":\"8.8.8.8:53\"}\n",
            super::validate::ERR_NOT_PRIVATE,
        ),
        (
            "{\"op\":\"join.code\",\"address\":\"nonsense\"}\n",
            super::validate::ERR_NOT_ADDRESS,
        ),
        (
            "{\"op\":\"join.code\",\"address\":\"10.0.0.1:1\",\"rendezvous\":\"has space\"}\n",
            "invalid rendezvous",
        ),
    ] {
        let a = call(&bn.sock, line.as_bytes()).await;
        assert_eq!(
            a,
            format!("{{\"error\":\"{want}\"}}\n").as_bytes(),
            "{line}"
        );
    }
    // a second join while one runs
    let addr = an.direct.unwrap();
    let mut first = Client::verified(&bn.sock).await;
    first
        .send(
            format!("{{\"op\":\"join.code\",\"address\":\"{addr}\",\"name\":\"joiner\"}}\n")
                .as_bytes(),
        )
        .await;
    assert_eq!(first.json().await["t"], "code");
    let second = call(
        &bn.sock,
        format!("{{\"op\":\"join.code\",\"address\":\"{addr}\"}}\n").as_bytes(),
    )
    .await;
    assert_eq!(
        second,
        format!("{{\"error\":\"{}\"}}\n", super::joiner::ERR_JOINING).as_bytes()
    );
    // while B joins out, nobody code-joins B
    assert!(bn.m.joining_out());
    drop(first);
    until("the join ended", || !bn.m.joining_out()).await;
    // deletion refuses
    bn.acct
        .shared()
        .deleting
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let a = call(
        &bn.sock,
        b"{\"op\":\"join.code\",\"address\":\"10.0.0.1:1\"}\n",
    )
    .await;
    assert_eq!(a, b"{\"error\":\"account deletion is in progress\"}\n");
    bn.acct
        .shared()
        .deleting
        .store(false, std::sync::atomic::Ordering::SeqCst);
    an.stop().await;
    bn.stop().await;
}

/// A session the test drives as a code joiner: dialed to `n`'s direct listener with a fresh identity.
async fn raw_joiner(n: &Node, name: &str) -> Arc<crate::sessions::Secure> {
    let addr = n.direct.unwrap();
    let conn = dial_direct(
        &NetEnv::system(),
        &format!("ws://{addr}"),
        &n.core.keys().node_id,
    )
    .await
    .unwrap();
    let id = Arc::new(PenIdentity::generate().unwrap());
    let init = Initiator {
        channel: n.core.channel(),
        identity: id,
        pq: PqMode::Prefer,
        cancel: Cancel::new(),
    };
    let mut p = SessionPayload::tcp(1);
    p.stream = "join-code".into();
    p.port = None;
    p.name = Some(name.into());
    let target = Target {
        node_id: n.core.keys().node_id.clone(),
        noise_pub: decode_key_32(&n.core.keys().noise_pub).unwrap(),
    };
    Arc::new(
        init.start(conn, &target, p)
            .await
            .unwrap()
            .confirm()
            .await
            .unwrap(),
    )
}

/// `TestCodeJoinSilentPreHelloTimesOut`: a joiner silent past the hello timeout is closed 4408 and its place freed;
/// a hello that is not one closes 4400.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_silent_or_wrong_joiner_is_closed() {
    let a = scratch("member", &[]);
    let codes = super::Options {
        code_join_hello_timeout: Duration::from_millis(150),
        ..super::Options::default()
    };
    let an = start(
        &a,
        Setup {
            sessions: true,
            direct: true,
            codes: Some(codes),
            ..Setup::default()
        },
    )
    .await;
    let sec = raw_joiner(&an, "silent").await;
    let e = tokio::time::timeout(WAIT, sec.recv())
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(e.code(), close_code::TIMEOUT, "{e}");
    until("the place is free", || !an.acct.has_active_code_joins()).await;
    let sec = raw_joiner(&an, "wrong").await;
    let lines = Lines::new(Arc::clone(&sec) as Arc<dyn Link>);
    lines
        .write(&Msg {
            t: "confirm".into(),
            ..Msg::default()
        })
        .await
        .unwrap();
    let e = tokio::time::timeout(WAIT, sec.recv())
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(e.code(), close_code::CRYPTO, "{e}");
    // a member's key or an invalid name is not admitted at all
    let refused = {
        let addr = an.direct.unwrap();
        let conn = dial_direct(
            &NetEnv::system(),
            &format!("ws://{addr}"),
            &an.core.keys().node_id,
        )
        .await
        .unwrap();
        let init = Initiator {
            channel: an.core.channel(),
            identity: Arc::new(PenIdentity::generate().unwrap()),
            pq: PqMode::Prefer,
            cancel: Cancel::new(),
        };
        let mut p = SessionPayload::tcp(1);
        p.stream = "join-code".into();
        p.port = None;
        p.name = Some("Not A Name".into());
        let target = Target {
            node_id: an.core.keys().node_id.clone(),
            noise_pub: decode_key_32(&an.core.keys().noise_pub).unwrap(),
        };
        init.start(conn, &target, p).await.err()
    };
    assert!(refused.is_some());
    an.stop().await;
}

/// A link whose close code the test reads.
struct Fake {
    peer: String,
    closed: Mutex<u16>,
}

impl Link for Fake {
    fn send<'a>(&'a self, _: &'a [u8]) -> BoxFuture<'a, Result<(), LinkError>> {
        Box::pin(async { Ok(()) })
    }
    fn recv(&self) -> BoxFuture<'_, Result<Vec<u8>, LinkError>> {
        Box::pin(async { Err(LinkError::LocalClosed) })
    }
    fn close(&self, code: u16) -> BoxFuture<'_, ()> {
        let mut c = self.closed.lock().unwrap();
        if *c == 0 {
            *c = code;
        }
        Box::pin(async {})
    }
}

impl Conn for Fake {
    fn set_queue_limit(&self, _: usize) {}
    fn relay(&self) -> Option<String> {
        Some("direct".into())
    }
    fn peer_key(&self) -> Option<String> {
        Some(self.peer.clone())
    }
}

/// `TestCodeJoinPreHelloPerSourceAndGlobalLRUEviction`: one pre-hello place per source (the older is evicted 4429),
/// four in all (the oldest evicted), a key once, and no reservation past four ready requests.
#[tokio::test]
async fn pre_hello_places_are_evicted_oldest_first() {
    let b = CodeJoins::default();
    let fake = |peer: &str| -> (Arc<Fake>, BoxConn) {
        let f = Arc::new(Fake {
            peer: peer.into(),
            closed: Mutex::new(0),
        });
        (Arc::clone(&f), f as BoxConn)
    };
    let reserve = |key: &str, c: &BoxConn| {
        b.reserve(
            key,
            "n",
            "fp".into(),
            c.peer_key().unwrap(),
            Some(Arc::clone(c)),
        )
    };
    let (f1, c1) = fake("s1");
    let r1 = reserve("k1", &c1).unwrap();
    let (f2, c2) = fake("s1");
    reserve("k2", &c2).unwrap();
    // let the eviction's close run
    tokio::task::yield_now().await;
    until("the older same-source one closed", || {
        *f1.closed.lock().unwrap() == close_code::CAPS
    })
    .await;
    assert!(
        matches!(reserve("k2", &c2), Err(Refused::NotAdmitted)),
        "a key once"
    );
    let (f3, c3) = fake("s3");
    reserve("k3", &c3).unwrap();
    let (_f4, c4) = fake("s4");
    reserve("k4", &c4).unwrap();
    let (_f5, c5) = fake("s5");
    reserve("k5", &c5).unwrap();
    let (_f6, c6) = fake("s6");
    reserve("k6", &c6).unwrap();
    // four pre-hello places: the sixth evicts the oldest (k2), the seventh the next (k3)
    until("the oldest closed", || {
        *f2.closed.lock().unwrap() == close_code::CAPS
    })
    .await;
    assert_eq!(*f3.closed.lock().unwrap(), 0);
    let (_f7, c7) = fake("s7");
    reserve("k7", &c7).unwrap();
    until("the next oldest closed", || {
        *f3.closed.lock().unwrap() == close_code::CAPS
    })
    .await;
    b.remove(&r1.id, r1.seq); // already evicted: nothing
    assert!(b.any());
}

/// `TestInviteStatusOpFollowsAMintToItsAdmitAndAck`'s burned half and `TestABurnWhoseAdmitIsNotSavedReportsBurnedUnsaved`:
/// a burned bound invite reports its nonce, the admit its card repeats and that its subject is a member.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn status_follows_a_burn_to_its_admit() {
    let a = scratch("member", &[]);
    let an = start(&a, Setup::default()).await;
    let j = PenIdentity::generate().unwrap();
    let book = super::seams::invite_book(&an.acct).unwrap();
    let sub = subject_of(&j.sign_pub_b64(), j.noise_pub(), "j");
    let now = an.core.now_ms();
    let inv = create_bound(&an.acct, book.as_ref(), sub, "m", now + 60_000, None).unwrap();
    let st = status_of(&an.core, book.as_ref(), "", "m").unwrap();
    assert_eq!((st.state.as_str(), st.expires_at), ("live", now + 60_000));
    // a join answers the offer nonce "n1": the admit and the burn
    let mesh = an.core.view().mesh_id.clone();
    let nonce =
        goat2_pen_proto::mesh::b64::encode(&[5u8; goat2_pen_proto::mesh::record::NONCE_BYTES]);
    let card = Card::make(
        &j,
        an.core.channel(),
        &mesh,
        &an.core.keys().node_id,
        &nonce,
        "j",
    )
    .unwrap();
    let me = an.acct.id.sign_pub_b64();
    let sign = PenIdentity::from_seeds(*a.id.sign_seed(), *a.id.noise_priv()).unwrap();
    assert_eq!(sign.sign_pub_b64(), me);
    let admit = an
        .core
        .commit_mesh(|m| {
            let f = RecordFields {
                card: Some(card.clone()),
                ..RecordFields::default()
            };
            m.set.append(&sign, TYPE_ADMIT, now, &f).map_err(|e| e.0)
        })
        .unwrap()
        .value;
    run(book.as_ref(), &|| now, |t| {
        let mut next = t.offers.clone();
        let x = next.by_id.iter_mut().find(|x| x.id == inv.id).unwrap();
        *x = terminal(x, INVITE_BURNED, now, &nonce);
        Ok((
            (),
            Change::Commit {
                next,
                attach: None,
                cancelled: Vec::new(),
            },
        ))
    })
    .unwrap();
    let st = status_of(&an.core, book.as_ref(), &inv.id, "").unwrap();
    assert_eq!(st.state, "burned");
    assert_eq!(
        (st.nonce.as_str(), st.admit.as_str(), st.member),
        (nonce.as_str(), admit.hash.as_str(), Some(true))
    );
    assert_eq!(st.mint_id, "m");
    an.stop().await;
}

/// `TestAWaitHearsAnAdmissionWhoseJoinDidNotFinish` for a bound wait: after the burn the wait answers the join's
/// outcome.
#[cfg(unix)] // the Unix control client
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_bound_wait_hears_the_burn_and_then_the_outcome() {
    let a = scratch("member", &["https://relay.example".to_owned()]);
    let an = start(&a, Setup::default()).await;
    let j = PenIdentity::generate().unwrap();
    let sub = format!(
        "{{\"signPub\":\"{}\",\"noisePub\":\"{}\",\"name\":\"j\"}}",
        j.sign_pub_b64(),
        j.noise_pub_b64()
    );
    let mut w = Client::verified(&an.sock).await;
    w.send(format!("{{\"op\":\"invite\",\"wait\":true,\"subject\":{sub}}}\n").as_bytes())
        .await;
    let first = w.json().await;
    let id = first["id"].as_str().unwrap().to_owned();
    an.book.fire_burned(&id);
    assert!(
        w.line_within(Duration::from_millis(200)).await.is_none(),
        "a burn alone is not the answer"
    );
    let member = an.core.view().members.values().next().unwrap().clone();
    an.m.tell_waiter(
        &id,
        crate::membership::JoinOutcome {
            member: Some(member),
            delivered: false,
        },
    );
    let o = w.json().await;
    assert_eq!(
        (o["t"].as_str(), o["delivered"].as_bool()),
        (Some("admitted"), Some(false)),
        "{o}"
    );
    an.stop().await;
}
