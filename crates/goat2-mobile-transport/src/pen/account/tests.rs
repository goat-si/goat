use super::*;
use crate::pen::client::PenDialOptions;
use crate::pen::noise::{KIND_ACCOUNT, PqMode, ResponderHandshake, pair_code, pair_sas};
use crate::pen::wire::ChannelTag;
use futures_util::{SinkExt, StreamExt};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

#[test]
fn labels_and_platforms_follow_go() {
    assert_eq!(normalize_device_label("  "), "Phone");
    assert_eq!(normalize_device_label("  Jun's iPhone  "), "Jun's iPhone");
    let long = "a".repeat(80);
    assert_eq!(normalize_device_label(&long).len(), 64);
    // A multi-byte character across byte 64 is cut whole, never split.
    let edge = format!("{}é", "a".repeat(63));
    assert_eq!(normalize_device_label(&edge), "a".repeat(63));
    assert_eq!(normalize_platform(" iOS "), "ios");
    assert_eq!(normalize_platform("ANDROID"), "android");
    assert_eq!(normalize_platform("ipados"), "mobile");
    assert_eq!(normalize_platform(""), "mobile");
}

#[test]
fn the_request_keeps_the_assertion_order_and_escapes_like_go() {
    let assertion = "{ \"z\": 1,\n  \"a\": \"x <y> & z\", \"s\": \"keep  spaces\" }";
    let req = phone_admit_request(assertion, "Tom & <Jerry>", "ios").expect("request");
    assert_eq!(
        String::from_utf8(req.to_vec()).unwrap(),
        "{\"t\":\"phone-admit\",\"assertion\":{\"z\":1,\"a\":\"x \\u003cy\\u003e \\u0026 z\",\"s\":\"keep  spaces\"},\"deviceName\":\"Tom \\u0026 \\u003cJerry\\u003e\",\"platform\":\"ios\"}"
    );
    // The bytes parse back to the same values.
    let v: serde_json::Value = serde_json::from_slice(&req).unwrap();
    assert_eq!(v["assertion"]["a"], "x <y> & z");
    assert_eq!(v["deviceName"], "Tom & <Jerry>");
}

#[test]
fn bad_assertions_and_oversized_requests_are_refused_before_any_dial() {
    for bad in ["", "   ", "{", "not json", "{\"a\":1} trailing"] {
        assert!(
            matches!(
                phone_admit_request(bad, "Phone", "ios"),
                Err(AccountAdmitError::InvalidAssertion)
            ),
            "{bad:?}"
        );
    }
    let big = format!("{{\"x\":\"{}\"}}", "a".repeat(PHONE_ADMIT_MAX_BYTES));
    assert!(matches!(
        phone_admit_request(&big, "Phone", "ios"),
        Err(AccountAdmitError::RequestTooLarge)
    ));
}

