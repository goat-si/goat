    struct PhoneTestHarness {
        _dir: tempfile::TempDir,
        streams: mpsc::Sender<(PeerIo, ServiceClient)>,
        phones: Arc<Phones>,
        gate: PhoneGate,
        assets: Arc<AssetService>,
        uploads: Arc<AttachmentUploads>,
        thread_id: ThreadId,
        paired: ServiceClient,
        unlisted: ServiceClient,
        server_task: tokio::task::JoinHandle<()>,
        host: Arc<crate::core::Host>,
    }

    impl Drop for PhoneTestHarness {
        fn drop(&mut self) {
            self.gate.close_all();
            self.server_task.abort();
        }
    }

    async fn start_phone_harness(speech_attached: bool) -> PhoneTestHarness {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().to_path_buf();
        let (store, _) = LaneAStore::open_unsynced(&data).unwrap();
        let store = Arc::new(store);
        let thread_id = ThreadId::from("th-phone-test");
        store
            .create(
                &thread_id,
                ThreadCreated {
                    capability_ceiling: None,
                    title: "Phone test".into(),
                    engine: EngineConfig {
                        model_selection: ModelSelection {
                            instance_id: "codex".into(),
                            model: "gpt-5".into(),
                            options: None,
                        },
                        cwd: data.display().to_string(),
                        ..super::created().engine
                    },
                    ..super::created()
                },
            )
            .unwrap();
        let host = Arc::new(
            crate::core::Host::open(
                {
                    let mut options = crate::core::HostOptions::new(
                        data.clone(),
                        1,
                        "secret-ui-token".into(),
                        data.display().to_string(),
                    );
                    // ART-UX: the hosted web reads this host's artifacts (whatever GOAT2_ARTIFACTS_STORE says).
                    options.artifacts_store_enabled = Some(true);
                    options
                },
                store.clone(),
                Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
                crate::stall::StallRecorder::open(&data).unwrap(),
            )
            .unwrap(),
        );
        let assets = host.inner.assets.clone();
        let uploads = host.inner.uploads.clone();
        let speech = if speech_attached {
            SpeechService::with_components(
                data.clone(),
                "secret-ui-token".into(),
                Arc::new(EchoSpeechBackend),
                AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "cpu"),
            )
        } else {
            SpeechService::new(data.clone(), "secret-ui-token".into())
        };
        let phones = Arc::new(Phones::in_memory());
        let paired = ServiceClient {
            id: "aaaaaaaaaaaaaaaaaaaaaaaaaa".into(),
            noise_pub: "ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY".into(),
            account_verified: false,
        };
        let unlisted = ServiceClient {
            id: "bbbbbbbbbbbbbbbbbbbbbbbbbb".into(),
            noise_pub: "YmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmJiYmI".into(),
            account_verified: false,
        };
        phones.add_phone_for_test(&paired.id, &paired.noise_pub);
        let gate = PhoneGate::new();
        let router = phone_router_with_services(
            host.clone(),
            phones.clone(),
            gate.clone(),
            WsOptions::default(),
            PhoneServices {
                assets: Some(assets.clone()),
                uploads: Some(uploads.clone()),
                speech: Some(speech),
                push_target: None,
                artifacts: crate::api::WsHost::artifact_render(&*host)
                    .map(|svc| goat2_host_assets::artifact_render::router(Some(svc))),
            },
        );
        let (tx, rx) = mpsc::channel(32);
        let server_task = tokio::spawn(serve_phones(rx, router));
        PhoneTestHarness {
            _dir: dir,
            streams: tx,
            phones,
            gate,
            assets,
            uploads,
            thread_id,
            paired,
            unlisted,
            server_task,
            host,
        }
    }

    #[tokio::test]
    async fn phone_thread_receives_browser_owner_and_replay_barrier() {
        use goat2_contracts::screen_relay::{
            ScreenRelayEpoch, ScreenRelayTabId, ScreenRelayThreadKey, ScreenTabController,
            ScreenTabEventKind, ScreenTabRef,
        };
        use tokio_tungstenite::tungstenite::Message as WsMsg;
        let h = start_phone_harness(false).await;
        h.host.set_machine(
            serde_json::from_value(json!({"nodeId":"host-env-1", "name":"Host Machine"})).unwrap(),
        );
        let relay = &h.host.inner.screen_relay;
        let seq = relay.attach(
            ScreenRelayEpoch::new("0123456789abcdef0123456789abcdef").unwrap(),
            Arc::new(|_, _| true),
        );
        let key = ScreenRelayThreadKey::new(format!("goat2-local:{}", h.thread_id)).unwrap();
        let tab = ScreenTabRef {
            thread_id: ThreadId::new(key.as_str()),
            tab_id: ScreenRelayTabId::new("phone-test-tab").unwrap(),
            generation: 1,
        };
        assert!(relay.event_with_metadata(
            seq,
            &key,
            &tab,
            &ScreenTabEventKind::State,
            None,
            Some(&ScreenTabController::Agent),
            Some(("Example", "https://example.test/"))
        ));
        let (stored, _) = relay.watch_owners(&h.thread_id);
        assert_eq!(stored.len(), 1);
        assert!(stored[0].title.is_none());
        assert!(stored[0].url.is_none());
        let (client_io, server_io) = tokio::io::duplex(1 << 16);
        h.streams
            .send((peer_io(Vec::new(), server_io), h.paired.clone()))
            .await
            .unwrap();
        let (mut ws, _) =
            tokio_tungstenite::client_async(format!("ws://pen{PHONE_WS_PATH}"), client_io)
                .await
                .unwrap();
        ws.send(WsMsg::Text(
            json!({"type":"subscribe_thread", "subId":"s", "threadId":h.thread_id})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
        let mut owner = None;
        let received = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let message = ws.next().await.unwrap().unwrap();
                let WsMsg::Text(text) = message else { continue };
                let value: serde_json::Value = serde_json::from_str(&text).unwrap();
                if value["type"] == "browser_tab_owner" {
                    owner = Some(value);
                } else if value["type"] == "browser_tab_owners_caught_up" {
                    return value;
                }
            }
        })
        .await;
        assert!(
            received.is_ok(),
            "phone subscription must replay browser owner and barrier"
        );
        let owner = owner.unwrap();
        assert_eq!(owner["owner"], "agent");
        assert_eq!(owner["threadId"], h.thread_id.as_str());
        assert_eq!(owner["tabId"], "phone-test-tab");
        assert_eq!(owner["generation"], 1);
        let initial_sequence = owner["sequence"].as_u64().unwrap();
        assert!(
            owner.get("title").is_none(),
            "phone replay must not include title"
        );
        assert!(
            owner.get("url").is_none(),
            "phone replay must not include URL"
        );
        assert_eq!(received.unwrap()["ownerEpoch"], relay.owner_epoch());
        assert!(relay.event_with_metadata(
            seq,
            &key,
            &tab,
            &ScreenTabEventKind::State,
            None,
            Some(&ScreenTabController::Human),
            Some(("private", "https://private.test/"))
        ));
        let person = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let message = ws.next().await.unwrap().unwrap();
                let WsMsg::Text(text) = message else { continue };
                let value: serde_json::Value = serde_json::from_str(&text).unwrap();
                if value["type"] == "browser_tab_owner" {
                    return value;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(person["owner"], "person");
        let person_sequence = person["sequence"].as_u64().unwrap();
        assert!(person_sequence > initial_sequence);
        assert!(person.get("title").is_none());
        assert!(person.get("url").is_none());
        assert!(relay.event_with_metadata(
            seq,
            &key,
            &tab,
            &ScreenTabEventKind::State,
            None,
            Some(&ScreenTabController::Agent),
            Some(("Example", "https://example.test/"))
        ));
        let agent = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let message = ws.next().await.unwrap().unwrap();
                let WsMsg::Text(text) = message else { continue };
                let value: serde_json::Value = serde_json::from_str(&text).unwrap();
                if value["type"] == "browser_tab_owner" {
                    return value;
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(agent["owner"], "agent");
        assert!(agent["sequence"].as_u64().unwrap() > person_sequence);
        assert_eq!(agent["tabId"], "phone-test-tab");
        assert_eq!(agent["generation"], 1);
        assert!(
            agent.get("title").is_none(),
            "phone live frame must not include title"
        );
        assert!(
            agent.get("url").is_none(),
            "phone live frame must not include URL"
        );
    }

