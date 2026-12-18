//! The login client's HTTP rules against a scripted local server: Wait's slow_down back-off, a poll answer read past
//! the wait's deadline (#4131) and dropped only on a cancel, no redirect, the 1 MiB body limit, the Bearer retry with
//! the node's proof, request bodies in Go's map order and the status-code mapping of each call.

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use goat2_pen_node::account::client::{
    AfterFn, BODY_LIMIT, Client, ClientError, Ctx, Sentinel, Start,
};
use goat2_pen_proto::identity::PenIdentity;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

#[derive(Debug, Clone)]
struct Seen {
    method: String,
    path: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

struct Reply {
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
    delay: Duration,
}

fn reply(status: u16, body: &str) -> Reply {
    Reply {
        status,
        headers: Vec::new(),
        body: body.as_bytes().to_vec(),
        delay: Duration::ZERO,
    }
}

type Script = Arc<dyn Fn(&Seen, usize) -> Reply + Send + Sync>;

/// A one-request-per-connection HTTP/1.1 server answering from `script` (the request and its index).
async fn serve(script: Script) -> (String, Arc<Mutex<Vec<Seen>>>) {
    goat2_pen_node::account::client::forbid_default_url_for_tests();
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s = Arc::clone(&seen);
    tokio::spawn(async move {
        loop {
            let Ok((mut c, _)) = l.accept().await else {
                return;
            };
            let (script, seen) = (Arc::clone(&script), Arc::clone(&s));
            tokio::spawn(async move {
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let head_end = loop {
                    let n = c.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break i + 4;
                    }
                };
                let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                let mut lines = head.split("\r\n");
                let mut first = lines.next().unwrap().split(' ');
                let (method, path) = (
                    first.next().unwrap().to_owned(),
                    first.next().unwrap().to_owned(),
                );
                let headers: Vec<(String, String)> = lines
                    .filter_map(|l| {
                        l.split_once(": ")
                            .map(|(k, v)| (k.to_owned(), v.to_owned()))
                    })
                    .collect();
                let len: usize = headers
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
                    .map_or(0, |(_, v)| v.parse().unwrap());
                while buf.len() < head_end + len {
                    let n = c.read(&mut chunk).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    buf.extend_from_slice(&chunk[..n]);
                }
                let req = Seen {
                    method,
                    path,
                    headers,
                    body: String::from_utf8_lossy(&buf[head_end..]).to_string(),
                };
                let idx = {
                    let mut s = seen.lock().unwrap();
                    s.push(req.clone());
                    s.len() - 1
                };
                let r = script(&req, idx);
                // discipline-allow: test-fixed-sleep the scripted in-process service's answer delay is the behavior under test
                tokio::time::sleep(r.delay).await;
                let mut out = format!(
                    "HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n",
                    r.status,
                    r.body.len()
                );
                for (k, v) in &r.headers {
                    out.push_str(&format!("{k}: {v}\r\n"));
                }
                out.push_str("\r\n");
                let _ = c.write_all(out.as_bytes()).await;
                let _ = c.write_all(&r.body).await;
                let _ = c.shutdown().await;
            });
        }
    });
    (url, seen)
}

fn start(interval: i64) -> Start {
    Start {
        device_code: "dc".into(),
        user_code: "AB-CD".into(),
        interval,
        ..Start::default()
    }
}

fn recording_after(log: &Arc<Mutex<Vec<Duration>>>) -> AfterFn {
    let log = Arc::clone(log);
    Arc::new(move |d| {
        log.lock().unwrap().push(d);
        Box::pin(async {})
    })
}

#[tokio::test]
async fn wait_adds_five_seconds_after_each_slow_down_and_stops_on_a_denial() {
    let codes = [429, 428, 429, 403];
    let (url, seen) = serve(Arc::new(move |_, i| reply(codes[i], "{}"))).await;
    let waits = Arc::new(Mutex::new(Vec::new()));
    let mut c = Client::new(&url);
    c.after = Some(recording_after(&waits));
    let id = PenIdentity::generate().unwrap();
    let e = c
        .wait(&Ctx::background(), &id, &start(1))
        .await
        .unwrap_err();
    assert_eq!(e, ClientError::Sentinel(Sentinel::Denied));
    let s = |n| Duration::from_secs(n);
    assert_eq!(*waits.lock().unwrap(), vec![s(1), s(6), s(6), s(11)]);
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 4);
    let r = &seen[0];
    assert_eq!(
        (r.method.as_str(), r.path.as_str()),
        ("POST", "/v1/device/token")
    );
    assert_eq!(r.header("content-type"), Some("application/json"));
    let body: serde_json::Value = serde_json::from_str(&r.body).unwrap();
    assert_eq!(body["deviceCode"], "dc");
    assert!(
        r.body.starts_with("{\"deviceCode\":\"dc\",\"proof\":\""),
        "Go's sorted map order: {}",
        r.body
    );
}

