use super::*;
use goat2_contracts::LiveV2Format;
use tokio::io::DuplexStream;

const MODEL: &str = "gemini-3.1-flash-live-preview";

fn request() -> LiveV2Start {
    LiveV2Start {
        target_ref: LiveV2Id::new("local-target").unwrap(),
        model: None,
        voice: LiveV2Id::new("Kore"),
        locale: None,
        media: LiveV2Offer::GeminiPcm {
            format: LiveV2Format::Pcm16,
            sample_rate_hz: 16000.try_into().unwrap(),
        },
    }
}

#[test]
fn only_explicit_google_keys_in_sensitive_header_at_fixed_origin() {
    for key in [
        "",
        "AIza",
        "Bearer fake",
        "ya29.invalid",
        "sk-proj-rejected-rejected",
        "AIzaNotValidWithSpaces Here",
        "AIzaNotValidWithCookies=xx",
        "AIzaNotValidNewline\r\nX: yes",
        "auth_tokens/fake",
        "eyJfake.fake.fake",
    ] {
        assert!(key_header(key).is_none());
    }
    assert!(key_header(&format!("AIza{}", "a".repeat(509))).is_none());
    let client = Client::builder().no_proxy().build().unwrap();
    for prefix in ["AIza", "AQ."] {
        let key = format!("{prefix}{}", "x".repeat(35));
        let request = upgrade_request(&client, key_header(&key).unwrap(), "test").unwrap();
        assert_eq!(
            request.url().as_str(),
            "https://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent"
        );
        assert_eq!(request.headers()["upgrade"], "websocket");
        assert!(!request.headers().contains_key("authorization"));
        let header = &request.headers()["x-goog-api-key"];
        assert!(header.is_sensitive());
        assert!(header == key.as_str());
        assert!(!format!("{request:?}").contains(&key));
    }
}

#[test]
fn upgrade_requires_exact_nonce_and_no_redirect_or_unsolicited_extensions() {
    let nonce = "dGhlIHNhbXBsZSBub25jZQ==";
    let mut headers = reqwest::header::HeaderMap::new();
    headers.insert("upgrade", HeaderValue::from_static("WebSocket"));
    headers.insert("connection", HeaderValue::from_static("Upgrade"));
    headers.insert(
        "sec-websocket-accept",
        HeaderValue::from_static("s3pPLMBiTxaQ9kYGzzhZRbK+xOo="),
    );
    assert!(valid_upgrade(
        StatusCode::SWITCHING_PROTOCOLS,
        &headers,
        nonce
    ));
    assert!(!valid_upgrade(
        StatusCode::TEMPORARY_REDIRECT,
        &headers,
        nonce
    ));
    assert!(!valid_upgrade(
        StatusCode::SWITCHING_PROTOCOLS,
        &headers,
        "wrong"
    ));
    headers.insert(
        "sec-websocket-extensions",
        HeaderValue::from_static("permessage-deflate"),
    );
    assert!(!valid_upgrade(
        StatusCode::SWITCHING_PROTOCOLS,
        &headers,
        nonce
    ));
}

