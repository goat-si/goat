use super::*;
use std::sync::Mutex;

#[derive(Default)]
struct Scripted {
    finished: Mutex<Vec<u64>>,
}

#[async_trait]
impl SpeechBackend for Scripted {
    async fn transcribe_chunk(
        &self,
        _: &str,
        _: &SpeechSessionConfig,
        pcm: &[u8],
        _: &ActiveAccelerator,
    ) -> Result<Option<String>, SpeechBackendError> {
        Ok(Some(
            match self.finished.lock().unwrap().len() {
                0 => "Please subscribe!",
                1 if pcm[0] != 0 => "그리고 그리고 그리고",
                1 => "",
                _ => "네",
            }
            .into(),
        ))
    }

    async fn finish_session(
        &self,
        _: &str,
        _: &SpeechSessionConfig,
        bytes: u64,
        _: &ActiveAccelerator,
    ) -> Result<String, SpeechBackendError> {
        let mut finished = self.finished.lock().unwrap();
        finished.push(bytes);
        Ok(match finished.len() {
            1 => "자막 제공",
            2 => "다음 단계 다음 단계 다음 단계",
            _ => "네 네",
        }
        .into())
    }
}

#[tokio::test]
async fn composable_filters_both_paths_and_keeps_the_latest_nonempty_partial_until_commit() {
    let backend = Arc::new(Scripted::default());
    let (_dir, service, base, server) = spawn_test_server_with(false, backend.clone()).await;
    let started = service
        .live_voice()
        .start_session(
            &service,
            LiveVoiceSessionStartRequest {
                mode: LiveVoiceMode::ThreadLive,
                transport: LiveVoiceTransportKind::ComposablePipeline,
                thread_id: Some("thr_speech".into()),
                bot_id: None,
                voice: None,
                model: None,
                locale: Some("ko-KR".into()),
                sdp_offer: None,
                byok_provider: None,
                vad_enabled: Some(false),
                remote_audio: Some(true),
                initial_items: None,
            },
        )
        .await
        .unwrap();
    let mut events = service
        .live_voice()
        .get_session(&started.session_id)
        .unwrap()
        .subscribe();
    let url = format!(
        "{}/ws/speech/live/{}?token=secret-ui-token",
        base.replacen("http://", "ws://", 1),
        started.session_id
    );
    let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
    ws.next().await.unwrap().unwrap();
    let voice = vec![32; 1280];
    ws.send(WsMsg::Binary(voice.clone().into())).await.unwrap();
    ws.send(WsMsg::Text(
        json!({"type":"commit_utterance"}).to_string().into(),
    ))
    .await
    .unwrap();
    let bed = 328_i16.to_le_bytes().repeat(320);
    for frame in [
        voice.clone(),
        vec![0; 640 * 40],
        // Pack the end of the second utterance and the third onset together.
        [vec![0; 640 * 30], voice].concat(),
        vec![0; 640 * 28],
        // Three seconds of -40 dBFS background, then -24 dBFS speech on the same bed.
        [bed.repeat(150), 2068_i16.to_le_bytes().repeat(640)].concat(),
        bed.repeat(28),
    ] {
        ws.send(WsMsg::Binary(frame.into())).await.unwrap();
    }
    ws.close(None).await.unwrap();
    let mut partials = Vec::new();
    let mut finals = Vec::new();
    loop {
        match tokio::time::timeout(std::time::Duration::from_secs(5), events.recv())
            .await
            .unwrap()
            .unwrap()
        {
            LiveVoiceServerEvent::TranscriptDelta { delta, .. } => partials.push(delta),
            LiveVoiceServerEvent::TranscriptDone { text, .. } => finals.push(text),
            LiveVoiceServerEvent::Closed { .. } => break,
            _ => {}
        }
    }
    assert_eq!(partials, ["그리고", "네", "네", "네", "네"]);
    assert_eq!(finals, ["다음 단계", "네 네", "네 네"]);
    assert_eq!(
        *backend.finished.lock().unwrap(),
        [1280, 640 * 72, 640 * 30, 640 * 180]
    );
    service.shutdown().await;
    server.abort();
}
