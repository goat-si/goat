//! push_seal_key on a phone's socket (capability push_seal/1): a listed reader gets and confirms its key; everyone
//! else is refused, and the capability is only there where the frame is answered.
use super::*;
use goat2_host_ports::push::phone_alerts::PhoneAlertHub;
use goat2_host_ports::push::seal_store::SealStore;
use tokio_tungstenite::tungstenite::Message;

const ACCOUNT: &str = "acct_1";

fn options(dir: &std::path::Path, phones: &Arc<Phones>, seals: bool) -> WsOptions {
    let hub = if seals {
        let store = SealStore::open(dir, phones.clone());
        PhoneAlertHub::with_seal_store(Arc::new(store))
    } else {
        PhoneAlertHub::default()
    };
    WsOptions {
        phone_alerts: Some(hub),
        ..WsOptions::default()
    }
}

fn services(account: Option<&str>) -> PhoneServices {
    let account = account.map(str::to_owned);
    PhoneServices {
        push_target: Some(Arc::new(move || {
            Some(goat2_contracts::PhonePushTarget {
                base_url: "https://relay.example".into(),
                account_id: account.clone()?,
            })
        })),
        ..PhoneServices::default()
    }
}

fn reader() -> Client {
    Client::Paired(vec!["orchestration:read".into()])
}

struct Phone {
    socket: Socket,
    capable: bool,
    environment: String,
    server: tokio::task::JoinHandle<()>,
    _host: tempfile::TempDir,
    _seals: tempfile::TempDir,
}

impl Phone {
    async fn new(who: Client, account: Option<&str>, seals: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let phones = Arc::new(Phones::in_memory());
        let options = options(dir.path(), &phones, seals);
        let (socket, hello, server, host, _, _) =
            phone_socket_with(options, services(account), phones, who).await;
        let capable = hello["hello"]["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c == goat2_contracts::PUSH_SEAL_CAPABILITY);
        Self {
            socket,
            capable,
            environment: hello["environmentId"].as_str().unwrap_or_default().into(),
            server,
            _host: host,
            _seals: dir,
        }
    }

    async fn ask(&mut self, extra: serde_json::Value) -> serde_json::Value {
        let mut frame = json!({"type": "push_seal_key", "reqId": "r1", "accountId": ACCOUNT, "deviceId": "dev-1"});
        frame
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        self.socket
            .send(Message::Text(frame.to_string().into()))
            .await
            .unwrap();
        loop {
            let answer = next_frame(&mut self.socket).await;
            if answer["reqId"] == "r1" {
                return answer;
            }
        }
    }
}

impl Drop for Phone {
    fn drop(&mut self) {
        self.server.abort();
    }
}

#[tokio::test]
async fn push_seal_key_is_handed_out_confirmed_and_turned_off() {
    let mut phone = Phone::new(reader(), Some(ACCOUNT), true).await;
    assert!(phone.capable);
    let pending = phone.ask(json!({})).await;
    assert_eq!(pending["type"], "push_seal_key");
    assert_eq!(pending["accountId"], ACCOUNT);
    assert_eq!(pending["deviceId"], "dev-1");
    assert_eq!(pending["environmentId"], phone.environment);
    assert_eq!(
        (&pending["keyEpoch"], &pending["confirmed"]),
        (&json!(1), &json!(false))
    );
    let kid = kid_of(pending["pushSealKey"].as_str().unwrap());
    assert_eq!(pending["kid"], kid);

    let confirmed = phone.ask(json!({"knownKid": pending["kid"]})).await;
    assert_eq!(confirmed["confirmed"], true);
    assert_eq!(confirmed["kid"], pending["kid"]);
    assert!(
        confirmed.get("pushSealKey").is_none(),
        "the key travels once"
    );

    let off = phone.ask(json!({"disable": true})).await;
    assert_eq!((&off["keyEpoch"], &off["kid"]), (&json!(0), &json!("")));
    assert_eq!(off["confirmed"], false);
}

/// The key id of a key as it travels.
fn kid_of(encoded: &str) -> String {
    use base64::Engine as _;
    let raw = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(encoded)
        .unwrap();
    goat2_contracts::sealed_push::key_id(&raw.try_into().unwrap())
}

#[tokio::test]
async fn push_seal_key_is_refused_with_a_code() {
    let mut phone = Phone::new(reader(), Some(ACCOUNT), true).await;
    for (extra, code) in [
        (json!({"accountId": "acct_2"}), "bad_frame"),
        (json!({"deviceId": "a/b"}), "bad_frame"),
    ] {
        let answer = phone.ask(extra.clone()).await;
        assert_eq!(
            (&answer["type"], &answer["code"]),
            (&json!("error"), &json!(code)),
            "{extra}"
        );
    }
}

#[tokio::test]
async fn push_seal_key_needs_a_listed_reader_and_a_sealing_host() {
    for (name, who, account, seals) in [
        (
            "a verified browser of the account",
            Client::Verified,
            Some(ACCOUNT),
            true,
        ),
        (
            "a pairing without the read scope",
            Client::Paired(vec!["terminal:read".into()]),
            Some(ACCOUNT),
            true,
        ),
        ("a host without a push relay", reader(), None, true),
        ("a host without a key store", reader(), Some(ACCOUNT), false),
    ] {
        let reads = !name.contains("read scope");
        let mut phone = Phone::new(who, account, seals).await;
        assert!(!phone.capable || !reads, "{name}");
        let answer = phone.ask(json!({})).await;
        assert_eq!(answer["type"], "error", "{name}: {answer}");
        assert!(answer.get("pushSealKey").is_none(), "{name}");
    }
}

#[test]
fn push_seal_key_is_not_for_a_temporary_web_session() {
    let (temp_web, phones, gate) = (
        TemporaryWebSessions::in_memory(),
        Arc::new(Phones::in_memory()),
        PhoneGate::new(),
    );
    let session = |client: PhoneDeliveryClient| PhoneSession {
        client: Arc::new(client),
        phones: phones.clone(),
        temp_web: temp_web.clone(),
        membership: phones.watch_membership(),
        temp_web_rev: temp_web.watch_revocations(),
        gate: gate.subscribe(),
        mobile_live_view: MobileLiveView::Off,
        seal_target: Some(SealTarget {
            account_id: ACCOUNT.into(),
            environment_id: "env".into(),
        }),
        challenge: None,
        _guard: None,
        _temp_guard: None,
    };
    let paired = ServiceClient {
        id: "bbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
        noise_pub: "YmJi".into(),
        account_verified: false,
    };
    assert!(
        session(PhoneDeliveryClient::Client(paired))
            .seal_phone()
            .is_some()
    );
    assert!(
        session(PhoneDeliveryClient::TemporaryWeb(ServiceTempWeb {
            session_id: "s1".into(),
            noise_pub: "YmJi".into(),
            origin: "https://web.example".into(),
            approver_phone_id: "bbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
            expires_at_ms: u64::MAX / 2,
            idle_timeout_ms: 600_000,
        }))
        .seal_phone()
        .is_none()
    );
}
