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
        host: Arc<goat2_host::core::Host>,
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
            goat2_host::core::Host::open(
                {
                    let mut options = goat2_host::core::HostOptions::new(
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
                Arc::new(goat2_host::engine::fake::FakeEngine::new(Default::default())),
                goat2_host::stall::StallRecorder::open(&data).unwrap(),
            )
            .unwrap(),
        );
        let assets = host.asset_service().clone();
        let uploads = host.attachment_uploads();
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
                artifacts: goat2_host::api::WsHost::artifact_render(&*host)
                    .map(|svc| goat2_host_assets::artifact_render::router(Some(svc))),
                ..PhoneServices::default()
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
        let relay = h.host.tab_relay();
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

    /// A paired phone closes the thread's browser tab it shows as "One tab open" (`live_view_close_tab`):
    /// the desktop relay closes the real tab, and the phone's own thread subscription hears the
    /// closed owner record, so its tab button and floating card go away.
    #[tokio::test]
    async fn phone_closes_a_browser_tab_and_hears_it_closed() {
        use goat2_contracts::screen_relay::{
            ScreenRelayEpoch, ScreenRelayTabId, ScreenRelayThreadKey, ScreenRelayValue,
            ScreenTabController, ScreenTabEventKind, ScreenTabOutcome, ScreenTabRef,
            ScreenTabRequest, ScreenTabReset,
        };
        use tokio_tungstenite::tungstenite::Message as WsMsg;
        let h = start_phone_harness(false).await;
        h.host.set_machine(
            serde_json::from_value(json!({"nodeId":"host-env-1", "name":"Host Machine"})).unwrap(),
        );
        let relay = h.host.tab_relay().clone();
        let key = ScreenRelayThreadKey::new(format!("goat2-local:{}", h.thread_id)).unwrap();
        let tab = ScreenTabRef {
            thread_id: ThreadId::new(key.as_str()),
            tab_id: ScreenRelayTabId::new("phone-close-tab").unwrap(),
            generation: 1,
        };
        // A desktop that closes a tab as AutomationPorts does: the closed state event, then the answer.
        let closes: Arc<std::sync::Mutex<Vec<ScreenTabRef>>> = Arc::default();
        let seq_cell = Arc::new(std::sync::OnceLock::<u64>::new());
        let (weak, seen, seq_for_sink) = (Arc::downgrade(&relay), closes.clone(), seq_cell.clone());
        let sink: goat2_host::screen::relay::RelaySink = Arc::new(move |frame, gate: goat2_host::screen::relay::WriteGate| {
            let (weak, seen, seq) = (weak.clone(), seen.clone(), seq_for_sink.clone());
            tokio::spawn(async move {
                let mut frame = frame;
                if gate.admit(&mut frame).is_none() {
                    return;
                }
                let goat2_contracts::subscribe::HostFrame::ScreenTabRequest { id, thread_key, request, .. } = frame else {
                    return;
                };
                let (Some(relay), Some(seq)) = (weak.upgrade(), seq.get().copied()) else { return };
                let ScreenTabRequest::Close { tab_ref, .. } = request else { return };
                seen.lock().unwrap().push(tab_ref.clone());
                relay.event_with_controller(
                    seq,
                    &thread_key,
                    &tab_ref,
                    &ScreenTabEventKind::State,
                    Some(&ScreenTabReset::Closed),
                    Some(&ScreenTabController::Agent),
                );
                relay.reply(
                    seq,
                    &id,
                    ScreenTabOutcome::Ok {
                        tab_ref: None,
                        value: ScreenRelayValue::new(json!({})),
                        receipt: None,
                        truncated: false,
                    },
                );
            });
            true
        });
        let seq = relay.attach(ScreenRelayEpoch::new("0123456789abcdef0123456789abcdef").unwrap(), sink);
        seq_cell.set(seq).unwrap();
        assert!(relay.event_with_controller(
            seq,
            &key,
            &tab,
            &ScreenTabEventKind::State,
            None,
            Some(&ScreenTabController::Agent),
        ));

        let (client_io, server_io) = tokio::io::duplex(1 << 16);
        h.streams
            .send((peer_io(Vec::new(), server_io), h.paired.clone()))
            .await
            .unwrap();
        let (mut ws, _) =
            tokio_tungstenite::client_async(format!("ws://pen{PHONE_WS_PATH}"), client_io)
                .await
                .unwrap();
        async fn next<S, E>(ws: &mut S) -> serde_json::Value
        where
            S: futures_util::Stream<Item = Result<WsMsg, E>> + Unpin,
            E: std::fmt::Debug,
        {
            loop {
                let message = futures_util::StreamExt::next(ws).await.unwrap().unwrap();
                let WsMsg::Text(text) = message else { continue };
                return serde_json::from_str(&text).unwrap();
            }
        }
        ws.send(WsMsg::Text(
            json!({"type":"subscribe_thread", "subId":"s", "threadId":h.thread_id}).to_string().into(),
        ))
        .await
        .unwrap();
        let replayed = tokio::time::timeout(Duration::from_secs(2), async {
            let mut owner = None;
            loop {
                let value = next(&mut ws).await;
                if value["type"] == "browser_tab_owner" {
                    owner = Some(value);
                } else if value["type"] == "browser_tab_owners_caught_up" {
                    return owner;
                }
            }
        })
        .await
        .expect("owner replay")
        .expect("the agent tab is replayed");
        assert_eq!(replayed["owner"], "agent");
        assert_eq!(replayed["tabId"], "phone-close-tab");

        ws.send(WsMsg::Text(
            json!({"type":"live_view_close_tab", "reqId":"close-1", "clientRequestId":"c-close-1", "threadId":h.thread_id, "tabId":"phone-close-tab"})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
        let (answer, closed) = tokio::time::timeout(Duration::from_secs(5), async {
            let (mut answer, mut closed) = (None, None);
            while answer.is_none() || closed.is_none() {
                let value = next(&mut ws).await;
                if value["type"] == "command_result" && value["reqId"] == "close-1" {
                    answer = Some(value);
                } else if value["type"] == "browser_tab_owner" {
                    closed = Some(value);
                }
            }
            (answer.unwrap(), closed.unwrap())
        })
        .await
        .expect("the phone hears the answer and the closed owner record");
        assert_eq!(answer["ok"], true, "{answer}");
        assert_eq!(closed["tabId"], "phone-close-tab", "{closed}");
        assert_eq!(closed["closed"], true, "{closed}");
        assert_eq!(*closes.lock().unwrap(), [tab]);
        let (live, _) = relay.watch_owners(&h.thread_id);
        assert!(live.is_empty(), "no live owner record is left");
    }

    /// A phone loses orchestration:operate while its close waits unwritten at the desktop relay: the
    /// desktop's writer, reaching it right then, is refused at write admission, the phone hears
    /// not_allowed and the tab stays open.
    #[tokio::test]
    async fn a_phone_whose_grant_ends_while_its_close_waits_never_closes_the_tab() {
        use goat2_contracts::screen_relay::{
            ScreenRelayEpoch, ScreenRelayTabId, ScreenRelayThreadKey, ScreenTabController,
            ScreenTabEventKind, ScreenTabRef, ScreenTabRequest,
        };
        use tokio_tungstenite::tungstenite::Message as WsMsg;
        let h = start_phone_harness(false).await;
        h.host.set_machine(
            serde_json::from_value(json!({"nodeId":"host-env-1", "name":"Host Machine"})).unwrap(),
        );
        let relay = h.host.tab_relay().clone();
        let key = ScreenRelayThreadKey::new(format!("goat2-local:{}", h.thread_id)).unwrap();
        let tab = ScreenTabRef {
            thread_id: ThreadId::new(key.as_str()),
            tab_id: ScreenRelayTabId::new("phone-held-tab").unwrap(),
            generation: 1,
        };
        // A desktop whose socket writer has not reached the Close yet: it holds the frame until
        // released, then tries to write it and reports whether the relay still let it.
        let queued = Arc::new(tokio::sync::Notify::new());
        let release = Arc::new(tokio::sync::Notify::new());
        let (written_tx, mut written_rx) = tokio::sync::mpsc::unbounded_channel::<bool>();
        let (q, r) = (queued.clone(), release.clone());
        let sink: goat2_host::screen::relay::RelaySink = Arc::new(move |frame, gate: goat2_host::screen::relay::WriteGate| {
            let goat2_contracts::subscribe::HostFrame::ScreenTabRequest { request, .. } = &frame else {
                return true;
            };
            if !matches!(request, ScreenTabRequest::Close { .. }) {
                return true;
            }
            let (q, r, written_tx) = (q.clone(), r.clone(), written_tx.clone());
            tokio::spawn(async move {
                let mut frame = frame;
                q.notify_one();
                r.notified().await;
                let _ = written_tx.send(gate.admit(&mut frame).is_some());
            });
            true
        });
        let seq = relay.attach(ScreenRelayEpoch::new("0123456789abcdef0123456789abcdef").unwrap(), sink);
        assert!(relay.event_with_controller(
            seq,
            &key,
            &tab,
            &ScreenTabEventKind::State,
            None,
            Some(&ScreenTabController::Agent),
        ));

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
            json!({"type":"live_view_close_tab", "reqId":"close-1", "clientRequestId":"c-close-1", "threadId":h.thread_id, "tabId":"phone-held-tab"})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(5), queued.notified())
            .await
            .expect("the close reaches the desktop's queue");
        // The phone stays paired but loses orchestration:operate.
        h.phones.add_phone_with_grant_for_test(
            &h.paired.id,
            &h.paired.noise_pub,
            goat2_contracts::PhoneTrustLevel::Owner,
            goat2_host_mesh::phones::default_owner_scopes()
                .into_iter()
                .filter(|scope| scope != "orchestration:operate")
                .collect(),
        );
        // The desktop's writer reaches the Close right away: the relay no longer lets it out.
        release.notify_one();
        let written = tokio::time::timeout(Duration::from_secs(5), written_rx.recv())
            .await
            .expect("the desktop writer ran")
            .unwrap();
        assert!(!written, "a close whose caller lost its grant is never written to the desktop");
        let answer = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let message = futures_util::StreamExt::next(&mut ws).await.unwrap().unwrap();
                let WsMsg::Text(text) = message else { continue };
                let value: serde_json::Value = serde_json::from_str(&text).unwrap();
                if value["type"] == "command_result" && value["reqId"] == "close-1" {
                    return value;
                }
            }
        })
        .await
        .expect("the phone hears the close end");
        assert_eq!(answer["ok"], false, "{answer}");
        assert_eq!(answer["error"]["reason"], "not_allowed", "{answer}");
        let (live, _) = relay.watch_owners(&h.thread_id);
        assert_eq!(live.len(), 1, "the tab stays open");
        assert!(!live[0].closed);
    }

    /// ART-UX (owner 2026-12-08): the owner's hosted web (a same-account verified browser on this
    /// host's Pen service) views this host's artifacts: it lists them, opens a render for the hosted
    /// shell and reads that render through the same Pen session, with the route's frame policy. As an
    /// owner-lineage client with the operate scope it may create an artifact (#6981: `artifact_create`
    /// needs Owner + `orchestration:operate`, a temporary web session never may), saving one into a
    /// thread workspace stays with the local UI, and a stream that is not admitted reads nothing.
    #[tokio::test]
    async fn hosted_web_views_this_hosts_artifacts_through_its_pen_session() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message as WsMsg;
        let h = start_phone_harness(false).await;
        h.host.set_machine(
            serde_json::from_value(json!({"nodeId":"host-env-1", "name":"Host Machine"})).unwrap(),
        );
        let store = h.host.artifact_store().cloned().expect("artifact store on");
        let made = store
            .create(goat2_host_store::artifacts::CreateArtifact {
                request: None,
                title: "Hosted page".into(),
                kind: goat2_contracts::ArtifactKind::Html,
                project_id: None,
                project_from_thread: false,
                thread_id: None,
                origin: Default::default(),
                capabilities: goat2_contracts::ArtifactCapabilities {
                    storage: true,
                    ..Default::default()
                },
                labels: Default::default(),
                text: "<!doctype html><p id=t>hosted</p>".into(),
            })
            .unwrap();
        let id = made.artifact.artifact_id.as_str().to_owned();
        let browser = ServiceClient {
            id: "web-acct:0123456789abcdef".into(),
            noise_pub: "YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWE".into(),
            account_verified: true,
        };
        let (client_io, server_io) = tokio::io::duplex(1 << 16);
        h.streams
            .send((peer_io(Vec::new(), server_io), browser.clone()))
            .await
            .unwrap();
        let (mut ws, _) =
            tokio_tungstenite::client_async(format!("ws://pen{PHONE_WS_PATH}"), client_io)
                .await
                .unwrap();
        let mut ask = async |req: &str, frame: serde_json::Value| {
            let mut frame = frame;
            frame["reqId"] = json!(req);
            frame["clientRequestId"] = json!(format!("c-{req}"));
            ws.send(WsMsg::Text(frame.to_string().into()))
                .await
                .unwrap();
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let WsMsg::Text(text) = ws.next().await.unwrap().unwrap() else {
                        continue;
                    };
                    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
                    if v["reqId"] == req {
                        return v;
                    }
                }
            })
            .await
            .expect("an answer")
        };
        let listed = ask("l", json!({"type": "artifact_list"})).await;
        assert_eq!(listed["ok"], true, "{listed}");
        assert_eq!(
            listed["value"]["artifactList"]["artifacts"][0]["artifactId"],
            id
        );
        let opened = ask(
            "r",
            json!({"type": "artifact_render_open", "artifactId": id, "capabilities": {"storage": true},
                "shell": {"kind": "web", "origin": "https://app.trygoat.ai"}}),
        )
        .await;
        assert_eq!(opened["ok"], true, "{opened}");
        let render = &opened["value"]["artifactRender"];
        let url = render["renderUrl"].as_str().unwrap().to_owned();
        let handle = render["bridgeHandle"].as_str().unwrap().to_owned();

        // The owner grant creates an artifact on this host; writing into a workspace stays local.
        let created = ask(
            "w",
            json!({"type": "artifact_create", "title": "x", "kind": "html", "text": "y"}),
        )
        .await;
        assert_eq!(created["ok"], true, "{created}");
        let listed = ask("l2", json!({"type": "artifact_list"})).await;
        let listed = listed["value"]["artifactList"]["artifacts"].as_array().unwrap();
        assert_eq!(listed.len(), 2, "{listed:?}");
        let saved = ask(
            "s",
            json!({"type": "artifact_save_to_workspace", "artifactId": id, "threadId": "t1", "path": "out.md"}),
        )
        .await;
        assert_eq!(saved["ok"], false, "{saved}");
        assert_eq!(saved["error"]["reason"], "not_authorized", "{saved}");

        // The render, read through the Pen session: the route's frame policy for the hosted shell.
        let (status, head, body) = send_raw_http(&h.streams, &browser, "GET", &url, &[], &[]).await;
        assert_eq!(status, 200, "{head}");
        let head = head.to_ascii_lowercase();
        assert!(
            head.contains("frame-ancestors https://app.trygoat.ai"),
            "{head}"
        );
        assert!(head.contains("sandbox allow-scripts allow-forms"), "{head}");
        assert!(String::from_utf8_lossy(&body).contains("<p id=t>hosted</p>"));
        // Its storage bridge answers over the same session with the handle.
        let (status, _, body) = send_raw_http(
            &h.streams,
            &browser,
            "POST",
            "/api/artifacts/storage/keys",
            &[
                ("authorization", &format!("Bearer {handle}")),
                ("content-type", "application/json"),
            ],
            json!({"frameGeneration": render["frameGeneration"]})
                .to_string()
                .as_bytes(),
        )
        .await;
        assert_eq!(status, 200, "{}", String::from_utf8_lossy(&body));
        // A stream that is not admitted reads nothing.
        let (status, _, _) = send_raw_http(&h.streams, &h.unlisted, "GET", &url, &[], &[]).await;
        assert_eq!(status, 403);
    }

    /// A paired phone belongs to the person, so it may turn the Vault fence on. A web session of the same account is
    /// no paired device and may not.
    #[tokio::test]
    async fn a_paired_phone_changes_the_vault_fence_and_a_web_session_does_not() {
        use futures_util::{SinkExt, StreamExt};
        use tokio_tungstenite::tungstenite::Message as WsMsg;
        let h = start_phone_harness(false).await;
        h.host.set_machine(
            serde_json::from_value(json!({"nodeId":"host-env-1", "name":"Host Machine"})).unwrap(),
        );
        let web = ServiceClient {
            id: "web-acct:0123456789abcdef".into(),
            noise_pub: "YWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWFhYWE".into(),
            account_verified: true,
        };
        let stored = || h.host.settings_store().get().vault_fence_enabled;
        // The phone of the person may, where this build can put agents behind the fence at all.
        let is_offered = goat2_host_projects::vault_fence::is_offered();
        let own = (!is_offered).then_some("not_allowed");
        for (client, reason) in [(web, Some("not_authorized")), (h.paired.clone(), own)] {
            let (client_io, server_io) = tokio::io::duplex(1 << 16);
            h.streams
                .send((peer_io(Vec::new(), server_io), client))
                .await
                .unwrap();
            let (mut ws, _) =
                tokio_tungstenite::client_async(format!("ws://pen{PHONE_WS_PATH}"), client_io)
                    .await
                    .unwrap();
            let frame = json!({"type": "update_settings", "reqId": "fence", "clientRequestId": "fence", "vaultFenceEnabled": true});
            ws.send(WsMsg::Text(frame.to_string().into())).await.unwrap();
            let reply = tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let WsMsg::Text(text) = ws.next().await.unwrap().unwrap() else {
                        continue;
                    };
                    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
                    if v["reqId"] == "fence" {
                        return v;
                    }
                }
            })
            .await
            .expect("an answer");
            assert_eq!(reply["ok"], reason.is_none(), "{reply}");
            assert_eq!(reply["error"]["reason"].as_str(), reason, "{reply}");
            assert_eq!(stored(), reason.is_none());
        }
    }
