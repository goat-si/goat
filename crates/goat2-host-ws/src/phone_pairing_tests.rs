use super::*;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _, DuplexStream};

const INVITE: &str = "0Fh_z1uKAGoODu_-";
const KEY: &str = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";
const SAS: &str = "iIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIiIg";
const BODY: &str = r#"{"name":"Pixel","platform":"android","appVersion":"1.0"}"#;

fn serve(
    phones: Arc<Phones>,
    machine: Option<(&str, &str)>,
) -> mpsc::Sender<(PeerIo, ServicePairing)> {
    let (tx, rx) = mpsc::channel(4);
    let machine = machine.map(|(a, b)| (a.to_owned(), b.to_owned()));
    tokio::spawn(serve_pairings(
        rx,
        pairing_router(Arc::new(move || machine.clone()), phones),
    ));
    tx
}

async fn open(tx: &mpsc::Sender<(PeerIo, ServicePairing)>, invite: &str) -> DuplexStream {
    open_with_key(tx, invite, KEY).await
}

async fn open_with_key(
    tx: &mpsc::Sender<(PeerIo, ServicePairing)>,
    invite: &str,
    noise_pub: &str,
) -> DuplexStream {
    let (a, b) = tokio::io::duplex(1 << 16);
    tx.send((
        crate::ws::peer::peer_io(Vec::new(), b),
        ServicePairing {
            invite: invite.into(),
            noise_pub: noise_pub.into(),
            sas: SAS.into(),
        },
    ))
    .await
    .unwrap();
    a
}

/// One HTTP/1.1 exchange on the stream (kept alive): the status and the body.
async fn request(s: &mut DuplexStream, method: &str, path: &str, body: &str) -> (u16, String) {
    let head = format!(
        "{method} {path} HTTP/1.1\r\nhost: pen\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    );
    s.write_all(head.as_bytes()).await.unwrap();
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(s.read_u8().await.unwrap());
    }
    let head = String::from_utf8(head).unwrap();
    let status: u16 = head[9..12].parse().unwrap();
    let length = head
        .lines()
        .find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .map(|v| v.trim().parse::<usize>().unwrap())
        })
        .unwrap_or(0);
    let mut body = vec![0; length];
    s.read_exact(&mut body).await.unwrap();
    (status, String::from_utf8(body).unwrap())
}

/// v1's flow: 202 at once with a pairing for the desktop (the code from the session's sas), 204 while nobody decided
/// (after the 25 s hold), then 200 with the phone's device id and this machine's id and name.
#[tokio::test(start_paused = true)]
async fn a_pairing_waits_for_the_person_then_answers_200_naming_this_machine() {
    let phones = Arc::new(Phones::in_memory());
    phones.live_invite_for_test(INVITE);
    let tx = serve(phones.clone(), Some(("device-1", "Studio")));
    let mut s = open(&tx, INVITE).await;
    assert_eq!(request(&mut s, "POST", PAIR_PATH, BODY).await.0, 202);
    assert_eq!(
        request(&mut s, "POST", PAIR_PATH, BODY).await.0,
        202,
        "a repeat"
    );
    let waiting = phones.waiting();
    assert_eq!(waiting.len(), 1, "one pairing per stream");
    assert_eq!(
        Some(waiting[0].code.clone()),
        goat2_mesh::pen::pair_code_from_sas(SAS)
    );
    assert_eq!(
        (waiting[0].name.as_str(), waiting[0].platform.as_str()),
        ("Pixel", "android")
    );
    let started = tokio::time::Instant::now();
    assert_eq!(request(&mut s, "GET", PAIR_RESULT_PATH, "").await.0, 204);
    assert!(started.elapsed() >= RESULT_HOLD);
    phones.answer(&waiting[0].pairing_id, true).await.unwrap();
    let (status, body) = request(&mut s, "GET", PAIR_RESULT_PATH, "").await;
    assert_eq!(status, 200);
    let body: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["deviceId"], phones.rows()[0].id.as_str());
    assert_eq!(body["environmentId"], "device-1");
    assert_eq!(body["label"], "Studio");
}

