//! P3-C behaviour the Go oracle cannot drive without live sockets: the in-band renewal answers (`authrefresh.go`),
//! the upgrade's JWT, revocation and owner-lineage step (`relayserver.go:610-650`), the re-check after a socket joins
//! (`relayserver.go:782-800`), and which sockets revocations, owner slot changes and entitlement revocations kick, with
//! which code (`revocation.go` `revokeJWTWithEvent`, `ownerslot.go`, `relayserver.go` `kickEntitlements`). A recording
//! [`SocketKicks`] stands in for the core.

// reason: this binary uses only the clock and keys of the support shared with p3c_go_parity.
#[allow(dead_code)]
mod p3c_support;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use goat2_pen_relay::policy::admission::{Renewal, RenewalState, SocketJwt};
use goat2_pen_relay::policy::entitlement::{Entitlement, sign_entitlement};
use goat2_pen_relay::policy::gotime::GoTime;
use goat2_pen_relay::policy::jwt::{HmacJwtVerifier, JwtClaims, sign_hmac_jwt};
use goat2_pen_relay::policy::ownerslot::OwnerLineageClaim;
use goat2_pen_relay::policy::revocation::{CODE_OWNER_CONFLICT, CODE_REVOKED, RevocationEvent};
use goat2_pen_relay::policy::sockets::{EntitlementMatch, SocketMatch};
use goat2_pen_relay::policy::{
    EntitlementVerifier, Policy, PolicyConfig, PolicyHandles, SocketKicks, SocketView,
};
use hyper::header::HeaderMap;
use p3c_support::{NOW, TestClock, public, seed};

/// One live socket as the core would hold it.
#[derive(Clone, Default)]
struct Sock {
    uplink: bool,
    node: String,
    jti: String,
    sub: String,
    iat: GoTime,
    ent: Option<Entitlement>,
    owner_account: String,
    owner_lineage: String,
}

/// The core's side, recording the kicks.
#[derive(Default)]
struct Core {
    socks: Mutex<Vec<(String, Sock)>>,
    kicked: Mutex<Vec<(String, u16)>>,
}

impl Core {
    fn add(&self, name: &str, s: Sock) {
        self.socks.lock().unwrap().push((name.to_owned(), s));
    }

    fn take(&self) -> Vec<(String, u16)> {
        std::mem::take(&mut *self.kicked.lock().unwrap())
    }

    fn kick(&self, code: u16, m: &dyn Fn(&Sock) -> bool) -> usize {
        let mut socks = self.socks.lock().unwrap();
        // Clients before uplinks, as Go's kickSockets and kickEntitlements.
        let mut hit: Vec<usize> = (0..socks.len()).filter(|&i| m(&socks[i].1)).collect();
        hit.sort_by_key(|&i| socks[i].1.uplink);
        let names: Vec<String> = hit.iter().map(|&i| socks[i].0.clone()).collect();
        socks.retain(|(n, _)| !names.contains(n));
        let mut k = self.kicked.lock().unwrap();
        k.extend(names.iter().map(|n| (n.clone(), code)));
        names.len()
    }
}

impl SocketKicks for Core {
    fn kick_sockets(&self, code: u16, matches: &SocketMatch<'_>) -> usize {
        self.kick(code, &|s| {
            matches(&SocketView {
                uplink: s.uplink,
                node_id: &s.node,
                jwt_jti: &s.jti,
                jwt_sub: &s.sub,
                jwt_iat: s.iat,
                ent: s.ent.as_ref(),
                owner_account_id: &s.owner_account,
                owner_lineage_id: &s.owner_lineage,
            })
        })
    }

    fn kick_entitlements(&self, matches: &EntitlementMatch<'_>) -> usize {
        self.kick(4403, &|s| s.ent.as_ref().is_some_and(matches))
    }

    fn has_competing_owner_socket(&self, account: &str, lineage: &str) -> bool {
        self.socks.lock().unwrap().iter().any(|(_, s)| {
            s.owner_account == account && !s.owner_lineage.is_empty() && s.owner_lineage != lineage
        })
    }
}