#[test]
fn explicit_live_model_is_pinned_and_only_current_scope_work_can_be_declared() {
    for model in [
        "",
        "gemini-3-pro",
        "models/",
        "gemini-live/other",
        "gemini-live?key=x",
        " gemini-live",
    ] {
        assert!(model_name(model).is_none());
    }
    assert_eq!(
        model_name("models/gemini-3.1-flash-live-preview"),
        Some(MODEL)
    );
    let mut req = request();
    let payload = setup(&req, MODEL, false, true).unwrap();
    assert_eq!(
        payload["setup"]["systemInstruction"]["parts"][0]["text"],
        super::super::COORDINATOR_CONTEXT_PROMPT
    );
    let body = &payload["setup"];
    assert_eq!(body["historyConfig"]["initialHistoryInClientContent"], true);
    let items = [ThreadRealtimeInitialItem {
        role: ConversationTextRole::Assistant,
        text: "framed history".into(),
    }];
    assert!(!body.to_string().contains("framed history"));
    let content = history(MODEL, &items);
    assert_eq!(content["clientContent"]["turnComplete"], false);
    assert_eq!(content["clientContent"]["turns"][0]["role"], "model");
    assert_eq!(
        content["clientContent"]["turns"][0]["parts"][0]["text"],
        "framed history"
    );
    assert_eq!(
        history("gemini-live-1", &items)["clientContent"]["turns"][0]["role"],
        "user"
    );
    assert_eq!(body["model"], "models/gemini-3.1-flash-live-preview");
    assert_eq!(
        body["generationConfig"]["responseModalities"],
        json!(["AUDIO"])
    );
    assert_eq!(
        body["generationConfig"]["speechConfig"]["voiceConfig"]["prebuiltVoiceConfig"]["voiceName"],
        "Kore"
    );
    assert_eq!(body["inputAudioTranscription"], json!({}));
    assert_eq!(body["outputAudioTranscription"], json!({}));
    assert!(body.get("tools").is_none());
    assert!(!payload.to_string().contains("local-target"));
    req.model = LiveV2Id::new("gemini-4-live");
    assert_eq!(setup(&req, MODEL, true, false), Err(Code::NotAllowed));
    let payload = setup(&req, "gemini-4-live", true, false).unwrap();
    let declarations = &payload["setup"]["tools"][0]["functionDeclarations"];
    assert_eq!(declarations.as_array().unwrap().len(), 1);
    assert_eq!(declarations[0]["name"], "request_work");
    assert_eq!(declarations[0]["behavior"], "NON_BLOCKING");
    assert_eq!(
        declarations[0]["parameters"]["properties"],
        json!({"goal":{"type":"STRING"}})
    );
    req.model = LiveV2Id::new(MODEL);
    assert!(
        setup(&req, MODEL, true, false).unwrap()["setup"]["tools"][0]["functionDeclarations"][0]
            .get("behavior")
            .is_none()
    );
    req.voice = LiveV2Id::new("bad/voice");
    assert_eq!(setup(&req, MODEL, false, false), Err(Code::InvalidFrame));
}

fn receive(state: &mut State, tx: &mpsc::Sender<Event>, frame: Value, tools: bool) -> Result<()> {
    let server = decode(Message::text(frame.to_string()))?.unwrap();
    state.receive(server, tools, tx)
}

fn caption(rx: &mut mpsc::Receiver<Event>, expected: (Role, Op, &str)) -> (String, Option<String>) {
    let Event::Caption {
        role,
        item,
        response,
        op,
        text,
    } = rx.try_recv().unwrap()
    else {
        panic!("expected caption")
    };
    assert_eq!((role, op, text.as_str()), expected);
    (item, response)
}

#[test]
fn late_input_survives_interruption_without_committing_an_interim_or_old_audio() {
    let mut state = State::default();
    let (tx, mut rx) = mpsc::channel(12);
    let mut push =
        |content| receive(&mut state, &tx, json!({"serverContent":content}), false).unwrap();
    push(json!({"interimInputTranscription":{"text":"확"}}));
    let user = caption(&mut rx, (Role::User, Op::Replace, "확"));
    assert_eq!(user.1, None);
    push(json!({"outputTranscription":{"text":"hello"}}));
    let (_, response) = caption(&mut rx, (Role::Assistant, Op::Append, "hello"));
    push(json!({"interrupted":true,"interimInputTranscription":{"text":"확인"}}));
    assert!(matches!(rx.try_recv(), Ok(Event::Interrupted)));
    assert_eq!(caption(&mut rx, (Role::User, Op::Replace, "확인")), user);
    push(
        json!({"modelTurn":{"parts":[{"inlineData":{"mimeType":"audio/pcm;rate=24000","data":"AAE="}}]},
        "outputTranscription":{"text":"stale"},"turnComplete":true}),
    );
    assert!(matches!(rx.try_recv(), Ok(Event::TurnComplete)));
    push(json!({"inputTranscription":{"text":"확인해"}}));
    assert_eq!(caption(&mut rx, (Role::User, Op::Final, "확인해")), user);
    push(json!({"inputTranscription":{"text":"확인해"}}));
    assert_ne!(caption(&mut rx, (Role::User, Op::Final, "확인해")), user);
    push(json!({"outputTranscription":{"text":"next"}}));
    assert_ne!(
        caption(&mut rx, (Role::Assistant, Op::Append, "next")).1,
        response
    );
    assert!(rx.try_recv().is_err());
}