/// 409 with fixed reasons: an invite that is not the live one, a result asked before any request, a decline; a
/// malformed request is 400 and raises nothing.
#[tokio::test]
async fn refusals_are_409_with_fixed_reasons() {
    let phones = Arc::new(Phones::in_memory());
    phones.live_invite_for_test(INVITE);
    let tx = serve(phones.clone(), Some(("device-1", "Studio")));

    let mut stale = open(&tx, "AAAAAAAAAAAAAAAA").await;
    assert_eq!(
        request(&mut stale, "POST", PAIR_PATH, BODY).await,
        (409, r#"{"reason":"expired"}"#.into())
    );

    let mut s = open(&tx, INVITE).await;
    assert_eq!(
        request(&mut s, "GET", PAIR_RESULT_PATH, "").await,
        (409, r#"{"reason":"expired"}"#.into())
    );
    assert_eq!(
        request(&mut s, "POST", PAIR_PATH, r#"{"name":""}"#).await.0,
        400
    );
    let long = format!(
        r#"{{"name":"{}","platform":"ios","appVersion":"1"}}"#,
        "x".repeat(65)
    );
    assert_eq!(request(&mut s, "POST", PAIR_PATH, &long).await.0, 400);
    assert!(phones.waiting().is_empty());

    assert_eq!(request(&mut s, "POST", PAIR_PATH, BODY).await.0, 202);
    let pairing = phones.waiting()[0].pairing_id.clone();
    phones.answer(&pairing, false).await.unwrap();
    assert_eq!(
        request(&mut s, "GET", PAIR_RESULT_PATH, "").await,
        (409, r#"{"reason":"declined"}"#.into())
    );
    assert!(phones.rows().is_empty());
}

async fn request_with_headers(
    s: &mut DuplexStream,
    method: &str,
    path: &str,
    extra_headers: &[(&str, &str)],
    body: &str,
) -> (u16, String) {
    let mut head = format!(
        "{method} {path} HTTP/1.1\r\nhost: pen\r\ncontent-type: application/json\r\ncontent-length: {}\r\n",
        body.len()
    );
    for (name, value) in extra_headers {
        head.push_str(&format!("{name}: {value}\r\n"));
    }
    head.push_str("\r\n");
    head.push_str(body);
    s.write_all(head.as_bytes()).await.unwrap();
    let mut raw_head = Vec::new();
    while !raw_head.ends_with(b"\r\n\r\n") {
        raw_head.push(s.read_u8().await.unwrap());
    }
    let raw_head = String::from_utf8(raw_head).unwrap();
    let status: u16 = raw_head[9..12].parse().unwrap();
    let length = raw_head
        .lines()
        .find_map(|l| {
            l.to_ascii_lowercase()
                .strip_prefix("content-length:")
                .map(|v| v.trim().parse::<usize>().unwrap())
        })
        .unwrap_or(0);
    let mut resp_body = vec![0; length];
    s.read_exact(&mut resp_body).await.unwrap();
    (status, String::from_utf8(resp_body).unwrap())
}

#[tokio::test]
async fn pairing_endpoints_reject_untrusted_origins_and_allow_native_and_app_origins() {
    let phones = Arc::new(Phones::in_memory());
    phones.live_invite_for_test(INVITE);
    let tx = serve(phones.clone(), Some(("device-1", "Studio")));

    let untrusted_cases: &[(&[(&str, &str)], &str)] = &[
        (&[("Origin", "https://evil.example")], "origin_not_allowed"),
        (&[("Origin", "http://localhost:3000")], "origin_not_allowed"),
        (&[("Origin", "null")], "invalid_origin"),
        (&[("Origin", "not-an-origin")], "invalid_origin"),
        (
            &[
                ("Origin", "goat2://app"),
                ("Origin", "https://evil.example"),
            ],
            "duplicate_origin",
        ),
        (&[("Sec-Fetch-Site", "cross-site")], "cross_site_rejected"),
        (&[("Sec-Fetch-Site", "same-site")], "same_site_rejected"),
    ];

    for (headers, expected_reason) in untrusted_cases {
        let mut s = open(&tx, INVITE).await;
        let (status, body) = request_with_headers(&mut s, "POST", PAIR_PATH, headers, BODY).await;
        assert_eq!(status, 403, "POST expected 403 for {headers:?}, got {body}");
        let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(parsed["reason"], *expected_reason);

        let (get_status, get_body) =
            request_with_headers(&mut s, "GET", PAIR_RESULT_PATH, headers, "").await;
        assert_eq!(
            get_status, 403,
            "GET expected 403 for {headers:?}, got {get_body}"
        );
        let get_parsed: serde_json::Value = serde_json::from_str(&get_body).unwrap();
        assert_eq!(get_parsed["reason"], *expected_reason);

        let (cancel_status, cancel_body) =
            request_with_headers(&mut s, "POST", PAIR_CANCEL_PATH, headers, "").await;
        assert_eq!(
            cancel_status, 403,
            "POST cancel expected 403 for {headers:?}, got {cancel_body}"
        );
        let cancel_parsed: serde_json::Value = serde_json::from_str(&cancel_body).unwrap();
        assert_eq!(cancel_parsed["reason"], *expected_reason);
    }
    assert!(
        phones.waiting().is_empty(),
        "rejected origin requests must not enqueue pairings"
    );

    // Trusted app renderer origins pass.
    for (idx, trusted) in ["goat2://app", "goat2-dev://app"].into_iter().enumerate() {
        let mut s = open_with_key(&tx, INVITE, &format!("trusted-key-{idx}")).await;
        let (status, _) = request_with_headers(
            &mut s,
            "POST",
            PAIR_PATH,
            &[("Origin", trusted), ("Sec-Fetch-Site", "cross-site")],
            BODY,
        )
        .await;
        assert_eq!(status, 202, "expected trusted origin {trusted} to pass");
    }
    assert_eq!(phones.waiting().len(), 2);
}

#[tokio::test]
async fn pairing_endpoint_caps_pending_queue_with_429_and_recovers_after_decline() {
    let phones = Arc::new(Phones::in_memory());
    phones.live_invite_for_test(INVITE);
    let tx = serve(phones.clone(), Some(("device-1", "Studio")));

    for idx in 0..crate::phones::MAX_PENDING_PAIRINGS {
        let mut s = open_with_key(&tx, INVITE, &format!("distinct-phone-{idx:02}")).await;
        let (status, _) = request(&mut s, "POST", PAIR_PATH, BODY).await;
        assert_eq!(status, 202);
    }
    assert_eq!(phones.waiting().len(), crate::phones::MAX_PENDING_PAIRINGS);

    // Overflowing the bounded queue with another distinct phone returns 429 Too Many Requests.
    let mut overflow = open_with_key(&tx, INVITE, "distinct-phone-overflow").await;
    let (status, body) = request(&mut overflow, "POST", PAIR_PATH, BODY).await;
    assert_eq!(status, 429, "expected 429 when queue full, got {body}");
    let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(parsed["reason"], "too_many_pending");
    assert_eq!(phones.waiting().len(), crate::phones::MAX_PENDING_PAIRINGS);

    // Declining one waiting pairing frees capacity for a subsequent pairing request.
    let first_id = phones.waiting()[0].pairing_id.clone();
    phones.answer(&first_id, false).await.unwrap();

    let mut recovered = open_with_key(&tx, INVITE, "distinct-phone-overflow").await;
    let (status, _) = request(&mut recovered, "POST", PAIR_PATH, BODY).await;
    assert_eq!(status, 202);
}

#[tokio::test]
async fn phone_cancel_ends_pending_pairing_refuses_later_approval_and_isolates_other_sessions() {
    let phones = Arc::new(Phones::in_memory());
    phones.live_invite_for_test(INVITE);
    let mut events = phones.pairing_events();
    let tx = serve(phones.clone(), Some(("device-1", "Studio")));

    let mut phone_a =
        open_with_key(&tx, INVITE, "phone-a-noise-pub-aaaaaaaaaaaaaaaaaaaaaaaaa").await;
    assert_eq!(request(&mut phone_a, "POST", PAIR_PATH, BODY).await.0, 202);
    let pairing_id = phones.waiting()[0].pairing_id.clone();

    // A different Noise session calling POST /api/pen/pair/cancel cannot cancel phone A's pairing.
    let mut phone_b =
        open_with_key(&tx, INVITE, "phone-b-noise-pub-bbbbbbbbbbbbbbbbbbbbbbbbb").await;
    assert_eq!(
        request(&mut phone_b, "POST", "/api/pen/pair/cancel", "")
            .await
            .0,
        204
    );
    assert_eq!(phones.waiting().len(), 1);
    assert_eq!(phones.waiting()[0].pairing_id, pairing_id);

    // Phone A cancels its own pending pairing over the same Noise session.
    assert_eq!(
        request(&mut phone_a, "POST", "/api/pen/pair/cancel", "")
            .await
            .0,
        204
    );
    assert!(phones.waiting().is_empty());

    // Desktop receives PairingEvent::Ended for the cancelled pairing.
    let mut saw_ended = false;
    while let Ok(ev) = events.try_recv() {
        if let crate::phones::PairingEvent::Ended {
            pairing_id: ended_id,
            ..
        } = ev
            && ended_id == pairing_id
        {
            saw_ended = true;
        }
    }
    assert!(
        saw_ended,
        "desktop must be notified when phone cancels pairing"
    );

    // A later host approval for that cancelled request is refused and stores no phone.
    assert_eq!(
        phones.answer(&pairing_id, true).await,
        Err(crate::phones::AnswerError::AlreadyAnswered)
    );
    assert!(phones.rows().is_empty());

    // Idempotent repeat cancel returns 204; a new POST /api/pen/pair on the cancelled stream is refused.
    assert_eq!(
        request(&mut phone_a, "POST", "/api/pen/pair/cancel", "")
            .await
            .0,
        204
    );
    assert_eq!(
        request(&mut phone_a, "POST", PAIR_PATH, BODY).await,
        (409, r#"{"reason":"cancelled"}"#.into())
    );
}

#[tokio::test]
async fn phone_cancel_racing_with_approval_leaves_no_stored_phone() {
    let phones = Arc::new(Phones::in_memory());
    phones.live_invite_for_test(INVITE);
    let tx = serve(phones.clone(), Some(("device-1", "Studio")));

    // First pair an unrelated phone B that must stay paired regardless of phone A's cancel.
    let mut phone_b =
        open_with_key(&tx, INVITE, "phone-b-noise-pub-bbbbbbbbbbbbbbbbbbbbbbbbb").await;
    assert_eq!(request(&mut phone_b, "POST", PAIR_PATH, BODY).await.0, 202);
    let pairing_b = phones.waiting()[0].pairing_id.clone();
    phones.answer(&pairing_b, true).await.unwrap();
    assert_eq!(phones.rows().len(), 1);
    let phone_b_id = phones.rows()[0].id.clone();

    // Start a fresh invite for phone A.
    let invite2 = "1Fh_z1uKAGoODu_-";
    phones.live_invite_for_test(invite2);
    let mut phone_a =
        open_with_key(&tx, invite2, "phone-a-noise-pub-aaaaaaaaaaaaaaaaaaaaaaaaa").await;
    assert_eq!(request(&mut phone_a, "POST", PAIR_PATH, BODY).await.0, 202);
    let pairing_a = phones.waiting()[0].pairing_id.clone();

    // Even when approval completes right before phone A's cancel arrives on the same Noise session,
    // phone A's cancel revokes that losing approval so no orphaned paired phone remains on the host.
    phones.answer(&pairing_a, true).await.unwrap();
    assert_eq!(phones.rows().len(), 2);
    assert_eq!(
        request(&mut phone_a, "POST", "/api/pen/pair/cancel", "")
            .await
            .0,
        204
    );
    assert_eq!(
        phones
            .rows()
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        vec![phone_b_id.as_str()],
        "cancelling phone A must revoke its raced approval without touching unrelated phone B"
    );

    // Concurrent tokio::join! race between approval and phone cancel must never leave phone A stored.
    let invite3 = "2Fh_z1uKAGoODu_-";
    phones.live_invite_for_test(invite3);
    let mut phone_c =
        open_with_key(&tx, invite3, "phone-c-noise-pub-ccccccccccccccccccccccccc").await;
    assert_eq!(request(&mut phone_c, "POST", PAIR_PATH, BODY).await.0, 202);
    let pairing_c = phones.waiting()[0].pairing_id.clone();

    let phones_for_answer = phones.clone();
    let pairing_c_for_answer = pairing_c.clone();
    let (answer_res, (cancel_status, _)) = tokio::join!(
        async move { phones_for_answer.answer(&pairing_c_for_answer, true).await },
        request(&mut phone_c, "POST", "/api/pen/pair/cancel", ""),
    );
    assert_eq!(cancel_status, 204);
    assert!(
        answer_res.is_ok() || answer_res == Err(crate::phones::AnswerError::AlreadyAnswered),
        "unexpected answer result: {answer_res:?}"
    );
    assert_eq!(
        phones
            .rows()
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        vec![phone_b_id.as_str()],
        "racing approval + cancel must never leave phone C stored"
    );

    // Replacement pairing whose raced approval is cancelled must restore the previously paired phone.
    let invite4 = "3Fh_z1uKAGoODu_-";
    phones.live_invite_for_test(invite4);
    let mut replacement =
        open_with_key(&tx, invite4, "phone-b-noise-pub-bbbbbbbbbbbbbbbbbbbbbbbbb").await;
    let replace_body = format!(
        r#"{{"name":"Pixel","platform":"android","appVersion":"1.0","replacesDeviceId":"{phone_b_id}"}}"#
    );
    assert_eq!(
        request(&mut replacement, "POST", PAIR_PATH, &replace_body)
            .await
            .0,
        202
    );
    let pairing_rep = phones.waiting()[0].pairing_id.clone();
    phones.answer(&pairing_rep, true).await.unwrap();
    assert_eq!(phones.rows().len(), 1);
    assert_ne!(phones.rows()[0].id, phone_b_id);
    assert_eq!(
        request(&mut replacement, "POST", PAIR_CANCEL_PATH, "")
            .await
            .0,
        204
    );
    assert_eq!(
        phones
            .rows()
            .iter()
            .map(|r| r.id.as_str())
            .collect::<Vec<_>>(),
        vec![phone_b_id.as_str()],
        "cancelling a raced replacement approval must restore the previously paired phone"
    );
}
