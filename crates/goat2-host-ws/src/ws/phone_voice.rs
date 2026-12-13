//! Phone speech and voice endpoints.

use super::*;

pub(super) fn voice_json_error(status: StatusCode, message: impl Into<String>) -> Response {
    (status, axum::Json(json!({ "message": message.into() }))).into_response()
}

/// Spawns a watcher that flips the returned `watch::Receiver<bool>` to `true` as soon as
/// `PhoneGate` closes or `client` is removed/replaced in `Phones`.
pub(super) fn spawn_phone_cancel_watcher(
    phones: Arc<Phones>,
    gate: &PhoneGate,
    client: Arc<ServiceClient>,
) -> (watch::Receiver<bool>, tokio::task::JoinHandle<()>) {
    let mut gate_rx = gate.subscribe();
    let mut membership_rx = phones.watch_membership();
    let initially_cancelled = *gate_rx.borrow() || !client_admitted(&phones, &client);
    let (cancel_tx, cancel_rx) = watch::channel(initially_cancelled);
    let task = tokio::spawn(async move {
        if initially_cancelled {
            return;
        }
        loop {
            tokio::select! {
                res = gate_rx.changed() => {
                    if res.is_err() || *gate_rx.borrow() {
                        let _ = cancel_tx.send(true);
                        return;
                    }
                }
                res = membership_rx.changed() => {
                    if res.is_err() || !client_admitted(&phones, &client) {
                        let _ = cancel_tx.send(true);
                        return;
                    }
                }
            }
        }
    });
    (cancel_rx, task)
}

pub(super) async fn phone_speech_upgrade(
    State(app): State<PhoneApp>,
    ConnectInfo(PhoneAddr(delivery)): ConnectInfo<PhoneAddr>,
    Path(session_id): Path<String>,
    ws: WebSocketUpgrade,
) -> Response {
    let PhoneDeliveryClient::Client(client) = delivery.as_ref() else {
        return StatusCode::FORBIDDEN.into_response();
    };
    let client = Arc::new(client.clone());
    if app.gate.is_closed() {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    if !client_admitted(&app.phones, &client) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !crate::speech::is_valid_session_id(&session_id) {
        return (StatusCode::BAD_REQUEST, "invalid speech session_id").into_response();
    }
    let Some(service) = app.services.speech.clone() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "speech transcription backend is not available",
        )
            .into_response();
    };
    if !service.is_backend_attached() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "speech transcription backend is not available",
        )
            .into_response();
    }
    if service.is_shutting_down() {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "speech service is shutting down",
        )
            .into_response();
    }
    let session_guard = match service.try_register_ws_session(session_id.clone()) {
        Ok(guard) => guard,
        Err(crate::speech::SessionRegisterError::ShuttingDown) => {
            return (
                StatusCode::SERVICE_UNAVAILABLE,
                "speech service is shutting down",
            )
                .into_response();
        }
        Err(crate::speech::SessionRegisterError::Duplicate) => {
            return (StatusCode::CONFLICT, "speech session_id is already active").into_response();
        }
        Err(crate::speech::SessionRegisterError::Busy) => {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                axum::Json(json!({
                    "ok": false,
                    "code": "speech_busy",
                    "message": "too many concurrent speech sessions",
                })),
            )
                .into_response();
        }
    };
    let phones = app.phones.clone();
    let gate = app.gate.clone();
    ws.max_message_size(crate::speech::relay::MAX_WS_FRAME_BYTES)
        .max_frame_size(crate::speech::relay::MAX_WS_FRAME_BYTES)
        .on_upgrade(move |mut socket| async move {
            let (cancel_rx, watcher) =
                spawn_phone_cancel_watcher(phones.clone(), &gate, client.clone());
            let _watcher_guard = AbortOnDrop(watcher);
            if *cancel_rx.borrow() {
                let _ = tokio::time::timeout(Duration::from_secs(1), socket.close()).await;
                return;
            }
            let _phone_guard = if client.account_verified {
                None
            } else {
                let Some(guard) = phones.connect(&client.id, &client.noise_pub) else {
                    let _ = tokio::time::timeout(Duration::from_secs(1), socket.close()).await;
                    return;
                };
                Some(guard)
            };
            let Some(backend) = service.current_backend() else {
                let _ = tokio::time::timeout(Duration::from_secs(1), socket.close()).await;
                return;
            };
            crate::speech::relay::run_session_with_cancel(
                socket,
                service,
                backend,
                session_id,
                session_guard,
                Some(cancel_rx),
            )
            .await;
        })
}

pub(super) async fn phone_voice_prewarm(State(app): State<PhoneApp>) -> Response {
    let Some(service) = app.services.speech.as_ref() else {
        return voice_json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Speech transcription backend is not available.",
        );
    };
    if !service.is_backend_attached() || service.is_shutting_down() {
        return voice_json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Speech transcription backend is not available.",
        );
    }
    (
        StatusCode::OK,
        axum::Json(json!({ "ok": true, "ready": true })),
    )
        .into_response()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VoiceTranscribeRequest {
    audio_base64: String,
    #[serde(default)]
    mime_type: Option<String>,
    #[serde(default)]
    sample_rate_hz: Option<u32>,
    #[serde(default)]
    duration_ms: Option<f64>,
    #[serde(default)]
    locale: Option<String>,
}