fn policy(config: PolicyConfig, jwt_secret: Option<&str>) -> (Policy, Arc<TestClock>) {
    let clock = TestClock::at(NOW);
    let verifier = Arc::new(EntitlementVerifier {
        keys: HashMap::from([("k1".to_string(), public(1))]),
        ..EntitlementVerifier::default()
    });
    let handles = PolicyHandles {
        entitlements: Some(verifier),
        jwt: jwt_secret.map(|s| Arc::new(HmacJwtVerifier::new(s.as_bytes(), Duration::ZERO)) as _),
        on_revocation_store_full: None,
    };
    (Policy::new(config, true, clock.clone(), handles), clock)
}

fn ent(account: &str, node: &str, iat: i64, exp: i64) -> Entitlement {
    Entitlement {
        account_id: account.into(),
        node_id: node.into(),
        relay_allowed: true,
        scopes: vec!["uplink".into()],
        issued_at: iat,
        expires_at: exp,
        ..Entitlement::default()
    }
}

fn token(e: &Entitlement) -> String {
    sign_entitlement(&seed(1), "k1", e).unwrap()
}

#[test]
fn p3c_renewals_answer_as_go() {
    let (p, clock) = policy(PolicyConfig::default(), None);
    let current = ent("a", "n1", NOW - 100, NOW + 100);
    let mut st = RenewalState::default();
    let renew = |st: &mut RenewalState, text: &str| {
        p.renew_uplink_auth(st, "n1", &current, "wss://relay.test", text)
    };
    for bad in [
        "auth:",
        "auth:x:tok",
        "auth::tok",
        "auth:123456789012345678901:tok",
        "auth:12",
    ] {
        assert_eq!(renew(&mut st, bad), Renewal::Fail, "{bad}");
    }
    assert_eq!(
        renew(&mut st, "auth:1:junk"),
        Renewal::No("auth-no:1:invalid entitlement".into())
    );
    assert_eq!(
        renew(&mut st, "auth:2:junk"),
        Renewal::No("auth-no:2:too soon".into()),
        "a second attempt within a second"
    );
    let cases = [
        (
            Entitlement {
                relay_allowed: false,
                ..ent("a", "n1", NOW, NOW + 200)
            },
            "relay disabled for entitlement",
        ),
        (
            Entitlement {
                scopes: vec!["client".into()],
                ..ent("a", "n1", NOW, NOW + 200)
            },
            "entitlement scope denied",
        ),
        (ent("a", "n2", NOW, NOW + 200), "entitlement node mismatch"),
        (
            ent("b", "n1", NOW, NOW + 200),
            "entitlement account mismatch",
        ),
        (ent("a", "n1", NOW, NOW + 100), "entitlement not later"),
    ];
    for (k, (e, reason)) in cases.iter().enumerate() {
        clock.advance(1);
        let got = renew(&mut st, &format!("auth:{k}: {} ", token(e)));
        assert_eq!(got, Renewal::No(format!("auth-no:{k}:{reason}")));
    }
    clock.advance(1);
    let later = ent("a", "n1", NOW, NOW + 500);
    match renew(&mut st, &format!("auth:007:{}", token(&later))) {
        Renewal::Accept { ent, ok, revoked } => {
            assert_eq!(ent.expires_at, NOW + 500);
            assert_eq!(ok, format!("auth-ok:007:{}", NOW + 500));
            assert_eq!(revoked, "auth-no:007:relay entitlement revoked");
            assert!(!p.renewal_revoked(&ent));
            p.revoke_account_entitlements(&ent.account_id, GoTime::ZERO, &Core::default());
            assert!(p.renewal_revoked(&ent));
        }
        other => panic!("{other:?}"),
    }
    assert!(p.auth_refresh_offered(true, GoTime::ZERO));
    assert!(!p.auth_refresh_offered(true, GoTime::unix(NOW, 0)));
    let (off, _) = policy(
        PolicyConfig {
            no_auth_refresh: true,
            ..PolicyConfig::default()
        },
        None,
    );
    assert!(!off.auth_refresh_offered(true, GoTime::ZERO));
}

