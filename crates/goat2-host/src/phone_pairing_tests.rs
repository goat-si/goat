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
    let (a, b) = tokio::io::duplex(1 << 16);
    tx.send((
        crate::ws::peer::peer_io(Vec::new(), b),
        ServicePairing {
            invite: invite.into(),
            noise_pub: KEY.into(),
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
