    #[tokio::test]
    async fn phone_ws_streams_cua_state_allows_stop_denies_resume_and_rejects_untrusted_origin() {
        use futures_util::StreamExt as _;
        use tokio_tungstenite::tungstenite::{self, Message as WsMsg};

        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().to_path_buf();
        let phone_id = "aaaaaaaaaaaaaaaaaaaaaaaaaa";
        let phone_key = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";

        std::fs::create_dir_all(data_dir.join("mesh")).unwrap();
        std::fs::write(
            data_dir.join("mesh/phones.json"),
            serde_json::to_vec(&json!({
                "phones": [{
                    "id": phone_id,
                    "noisePub": phone_key,
                    "name": "Test Phone",
                    "platform": "ios",
                    "pairedAt": "2026-12-01T00:00:00Z"
                }]
            }))
            .unwrap(),
        )
        .unwrap();

        let mut opts =
            goat2_host::core::HostOptions::new(data_dir.clone(), 1, "ui-token".into(), "/tmp".into());
        opts.memory_sample = Duration::from_secs(3600);
        let (store, _) = goat2_host::store::LaneAStore::open_unsynced(&data_dir).unwrap();
        let fake = goat2_host::engine::fake::FakeEngine::new(goat2_host::engine::fake::FakeScript::default());
        let stall = goat2_host::stall::StallRecorder::open(&data_dir).unwrap();
        let host = Arc::new(
            goat2_host::core::Host::open(opts, Arc::new(store), Arc::new(fake), stall).unwrap(),
        );
        let machine: goat2_contracts::MachineRef = serde_json::from_value(json!({
            "nodeId": "host-env-1",
            "name": "Host Machine"
        }))
        .unwrap();
        host.set_machine(machine);

        let phones = Arc::new(Phones::load(&data_dir));
        let gate = PhoneGate::new();
        let push_data = data_dir.clone();
        let services = PhoneServices {
            push_target: Some(Arc::new(move || {
                goat2_host::pen_service::push_target(&push_data)
            })),
            ..PhoneServices::default()
        };
        let (stream_tx, stream_rx) = mpsc::channel(8);
        let server = tokio::spawn(serve_phones(
            stream_rx,
            phone_router_with_services(
                host.clone(),
                phones,
                gate.clone(),
                WsOptions::default(),
                services,
            ),
        ));

        // 1. Untrusted Origin header on /ws upgrade is rejected with HTTP 403.
        let (client_io, server_io) = tokio::io::duplex(1 << 16);
        stream_tx
            .send((
                peer_io(Vec::new(), server_io),
                ServiceClient {
                    id: phone_id.into(),
                    noise_pub: phone_key.into(),
                    account_verified: false,
                },
            ))
            .await
            .unwrap();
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
        let err = tokio_tungstenite::client_async(bad_req, client_io)
            .await
            .expect_err("untrusted origin must be rejected on phone WS upgrade");
        match err {
            tungstenite::Error::Http(resp) => assert_eq!(resp.status(), StatusCode::FORBIDDEN),
            other => panic!("expected HTTP 403 rejection, got {other:?}"),
        }

        // Credentials are created after the router so the connection reads their latest state.
        use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
        use goat2_host_core::push::sign::{PushSigner, SeedSigner, node_id};
        assert!(goat2_host::pen_service::push_target(&data_dir).is_none());
        std::fs::write(
            data_dir.join("push-relay.json"),
            r#"{"baseUrl":"https://push.example"}"#,
        )
        .unwrap();
        let pen = goat2_host::pen_service::pen_node(&data_dir).dir;
        std::fs::create_dir_all(&pen).unwrap();
        std::fs::write(
            pen.join("identity.json"),
            json!({"signSeed": URL_SAFE_NO_PAD.encode([7; 32])}).to_string(),
        )
        .unwrap();
        let node = node_id(&SeedSigner::new(&[7; 32]).public_key());
        let claims =
            URL_SAFE_NO_PAD.encode(json!({"nodeId": node, "accountId": "account"}).to_string());
        std::fs::write(pen.join("entitlement.token"), format!("e.{claims}.x")).unwrap();
        // 2. Native mobile client (no Origin) upgrades, gets PhoneHello first, then ComputerUseState.
        let (client_io, server_io) = tokio::io::duplex(1 << 16);
        stream_tx
            .send((
                peer_io(Vec::new(), server_io),
                ServiceClient {
                    id: phone_id.into(),
                    noise_pub: phone_key.into(),
                    account_verified: false,
                },
            ))
            .await
            .unwrap();
        let (mut ws, _) =
            tokio_tungstenite::client_async(format!("ws://pen{PHONE_WS_PATH}"), client_io)
                .await
                .expect("native phone connects");

        async fn read_json(
            ws: &mut tokio_tungstenite::WebSocketStream<tokio::io::DuplexStream>,
        ) -> serde_json::Value {
            loop {
                let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
                    .await
                    .expect("frame timeout")
                    .expect("stream open")
                    .expect("valid ws frame");
                if let WsMsg::Text(text) = msg {
                    return serde_json::from_str::<serde_json::Value>(&text).unwrap();
                }
            }
        }

        let first = read_json(&mut ws).await;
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

        let initial_cua = read_json(&mut ws).await;
        assert_eq!(
            initial_cua["type"], "computer_use_state",
            "phone socket must receive initial computer_use_state frame"
        );
        assert_eq!(initial_cua["emergencyStopped"], false);

        // 3. StopComputerUse is allowed from phone socket and streams updated state.
        ws.send(WsMsg::Text(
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
            let frame = read_json(&mut ws).await;
            if frame["type"] == "command_result" && frame["reqId"] == "req-stop-1" {
                assert_eq!(frame["ok"], true, "{frame}");
                assert_eq!(frame["value"]["computerUseState"]["emergencyStopped"], true);
                saw_stop_ok = true;
            } else if frame["type"] == "computer_use_state" && frame["emergencyStopped"] == true {
                saw_stopped_state = true;
            }
        }

        // 4. ResumeComputerUse is strictly rejected on phone socket (desktop-only).
        ws.send(WsMsg::Text(
            json!({
                "type": "resume_computer_use",
                "reqId": "req-resume-1",
                "clientRequestId": "cid-resume-1"
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
        let resume_reply = loop {
            let frame = read_json(&mut ws).await;
            if frame["type"] == "command_result" && frame["reqId"] == "req-resume-1" {
                break frame;
            }
        };
        assert_eq!(resume_reply["ok"], false, "{resume_reply}");
        assert_eq!(resume_reply["error"]["code"], "permission_denied");
        assert_eq!(resume_reply["error"]["reason"], "not_authorized");
        assert!(
            host.computer_use_control_state().emergency_stopped,
            "rejected phone resume must not un-stop computer use"
        );

        // 5. Secrets management commands are rejected on phone socket and never leak canary values.
        let canary = "canary-super-secret-value-9f8e7d6c";
        ws.send(WsMsg::Text(
            json!({
                "type": "create_secret",
                "reqId": "req-sec-1",
                "clientRequestId": "cid-sec-1",
                "name": "MOBILE_BLOCKED",
                "scope": "global",
                "value": canary
            })
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
        let secret_reply = loop {
            let frame = read_json(&mut ws).await;
            if frame["type"] == "command_result" && frame["reqId"] == "req-sec-1" {
                break frame;
            }
        };
        assert_eq!(secret_reply["ok"], false, "{secret_reply}");
        assert_eq!(secret_reply["error"]["code"], "permission_denied");
        assert_eq!(secret_reply["error"]["reason"], "not_authorized");
        assert!(!secret_reply.to_string().contains(canary));

        gate.close_all();
        server.abort();
    }

    #[tokio::test]
    async fn phone_ws_advertises_default_push_relay_without_push_relay_json() {
        use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
        use futures_util::StreamExt as _;
        use goat2_host_core::push::sign::{PushSigner, SeedSigner, node_id};
        use tokio_tungstenite::tungstenite::Message as WsMsg;

        let dir = tempfile::tempdir().unwrap();
        let data_dir = dir.path().to_path_buf();
        let phone_id = "bbbbbbbbbbbbbbbbbbbbbbbbbb";
        let phone_key = "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY";

        std::fs::create_dir_all(data_dir.join("mesh")).unwrap();
        std::fs::write(
            data_dir.join("mesh/phones.json"),
            serde_json::to_vec(&json!({
                "phones": [{
                    "id": phone_id,
                    "noisePub": phone_key,
                    "name": "Default Push Phone",
                    "platform": "ios",
                    "pairedAt": "2026-12-26T00:00:00Z"
                }]
            }))
            .unwrap(),
        )
        .unwrap();

        let pen = goat2_host::pen_service::pen_node(&data_dir).dir;
        std::fs::create_dir_all(&pen).unwrap();
        std::fs::write(
            pen.join("identity.json"),
            json!({"signSeed": URL_SAFE_NO_PAD.encode([9; 32])}).to_string(),
        )
        .unwrap();
        let node = node_id(&SeedSigner::new(&[9; 32]).public_key());
        let claims =
            URL_SAFE_NO_PAD.encode(json!({"nodeId": node, "accountId": "acct-live"}).to_string());
        std::fs::write(pen.join("entitlement.token"), format!("e.{claims}.x")).unwrap();

        let mut opts = goat2_host::core::HostOptions::new(
            data_dir.clone(),
            1,
            "ui-token".into(),
            "/tmp".into(),
        );
        opts.memory_sample = Duration::from_secs(3600);
        let (store, _) = goat2_host::store::LaneAStore::open_unsynced(&data_dir).unwrap();
        let fake = goat2_host::engine::fake::FakeEngine::new(
            goat2_host::engine::fake::FakeScript::default(),
        );
        let stall = goat2_host::stall::StallRecorder::open(&data_dir).unwrap();
        let host = Arc::new(
            goat2_host::core::Host::open(opts, Arc::new(store), Arc::new(fake), stall).unwrap(),
        );
        let machine: goat2_contracts::MachineRef = serde_json::from_value(json!({
            "nodeId": "host-env-default-push",
            "name": "Default Push Host"
        }))
        .unwrap();
        host.set_machine(machine);

        let phones = Arc::new(Phones::load(&data_dir));
        let phone_alerts =
            goat2_host_ports::push::phone_alerts::PhoneAlertHub::sealed(&data_dir, phones.clone());
        let gate = PhoneGate::new();
        let push_data = data_dir.clone();
        let services = PhoneServices {
            push_target: Some(Arc::new(move || {
                goat2_host::pen_service::push_target(&push_data)
            })),
            ..PhoneServices::default()
        };
        let (stream_tx, stream_rx) = mpsc::channel(8);
        let server = tokio::spawn(serve_phones(
            stream_rx,
            phone_router_with_services(
                host.clone(),
                phones,
                gate.clone(),
                WsOptions {
                    phone_alerts: Some(phone_alerts),
                    ..WsOptions::default()
                },
                services,
            ),
        ));

        let (client_io, server_io) = tokio::io::duplex(1 << 16);
        stream_tx
            .send((
                peer_io(Vec::new(), server_io),
                ServiceClient {
                    id: phone_id.into(),
                    noise_pub: phone_key.into(),
                    account_verified: false,
                },
            ))
            .await
            .unwrap();
        let (mut ws, _) =
            tokio_tungstenite::client_async(format!("ws://pen{PHONE_WS_PATH}"), client_io)
                .await
                .expect("native phone connects");

        let first = loop {
            let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
                .await
                .expect("frame timeout")
                .expect("stream open")
                .expect("valid ws frame");
            if let WsMsg::Text(text) = msg {
                break serde_json::from_str::<serde_json::Value>(&text).unwrap();
            }
        };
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
        let (client_io_off, server_io_off) = tokio::io::duplex(1 << 16);
        stream_tx
            .send((
                peer_io(Vec::new(), server_io_off),
                ServiceClient {
                    id: phone_id.into(),
                    noise_pub: phone_key.into(),
                    account_verified: false,
                },
            ))
            .await
            .unwrap();
        let (mut ws_off, _) =
            tokio_tungstenite::client_async(format!("ws://pen{PHONE_WS_PATH}"), client_io_off)
                .await
                .expect("native phone reconnects after opt-out");
        let second = loop {
            let msg = tokio::time::timeout(Duration::from_secs(5), ws_off.next())
                .await
                .expect("frame timeout")
                .expect("stream open")
                .expect("valid ws frame");
            if let WsMsg::Text(text) = msg {
                break serde_json::from_str::<serde_json::Value>(&text).unwrap();
            }
        };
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

        gate.close_all();
        server.abort();
    }

    #[test]
    fn phone_push_target_tracks_scratch_credentials_and_defaults() {
        use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
        use goat2_host::pen_service::{pen_node, push_relay_for_server, push_target};
        use goat2_host_core::push::sign::{PushSigner, SeedSigner, node_id};
        use goat2_mesh::pen::PenChannel;
        use std::path::Path;

        let write_creds = |data_dir: &Path, acct: &str| {
            let pen = pen_node(data_dir).dir;
            std::fs::create_dir_all(&pen).unwrap();
            std::fs::write(
                pen.join("identity.json"),
                json!({"signSeed": URL_SAFE_NO_PAD.encode([7; 32])}).to_string(),
            )
            .unwrap();
            let node = node_id(&SeedSigner::new(&[7; 32]).public_key());
            let claims = URL_SAFE_NO_PAD
                .encode(json!({"nodeId": node, "accountId": acct}).to_string());
            std::fs::write(pen.join("entitlement.token"), format!("e.{claims}.x")).unwrap();
        };

        // Explicit push-relay.json override tracks scratch credentials.
        let override_dir = tempfile::tempdir().unwrap();
        assert!(push_target(override_dir.path()).is_none());
        std::fs::write(
            override_dir.path().join("push-relay.json"),
            r#"{"baseUrl":"https://push.example"}"#,
        )
        .unwrap();
        assert!(push_target(override_dir.path()).is_none());
        write_creds(override_dir.path(), "account");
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

        write_creds(dir.path(), "acct-live");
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
        write_creds(&dev_dir, "acct-dev");
        let expected_dev = goat2_host_mesh::phones::allowed_relays(PenChannel::Dev)
            .into_iter()
            .next()
            .unwrap();
        assert_eq!(push_target(&dev_dir).unwrap().base_url, expected_dev);
        std::fs::write(pen_node(&dev_dir).dir.join("channel"), "release\n").unwrap();
        assert!(push_target(&dev_dir).is_none());
    }