fn jwt_headers(claims: &JwtClaims) -> HeaderMap {
    let mut h = HeaderMap::new();
    let tok = sign_hmac_jwt(b"k", claims).unwrap();
    h.insert(
        "x-goat-revocation-authorization",
        format!("Bearer {tok}").parse().unwrap(),
    );
    h
}

#[test]
fn p3c_upgrade_jwt_step_refuses_as_go() {
    let core = Core::default();
    let (p, clock) = policy(
        PolicyConfig {
            jwt_required: true,
            ..PolicyConfig::default()
        },
        Some("k"),
    );
    let claims = JwtClaims {
        jti: "j1".into(),
        subject: "acct".into(),
        node_id: "n1".into(),
        owner_lineage_id: "L1".into(),
        issued_at: GoTime::unix(NOW - 10, 0),
        expires_at: GoTime::unix(NOW + 60, 0),
        ..JwtClaims::default()
    };
    let refused = |h: &HeaderMap, node: &str, e: Option<&Entitlement>| {
        p.check_upgrade_jwt(h, node, e, &core)
            .map(|_| ())
            .unwrap_err()
    };
    let r = refused(&HeaderMap::new(), "n1", None);
    assert_eq!((r.status, r.reason), (401, "unauthorized"), "JWTRequired");
    let mut bad = HeaderMap::new();
    bad.insert(
        "x-goat-revocation-authorization",
        "Bearer x.y.z".parse().unwrap(),
    );
    assert_eq!(refused(&bad, "n1", None).status, 401);
    let h = jwt_headers(&claims);
    assert_eq!(
        (
            refused(&h, "n2", None).status,
            refused(&h, "n2", None).reason
        ),
        (403, "forbidden")
    );
    let other = JwtClaims {
        account_id: "x".into(),
        ..claims.clone()
    };
    let e = ent("acct", "n1", NOW, NOW + 60);
    assert_eq!(
        refused(&jwt_headers(&other), "n1", Some(&e)).status,
        403,
        "account mismatch"
    );
    let got = p.check_upgrade_jwt(&h, "n1", None, &core).unwrap();
    assert_eq!(
        got,
        SocketJwt {
            jti: "j1".into(),
            sub: "acct".into(),
            iat: GoTime::unix(NOW - 10, 0),
            expires_at: GoTime::unix(NOW + 60, 0),
            owner_account_id: "acct".into(),
            owner_lineage_id: "L1".into(),
        }
    );
    p.claim_owner_slot(
        &OwnerLineageClaim {
            account_id: "acct".into(),
            lineage_id: "L0".into(),
            generation: 1,
            ..Default::default()
        },
        &core,
    )
    .unwrap();
    let r = refused(&h, "n1", None);
    assert_eq!((r.status, r.reason), (409, "owner lineage conflict"));
    p.force_release_owner_slot("acct", &core);
    core.add(
        "rival",
        Sock {
            owner_account: "acct".into(),
            owner_lineage: "L9".into(),
            ..Sock::default()
        },
    );
    assert_eq!(
        refused(&h, "n1", None).status,
        409,
        "a live socket of another lineage"
    );
    core.take();
    core.socks.lock().unwrap().clear();
    p.revoke_jwt(
        RevocationEvent {
            jti: "j1".into(),
            ..Default::default()
        },
        &core,
    )
    .unwrap();
    let r = refused(&h, "n1", None);
    assert_eq!((r.status, r.reason), (401, "token revoked"));
    // The re-check after joining.
    let joined = |e: Option<&Entitlement>, jwt: &SocketJwt, competing| {
        p.recheck_joined("n1", e, jwt, competing)
    };
    assert_eq!(
        joined(None, &got, false),
        Some(CODE_REVOKED),
        "its jti is revoked now"
    );
    let fresh = SocketJwt {
        jti: "j2".into(),
        ..got.clone()
    };
    assert_eq!(joined(None, &fresh, false), None);
    assert_eq!(joined(None, &fresh, true), Some(CODE_OWNER_CONFLICT));
    clock.advance(61);
    assert_eq!(
        joined(None, &fresh, false),
        Some(CODE_REVOKED),
        "its JWT expired"
    );
    let anon = SocketJwt::default();
    assert_eq!(joined(Some(&e), &anon, false), None);
    p.revoke_entitlement("", GoTime::ZERO, &core);
    p.revoke_node_entitlements("n1", GoTime::ZERO, &core);
    assert_eq!(joined(Some(&e), &anon, false), Some(4403));
}

