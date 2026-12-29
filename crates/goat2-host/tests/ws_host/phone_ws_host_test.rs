    /// The Noise key of the paired phone in these tests.
    const PUSH_PHONE_KEY: &str = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";
    type PushPhoneSocket = tokio_tungstenite::WebSocketStream<tokio::io::DuplexStream>;

    /// A host with one paired phone, served by the phone router.
    struct PushPhone {
        dir: tempfile::TempDir,
        id: &'static str,
        host: Arc<goat2_host::core::Host>,
        gate: PhoneGate,
        streams: mpsc::Sender<(goat2_host::ws::peer::PeerIo, ServiceClient)>,
        server: tokio::task::JoinHandle<()>,
    }

    impl PushPhone {
        /// `alerts` seals phone alerts, which adds the push seal to the hello of a signed-in host.
        fn open(dir: tempfile::TempDir, id: &'static str, alerts: bool) -> Self {
            let data = dir.path().to_path_buf();
            std::fs::create_dir_all(data.join("mesh")).unwrap();
            std::fs::write(
                data.join("mesh/phones.json"),
                json!({"phones": [{"id": id, "noisePub": PUSH_PHONE_KEY, "name": "Test Phone",
                    "platform": "ios", "pairedAt": "2026-12-01T00:00:00Z"}]})
                .to_string(),
            )
            .unwrap();
            let mut opts =
                goat2_host::core::HostOptions::new(data.clone(), 1, "ui-token".into(), "/tmp".into());
            opts.memory_sample = Duration::from_secs(3600);
            let (store, _) = goat2_host::store::LaneAStore::open_unsynced(&data).unwrap();
            let fake = goat2_host::engine::fake::FakeEngine::new(Default::default());
            let stall = goat2_host::stall::StallRecorder::open(&data).unwrap();
            let host = Arc::new(
                goat2_host::core::Host::open(opts, Arc::new(store), Arc::new(fake), stall).unwrap(),
            );
            host.set_machine(
                serde_json::from_value(json!({"nodeId": "host-env-1", "name": "Host Machine"})).unwrap(),
            );
            let phones = Arc::new(Phones::load(&data));
            let options = WsOptions {
                phone_alerts: alerts.then(|| {
                    goat2_host_ports::push::phone_alerts::PhoneAlertHub::sealed(&data, phones.clone())
                }),
                ..WsOptions::default()
            };
            let gate = PhoneGate::new();
            let services = PhoneServices {
                push_target: Some(Arc::new(move || goat2_host::pen_service::push_target(&data))),
                ..PhoneServices::default()
            };
            let (streams, rx) = mpsc::channel(8);
            let server = tokio::spawn(serve_phones(
                rx,
                phone_router_with_services(host.clone(), phones, gate.clone(), options, services),
            ));
            Self { dir, id, host, gate, streams, server }
        }

        /// A Pen stream from the phone.
        async fn dial(&self) -> tokio::io::DuplexStream {
            let (client, server) = tokio::io::duplex(1 << 16);
            let phone = ServiceClient {
                id: self.id.into(),
                noise_pub: PUSH_PHONE_KEY.into(),
                account_verified: false,
            };
            self.streams.send((peer_io(Vec::new(), server), phone)).await.unwrap();
            client
        }

        async fn connect(&self) -> PushPhoneSocket {
            tokio_tungstenite::client_async(format!("ws://pen{PHONE_WS_PATH}"), self.dial().await)
                .await
                .expect("native phone connects")
                .0
        }

        fn close(self) {
            self.gate.close_all();
            self.server.abort();
        }
    }

    async fn push_phone_read(ws: &mut PushPhoneSocket) -> serde_json::Value {
        use futures_util::StreamExt as _;
        loop {
            let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
                .await
                .expect("frame timeout")
                .expect("stream open")
                .expect("valid ws frame");
            if let tokio_tungstenite::tungstenite::Message::Text(text) = msg {
                return serde_json::from_str(&text).unwrap();
            }
        }
    }

    /// Sends a command and answers its result. Other frames on the way are skipped.
    async fn push_phone_command(ws: &mut PushPhoneSocket, frame: serde_json::Value) -> serde_json::Value {
        ws.send(tokio_tungstenite::tungstenite::Message::Text(frame.to_string().into())).await.unwrap();
        loop {
            let answer = push_phone_read(ws).await;
            if answer["type"] == "command_result" && answer["reqId"] == frame["reqId"] {
                return answer;
            }
        }
    }

    /// The Pen identity and account token of a signed-in host.
    fn push_sign_in(data: &std::path::Path, account: &str) {
        use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
        use goat2_host_core::push::sign::{PushSigner, SeedSigner, node_id};
        let pen = goat2_host::pen_service::pen_node(data).dir;
        std::fs::create_dir_all(&pen).unwrap();
        let identity = json!({"signSeed": URL_SAFE_NO_PAD.encode([7; 32])});
        std::fs::write(pen.join("identity.json"), identity.to_string()).unwrap();
        let node = node_id(&SeedSigner::new(&[7; 32]).public_key());
        let claims = URL_SAFE_NO_PAD.encode(json!({"nodeId": node, "accountId": account}).to_string());
        std::fs::write(pen.join("entitlement.token"), format!("e.{claims}.x")).unwrap();
    }

    #[tokio::test]
    async fn phone_ws_streams_cua_state_allows_stop_denies_resume_and_rejects_untrusted_origin() {
        use tokio_tungstenite::tungstenite;

        let phone = PushPhone::open(tempfile::tempdir().unwrap(), "aaaaaaaaaaaaaaaaaaaaaaaaaa", false);
        let data_dir = phone.dir.path().to_path_buf();

        // 1. Untrusted Origin header on /ws upgrade is rejected with HTTP 403.
        let bad_req = tungstenite::http::Request::builder()
            .uri(format!("ws://pen{PHONE_WS_PATH}"))
            .header("Host", "pen")
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Sec-WebSocket-Version", "13")
            .header("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
            .header("Origin", "https://evil.example")
            .body(())
            .unwrap();
        let err = tokio_tungstenite::client_async(bad_req, phone.dial().await)
            .await
            .expect_err("untrusted origin must be rejected on phone WS upgrade");
        match err {
            tungstenite::Error::Http(resp) => assert_eq!(resp.status(), StatusCode::FORBIDDEN),
            other => panic!("expected HTTP 403 rejection, got {other:?}"),
        }

        // Credentials are created after the router so the connection reads their latest state.
        assert!(goat2_host::pen_service::push_target(&data_dir).is_none());
        std::fs::write(
            data_dir.join("push-relay.json"),
            r#"{"baseUrl":"https://push.example"}"#,
        )
        .unwrap();
        push_sign_in(&data_dir, "account");
        // 2. Native mobile client (no Origin) upgrades, gets PhoneHello first, then ComputerUseState.
        let mut ws = phone.connect().await;

        let first = push_phone_read(&mut ws).await;
        assert_eq!(
            first["push"],
            json!({"baseUrl": "https://push.example", "accountId": "account"})
        );
        assert_eq!(
            first["type"], "phone_hello",
            "first frame must be phone_hello"
        );
        // push/1 is advertised under the default options unless GOAT2_PUSH opts out
        let push = goat2_host::ws::push_from_env(std::env::var("GOAT2_PUSH").ok().as_deref());
        assert_eq!(
            first["hello"]["capabilities"]
                .as_array()
                .unwrap()
                .contains(&json!(goat2_contracts::PUSH_CAPABILITY)),
            push,
            "{first}"
        );

        let initial_cua = push_phone_read(&mut ws).await;
        assert_eq!(
            initial_cua["type"], "computer_use_state",
            "phone socket must receive initial computer_use_state frame"
        );
        assert_eq!(initial_cua["emergencyStopped"], false);

        // 3. StopComputerUse is allowed from phone socket and streams updated state.
        ws.send(tungstenite::Message::Text(
            json!({
                "type": "stop_computer_use",
                "reqId": "req-stop-1",
                "clientRequestId": "cid-stop-1",
                "reason": "mobile_emergency_stop"
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();

        let mut saw_stop_ok = false;
        let mut saw_stopped_state = false;
        while !(saw_stop_ok && saw_stopped_state) {
            let frame = push_phone_read(&mut ws).await;
            if frame["type"] == "command_result" && frame["reqId"] == "req-stop-1" {
                assert_eq!(frame["ok"], true, "{frame}");
                assert_eq!(frame["value"]["computerUseState"]["emergencyStopped"], true);
                saw_stop_ok = true;
            } else if frame["type"] == "computer_use_state" && frame["emergencyStopped"] == true {
                saw_stopped_state = true;
            }
        }

        // 4. ResumeComputerUse is strictly rejected on phone socket (desktop-only).
        let resume_reply = push_phone_command(&mut ws, json!({
                "type": "resume_computer_use",
                "reqId": "req-resume-1",
                "clientRequestId": "cid-resume-1"
            })).await;
        assert_eq!(resume_reply["ok"], false, "{resume_reply}");
        assert_eq!(resume_reply["error"]["code"], "permission_denied");
        assert_eq!(resume_reply["error"]["reason"], "not_authorized");
        assert!(
            phone.host.computer_use_control_state().emergency_stopped,
            "rejected phone resume must not un-stop computer use"
        );

        // 5. Secrets management commands are rejected on phone socket and never leak canary values.
        let canary = "canary-super-secret-value-9f8e7d6c";
        let secret_reply = push_phone_command(&mut ws, json!({
                "type": "create_secret",
                "reqId": "req-sec-1",
                "clientRequestId": "cid-sec-1",
                "name": "MOBILE_BLOCKED",
                "scope": "global",
                "value": canary
            })).await;
        assert_eq!(secret_reply["ok"], false, "{secret_reply}");
        assert_eq!(secret_reply["error"]["code"], "permission_denied");
        assert_eq!(secret_reply["error"]["reason"], "not_authorized");
        assert!(!secret_reply.to_string().contains(canary));

        phone.close();
    }

    #[tokio::test]
    async fn phone_ws_advertises_default_push_relay_without_push_relay_json() {
        let dir = tempfile::tempdir().unwrap();
        push_sign_in(dir.path(), "acct-live");
        let phone = PushPhone::open(dir, "bbbbbbbbbbbbbbbbbbbbbbbbbb", true);
        let data_dir = phone.dir.path().to_path_buf();
        let mut ws = phone.connect().await;
        let first = push_phone_read(&mut ws).await;
        assert_eq!(first["type"], "phone_hello");
        let expected_url = goat2_host_mesh::phones::allowed_relays(
            goat2_host::pen_service::pen_channel(&data_dir),
        )
        .into_iter()
        .next()
        .expect("release channel must define primary dedicated relay");
        assert_eq!(
            first["push"],
            json!({"baseUrl": expected_url, "accountId": "acct-live"}),
            "PhoneHello.push must advertise default relay when signed in without push-relay.json"
        );
        assert!(
            first["hello"]["capabilities"]
                .as_array()
                .unwrap()
                .contains(&json!(goat2_contracts::PUSH_SEAL_CAPABILITY)),
            "signed-in host with sealed phone alerts must advertise push_seal/1: {first}"
        );

        // Opting out via push-relay.json suppresses PhoneHello.push and push_seal/1 on reconnect.
        std::fs::write(data_dir.join("push-relay.json"), r#"{"enabled":false}"#).unwrap();
        let mut ws = phone.connect().await;
        let second = push_phone_read(&mut ws).await;
        assert_eq!(second["type"], "phone_hello");
        assert!(
            second.get("push").is_none() || second["push"].is_null(),
            "opted-out host must omit PhoneHello.push: {second}"
        );
        assert!(
            !second["hello"]["capabilities"]
                .as_array()
                .unwrap()
                .contains(&json!(goat2_contracts::PUSH_SEAL_CAPABILITY)),
            "opted-out host must not advertise push_seal/1: {second}"
        );

        phone.close();
    }

    #[test]
    fn phone_push_target_tracks_scratch_credentials_and_defaults() {
        use goat2_host::pen_service::{pen_node, push_relay_for_server, push_target};
        use goat2_mesh::pen::PenChannel;

        // Explicit push-relay.json override tracks scratch credentials.
        let override_dir = tempfile::tempdir().unwrap();
        assert!(push_target(override_dir.path()).is_none());
        std::fs::write(
            override_dir.path().join("push-relay.json"),
            r#"{"baseUrl":"https://push.example"}"#,
        )
        .unwrap();
        assert!(push_target(override_dir.path()).is_none());
        push_sign_in(override_dir.path(), "account");
        let target = push_target(override_dir.path()).unwrap();
        assert_eq!(target.base_url, "https://push.example");
        assert_eq!(target.account_id, "account");

        // Fake-engine isolation (`allow_default = false`) stays None without explicit push-relay.json.
        let dir = tempfile::tempdir().unwrap();
        assert!(push_relay_for_server(dir.path(), false).is_none());

        // Real host (`allow_default = true`) arms default relay before sign-in, refuses creds until
        // signed in, and activates immediately upon sign-in without restarting Doorbell.
        let expected_release = goat2_host_mesh::phones::allowed_relays(PenChannel::Release)
            .into_iter()
            .next()
            .unwrap();
        let relay = push_relay_for_server(dir.path(), true).expect("real host arms default relay");
        assert_eq!(relay.cfg.base_url, expected_release);
        assert!(relay.creds.load().is_err());
        assert!(push_target(dir.path()).is_none());

        push_sign_in(dir.path(), "acct-live");
        assert_eq!(relay.creds.load().unwrap().account_id, "acct-live");
        assert_eq!(push_target(dir.path()).unwrap().base_url, expected_release);

        // Runtime push-relay.json opt-out immediately blocks credentials and push_target.
        std::fs::write(dir.path().join("push-relay.json"), r#"{"enabled":false}"#).unwrap();
        assert!(relay.creds.load().is_err());
        assert!(push_target(dir.path()).is_none());
        assert!(push_relay_for_server(dir.path(), true).is_none());
        std::fs::remove_file(dir.path().join("push-relay.json")).unwrap();
        assert!(relay.creds.load().is_ok());

        // Runtime URL change invalidates the stale startup relay credentials.
        std::fs::write(
            dir.path().join("push-relay.json"),
            r#"{"baseUrl":"https://other.example"}"#,
        )
        .unwrap();
        assert!(relay.creds.load().is_err());
        assert_eq!(
            push_target(dir.path()).unwrap().base_url,
            "https://other.example"
        );
        std::fs::remove_file(dir.path().join("push-relay.json")).unwrap();
        assert!(relay.creds.load().is_ok());

        // pen/config.json relaysOff and private-only relays block credentials; allowlisted worker
        // relays still map to the dedicated primary push relay.
        let pen = pen_node(dir.path()).dir;
        std::fs::write(pen.join("config.json"), r#"{"relaysOff":true}"#).unwrap();
        assert!(relay.creds.load().is_err());
        assert!(push_target(dir.path()).is_none());

        std::fs::write(
            pen.join("config.json"),
            r#"{"relays":["https://private.corp.example"]}"#,
        )
        .unwrap();
        assert!(relay.creds.load().is_err());
        assert!(push_target(dir.path()).is_none());

        std::fs::write(
            pen.join("config.json"),
            r#"{"relays":["https://pen-relay.pos090001.workers.dev"]}"#,
        )
        .unwrap();
        assert!(relay.creds.load().is_ok());
        assert_eq!(push_target(dir.path()).unwrap().base_url, expected_release);

        // pen/down, pen/left, and OtherChannel block credentials and push_target.
        std::fs::write(pen.join("down"), "").unwrap();
        assert!(relay.creds.load().is_err());
        assert!(push_target(dir.path()).is_none());
        std::fs::remove_file(pen.join("down")).unwrap();

        std::fs::write(pen.join("left"), "").unwrap();
        assert!(relay.creds.load().is_err());
        assert!(push_target(dir.path()).is_none());
        std::fs::remove_file(pen.join("left")).unwrap();

        std::fs::write(pen.join("channel"), "dev\n").unwrap();
        assert!(relay.creds.load().is_err());
        assert!(push_target(dir.path()).is_none());
        std::fs::write(pen.join("channel"), "release\n").unwrap();
        assert!(relay.creds.load().is_ok());

        // Dev channel (.goat2-dev) resolves Dev primary relay and rejects release channel record.
        let dev_parent = tempfile::tempdir().unwrap();
        let dev_dir = dev_parent.path().join(".goat2-dev");
        push_sign_in(&dev_dir, "acct-dev");
        let expected_dev = goat2_host_mesh::phones::allowed_relays(PenChannel::Dev)
            .into_iter()
            .next()
            .unwrap();
        assert_eq!(push_target(&dev_dir).unwrap().base_url, expected_dev);
        std::fs::write(pen_node(&dev_dir).dir.join("channel"), "release\n").unwrap();
        assert!(push_target(&dev_dir).is_none());
    }

