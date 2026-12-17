use super::*;
use crate::pen::login::login_kid;
use sha2::{Digest, Sha256};

/// A loopback HTTP/1.1 server answering each connection's one request with the next queued answer.
pub(crate) mod fake_http {
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};

    #[derive(Debug, Clone)]
    pub(crate) struct Seen {
        pub head: String,
        pub body: Vec<u8>,
    }

    impl Seen {
        pub fn header(&self, name: &str) -> Option<String> {
            self.head.lines().skip(1).find_map(|l| {
                let (k, v) = l.split_once(':')?;
                k.trim()
                    .eq_ignore_ascii_case(name)
                    .then(|| v.trim().to_owned())
            })
        }
        pub fn json(&self) -> serde_json::Value {
            serde_json::from_slice(&self.body).expect("json body")
        }
    }

    pub(crate) struct Answer {
        pub status: u16,
        pub headers: Vec<(String, String)>,
        pub body: String,
    }

    pub(crate) fn answer(status: u16, body: &str) -> Answer {
        Answer {
            status,
            headers: Vec::new(),
            body: body.to_owned(),
        }
    }

    pub(crate) struct Server {
        pub url: String,
        pub seen: Arc<Mutex<Vec<Seen>>>,
        pub connections: Arc<AtomicUsize>,
        answers: Arc<Mutex<VecDeque<Answer>>>,
    }

    impl Server {
        pub fn push(&self, a: Answer) {
            self.answers.lock().unwrap().push_back(a);
        }
        pub fn seen(&self, i: usize) -> Seen {
            self.seen.lock().unwrap()[i].clone()
        }
        pub fn connection_count(&self) -> usize {
            self.connections.load(Ordering::SeqCst)
        }
    }

    pub(crate) async fn serve(answers: Vec<Answer>) -> Server {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let url = format!("http://{}", listener.local_addr().expect("addr"));
        let seen = Arc::new(Mutex::new(Vec::new()));
        let connections = Arc::new(AtomicUsize::new(0));
        let answers = Arc::new(Mutex::new(VecDeque::from(answers)));
        let (seen_t, conns_t, answers_t) = (
            Arc::clone(&seen),
            Arc::clone(&connections),
            Arc::clone(&answers),
        );
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                conns_t.fetch_add(1, Ordering::SeqCst);
                let (seen, answers) = (Arc::clone(&seen_t), Arc::clone(&answers_t));
                tokio::spawn(async move {
                    let (rd, mut wr) = tokio::io::split(tcp);
                    let mut rd = BufReader::new(rd);
                    let mut head = String::new();
                    loop {
                        let mut line = String::new();
                        if rd.read_line(&mut line).await.unwrap_or(0) == 0 {
                            return;
                        }
                        if line == "\r\n" {
                            break;
                        }
                        head.push_str(&line);
                    }
                    let len = head
                        .lines()
                        .find_map(|l| {
                            let (k, v) = l.split_once(':')?;
                            k.trim()
                                .eq_ignore_ascii_case("content-length")
                                .then(|| v.trim().parse::<usize>().ok())?
                        })
                        .unwrap_or(0);
                    let mut body = vec![0u8; len];
                    if rd.read_exact(&mut body).await.is_err() {
                        return;
                    }
                    seen.lock().unwrap().push(Seen { head, body });
                    let a = answers
                        .lock()
                        .unwrap()
                        .pop_front()
                        .unwrap_or(answer(500, ""));
                    let mut out = format!(
                        "HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n",
                        a.status,
                        a.body.len()
                    );
                    for (k, v) in a.headers {
                        out.push_str(&format!("{k}: {v}\r\n"));
                    }
                    out.push_str("\r\n");
                    out.push_str(&a.body);
                    let _ = wr.write_all(out.as_bytes()).await;
                    let _ = wr.shutdown().await;
                });
            }
        });
        Server {
            url,
            seen,
            connections,
            answers,
        }
    }
}