#[test]
fn p3c_revocations_kick_the_sockets_go_kicks() {
    let core = Core::default();
    let (p, _) = policy(PolicyConfig::default(), None);
    let at = NOW - 50;
    let socks = [
        (
            "jti",
            Sock {
                jti: "J".into(),
                ..Sock::default()
            },
        ),
        (
            "sub_old",
            Sock {
                sub: "S".into(),
                iat: GoTime::unix(at - 1, 0),
                ..Sock::default()
            },
        ),
        (
            "sub_same",
            Sock {
                sub: "S".into(),
                iat: GoTime::unix(at, 0),
                ..Sock::default()
            },
        ),
        (
            "sub_new",
            Sock {
                sub: "S".into(),
                iat: GoTime::unix(at + 1, 0),
                ..Sock::default()
            },
        ),
        (
            "sub_no_iat",
            Sock {
                sub: "S".into(),
                ..Sock::default()
            },
        ),
        (
            "node_uplink",
            Sock {
                uplink: true,
                node: "N".into(),
                ..Sock::default()
            },
        ),
        (
            "node_fresh_ent",
            Sock {
                node: "N".into(),
                ent: Some(ent("x", "N", at + 1, NOW + 60)),
                ..Sock::default()
            },
        ),
        (
            "node_fresh_ent_jwt",
            Sock {
                node: "N".into(),
                jti: "other".into(),
                ent: Some(ent("x", "N", at + 1, NOW + 60)),
                ..Sock::default()
            },
        ),
        (
            "other",
            Sock {
                node: "M".into(),
                sub: "T".into(),
                ..Sock::default()
            },
        ),
    ];
    for (n, s) in socks.iter().cloned() {
        core.add(n, s);
    }
    let ev = RevocationEvent {
        jti: "J".into(),
        subject: "S".into(),
        node_id: "N".into(),
        revoked_at: GoTime::unix(at, 0),
        ..Default::default()
    };
    let (rec, kicked) = p.revoke_jwt(ev, &core).unwrap();
    assert_eq!(rec.event_id, 1);
    let got = core.take();
    let names: Vec<&str> = got.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(
        names,
        [
            "jti",
            "sub_old",
            "sub_same",
            "sub_no_iat",
            "node_fresh_ent_jwt",
            "node_uplink"
        ],
        "clients first, then uplinks; a node revocation spares a socket whose own entitlement is newer"
    );
    assert!(got.iter().all(|(_, c)| *c == CODE_REVOKED));
    assert_eq!(kicked, 6);

    // Entitlement revocation by account: only entitlements issued at or before the revocation, code 4403.
    let core = Core::default();
    core.add(
        "old",
        Sock {
            ent: Some(ent("A", "n", NOW - 10, NOW + 60)),
            ..Sock::default()
        },
    );
    core.add(
        "new",
        Sock {
            ent: Some(ent("A", "n", NOW + 1, NOW + 60)),
            ..Sock::default()
        },
    );
    core.add(
        "no_iat",
        Sock {
            ent: Some(ent("A", "n", 0, NOW + 60)),
            ..Sock::default()
        },
    );
    core.add("anon", Sock::default());
    assert_eq!(p.revoke_account_entitlements("A", GoTime::ZERO, &core), 2);
    assert_eq!(
        core.take(),
        [("old".to_string(), 4403), ("no_iat".to_string(), 4403)]
    );

    // Owner slots: a claim or transfer ends the other lineages of the account; a force release ends all of them.
    let core = Core::default();
    for (n, l) in [("l1", "L1"), ("l2", "L2"), ("none", "")] {
        core.add(
            n,
            Sock {
                owner_account: "acct".into(),
                owner_lineage: l.into(),
                ..Sock::default()
            },
        );
    }
    core.add(
        "elsewhere",
        Sock {
            owner_account: "b".into(),
            owner_lineage: "L2".into(),
            ..Sock::default()
        },
    );
    let claim = |l: &str, g| OwnerLineageClaim {
        account_id: "acct".into(),
        lineage_id: l.into(),
        generation: g,
        ..Default::default()
    };
    p.claim_owner_slot(&claim("L1", 1), &core).unwrap();
    assert_eq!(core.take(), [("l2".to_string(), CODE_OWNER_CONFLICT)]);
    core.add(
        "l2b",
        Sock {
            owner_account: "acct".into(),
            owner_lineage: "L2".into(),
            ..Sock::default()
        },
    );
    let (_, kicked) = p
        .transfer_owner_slot("acct", "L1", &claim("L2", 2), &core)
        .unwrap();
    assert_eq!(
        (kicked, core.take()),
        (1, vec![("l1".to_string(), CODE_OWNER_CONFLICT)])
    );
    assert_eq!(p.force_release_owner_slot(" acct ", &core), 1);
    assert_eq!(core.take(), [("l2b".to_string(), CODE_OWNER_CONFLICT)]);
}