#[tokio::test]
async fn a_poll_out_when_the_wait_ends_is_still_read_and_a_cancel_drops_it() {
    let (url, _) = serve(Arc::new(|_, _| Reply {
        delay: Duration::from_millis(1200),
        ..reply(403, "{}")
    }))
    .await;
    let mut c = Client::new(&url);
    let waits = Arc::new(Mutex::new(Vec::new()));
    c.after = Some(recording_after(&waits));
    let id = PenIdentity::generate().unwrap();
    let short = Ctx::background().with_timeout(Duration::from_millis(300));
    let e = c.wait(&short, &id, &start(1)).await.unwrap_err();
    assert_eq!(
        e,
        ClientError::Sentinel(Sentinel::Denied),
        "the answer that came after the deadline counts"
    );
    let (ctx, cancel) = Ctx::background().with_cancel();
    tokio::spawn(async move {
        // discipline-allow: test-fixed-sleep the cancel lands while the wait under test runs; the service is in-process, no child
        tokio::time::sleep(Duration::from_millis(300)).await;
        cancel.cancel();
    });
    let e = c.wait(&ctx, &id, &start(1)).await.unwrap_err();
    assert_eq!(
        e.to_string(),
        format!("Post \"{url}/v1/device/token\": context canceled")
    );
}

#[tokio::test]
async fn no_redirect_is_followed_and_bodies_stop_at_one_mib() {
    let (url, seen) = serve(Arc::new(|r, _| {
        if r.path == "/v1/keys" {
            Reply {
                headers: vec![("Location", "http://127.0.0.1:1/v1/keys".into())],
                ..reply(302, "moved")
            }
        } else {
            Reply {
                body: vec![b'a'; BODY_LIMIT + 10],
                ..reply(500, "")
            }
        }
    }))
    .await;
    let c = Client::new(&url);
    let e = c.keys(&Ctx::background()).await.unwrap_err();
    assert_eq!(e.to_string(), "login service answered 302: moved");
    assert_eq!(seen.lock().unwrap().len(), 1);
    let id = PenIdentity::generate().unwrap();
    let e = c
        .forget(&Ctx::background(), &id, "n", SystemTime::now())
        .await
        .unwrap_err();
    let ClientError::Http(h) = e else { panic!() };
    assert_eq!((h.status, h.body.len()), (500, BODY_LIMIT));
}

#[tokio::test]
async fn a_refused_bearer_is_retried_with_the_proof_alone() {
    let (url, seen) = serve(Arc::new(|r, _| {
        if r.header("authorization").is_some() {
            reply(401, "{\"error\":\"invalid_bearer\"}")
        } else {
            reply(200, "{\"redeemed\":true,\"accountId\":\"acct\",\"relayAllowed\":true,\"tier\":\"pro\",\"maxHosts\":15,\"entitlement\":\" jwt \"}")
        }
    }))
    .await;
    let c = Client::new(&url);
    let id = PenIdentity::generate().unwrap();
    let res = c
        .redeem_early_access_code(
            &Ctx::background(),
            Some(&id),
            " acct ",
            " tok ",
            " goat-ab12-cd34 ",
            SystemTime::now(),
        )
        .await
        .unwrap();
    assert_eq!(
        (res.status.as_str(), res.tier.as_str(), res.max_hosts),
        ("early_access", "pro", Some(15))
    );
    assert_eq!(&*res.entitlement, " jwt ");
    let answer = goat2_pen_proto::control::goencode::marshal(&res.to_answer()).unwrap();
    assert_eq!(
        String::from_utf8(answer).unwrap(),
        "{\"redeemed\":true,\"accountId\":\"acct\",\"status\":\"early_access\",\"relayAllowed\":true,\"tier\":\"pro\",\"maxHosts\":15}"
    );
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].header("authorization"), Some("Bearer tok"));
    assert_eq!(seen[1].header("authorization"), None);
    for r in seen.iter() {
        let b: serde_json::Value = serde_json::from_str(&r.body).unwrap();
        assert_eq!(
            (b["code"].as_str(), b["accountId"].as_str()),
            (Some("GOAT-AB12-CD34"), Some("acct"))
        );
        let keys: Vec<&str> = r
            .body
            .split("\":")
            .filter_map(|k| k.rsplit('"').next())
            .collect();
        assert_eq!(keys[..5], ["accountId", "by", "code", "proof", "ts"]);
    }
}