use fake_http::{answer, serve};

const TEST: LoginPolicy = LoginPolicy {
    allow_loopback_http: true,
};

fn phone() -> PenIdentity {
    PenIdentity::from_phone_noise_key([0x7a; 32]).expect("phone identity")
}

/// A login service key that issues assertions like Go `login.IssueWithAccount`.
struct Issuer {
    key: PenIdentity,
}

impl Issuer {
    fn new() -> Self {
        Self {
            key: PenIdentity::generate().expect("login key"),
        }
    }
    fn kid(&self) -> String {
        login_kid(self.key.sign_pub())
    }
    fn assertion(
        &self,
        iss: &str,
        sub: &str,
        account_id: &str,
        provider: &str,
        keys: &PenIdentity,
    ) -> serde_json::Value {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let mut body = serde_json::json!({
            "v": 1, "iss": iss, "kid": self.kid(), "sub": sub, "email": "me@example.com",
            "signPub": keys.sign_pub_b64(), "noisePub": keys.noise_pub_b64(), "iat": now, "exp": now + 600,
        });
        if !account_id.is_empty() {
            body["accountId"] = account_id.into();
        }
        if !provider.is_empty() {
            body["provider"] = provider.into();
        }
        let body = body.to_string().into_bytes();
        let mut digest = b"pen-login/1 assertion".to_vec();
        digest.extend_from_slice(&Sha256::digest(&body));
        let sig = self.key.sign_ed25519(&digest).expect("sign");
        serde_json::json!({ "body": encode_b64url(&body), "sig": encode_b64url(&sig) })
    }
    /// A token answer. `account_sub` is the token's account; the assertion names `sub`.
    fn token(
        &self,
        iss: &str,
        sub: &str,
        account_sub: &str,
        provider: &str,
        keys: &PenIdentity,
    ) -> String {
        serde_json::json!({
            "assertion": self.assertion(iss, sub, "", provider, keys),
            "account": { "sub": account_sub, "email": "me@example.com", "provider": provider },
            "loginKey": { "kid": self.kid(), "pub": encode_b64url(self.key.sign_pub()) },
            "mesh": { "meshId": "mesh-1", "members": [
                { "nodeId": "n1", "signPub": "x", "noisePub": "k1", "name": "  Studio  " },
                { "nodeId": "n2", "signPub": "x", "noisePub": "k2", "name": "" },
                { "nodeId": "", "signPub": "x", "noisePub": "k3", "name": "dropped" },
                { "nodeId": "n4", "signPub": "x", "noisePub": "", "name": "dropped" }
            ]},
            "entitlement": "  ent-secret-123  "
        })
        .to_string()
    }
}

fn start_body(interval: Option<i64>, complete: &str) -> String {
    let mut v = serde_json::json!({
        "deviceCode": "DEVCODE", "userCode": "ABCD-EFGH", "verificationUri": "https://login.example/device",
        "expiresIn": 0,
    });
    if let Some(i) = interval {
        v["interval"] = i.into();
    }
    if !complete.is_empty() {
        v["verificationUriComplete"] = complete.into();
    }
    v.to_string()
}

#[test]
fn device_names_slug_like_go() {
    for (raw, want) in [
        ("   ", "mobile-phone"),
        ("  -.Leading dots and dashes-.", "leading-dots-and-dashes"),
        ("Jun's iPhone 15 Pro", "juns-iphone-15-pro"),
        ("MiXeD_Case.Name", "mixed-case-name"),
        ("a--b__c..d", "a-b-c-d"),
        (
            "this is a very long device name that keeps going on",
            "this-is-a-very-long-device-n",
        ),
        ("Ünïcødé phone", "ncd-phone"),
        ("갤럭시 S24", "s24"),
    ] {
        assert_eq!(slug_device_name_for_login(raw), want, "{raw:?}");
    }
    assert_eq!(next_poll_interval(5, false), 5);
    assert_eq!(next_poll_interval(5, true), 10);
}