async fn next(
    b: &mut goat2_pen_relay::Body,
) -> Option<Result<hyper::body::Frame<bytes::Bytes>, std::convert::Infallible>> {
    use http_body_util::BodyExt as _;
    tokio::time::timeout(Duration::from_secs(10), b.frame())
        .await
        .unwrap()
}

#[tokio::test]
async fn p3c_revocation_stream_delivers_live_events_and_ends_on_close() {
    let (p, _) = policy(
        PolicyConfig {
            revocation_stream_token: goat2_pen_relay::policy::Token::new("str".into()),
            revocation_keepalive: Duration::from_millis(50),
            ..PolicyConfig::default()
        },
        None,
    );
    let req = hyper::Request::get("/revocations/stream")
        .header("authorization", "Bearer str")
        .body(http_body_util::Empty::<bytes::Bytes>::new())
        .unwrap();
    let resp = p.handle_revocation_stream(&req);
    assert_eq!(resp.status(), 200);
    let mut body = resp.into_body();
    let epoch = p.revocations().store().epoch().to_owned();
    let first = next(&mut body).await.unwrap().unwrap().into_data().unwrap();
    assert_eq!(
        first,
        format!("{{\"type\":\"synced\",\"epoch\":\"{epoch}\",\"latestEventId\":0}}\n")
    );
    p.revoke_jwt(
        RevocationEvent {
            jti: "j".into(),
            ..Default::default()
        },
        &Core::default(),
    )
    .unwrap();
    let mut seen = String::new();
    while !seen.contains("\"jti\":\"j\"") {
        let chunk = next(&mut body).await.unwrap().unwrap().into_data().unwrap();
        seen.push_str(std::str::from_utf8(&chunk).unwrap());
    }
    assert!(
        seen.contains(&format!(
            "\"epoch\":\"{epoch}\",\"eventId\":1,\"jti\":\"j\""
        )),
        "{seen}"
    );
    let ka = next(&mut body).await.unwrap().unwrap().into_data().unwrap();
    assert_eq!(ka, "{\"type\":\"keepalive\"}\n");
    p.close();
    assert!(next(&mut body).await.is_none(), "Close ends the stream");
    assert_eq!(p.revocations().subscribers(), 0);
}