#[test]
fn authoritative_input_pieces_do_not_accumulate_previews_or_end_at_output_boundary() {
    let mut state = State::default();
    let (tx, mut rx) = mpsc::channel(8);
    for content in [
        json!({"interimInputTranscription":{"text":"guess"}}),
        json!({"inputTranscription":{"text":"a","finished":false}}),
        json!({"turnComplete":true}),
        json!({"interimInputTranscription":{"text":"obsolete"}}),
        json!({"inputTranscription":{"text":" b","finished":true}}),
    ] {
        receive(&mut state, &tx, json!({"serverContent":content}), false).unwrap();
    }
    let user = caption(&mut rx, (Role::User, Op::Replace, "guess"));
    assert_eq!(caption(&mut rx, (Role::User, Op::Replace, "a")), user);
    assert!(matches!(rx.try_recv(), Ok(Event::TurnComplete)));
    assert_eq!(caption(&mut rx, (Role::User, Op::Append, " b")), user);
    assert_eq!(caption(&mut rx, (Role::User, Op::Final, "")), user);
    assert!(rx.try_recv().is_err());
}

#[test]
fn tool_proposals_are_closed_and_cancellation_and_receipt_keep_call_id() {
    let (tx, mut rx) = mpsc::channel(4);
    let mut state = State::default();
    let frame = |name: &str, args: Value| json!({"toolCall":{"functionCalls":[{"id":"abc","name":name,"args":args}]}});
    let valid = frame("request_work", json!({"goal":"check"}));
    assert_eq!(
        receive(&mut state, &tx, valid.clone(), false),
        Err(Code::NotAllowed)
    );
    assert_eq!(
        receive(
            &mut state,
            &tx,
            frame("other", json!({"goal":"check"})),
            true
        ),
        Err(Code::NotAllowed)
    );
    for args in [
        json!({}),
        json!(["check"]),
        json!({"goal":""}),
        json!({"goal":"check","targetRef":"elsewhere"}),
        json!({"goal":"check","approved":true}),
        json!({"goal":"x".repeat(8193)}),
    ] {
        assert_eq!(
            receive(&mut state, &tx, frame("request_work", args), true),
            Err(Code::ProviderError)
        );
    }
    assert!(rx.try_recv().is_err());
    receive(&mut state, &tx, valid, true).unwrap();
    assert!(
        matches!(rx.try_recv(),Ok(Event::Tool{call_id,goal}) if call_id.as_str()=="abc" && goal.as_str()=="check")
    );
    receive(
        &mut state,
        &tx,
        json!({"toolCallCancellation":{"ids":["abc"]}}),
        true,
    )
    .unwrap();
    assert!(matches!(rx.try_recv(),Ok(Event::Cancel(id)) if id.as_str()=="abc"));
    let result = || Command::ToolResult {
        call_id: "abc".into(),
        accepted: false,
    };
    assert_eq!(command(result(), false), Err(Code::NotAllowed));
    assert_eq!(
        command(result(), true).unwrap(),
        json!({"toolResponse":{"functionResponses":[
            {"name":"request_work","id":"abc","response":{"accepted":false}}
        ]}})
    );
}