#[tokio::test]
async fn device_start_signs_with_the_phone_and_normalizes_like_go() {
    for (interval, want) in [
        (None, 2),
        (Some(0), 2),
        (Some(1), 5),
        (Some(2), 2),
        (Some(7), 7),
    ] {
        let srv = serve(vec![answer(200, &start_body(interval, ""))]).await;
        let s = start_device_login(
            &phone(),
            &format!("{}/", srv.url),
            "",
            "Jun's iPhone",
            Duration::from_secs(5),
            TEST,
        )
        .await
        .expect("start");
        assert_eq!(s.interval_sec, want, "interval {interval:?}");
        assert_eq!(s.expires_in_sec, 600);
        assert_eq!(s.provider, "google");
        assert_eq!(s.device_code.as_str(), "DEVCODE");
        assert_eq!(s.verification_uri, "https://login.example/device");
        let seen = srv.seen(0);
        assert!(
            seen.head.starts_with("POST /v1/device/start HTTP/1.1"),
            "{}",
            seen.head
        );
        let body = seen.json();
        assert_eq!(body["name"], "juns-iphone");
        assert_eq!(body["provider"], "google");
        let id = phone();
        let proof = crate::pen::identity::decode_b64url(body["proof"].as_str().unwrap()).unwrap();
        crate::pen::identity::verify_ed25519(
            id.sign_pub(),
            &start_message(id.sign_pub(), id.noise_pub(), "juns-iphone"),
            &proof,
        )
        .expect("the start proof verifies under the phone's key");
    }
    let srv = serve(vec![answer(
        200,
        &start_body(Some(3), "https://login.example/device?user_code=X"),
    )])
    .await;
    let s = start_device_login(
        &phone(),
        &srv.url,
        "GitHub",
        "p",
        Duration::from_secs(5),
        TEST,
    )
    .await
    .unwrap();
    assert_eq!(
        s.verification_uri, "https://login.example/device?user_code=X",
        "complete wins"
    );
    assert_eq!(s.provider, "github");
    let srv = serve(vec![answer(
        200,
        r#"{"deviceCode":"DSECRET","userCode":"U","interval":3,"expiresIn":60}"#,
    )])
    .await;
    let s = start_device_login(&phone(), &srv.url, "", "p", Duration::from_secs(5), TEST)
        .await
        .unwrap();
    assert_eq!(s.verification_uri, format!("{}/device?code=U", srv.url));
    assert_eq!(s.expires_in_sec, 60);
    let printed = format!("{s:?}");
    assert!(!printed.contains("DSECRET"), "{printed}");
    let bridge: serde_json::Value = serde_json::from_str(&s.to_bridge_json()).unwrap();
    assert_eq!(bridge["deviceCode"], "DSECRET");
    assert_eq!(bridge["intervalSec"], 3);
}