#[tokio::test]
async fn each_call_maps_the_service_answers_as_go_does() {
    let table: Arc<Mutex<Vec<(u16, &'static str)>>> = Arc::new(Mutex::new(Vec::new()));
    let t = Arc::clone(&table);
    let (url, _) = serve(Arc::new(move |_, _| {
        let (code, body) = t.lock().unwrap().remove(0);
        reply(code, body)
    }))
    .await;
    let c = Client::new(&url);
    let id = PenIdentity::generate().unwrap();
    let bg = Ctx::background();
    let push = |x: (u16, &'static str)| table.lock().unwrap().push(x);
    let redeem = || {
        c.redeem_early_access_code(
            &bg,
            Some(&id),
            "acct",
            "",
            "GOAT-AB12-CD34",
            SystemTime::now(),
        )
    };
    for (code, body, want) in [
        (
            410,
            "{\"error\":\"code_revoked\"}",
            "this early-access invite code has been revoked",
        ),
        (
            410,
            "{\"code\":\"code_exhausted\"}",
            "this early-access invite code has already reached its usage limit",
        ),
        (410, "{}", "this early-access invite code has expired"),
        (409, "{}", "this account has already redeemed early access"),
        (
            409,
            "{\"error\":\"x\",\"message\":\"server says\"}",
            "server says",
        ),
        (429, "{}", "too many requests; try again shortly"),
        (401, "{}", "sign in to redeem an early-access invite code"),
        (400, "{}", "invalid early-access invite code"),
        (200, "{}", "login: malformed early-access answer: <nil>"),
        (
            200,
            "{\"redeemed\":\"yes\"}",
            "login: malformed early-access answer: json: cannot unmarshal string into Go struct field EarlyAccessStatus.redeemed of type bool",
        ),
        (
            502,
            "bad gateway\n",
            "login service answered 502: bad gateway",
        ),
    ] {
        push((code, body));
        assert_eq!(
            redeem().await.unwrap_err().to_string(),
            want,
            "{code} {body}"
        );
    }
    for (code, body, want) in [
        (409, "{}", "this account is currently being deleted"),
        (429, "{}", "too many requests; try again shortly"),
        (
            200,
            "{\"deviceCode\":\"\",\"userCode\":\"u\"}",
            "login: malformed device/start answer",
        ),
        (500, "", "login service answered 500: "),
    ] {
        push((code, body));
        assert_eq!(
            c.start(&bg, Some(&id), "n").await.unwrap_err().to_string(),
            want
        );
    }
    push((
        200,
        "{\"deviceCode\":\"d\",\"userCode\":\"u\",\"interval\":0}",
    ));
    assert_eq!(
        c.start_github(&bg, Some(&id), "n").await.unwrap().interval,
        2
    );
    for (code, body, want) in [
        (
            200,
            "{\"status\":\"active\",\"tier\":\"waitlist\",\"relayAllowed\":false}",
            "waitlist",
        ),
        (
            200,
            "{\"status\":\"active\",\"tier\":\"free\",\"relayAllowed\":true}",
            "active",
        ),
    ] {
        push((code, body));
        assert_eq!(c.early_access_status(&bg, "t").await.unwrap().status, want);
    }
    push((200, "{}"));
    assert_eq!(
        c.early_access_status(&bg, "t")
            .await
            .unwrap_err()
            .to_string(),
        "login: malformed early-access status: <nil>"
    );
    push((404, "{}"));
    assert_eq!(
        c.early_access_status(&bg, "t").await.unwrap_err(),
        ClientError::Sentinel(Sentinel::AccountNotFound)
    );
    push((204, ""));
    let d = c
        .delete_account(&bg, Some(&id), "acct", SystemTime::now())
        .await
        .unwrap();
    assert!(d.deleted && d.account_id == "acct" && !d.already);
    push((
        200,
        "{\"deleted\":false,\"alreadyDeleted\":true,\"accountId\":\"\"}",
    ));
    let d = c
        .delete_account(&bg, Some(&id), "acct", SystemTime::now())
        .await
        .unwrap();
    assert!(d.deleted && d.already && d.account_id == "acct");
    push((409, "{}"));
    assert!(
        c.delete_account(&bg, Some(&id), "acct", SystemTime::now())
            .await
            .unwrap_err()
            .is(Sentinel::AccountDeleting)
    );
    push((200, "{\"ok\":false,\"entitlement\":\" e \"}"));
    let a = goat2_pen_proto::login::Assertion {
        body: b"{}".to_vec(),
        sig: [0; 64],
        claims: Default::default(),
    };
    let r = c.register_with_result(&bg, &id, &a, "m").await.unwrap();
    assert!(!r.ok, "Go decodes the body over its OK: true");
    assert_eq!(&*r.entitlement, "e");
    push((200, "  "));
    assert!(c.register_with_result(&bg, &id, &a, "m").await.unwrap().ok);
    push((200, "{\"entitlement\":\"  \"}"));
    assert_eq!(
        c.refresh_entitlement(&bg, Some(&id), "acct", SystemTime::now())
            .await
            .unwrap_err()
            .to_string(),
        "login: entitlement refresh returned empty token"
    );
    push((200, "{\"ok\":true}"));
    let e = c
        .vouch(
            &bg,
            Some(&id),
            "a",
            "m",
            &[1; 32],
            &[2; 32],
            "n",
            SystemTime::now(),
        )
        .await
        .unwrap_err();
    assert_eq!(e.to_string(), "login: invalid vouch answer");
    push((
        409,
        "{\"error\":\"DEVICE_LIMIT_REACHED\",\"limit\":3,\"activeHosts\":3,\"deviceKind\":\"host\"}",
    ));
    let e = c
        .vouch(
            &bg,
            Some(&id),
            "a",
            "m",
            &[1; 32],
            &[2; 32],
            "n",
            SystemTime::now(),
        )
        .await
        .unwrap_err();
    assert_eq!(e.to_string(), "login: device limit reached (3/3)");
    push((500, "oops"));
    let e = c
        .vouch(
            &bg,
            Some(&id),
            "a",
            "m",
            &[1; 32],
            &[2; 32],
            "n",
            SystemTime::now(),
        )
        .await
        .unwrap_err();
    assert_eq!(e.to_string(), "login service answered 500: oops");
    push((403, "{}"));
    let e = c
        .sign_in_apple(&bg, Some(&id), "node-a", "tok", "", "")
        .await
        .unwrap_err();
    assert_eq!(e, ClientError::Sentinel(Sentinel::Denied));
    push((409, "{}"));
    let e = c
        .sign_in_apple(&bg, Some(&id), "node-a", "tok", "code", "n")
        .await
        .unwrap_err();
    assert!(e.is(Sentinel::IdentityAlreadyLinked));
    assert_eq!(
        c.sign_in_apple(&bg, Some(&id), "bad name", "t", "", "")
            .await
            .unwrap_err()
            .to_string(),
        "login: invalid node name \"bad name\""
    );
    assert_eq!(
        c.sign_in_apple(&bg, Some(&id), "n", " ", "", "")
            .await
            .unwrap_err()
            .to_string(),
        "login: apple identityToken is required"
    );
    push((200, "{\"account\":{\"sub\":\"s\",\"accountId\":\"acct\"}}"));
    let acct = c
        .link_identity(&bg, Some(&id), Some(&a), "github", "tok", "", "")
        .await
        .unwrap();
    assert_eq!(acct.canonical_account_id(), "acct");
    push((409, "{\"error\":\"email_in_use\"}"));
    let e = c
        .link_identity(&bg, Some(&id), Some(&a), "github", "tok", "", "")
        .await
        .unwrap_err();
    assert!(e.is(Sentinel::EmailConflict));
    assert_eq!(
        c.link_identity(&bg, Some(&id), None, "github", "t", "", "")
            .await
            .unwrap_err()
            .to_string(),
        "login: identity and assertion are required"
    );
    assert!(table.lock().unwrap().is_empty());
}
