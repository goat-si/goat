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

async fn run_composable(
    backend: Arc<dyn SpeechBackend>,
    frames: Vec<WsMsg>,
) -> Vec<LiveVoiceServerEvent> {
    let (_dir, service, base, server) = spawn_test_server_with(false, backend).await;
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
    for frame in frames {
        ws.send(frame).await.unwrap();
    }
    ws.close(None).await.unwrap();
    let mut received = Vec::new();
    loop {
        let event = tokio::time::timeout(std::time::Duration::from_secs(5), events.recv())
            .await
            .unwrap()
            .unwrap();
        if matches!(event, LiveVoiceServerEvent::Closed { .. }) {
            break;
        }
        received.push(event);
    }
    service.shutdown().await;
    server.abort();
    received
}

fn commit() -> WsMsg {
    WsMsg::Text(json!({"type":"commit_utterance"}).to_string().into())
}

#[tokio::test]
async fn composable_filters_both_paths_and_keeps_the_latest_nonempty_partial_until_commit() {
    let backend = Arc::new(Scripted::default());
    let voice = vec![32; 1280];
    let mut messages = vec![WsMsg::Binary(voice.clone().into()), commit()];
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
        messages.push(WsMsg::Binary(frame.into()));
    }
    let mut partials = Vec::new();
    let mut finals = Vec::new();
    for event in run_composable(backend.clone(), messages).await {
        match event {
            LiveVoiceServerEvent::TranscriptDelta { delta, .. } => partials.push(delta),
            LiveVoiceServerEvent::TranscriptDone { text, .. } => finals.push(text),
            _ => {}
        }
    }
    assert_eq!(partials, ["그리고", "네", "네", "네", "네"]);
    assert_eq!(finals, ["다음 단계", "네 네", "네 네"]);
    assert_eq!(
        *backend.finished.lock().unwrap(),
        [1280, 640 * 72, 640 * 30, 640 * 180]
    );
}

#[derive(Default)]
struct TurnBackend {
    transcripts: Vec<(&'static str, &'static str)>,
    chunks: Mutex<Vec<(String, Vec<u8>)>>,
    cancelled: Mutex<Vec<String>>,
    finished: Mutex<Vec<u64>>,
}

#[async_trait]
impl SpeechBackend for TurnBackend {
    async fn transcribe_chunk(
        &self,
        id: &str,
        _: &SpeechSessionConfig,
        pcm: &[u8],
        _: &ActiveAccelerator,
    ) -> Result<Option<String>, SpeechBackendError> {
        self.chunks
            .lock()
            .unwrap()
            .push((id.to_owned(), pcm.to_vec()));
        let index = self.finished.lock().unwrap().len();
        Ok(self
            .transcripts
            .get(index)
            .map(|(preview, _)| preview.to_string()))
    }

    async fn finish_session(
        &self,
        _: &str,
        _: &SpeechSessionConfig,
        bytes: u64,
        _: &ActiveAccelerator,
    ) -> Result<String, SpeechBackendError> {
        let mut finished = self.finished.lock().unwrap();
        let index = finished.len();
        finished.push(bytes);
        Ok(self
            .transcripts
            .get(index)
            .map_or("", |(_, text)| text)
            .to_string())
    }

    async fn cancel_session(&self, id: &str) {
        self.cancelled.lock().unwrap().push(id.to_owned());
    }
}

#[tokio::test]
async fn rejected_or_empty_final_clears_only_an_emitted_user_preview() {
    let backend = Arc::new(TurnBackend {
        transcripts: vec![
            ("시청해 주셔서", "시청해 주셔서 감사합니다"),
            ("시작", "   "),
            ("Please subscribe", ""),
            ("안녕", "안녕하세요"),
            ("", "자막 제공"),
        ],
        ..Default::default()
    });
    let frames = (0..backend.transcripts.len())
        .flat_map(|_| [WsMsg::Binary(vec![32; 1280].into()), commit()])
        .collect();
    let mut captions = Vec::new();
    for event in run_composable(backend, frames).await {
        match event {
            LiveVoiceServerEvent::TranscriptDelta {
                turn_id,
                role,
                delta,
                ..
            } => {
                assert_eq!(role, "user");
                captions.push((turn_id, "preview", delta));
            }
            LiveVoiceServerEvent::TranscriptDone {
                turn_id,
                role,
                text,
                ..
            } => {
                assert_eq!(role, "user");
                captions.push((turn_id, "final", text));
            }
            _ => {}
        }
    }
    assert_eq!(
        captions,
        [
            (1, "preview", "시청해 주셔서".into()),
            (1, "preview", String::new()),
            (1, "preview", "시작".into()),
            (1, "preview", String::new()),
            (1, "preview", "안녕".into()),
            (1, "final", "안녕하세요".into()),
        ]
    );
}

#[tokio::test]
async fn barge_in_restores_split_onset_and_preroll_without_duplicating_a_partial_frame() {
    let backend = Arc::new(TurnBackend::default());
    let speaking = WsMsg::Text(
        json!({"type":"assistant_state","state":"speaking","turnId":1})
            .to_string()
            .into(),
    );
    // Three idle frames (only the last two are pre-roll), one full onset frame,
    // then split both the confirmation frame and the following frame across messages.
    let audio: Vec<_> = [10_i16, 20, 30, 2000, 3000, 4000]
        .into_iter()
        .flat_map(|sample| sample.to_le_bytes().repeat(320))
        .collect();
    let split = 4 * 640 + 120;
    let end = 5 * 640 + 200;
    let frames = vec![
        speaking,
        WsMsg::Binary(audio[..split].to_vec().into()),
        WsMsg::Binary(audio[split..end].to_vec().into()),
        WsMsg::Binary(audio[end..].to_vec().into()),
        commit(),
    ];
    let events = run_composable(backend.clone(), frames).await;
    assert!(events.iter().any(|event| matches!(
        event,
        LiveVoiceServerEvent::BargeInAck {
            cancelled_turn_id: 1,
            active_turn_id: 2,
            ..
        }
    )));
    let chunks = backend.chunks.lock().unwrap();
    assert_eq!(chunks.len(), 3);
    assert!(chunks[0].0.ends_with("-t1"));
    assert_eq!(*backend.cancelled.lock().unwrap(), [chunks[0].0.clone()]);
    assert!(chunks[1].0.ends_with("-t2"));
    assert_eq!(chunks[1].0, chunks[2].0);
    assert_eq!(*backend.finished.lock().unwrap(), [5 * 640]);
    assert!(chunks[1].1 == audio[640..end]);
    assert!(chunks[2].1 == audio[end..]);
}