#[tokio::test]
async fn device_start_refuses_and_maps_errors() {
    let id = phone();
    assert_eq!(
        start_device_login(
            &id,
            "http://127.0.0.1:1",
            "apple",
            "p",
            Duration::from_secs(1),
            TEST
        )
        .await
        .unwrap_err(),
        LoginServiceError::AppleUsesSignIn
    );
    assert_eq!(
        start_device_login(
            &id,
            "http://127.0.0.1:1",
            "myspace",
            "p",
            Duration::from_secs(1),
            TEST
        )
        .await
        .unwrap_err(),
        LoginServiceError::UnsupportedProvider
    );
    for url in [
        "http://login.example",
        "ftp://x",
        "not a url",
        "https://user:pw@login.example",
        "https://x/?q=1",
    ] {
        assert_eq!(
            start_device_login(&id, url, "", "p", Duration::from_secs(1), TEST)
                .await
                .unwrap_err(),
            LoginServiceError::InvalidUrl,
            "{url}"
        );
    }
    assert_eq!(
        start_device_login(
            &id,
            "http://127.0.0.1:1",
            "",
            "p",
            Duration::from_secs(1),
            LoginPolicy::default()
        )
        .await
        .unwrap_err(),
        LoginServiceError::InvalidUrl,
        "production refuses plain http even to loopback"
    );
    let srv = serve(vec![
        answer(409, r#"{"error":"email_in_use"}"#),
        answer(409, r#"{"error":"something new","message":"secret text"}"#),
        answer(429, ""),
        answer(500, "internal secret text"),
        answer(200, r#"{"deviceCode":"","userCode":"U"}"#),
        answer(302, "secret"),
    ])
    .await;
    let mut errs = Vec::new();
    for _ in 0..6 {
        errs.push(
            start_device_login(&id, &srv.url, "", "p", Duration::from_secs(5), TEST)
                .await
                .unwrap_err(),
        );
    }
    assert_eq!(
        errs,
        vec![
            LoginServiceError::Conflict(LoginConflict::EmailConflict),
            LoginServiceError::Conflict(LoginConflict::Other),
            LoginServiceError::RateLimited,
            LoginServiceError::Http(500),
            LoginServiceError::Malformed("device/start"),
            LoginServiceError::Http(302),
        ]
    );
    for e in &errs {
        assert!(!format!("{e} {e:?}").contains("secret"), "{e:?}");
    }
    assert_eq!(srv.connection_count(), 6, "a redirect is never followed");
}

#[tokio::test]
async fn a_poll_maps_each_status_like_go() {
    let id = phone();
    let srv = serve(vec![
        answer(428, r#"{"status":"pending"}"#),
        answer(429, r#"{"status":"slow_down"}"#),
        answer(410, ""),
        answer(403, ""),
        answer(409, r#"{"error":"assertion_used"}"#),
        answer(409, r#"{"error":"zzz"}"#),
        answer(502, "upstream secret"),
        answer(200, r#"{"assertion":null}"#),
    ])
    .await;
    let poll = || {
        poll_device_token(
            &id,
            &srv.url,
            "Q09ERQ",
            Duration::from_secs(5),
            TEST,
            ChannelTag::Release,
        )
    };
    assert!(matches!(
        poll().await,
        Ok(DevicePoll::Pending { slow_down: false })
    ));
    assert!(matches!(
        poll().await,
        Ok(DevicePoll::Pending { slow_down: true })
    ));
    assert_eq!(poll().await.unwrap_err(), LoginServiceError::Expired);
    assert_eq!(poll().await.unwrap_err(), LoginServiceError::Denied);
    assert_eq!(
        poll().await.unwrap_err(),
        LoginServiceError::Conflict(LoginConflict::AssertionUsed)
    );
    assert_eq!(
        poll().await.unwrap_err(),
        LoginServiceError::Conflict(LoginConflict::Other)
    );
    assert_eq!(poll().await.unwrap_err(), LoginServiceError::Http(502));
    assert_eq!(
        poll().await.unwrap_err(),
        LoginServiceError::Malformed("token")
    );
    let body = srv.seen(0).json();
    assert_eq!(body["deviceCode"], "Q09ERQ");
    let proof = crate::pen::identity::decode_b64url(body["proof"].as_str().unwrap()).unwrap();
    crate::pen::identity::verify_ed25519(id.sign_pub(), &poll_message("Q09ERQ"), &proof)
        .expect("poll proof");
    assert_eq!(
        poll_device_token(
            &id,
            &srv.url,
            "  ",
            Duration::from_secs(1),
            TEST,
            ChannelTag::Release
        )
        .await
        .unwrap_err(),
        LoginServiceError::DeviceCodeRequired
    );
    assert_eq!(
        DevicePoll::Pending { slow_down: true }
            .to_bridge_json()
            .as_str(),
        r#"{"pending":true,"slowDown":true}"#
    );
    assert_eq!(
        DevicePoll::Pending { slow_down: false }
            .to_bridge_json()
            .as_str(),
        r#"{"pending":true}"#
    );
}

#[tokio::test]
async fn a_signed_in_token_is_verified_and_shaped_like_go() {
    let id = phone();
    let issuer = Issuer::new();
    let srv = serve(vec![]).await;
    srv.push(answer(
        200,
        &issuer.token(&srv.url, "1001", "1001", "", &id),
    ));
    let out = poll_device_token(
        &id,
        &format!("{}/", srv.url),
        "C",
        Duration::from_secs(5),
        TEST,
        ChannelTag::Release,
    )
    .await
    .expect("signed in");
    let DevicePoll::SignedIn(s) = out else {
        panic!("not signed in")
    };
    assert_eq!(s.account_id, "1001");
    assert_eq!(s.provider, "google");
    assert_eq!(s.mesh_id, "mesh-1");
    assert_eq!(s.entitlement.as_str(), "ent-secret-123");
    let relays = compiled_relays(ChannelTag::Release);
    assert_eq!(
        s.members,
        vec![
            OfferedMember {
                node_id: "n1".into(),
                name: "Studio".into(),
                noise_pub: "k1".into(),
                relays: relays.clone()
            },
            OfferedMember {
                node_id: "n2".into(),
                name: "n2".into(),
                noise_pub: "k2".into(),
                relays: relays.clone()
            },
        ]
    );
    let bridge: serde_json::Value = serde_json::from_str(&s.to_bridge_json()).unwrap();
    assert_eq!(bridge["pending"], false);
    assert_eq!(bridge["accountId"], "1001");
    assert_eq!(bridge["entitlement"], "ent-secret-123");
    assert_eq!(bridge["members"][0]["relays"], serde_json::json!(relays));
    let a: serde_json::Value = serde_json::from_str(&s.assertion_json).unwrap();
    assert_eq!(a.as_object().unwrap().len(), 2);
    assert!(a["body"].is_string() && a["sig"].is_string());
    let printed = format!("{s:?}");
    assert!(
        !printed.contains("ent-secret") && !printed.contains("assertion_json"),
        "{printed}"
    );
}

#[tokio::test]
async fn a_token_not_bound_to_this_phone_service_or_account_is_refused() {
    let id = phone();
    let other = PenIdentity::generate().unwrap();
    let issuer = Issuer::new();
    let srv = serve(vec![]).await;
    let url = srv.url.clone();
    srv.push(answer(200, &issuer.token(&url, "1001", "1001", "", &other)));
    srv.push(answer(
        200,
        &issuer.token("https://login.other", "1001", "1001", "", &id),
    ));
    srv.push(answer(200, &issuer.token(&url, "1001", "2002", "", &id)));
    let mut forged =
        serde_json::from_str::<serde_json::Value>(&issuer.token(&url, "1001", "1001", "", &id))
            .unwrap();
    forged["loginKey"]["pub"] = encode_b64url(other.sign_pub()).into();
    srv.push(answer(200, &forged.to_string()));
    let poll = || {
        poll_device_token(
            &id,
            &url,
            "C",
            Duration::from_secs(5),
            TEST,
            ChannelTag::Release,
        )
    };
    assert_eq!(
        poll().await.unwrap_err(),
        LoginServiceError::NotBound,
        "assertion for other keys"
    );
    assert_eq!(
        poll().await.unwrap_err(),
        LoginServiceError::NotBound,
        "another issuer"
    );
    assert_eq!(
        poll().await.unwrap_err(),
        LoginServiceError::NotBound,
        "another account"
    );
    assert_eq!(
        poll().await.unwrap_err(),
        LoginServiceError::AssertionInvalid,
        "a key that did not sign it"
    );
}

#[tokio::test]
async fn apple_sign_in_is_verified_and_every_failure_is_opaque() {
    let id = phone();
    let issuer = Issuer::new();
    let apple = |srv: &fake_http::Server, tok: &str, nonce: &str| {
        let url = srv.url.clone();
        let (tok, nonce) = (tok.to_owned(), nonce.to_owned());
        let id = &id;
        async move {
            sign_in_with_apple(
                id,
                &url,
                "Jun's iPhone",
                &tok,
                "",
                &nonce,
                Duration::from_secs(5),
                TEST,
                ChannelTag::Release,
            )
            .await
        }
    };
    let srv = serve(vec![]).await;
    assert_eq!(
        apple(&srv, " ", "n").await.unwrap_err(),
        LoginServiceError::AppleInputRequired
    );
    assert_eq!(
        apple(&srv, "t", " ").await.unwrap_err(),
        LoginServiceError::AppleInputRequired
    );
    assert_eq!(srv.connection_count(), 0);
    srv.push(answer(
        200,
        &issuer.token(&srv.url, "apple_subject", "apple_subject", "apple", &id),
    ));
    let s = apple(&srv, "fixture", "nonce")
        .await
        .expect("apple sign-in");
    assert_eq!(s.provider, "apple");
    let body = srv.seen(0).json();
    assert!(
        srv.seen(0)
            .head
            .starts_with("POST /v1/apple/signin HTTP/1.1")
    );
    assert_eq!(body["name"], "juns-iphone");
    assert_eq!(body["nonce"], "nonce");
    assert!(body.get("authorizationCode").is_none());
    let proof = crate::pen::identity::decode_b64url(body["proof"].as_str().unwrap()).unwrap();
    crate::pen::identity::verify_ed25519(
        id.sign_pub(),
        &apple_signin_message(
            id.sign_pub(),
            id.noise_pub(),
            "juns-iphone",
            "fixture",
            "nonce",
        ),
        &proof,
    )
    .expect("apple proof");
    srv.push(answer(403, r#"{"error":"denied","detail":"apple-secret"}"#));
    srv.push(answer(
        200,
        &issuer.token(&srv.url, "g", "g", "google", &id),
    ));
    srv.push(answer(409, r#"{"error":"identity_linked"}"#));
    for _ in 0..3 {
        let e = apple(&srv, "fixture", "nonce").await.unwrap_err();
        assert_eq!(e, LoginServiceError::AppleNotVerified);
    }
}

#[tokio::test]
async fn token_and_assertion_shapes_are_strict() {
    let id = phone();
    let issuer = Issuer::new();
    let srv = serve(vec![]).await;
    let url = srv.url.clone();
    let good: serde_json::Value =
        serde_json::from_str(&issuer.token(&url, "1001", "1001", "", &id)).unwrap();
    let mut extra = good.clone();
    extra["assertion"]["extra"] = "x".into();
    let mut positional = good.clone();
    positional["assertion"] =
        serde_json::json!([good["assertion"]["body"], good["assertion"]["sig"]]);
    srv.push(answer(200, &extra.to_string()));
    srv.push(answer(200, &positional.to_string()));
    srv.push(answer(200, "[1,2,3]"));
    srv.push(answer(200, &good.to_string()));
    let poll = || {
        poll_device_token(
            &id,
            &url,
            "C",
            Duration::from_secs(5),
            TEST,
            ChannelTag::Release,
        )
    };
    assert_eq!(
        poll().await.unwrap_err(),
        LoginServiceError::Malformed("token"),
        "unknown assertion member"
    );
    assert_eq!(
        poll().await.unwrap_err(),
        LoginServiceError::Malformed("token"),
        "positional assertion"
    );
    assert_eq!(
        poll().await.unwrap_err(),
        LoginServiceError::Malformed("token"),
        "positional token"
    );
    assert!(matches!(poll().await, Ok(DevicePoll::SignedIn(_))));
}