#[tokio::test]
async fn p3c_close_ends_a_stream_whose_client_stopped_reading() {
    // revocation.go:1180-1194: the stream's loop selects on revStop; a send blocked on a client that does not read
    // must not keep the subscription past Close. The runtime has one thread, so after the yields below the stream task
    // has run until it blocks sending to the full body channel.
    let (p, _) = policy(
        PolicyConfig {
            revocation_stream_token: goat2_pen_relay::policy::Token::new("str".into()),
            ..PolicyConfig::default()
        },
        None,
    );
    let req = hyper::Request::get("/revocations/stream")
        .header("authorization", "Bearer str")
        .body(http_body_util::Empty::<bytes::Bytes>::new())
        .unwrap();
    let mut body = p.handle_revocation_stream(&req).into_body();
    let synced = next(&mut body).await.unwrap().unwrap().into_data().unwrap();
    assert!(synced.starts_with(b"{\"type\":\"synced\""));
    for k in 0..4 {
        let ev = RevocationEvent {
            jti: format!("j{k}"),
            ..Default::default()
        };
        p.revoke_jwt(ev, &Core::default()).unwrap();
    }
    let j0 = next(&mut body).await.unwrap().unwrap().into_data().unwrap();
    assert!(String::from_utf8_lossy(&j0).contains("\"jti\":\"j0\""));
    for _ in 0..16 {
        tokio::task::yield_now().await;
    }
    assert_eq!(p.revocations().subscribers(), 1);
    p.close();
    for _ in 0..64 {
        if p.revocations().subscribers() == 0 {
            break;
        }
        tokio::task::yield_now().await;
    }
    assert_eq!(
        p.revocations().subscribers(),
        0,
        "the stream kept its subscription after Close"
    );
    drop(body);
}

/// A clock that moves one second each time it is read.
struct SteppingClock(Mutex<i64>);

impl goat2_pen_relay::Clock for SteppingClock {
    fn now(&self) -> std::time::SystemTime {
        let mut t = self.0.lock().unwrap();
        let now = std::time::UNIX_EPOCH + Duration::from_secs(*t as u64);
        *t += 1;
        now
    }
}

#[test]
fn p3c_recheck_reads_the_clock_for_each_check() {
    // relayserver.go:791-798: the revocation lookup and the JWT expiry each read the clock (IsJWTRevokedAt's
    // clockNow, then clockNow again), so an expiry reached between them ends the socket.
    let exp = NOW + 100;
    let clock = Arc::new(SteppingClock(Mutex::new(exp - 1)));
    let p = Policy::new(
        PolicyConfig::default(),
        true,
        clock,
        PolicyHandles::default(),
    );
    let jwt = SocketJwt {
        jti: "j".into(),
        expires_at: GoTime::unix(exp, 0),
        ..SocketJwt::default()
    };
    assert_eq!(
        p.recheck_joined("n1", None, &jwt, false),
        Some(CODE_REVOKED)
    );
}

#[test]
fn p3c_close_ends_a_stream_waiting_for_a_resync_snapshot() {
    // revocation.go:1204-1221: a resync is one arm of the stream's select, so Close ends the stream even while its
    // snapshot cannot be built yet. Here the only blocking thread is busy, so the snapshot job cannot start.
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .max_blocking_threads(1)
        .build()
        .unwrap();
    rt.block_on(async {
        let (p, _) = policy(
            PolicyConfig {
                revocation_stream_token: goat2_pen_relay::policy::Token::new("str".into()),
                ..PolicyConfig::default()
            },
            None,
        );
        let (release, hold) = std::sync::mpsc::channel::<()>();
        let busy = tokio::task::spawn_blocking(move || {
            let _ = hold.recv();
        });
        let req = hyper::Request::get("/revocations/stream")
            .header("authorization", "Bearer str")
            .body(http_body_util::Empty::<bytes::Bytes>::new())
            .unwrap();
        let mut body = p.handle_revocation_stream(&req).into_body();
        next(&mut body).await.unwrap().unwrap();
        // More events than the subscriber's buffer holds while the client reads nothing: the stream must resync.
        for k in 0..80 {
            let ev = RevocationEvent {
                jti: format!("j{k}"),
                ..Default::default()
            };
            p.revoke_jwt(ev, &Core::default()).unwrap();
        }
        // Read until the stream goes quiet: it then waits for the snapshot the busy pool cannot build.
        while tokio::time::timeout(
            Duration::from_millis(300),
            http_body_util::BodyExt::frame(&mut body),
        )
        .await
        .is_ok()
        {}
        p.close();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while p.revocations().subscribers() != 0 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the stream kept its subscription while waiting for a snapshot after Close"
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        release.send(()).unwrap();
        busy.await.unwrap();
        drop(body);
    });
}