#[test]
fn provider_errors_invalid_pcm_and_backpressure_are_explicit() {
    let (tx, mut rx) = mpsc::channel(1);
    let mut state = State::default();
    for (mime, data) in [
        ("audio/pcm;rate=16000", "AAE="),
        ("audio/pcm;rate=24000", "!!"),
        ("audio/pcm;rate=24000", "AA=="),
    ] {
        let frame = json!({"serverContent":{"modelTurn":{"parts":[{"inlineData":{"mimeType":mime,"data":data}}]}}});
        assert_eq!(
            receive(&mut state, &tx, frame, false),
            Err(Code::ProviderError)
        );
    }
    assert_eq!(audio(&[0]), Err(Code::InvalidFrame));
    assert_eq!(
        audio(&vec![0; LIVE_V2_CLIENT_MAX_BYTES + 2]),
        Err(Code::InvalidFrame)
    );
    assert_eq!(
        receive(&mut state, &tx, json!({"goAway":{}}), false),
        Err(Code::Disconnected)
    );
    assert_eq!(
        receive(
            &mut state,
            &tx,
            json!({"error":{"message":"provider detail"}}),
            false
        ),
        Err(Code::ProviderError)
    );
    assert_eq!(
        receive(&mut state, &tx, json!({"setupComplete":{}}), false),
        Err(Code::ProviderError)
    );
    let frame = json!({"serverContent":{"turnComplete":true}});
    receive(&mut state, &tx, frame.clone(), false).unwrap();
    assert_eq!(
        receive(&mut state, &tx, frame.clone(), false),
        Err(Code::Overloaded)
    );
    rx.close();
    assert_eq!(
        receive(&mut state, &tx, frame, false),
        Err(Code::Disconnected)
    );
}

async fn sockets() -> (WebSocketStream<DuplexStream>, WebSocketStream<DuplexStream>) {
    let (a, b) = tokio::io::duplex(8192);
    (
        WebSocketStream::from_raw_socket(a, SocketRole::Client, None).await,
        WebSocketStream::from_raw_socket(b, SocketRole::Server, None).await,
    )
}

async fn next(peer: &mut WebSocketStream<DuplexStream>) -> Value {
    serde_json::from_slice(&peer.next().await.unwrap().unwrap().into_data()).unwrap()
}

