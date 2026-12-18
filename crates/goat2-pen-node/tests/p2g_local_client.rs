//! The Rust login client against the Go login service (`pen/internal/logintest/cmd/logintest`, built from this
//! checkout and run as a child in a scratch home): device start and poll with auto-approval, pending and slow_down,
//! register and its conflicts, entitlement refresh, early access, vouch, forget and account deletion.
#[path = "p2g_support.rs"]
mod p2g_support;

use std::time::{Duration, SystemTime};

use goat2_pen_node::account::client::{Client, ClientError, Ctx, CtxError, Sentinel, Token};
use goat2_pen_proto::identity::PenIdentity;

const APPROVE: &str = "p2g-user,p2g@example.test";

fn ctx() -> Ctx {
    Ctx::background().with_timeout(Duration::from_secs(60))
}

fn now() -> SystemTime {
    SystemTime::now()
}

async fn sign_in(c: &Client, id: &PenIdentity, name: &str) -> Token {
    let mut st = c
        .start_with_provider(&ctx(), Some(id), name, "")
        .await
        .unwrap();
    st.interval = 1;
    c.wait(&ctx(), id, &st).await.unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn device_flow_register_refresh_vouch_forget_and_delete() {
    let bin = p2g_support::build_logintest();
    let svc = p2g_support::LoginTest::start(&bin, Some(APPROVE));
    let c = Client::new(&format!("{}/", svc.url));
    assert_eq!(c.url, svc.url);
    let keys = c.keys(&ctx()).await.unwrap().unwrap();
    assert_eq!(keys.len(), 1);
    assert_eq!(keys[0].kid.len(), 8);

    let id = PenIdentity::generate().unwrap();
    let st = c.start(&ctx(), Some(&id), "node-a").await.unwrap();
    assert_eq!((st.interval, st.expires_in), (2, 600));
    assert_eq!(st.provider, "");
    assert_eq!(st.verification_uri, format!("{}/device", svc.url));
    assert_eq!(st.user_code.len(), 9);
    let gh = c.start_github(&ctx(), Some(&id), "node-a").await.unwrap();
    assert_eq!(gh.provider, "github");
    assert_eq!(gh.verification_uri, format!("{}/github/device", svc.url));
    assert_eq!(
        gh.verification_uri_complete,
        format!("{}/github/device?user_code={}", svc.url, &*gh.user_code)
    );
    let e = c
        .start_with_provider(&ctx(), Some(&id), "node-a", "apple")
        .await
        .unwrap_err();
    assert_eq!(
        e.to_string(),
        "login: apple sign-in uses SignInApple, not device flow"
    );
    let e = c
        .start_with_provider(&ctx(), Some(&id), "node-a", "gitlab")
        .await
        .unwrap_err();
    assert_eq!(e.to_string(), "login: unsupported provider \"gitlab\"");
    assert_eq!(
        c.start(&ctx(), None, "x").await.unwrap_err().to_string(),
        "login: identity is required"
    );
    // A bad name: the service answers 400.
    let e = c.start(&ctx(), Some(&id), "bad name!").await.unwrap_err();
    assert_eq!(
        e.to_string(),
        "login service answered 400: {\"error\":\"bad proof\"}"
    );

    let tok = sign_in(&c, &id, "node-a").await;
    assert_eq!(
        (tok.account.sub.as_str(), tok.account.email.as_str()),
        ("p2g-user", "p2g@example.test")
    );
    assert!(tok.mesh.is_none());
    let a = tok.assertion.clone().unwrap();
    assert_eq!(a.claims.iss, svc.url);
    let e = c.poll(&ctx(), &id, &st.device_code).await;
    assert!(
        matches!(e, Ok((Some(_), false))),
        "the first start is still approved: {e:?}"
    );
    // Inside the service's 2 s minimum gap it is slow_down; after it, the redeemed code is gone (410).
    assert_eq!(
        c.poll(&ctx(), &id, &st.device_code).await.unwrap(),
        (None, true)
    );
    // discipline-allow: test-fixed-sleep logintest's device-flow poll interval (2 s) must pass before the next poll is answered; no child readiness is waited on
    tokio::time::sleep(Duration::from_millis(2100)).await;
    assert_eq!(
        c.poll(&ctx(), &id, &st.device_code).await.unwrap_err(),
        ClientError::Sentinel(Sentinel::Expired)
    );

    let res = c
        .register_with_result(&ctx(), &id, &a, "mesh-1")
        .await
        .unwrap();
    assert!(res.ok);
    assert_eq!(
        (res.node_id.as_str(), res.mesh_id.as_str()),
        (id.node_id().as_str(), "mesh-1")
    );
    let e = c.register(&ctx(), &id, &a, "mesh-1").await.unwrap_err();
    assert!(e.is(Sentinel::AssertionUsed));
    assert_eq!(
        e.to_string(),
        "this sign-in was already used to register; run goat2-pen login again"
    );

    // A second node of the account is offered the mesh and cannot register elsewhere.
    let id2 = PenIdentity::generate().unwrap();
    let tok2 = sign_in(&c, &id2, "node-b").await;
    let offered = tok2.mesh.clone().unwrap();
    assert_eq!(offered.mesh_id, "mesh-1");
    let members = offered.members.unwrap();
    assert_eq!(members.len(), 1);
    assert_eq!(
        (members[0].node_id.as_str(), members[0].name.as_str()),
        (id.node_id().as_str(), "node-a")
    );
    let e = c
        .register(&ctx(), &id2, tok2.assertion.as_ref().unwrap(), "mesh-2")
        .await
        .unwrap_err();
    let ClientError::Conflict(conflict) = &e else {
        panic!("{e:?}")
    };
    assert_eq!(
        (conflict.code.as_str(), conflict.existing_mesh_id.as_str()),
        ("mesh_mismatch", "mesh-1")
    );
    assert_eq!(
        e.to_string(),
        "this Google account is registered with another mesh"
    );

    // Entitlement refresh: this service holds no entitlement to hand out; an unregistered node is refused.
    let e = c
        .refresh_entitlement(&ctx(), Some(&id), " p2g-user ", now())
        .await
        .unwrap_err();
    assert_eq!(
        e.to_string(),
        "login service answered 403: {\"error\":\"entitlement_unavailable\"}"
    );
    let e = c
        .refresh_entitlement(&ctx(), Some(&id2), "p2g-user", now())
        .await
        .unwrap_err();
    assert_eq!(
        e.to_string(),
        "login service answered 403: {\"error\":\"node_not_registered\"}"
    );
    assert_eq!(
        c.refresh_entitlement(&ctx(), None, "a", now())
            .await
            .unwrap_err()
            .to_string(),
        "login: identity is required"
    );
    assert_eq!(
        c.refresh_entitlement(&ctx(), Some(&id), " ", now())
            .await
            .unwrap_err()
            .to_string(),
        "login: accountId is required"
    );

    // Early access: the node's proof reaches the code check (no codes here); a bearer the service does not know is
    // retried with the proof; a bearer alone needs a sign-in.
    let e = c
        .redeem_early_access_code(&ctx(), Some(&id), "p2g-user", "", "goat-abcd-efgh", now())
        .await
        .unwrap_err();
    assert_eq!(e, ClientError::Sentinel(Sentinel::InvalidEarlyAccessCode));
    let e = c
        .redeem_early_access_code(
            &ctx(),
            Some(&id),
            "p2g-user",
            "who",
            "GOAT-ABCD-EFGH",
            now(),
        )
        .await
        .unwrap_err();
    assert_eq!(e, ClientError::Sentinel(Sentinel::InvalidEarlyAccessCode));
    let e = c
        .redeem_early_access_code(&ctx(), None, "", "who", "GOAT-ABCD-EFGH", now())
        .await
        .unwrap_err();
    assert_eq!(
        e.to_string(),
        "sign in to redeem an early-access invite code"
    );
    let e = c
        .redeem_early_access_code(&ctx(), Some(&id), "p2g-user", "", "GOAT-1", now())
        .await
        .unwrap_err();
    assert_eq!(e.to_string(), "invalid early-access invite code");
    let e = c
        .redeem_early_access_code(&ctx(), None, "", " ", "GOAT-ABCD-EFGH", now())
        .await
        .unwrap_err();
    assert_eq!(
        e.to_string(),
        "login: bearer entitlement token or signed-in node identity is required"
    );
    let e = c.early_access_status(&ctx(), "who").await.unwrap_err();
    assert_eq!(
        e.to_string(),
        "login service answered 401: {\"error\":\"invalid_bearer\"}"
    );
    assert_eq!(
        c.early_access_status(&ctx(), " ")
            .await
            .unwrap_err()
            .to_string(),
        "login: bearer entitlement token is required"
    );
    let far = Client::new("http://example.com");
    assert_eq!(
        far.early_access_status(&ctx(), "t")
            .await
            .unwrap_err()
            .to_string(),
        "login: bearer auth requires https (or loopback http)"
    );

    // Vouch: a registered member vouches another node into its mesh.
    let id3 = PenIdentity::generate().unwrap();
    let v = c
        .vouch(
            &ctx(),
            Some(&id),
            "p2g-user",
            "mesh-1",
            id3.sign_pub(),
            id3.noise_pub(),
            "node-c",
            now(),
        )
        .await
        .unwrap();
    assert!(v.ok && v.vouched && !v.already_registered);
    assert_eq!(
        (v.node_id.as_str(), v.active_hosts),
        (id3.node_id().as_str(), 2)
    );
    let e = c
        .vouch(
            &ctx(),
            Some(&id),
            "p2g-user",
            "mesh-x",
            id3.sign_pub(),
            id3.noise_pub(),
            "node-c",
            now(),
        )
        .await
        .unwrap_err();
    assert_eq!(e.to_string(), "login: vouch denied (409: mesh_mismatch)");
    let e = c
        .vouch(
            &ctx(),
            Some(&id),
            "p2g-user",
            "mesh-1",
            b"short",
            id3.noise_pub(),
            "x",
            now(),
        )
        .await
        .unwrap_err();
    assert_eq!(
        e.to_string(),
        "login: invalid vouch identity, account, mesh or member keys"
    );

    // Forget, then vouching the forgotten node again is refused for a while.
    c.forget(&ctx(), &id, &id3.node_id(), now()).await.unwrap();
    let e = c
        .vouch(
            &ctx(),
            Some(&id),
            "p2g-user",
            "mesh-1",
            id3.sign_pub(),
            id3.noise_pub(),
            "node-c",
            now(),
        )
        .await
        .unwrap_err();
    let ClientError::Vouch(ve) = &e else {
        panic!("{e:?}")
    };
    assert_eq!(
        (ve.code.as_str(), ve.retry_after_sec, ve.status),
        ("member_forgotten", 2400, 409)
    );
    let e = c
        .forget(&ctx(), &id, "x", now() - Duration::from_secs(3600))
        .await
        .unwrap_err();
    assert_eq!(
        e.to_string(),
        "login service answered 400: {\"error\":\"bad proof or stale ts\"}"
    );

    // Deletion: once, then the account is gone.
    let del = c
        .delete_account(&ctx(), Some(&id), "p2g-user", now())
        .await
        .unwrap();
    assert!(del.deleted);
    assert_eq!(del.account_id, "p2g-user");
    let e = c
        .delete_account(&ctx(), Some(&id), "p2g-user", now())
        .await
        .unwrap_err();
    assert_eq!(e, ClientError::Sentinel(Sentinel::AccountNotFound));
    assert_eq!(
        c.delete_account(&ctx(), None, "a", now())
            .await
            .unwrap_err()
            .to_string(),
        "login: identity is required"
    );
    assert_eq!(
        c.delete_account(&ctx(), Some(&id), "", now())
            .await
            .unwrap_err()
            .to_string(),
        "login: accountId is required"
    );
    drop(svc);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_pending_sign_in_polls_slow_down_and_the_wait_ends_with_its_context() {
    let bin = p2g_support::build_logintest();
    let svc = p2g_support::LoginTest::start(&bin, None);
    let c = Client::new(&svc.url);
    let id = PenIdentity::generate().unwrap();
    let st = c.start(&ctx(), Some(&id), "node-a").await.unwrap();
    assert!(!c.poll(&ctx(), &id, &st.device_code).await.unwrap().1);
    let (tok, slow) = c.poll(&ctx(), &id, &st.device_code).await.unwrap();
    assert!(
        tok.is_none() && slow,
        "a poll inside the 2 s minimum is slow_down"
    );
    let e = c
        .poll(&ctx(), &PenIdentity::generate().unwrap(), &st.device_code)
        .await
        .unwrap_err();
    assert_eq!(
        e.to_string(),
        "login service answered 400: {\"error\":\"bad proof\"}"
    );
    let short = Ctx::background().with_timeout(Duration::from_millis(1500));
    let mut fast = st.clone();
    fast.interval = 1;
    let e = c.wait(&short, &id, &fast).await.unwrap_err();
    assert_eq!(e, ClientError::Ctx(CtxError::DeadlineExceeded));
    assert_eq!(e.to_string(), "context deadline exceeded");
}

#[tokio::test]
async fn a_service_that_is_not_there_is_a_transport_error() {
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    drop(l);
    let e = Client::new(&url).keys(&ctx()).await.unwrap_err();
    let ClientError::Transport { op, url: u, .. } = &e else {
        panic!("{e:?}")
    };
    assert_eq!(
        (op.as_str(), u.as_str()),
        ("Get", format!("{url}/v1/keys").as_str())
    );
    assert!(
        e.to_string()
            .starts_with(&format!("Get \"{url}/v1/keys\": "))
    );
    let e = Client::new("ftp://x").keys(&ctx()).await.unwrap_err();
    assert_eq!(
        e.to_string(),
        "Get \"ftp://x/v1/keys\": unsupported protocol scheme \"ftp\""
    );
}
