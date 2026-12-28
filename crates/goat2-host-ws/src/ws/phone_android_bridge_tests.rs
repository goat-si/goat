//! Who may open `/android-bridge/v1` on the paired-phone router, over real sockets.

use std::collections::HashMap;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_host_device::test_support::{FakeDeviceHost, enable_device_support};
use goat2_mesh::pen::ServiceTempWeb;
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::{Error as WsError, Message as WsMessage};

use super::*;

const OWNER: (&str, &str) = ("phone-owner", "key-owner");
const OTHER: (&str, &str) = ("phone-other", "key-other");
const PATIENCE: Duration = Duration::from_secs(10);

type Socket =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Fixture {
    devices: Arc<DeviceService>,
    phones: Arc<Phones>,
    addr: std::net::SocketAddr,
    server: tokio::task::JoinHandle<()>,
    _data: tempfile::TempDir,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

fn paired(who: (&str, &str), account_verified: bool) -> PhoneDeliveryClient {
    PhoneDeliveryClient::Client(ServiceClient {
        id: who.0.to_owned(),
        noise_pub: who.1.to_owned(),
        account_verified,
    })
}

async fn fixture() -> Fixture {
    let data = tempfile::tempdir().unwrap();
    let devices = DeviceService::with_host(
        data.path().to_path_buf(),
        "ui".to_owned(),
        FakeDeviceHost::with_android(Vec::new()),
    );
    enable_device_support(&devices, true).await;
    let phones = Arc::new(Phones::in_memory());
    phones.add_phone_for_test(OWNER.0, OWNER.1);
    phones.add_phone_for_test(OTHER.0, OTHER.1);
    let clients: HashMap<&str, Arc<PhoneDeliveryClient>> = HashMap::from([
        ("owner", Arc::new(paired(OWNER, false))),
        ("other", Arc::new(paired(OTHER, false))),
        ("stranger", Arc::new(paired(("phone-x", "key-x"), false))),
        ("browser", Arc::new(paired(OWNER, true))),
        (
            "temporary",
            Arc::new(PhoneDeliveryClient::TemporaryWeb(ServiceTempWeb {
                session_id: "s".to_owned(),
                noise_pub: OWNER.1.to_owned(),
                origin: "https://web.trygoat.ai".to_owned(),
                approver_phone_id: OWNER.0.to_owned(),
                expires_at_ms: u64::MAX / 2,
                idle_timeout_ms: 600_000,
            })),
        ),
    ]);
    let auth = PhoneAuth {
        phones: phones.clone(),
        temp_web: TemporaryWebSessions::in_memory(),
        gate: PhoneGate::new(),
    };
    let app = router(auth, Some(devices.clone())).layer(axum::middleware::from_fn(
        move |mut req: axum::extract::Request, next: axum::middleware::Next| {
            let who = req.headers()["x-test-phone"].to_str().unwrap().to_owned();
            let client = clients[who.as_str()].clone();
            req.extensions_mut().insert(ConnectInfo(PhoneAddr(client)));
            next.run(req)
        },
    ));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    Fixture {
        devices,
        phones,
        addr,
        server,
        _data: data,
    }
}

fn token(uri: &str) -> String {
    let uri = url::Url::parse(uri).unwrap();
    let mut pairs = uri.query_pairs();
    pairs.find(|(k, _)| k == "token").unwrap().1.into_owned()
}

impl Fixture {
    /// Dials as `who` with a good proof for `token`. The error is the status of the refusal.
    async fn dial(&self, who: &str, token: &str) -> Result<Socket, u16> {
        use base64::Engine as _;
        let encoded = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        let mut nonce = [0u8; 32];
        ring::rand::SecureRandom::fill(&ring::rand::SystemRandom::new(), &mut nonce).unwrap();
        let nonce = encoded.encode(nonce);
        let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, token.as_bytes());
        let tag = ring::hmac::sign(&key, format!("device|install-a|{nonce}").as_bytes());
        let proof: String = tag.as_ref().iter().map(|b| format!("{b:02x}")).collect();
        let mut request = format!("ws://{}{ANDROID_BRIDGE_PATH}", self.addr)
            .into_client_request()
            .unwrap();
        for (name, value) in [
            ("x-test-phone", who),
            ("x-goat-bridge-device", "install-a"),
            ("x-goat-bridge-nonce", &nonce),
            ("x-goat-bridge-proof", &proof),
        ] {
            request.headers_mut().insert(name, value.parse().unwrap());
        }
        match tokio_tungstenite::connect_async(request).await {
            Ok((socket, _)) => Ok(socket),
            Err(WsError::Http(refused)) => Err(refused.status().as_u16()),
            Err(err) => panic!("dial failed: {err}"),
        }
    }
}

#[tokio::test]
async fn only_the_paired_phone_that_used_the_code_connects_and_removing_it_hangs_up() {
    let fixture = fixture().await;
    let invite = fixture
        .devices
        .pair_android_bridge(Some("wss://host.example"))
        .unwrap();
    let token = token(&invite.uri);
    // A right proof is not enough for a client that no person paired.
    for who in ["temporary", "browser", "stranger"] {
        assert_eq!(fixture.dial(who, &token).await.err(), Some(403), "{who}");
    }
    assert_eq!(fixture.dial("owner", "wrong").await.err(), Some(401));

    let mut events = fixture.devices.subscribe();
    let mut socket = fixture.dial("owner", &token).await.unwrap();
    let hello = socket.next().await.unwrap().unwrap().into_text().unwrap();
    let hello: Value = serde_json::from_str(&hello).unwrap();
    assert_eq!(hello["op"], "health");
    // The host refuses a phone that does not tell its pause epoch.
    let health = json!({ "id": hello["id"], "ok": true, "result": {
        "protocol": "goat2-android-bridge/v1", "pauseEpoch": 0, "paused": false, "revoked": false, "locked": false,
    }});
    socket
        .send(WsMessage::text(health.to_string()))
        .await
        .unwrap();
    let listed = async {
        while !fixture
            .devices
            .state()
            .await
            .devices
            .iter()
            .any(|d| d.id == invite.device_id)
        {
            let _ = events.recv().await;
        }
    };
    tokio::time::timeout(PATIENCE, listed)
        .await
        .expect("the phone was not listed");

    // The code belongs to that phone now, also when another paired phone has a copy.
    assert_eq!(fixture.dial("other", &token).await.err(), Some(401));

    // No Pen node takes the new list in this test; the phone leaves the host's own list all the same.
    let _ = fixture.phones.remove(&[OWNER.0.to_owned()]).await;
    let hung_up = async { while let Some(Ok(_)) = socket.next().await {} };
    tokio::time::timeout(PATIENCE, hung_up)
        .await
        .expect("the removed phone kept its connection");
    assert_eq!(fixture.dial("owner", &token).await.err(), Some(403));
}