pub(super) async fn phone_voice_transcribe(
    State(app): State<PhoneApp>,
    ConnectInfo(PhoneAddr(delivery)): ConnectInfo<PhoneAddr>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let PhoneDeliveryClient::Client(client) = delivery.as_ref() else {
        return voice_json_error(
            StatusCode::FORBIDDEN,
            "Temporary web sessions cannot use host speech transcription.",
        );
    };
    let client = Arc::new(client.clone());
    if let Some(content_length) = headers
        .get(axum::http::header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<usize>().ok())
        && content_length > VOICE_TRANSCRIBE_MAX_BODY_BYTES
    {
        return voice_json_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "Voice transcription payload exceeds the 16 MiB limit.",
        );
    }
    let bytes = match axum::body::to_bytes(body, VOICE_TRANSCRIBE_MAX_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(_) => {
            return voice_json_error(
                StatusCode::PAYLOAD_TOO_LARGE,
                "Voice transcription payload exceeds the 16 MiB limit.",
            );
        }
    };
    let Some(service) = app.services.speech.clone() else {
        return voice_json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Speech transcription backend is not available.",
        );
    };
    if !service.is_backend_attached() || service.is_shutting_down() {
        return voice_json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Speech transcription backend is not available.",
        );
    }
    let payload: VoiceTranscribeRequest = match serde_json::from_slice(&bytes) {
        Ok(parsed) => parsed,
        Err(_) => {
            return voice_json_error(
                StatusCode::BAD_REQUEST,
                "Invalid voice transcription JSON request.",
            );
        }
    };
    if let Some(mime) = payload.mime_type.as_deref() {
        let base = mime.split(';').next().unwrap_or("").trim();
        if !base.eq_ignore_ascii_case("audio/wav")
            && !base.eq_ignore_ascii_case("audio/x-wav")
            && !base.eq_ignore_ascii_case("audio/wave")
        {
            return voice_json_error(
                StatusCode::BAD_REQUEST,
                "Voice transcription only accepts audio/wav payloads.",
            );
        }
    }
    if let Some(duration_ms) = payload.duration_ms
        && (!duration_ms.is_finite() || duration_ms <= 0.0)
    {
        return voice_json_error(
            StatusCode::BAD_REQUEST,
            "durationMs must be a positive finite number.",
        );
    }
    let locale = match payload.locale {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() || trimmed.len() > 64 {
                return voice_json_error(
                    StatusCode::BAD_REQUEST,
                    "locale must be between 1 and 64 characters.",
                );
            }
            Some(trimmed.to_owned())
        }
        None => None,
    };
    let normalized_b64: String = payload
        .audio_base64
        .chars()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    if normalized_b64.is_empty() {
        return voice_json_error(StatusCode::BAD_REQUEST, "audioBase64 must not be empty.");
    }
    let wav_bytes = match base64::engine::general_purpose::STANDARD
        .decode(normalized_b64.as_bytes())
    {
        Ok(decoded) => decoded,
        Err(_) => {
            return voice_json_error(StatusCode::BAD_REQUEST, "audioBase64 is not valid base64.");
        }
    };
    let (wav_sample_rate, pcm16) = match crate::speech::relay::parse_pcm16_wav(&wav_bytes) {
        Ok(parsed) => parsed,
        Err(reason) => return voice_json_error(StatusCode::BAD_REQUEST, reason),
    };
    if let Some(declared_rate) = payload.sample_rate_hz {
        if !(crate::speech::relay::MIN_SAMPLE_RATE_HZ..=crate::speech::relay::MAX_SAMPLE_RATE_HZ)
            .contains(&declared_rate)
        {
            return voice_json_error(
                StatusCode::BAD_REQUEST,
                "sampleRateHz must be between 8000 and 48000 Hz.",
            );
        }
        if declared_rate != wav_sample_rate {
            return voice_json_error(
                StatusCode::BAD_REQUEST,
                "Declared sampleRateHz does not match WAV header sample rate.",
            );
        }
    }

    let (cancel_rx, watcher) =
        spawn_phone_cancel_watcher(app.phones.clone(), &app.gate, client.clone());
    let _watcher_guard = AbortOnDrop(watcher);
    if *cancel_rx.borrow() {
        return voice_json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Phone session is no longer active.",
        );
    }
    let session_id = format!("phone-http-{}", uuid::Uuid::new_v4().simple());
    let Some(_session_guard) = service.try_register_session(session_id.clone()) else {
        return voice_json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Speech transcription backend is not available.",
        );
    };
    let config = SpeechSessionConfig {
        sample_rate_hz: wav_sample_rate,
        locale,
    };
    let outcome = crate::speech::relay::transcribe_pcm16_oneshot(
        &service,
        &session_id,
        &config,
        pcm16,
        Some(cancel_rx),
    )
    .await;

    match outcome {
        Ok(text) => (StatusCode::OK, axum::Json(json!({ "text": text }))).into_response(),
        Err(crate::speech::relay::OneshotTranscribeError::Cancelled) => voice_json_error(
            StatusCode::SERVICE_UNAVAILABLE,
            "Speech transcription was cancelled.",
        ),
        Err(crate::speech::relay::OneshotTranscribeError::Failed(msg)) => {
            voice_json_error(StatusCode::BAD_GATEWAY, msg)
        }
    }
}