#[tokio::test]
async fn setup_rejects_content_before_ack() {
    let (socket, mut peer) = sockets().await;
    let setup = setup(&request(), MODEL, false, false).unwrap();
    peer.send(Message::text(r#"{"serverContent":{"turnComplete":true}}"#))
        .await
        .unwrap();
    assert!(matches!(
        Gemini::start(socket, setup, false).await,
        Err(Code::ProviderError)
    ));
}

#[tokio::test]
async fn stalled_microphone_write_does_not_delay_interruption() {
    use tokio::io::AsyncReadExt;

    let (socket, mut peer) = sockets().await;
    let (audio_tx, audio_rx) = mpsc::channel(1);
    let (_commands, cmd_rx) = mpsc::channel(1);
    let (events, mut rx) = mpsc::channel(1);
    let live = Gemini {
        socket,
        tools: false,
    };
    // This encoded frame is larger than the duplex transport's capacity.
    audio_tx.try_send(vec![0; 16384]).unwrap();
    let scenario = async {
        // Observe the first byte, then leave the rest of the write blocked.
        peer.get_mut().read_u8().await.unwrap();
        peer.send(Message::text(r#"{"serverContent":{"interrupted":true}}"#))
            .await
            .unwrap();
        assert!(matches!(rx.recv().await, Some(Event::Interrupted)));
        rx.close();
    };
    let (result, ()) = timeout(Duration::from_secs(5), async {
        tokio::join!(live.run(audio_rx, cmd_rx, events), scenario)
    })
    .await
    .unwrap();
    assert_eq!(result, Ok(()));
}

#[tokio::test]
async fn duplex_live_session_streams_pcm_text_and_one_transcript_per_generation() {
    let (socket, mut peer) = sockets().await;
    let (audio_tx, audio_rx) = mpsc::channel(1);
    let (cmd_tx, cmd_rx) = mpsc::channel(1);
    let (events, mut rx) = mpsc::channel(8);
    let provider = async {
        let live = Gemini::start(socket, setup(&request(), MODEL, false, false)?, false).await?;
        live.run(audio_rx, cmd_rx, events).await
    };
    let scenario = async {
        assert_eq!(
            next(&mut peer).await["setup"]["model"],
            "models/gemini-3.1-flash-live-preview"
        );
        peer.send(Message::binary(br#"{"setupComplete":{}}"#.to_vec()))
            .await
            .unwrap();
        audio_tx.try_send(vec![0, 1]).unwrap();
        assert_eq!(
            next(&mut peer).await,
            json!({"realtimeInput":{"audio":{"mimeType":"audio/pcm;rate=16000","data":"AAE="}}})
        );
        assert!(cmd_tx.try_send(Command::Typed("hello".into())).is_ok());
        assert_eq!(
            next(&mut peer).await,
            json!({"realtimeInput":{"text":"hello"}})
        );
        for content in [
            json!({"modelTurn":{"parts":[{"text":"ignored"},{"inlineData":{"mimeType":"audio/pcm;rate=24000","data":"AAE="}}]}}),
            json!({"outputTranscription":{"text":" ok"}}),
            json!({"generationComplete":true}),
            json!({"turnComplete":true}),
        ] {
            peer.send(Message::text(json!({"serverContent":content}).to_string()))
                .await
                .unwrap();
        }
        let Some(Event::Audio { response, pcm }) = rx.recv().await else {
            panic!("expected audio")
        };
        assert_eq!(pcm, [0, 1]);
        let Some(Event::Caption {
            role: Role::Assistant,
            op: Op::Append,
            text,
            response: Some(id),
            ..
        }) = rx.recv().await
        else {
            panic!("expected caption")
        };
        assert_eq!(id, response);
        assert_eq!(text, " ok");
        assert!(
            matches!(rx.recv().await,Some(Event::Caption{op:Op::Final,response:Some(id),..}) if id==response)
        );
        assert!(matches!(rx.recv().await, Some(Event::TurnComplete)));
        peer.send(Message::text(r#"{"goAway":{}}"#)).await.unwrap();
    };
    let (result, ()) = timeout(Duration::from_secs(5), async {
        tokio::join!(provider, scenario)
    })
    .await
    .unwrap();
    assert_eq!(result, Err(Code::Disconnected));
}

#[test]
fn review_output_tail_after_generation_complete_precedes_final() {
    let mut state = State::default();
    let (tx, mut rx) = mpsc::channel(8);
    for content in [
        json!({"outputTranscription":{"text":"one"}}),
        json!({"generationComplete":true}),
        json!({"outputTranscription":{"text":" two"}}),
        json!({"turnComplete":true}),
    ] {
        receive(&mut state, &tx, json!({"serverContent":content}), false).unwrap();
    }
    let generation = caption(&mut rx, (Role::Assistant, Op::Append, "one"));
    assert_eq!(
        caption(&mut rx, (Role::Assistant, Op::Append, " two")),
        generation
    );
    assert_eq!(
        caption(&mut rx, (Role::Assistant, Op::Final, "")),
        generation
    );
    assert!(matches!(rx.try_recv(), Ok(Event::TurnComplete)));
}

#[test]
fn read_paths_are_explicit_proposals_without_new_wire_commands() {
    let setup = setup(&request(), MODEL, true, false).unwrap();
    let declaration = &setup["setup"]["tools"][0]["functionDeclarations"][0];
    let description = declaration["description"].as_str().unwrap();
    let mut state = State::default();
    let (tx, mut rx) = mpsc::channel(1);
    for path in [
        "thread.list",
        "repo.map",
        "host.status",
        "memory.search",
        "pull_request.list",
        "device.screenshot",
        "mcp_server.list",
    ] {
        assert!(
            description.contains(path),
            "missing read example for {path}"
        );
        let call = json!({"toolCall":{"functionCalls":[{"id":path,"name":"request_work","args":{"goal":path}}]}});
        receive(&mut state, &tx, call, true).unwrap();
        assert!(
            matches!(rx.try_recv(),Ok(Event::Tool{call_id,goal}) if call_id.as_str()==path && goal.as_str()==path)
        );
    }
}