#[test]
fn a_reply_must_be_queued_with_an_id_and_the_same_code() {
    let ok = br#"{"t":"queued","id":"r1","code":"123456","machineName":"Mac","nodeId":"n","noisePub":"k","expiresAt":"later","extra":true}"#;
    let admit = verify_phone_admit_reply(ok, "123456").expect("queued");
    assert_eq!(admit.request_id, "r1");
    assert_eq!(admit.machine_name, "Mac");
    assert!(matches!(
        verify_phone_admit_reply(ok, "123457"),
        Err(AccountAdmitError::SasMismatch)
    ));
    assert!(matches!(
        verify_phone_admit_reply(ok, "12345"),
        Err(AccountAdmitError::SasMismatch)
    ));
    assert!(matches!(
        verify_phone_admit_reply(br#"{"t":"denied","id":"r1","code":"123456"}"#, "123456"),
        Err(AccountAdmitError::UnexpectedReply)
    ));
    assert!(matches!(
        verify_phone_admit_reply(br#"{"t":"queued","code":"123456"}"#, "123456"),
        Err(AccountAdmitError::UnexpectedReply)
    ));
    assert!(matches!(
        verify_phone_admit_reply(b"nope", "1"),
        Err(AccountAdmitError::InvalidReply)
    ));
    let big = vec![b' '; PHONE_ADMIT_MAX_BYTES + 1];
    assert!(matches!(
        verify_phone_admit_reply(&big, "1"),
        Err(AccountAdmitError::ReplyTooLarge)
    ));
}

enum Answer {
    RightCode,
    WrongCode,
}

/// A node speaking just enough of a kind 0x04 session: one raw request record in, one raw reply out.
async fn account_node(
    answer: Answer,
) -> (
    String,
    PenIdentity,
    tokio::task::JoinHandle<serde_json::Value>,
) {
    let node = PenIdentity::generate().expect("node identity");
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("listen");
    let relay = format!("http://{}", listener.local_addr().unwrap());
    let node_for_task = PenIdentity::from_seeds(*node.sign_seed(), *node.noise_priv()).unwrap();
    let task = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.expect("accept");
        let mut ws = tokio_tungstenite::accept_async(tcp).await.expect("ws");
        let next = |m: Option<Result<Message, _>>| match m {
            Some(Ok(Message::Binary(b))) => b.to_vec(),
            other => panic!("expected a binary record, got {other:?}"),
        };
        let msg1 = next(ws.next().await);
        let hs = ResponderHandshake::read_message1(
            ChannelTag::Release,
            &node_for_task,
            &node_for_task.node_id(),
            &msg1,
            PqMode::Off,
        )
        .expect("message 1");
        assert_eq!(hs.payload.stream, "account-phone");
        assert_eq!(hs.payload.name.as_deref(), Some("Phone"));
        assert_eq!(msg1[0], KIND_ACCOUNT);
        let mut eph = [0u8; 32];
        getrandom::fill(&mut eph).unwrap();
        let (msg2, pending) = hs.write_message2(None, eph, None).expect("message 2");
        ws.send(Message::Binary(msg2.into())).await.unwrap();
        let confirm = next(ws.next().await);
        let mut session = pending.confirm(&[&confirm]).expect("confirm");
        let request = session
            .recv
            .decrypt_record(&next(ws.next().await))
            .expect("request");
        let code = match answer {
            Answer::RightCode => pair_code(&pair_sas(&session.handshake_hash)),
            Answer::WrongCode => "000000".to_owned(),
        };
        let reply = format!(r#"{{"t":"queued","id":"req-1","code":"{code}","machineName":"Mac"}}"#);
        let ct = session.send.encrypt_record(reply.as_bytes()).unwrap();
        ws.send(Message::Binary(ct.into())).await.unwrap();
        // The phone closes 1000 after the reply.
        let mut closed = None;
        while let Some(Ok(m)) = ws.next().await {
            if let Message::Close(f) = m {
                closed = f.map(|f| u16::from(f.code));
                break;
            }
        }
        assert_eq!(closed, Some(1000));
        serde_json::from_slice(&request).expect("request json")
    });
    (relay, node, task)
}

fn opts_for(relay: String, node: &PenIdentity) -> PenDialOptions {
    PenDialOptions {
        channel: ChannelTag::Release,
        node_id: node.node_id(),
        remote_noise_pub: *node.noise_pub(),
        relays: vec![relay],
        direct: Vec::new(),
        service: String::new(),
        ws_path: "/".into(),
        pq_mode: PqMode::Off,
        offer_rekey: true,
        ask_refusal: false,
        timeout: Duration::from_secs(10),
        allow_loopback_direct: false,
        enforce_relay_allowlist: false,
        fallback_relays: Vec::new(),
    }
}

fn request() -> AccountAdmitRequest {
    AccountAdmitRequest {
        assertion_json: r#"{ "v": 1, "sig": "abc" }"#.into(),
        device_name: "".into(),
        platform: "Android".into(),
    }
}

#[tokio::test]
async fn an_admission_sends_one_raw_record_and_checks_the_code() {
    let (relay, node, task) = account_node(Answer::RightCode).await;
    let phone = PenIdentity::generate().unwrap();
    let admit = account_phone_admit(
        &opts_for(relay, &node),
        &phone,
        &RelayWinnerCache::new(),
        &CachedHints::default(),
        &Notify::new(),
        &AtomicBool::new(false),
        &request(),
    )
    .await
    .expect("queued");
    assert_eq!(admit.request_id, "req-1");
    assert_eq!(admit.code.len(), 6);
    let sent = task.await.unwrap();
    assert_eq!(sent["t"], "phone-admit");
    assert_eq!(sent["assertion"]["sig"], "abc");
    assert_eq!(sent["deviceName"], "Phone");
    assert_eq!(sent["platform"], "android");
}

#[tokio::test]
async fn a_code_that_does_not_match_the_session_is_refused() {
    let (relay, node, task) = account_node(Answer::WrongCode).await;
    let phone = PenIdentity::generate().unwrap();
    let res = account_phone_admit(
        &opts_for(relay, &node),
        &phone,
        &RelayWinnerCache::new(),
        &CachedHints::default(),
        &Notify::new(),
        &AtomicBool::new(false),
        &request(),
    )
    .await;
    assert!(
        matches!(res, Err(AccountAdmitError::SasMismatch)),
        "{res:?}"
    );
    task.await.unwrap();
}
