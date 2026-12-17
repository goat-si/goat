use super::super::ws::local_v2;
use super::super::*;
use crate::speech::{
    AccelerationPreference, AccelerationStateMachine, ActiveAccelerator, SpeechBackend,
    SpeechBackendError,
};
use goat2_contracts::{LiveV2Code, LiveV2Op};
use std::sync::Mutex;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Pause {
    #[default]
    None,
    Feed,
    Finish,
}

#[derive(Default)]
struct Backend {
    pause: Pause,
    empty_final: bool,
    transcript: Option<&'static str>,
    fed: Mutex<Vec<String>>,
    finished: Mutex<Vec<(String, u64)>>,
    cancelled: Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl SpeechBackend for Backend {
    async fn transcribe_chunk(
        &self,
        id: &str,
        _: &SpeechSessionConfig,
        _: &[u8],
        _: &ActiveAccelerator,
    ) -> Result<Option<String>, SpeechBackendError> {
        self.fed.lock().unwrap().push(id.to_owned());
        if self.pause == Pause::Feed {
            return std::future::pending().await;
        }
        Ok(Some(self.transcript.unwrap_or("preview").into()))
    }

    async fn finish_session(
        &self,
        id: &str,
        _: &SpeechSessionConfig,
        bytes: u64,
        _: &ActiveAccelerator,
    ) -> Result<String, SpeechBackendError> {
        if self.pause == Pause::Finish {
            return std::future::pending().await;
        }
        self.finished.lock().unwrap().push((id.to_owned(), bytes));
        Ok(if self.empty_final {
            ""
        } else {
            self.transcript.unwrap_or("done")
        }
        .into())
    }

    async fn cancel_session(&self, id: &str) {
        self.cancelled.lock().unwrap().push(id.to_owned());
    }
}

fn service(backend: Arc<Backend>) -> (tempfile::TempDir, Arc<SpeechService>) {
    let dir = tempfile::tempdir().unwrap();
    let service = SpeechService::with_components(
        dir.path().to_owned(),
        "test".into(),
        backend,
        AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "cpu"),
    );
    (dir, service)
}

// 16 kHz PCM16, two voiced 20 ms frames followed by 800 ms of silence before any preview.
const VOICE: usize = 1280;
const SILENCE: usize = 25600;

#[tokio::test]
async fn stop_cancels_an_idle_or_in_flight_slot_without_finishing_it() {
    for pause in [Pause::None, Pause::Feed, Pause::Finish] {
        let backend = Arc::new(Backend {
            pause,
            ..Backend::default()
        });
        let (_dir, service) = service(backend.clone());
        let (tx, pcm) = mpsc::channel(1);
        let (events, mut rx) = mpsc::channel(4);
        let (stop, stopped) = watch::channel(false);
        let mut frame = vec![32; VOICE];
        if pause == Pause::Finish {
            frame.resize(VOICE + SILENCE, 0);
        }
        tx.try_send(frame).unwrap();
        let worker = local_v2(
            service.clone(),
            "test".into(),
            SpeechSessionConfig::default(),
            pcm,
            events,
            stopped,
        );
        tokio::pin!(worker);
        assert!(futures_util::poll!(&mut worker).is_pending());
        assert_eq!(backend.fed.lock().unwrap().len(), 1);
        service.detach_backend();
        stop.send_replace(true);
        assert_eq!(
            futures_util::poll!(&mut worker),
            std::task::Poll::Ready(Ok(()))
        );
        assert_eq!(
            *backend.cancelled.lock().unwrap(),
            *backend.fed.lock().unwrap()
        );
        assert!(backend.finished.lock().unwrap().is_empty());
        assert!(matches!(rx.try_recv(), Ok(LocalEvent::Speech(true))));
        while let Ok(event) = rx.try_recv() {
            assert!(matches!(
                event,
                LocalEvent::Speech(false)
                    | LocalEvent::Caption {
                        op: LiveV2Op::Replace,
                        ..
                    }
            ));
        }
        assert_eq!(service.active_session_count(), 0);
    }
}

#[tokio::test]
async fn stop_wakes_a_worker_before_the_first_frame() {
    let backend = Arc::new(Backend::default());
    let (_dir, service) = service(backend.clone());
    let (tx, pcm) = mpsc::channel(1);
    let (events, mut rx) = mpsc::channel(1);
    let (stop, stopped) = watch::channel(false);
    let worker = local_v2(
        service,
        "test".into(),
        SpeechSessionConfig::default(),
        pcm,
        events,
        stopped,
    );
    tokio::pin!(worker);
    assert!(futures_util::poll!(&mut worker).is_pending());
    stop.send_replace(true);
    assert_eq!(
        futures_util::poll!(&mut worker),
        std::task::Poll::Ready(Ok(()))
    );
    assert!(tx.is_closed());
    assert!(rx.try_recv().is_err());
    assert!(backend.fed.lock().unwrap().is_empty());
    assert!(backend.cancelled.lock().unwrap().is_empty());
}

#[tokio::test]
async fn full_event_queue_fails_closed_and_cancels_the_slot() {
    let backend = Arc::new(Backend::default());
    let (_dir, service) = service(backend.clone());
    let (tx, pcm) = mpsc::channel(1);
    let (events, _rx) = mpsc::channel(1);
    let (_stop, stopped) = watch::channel(false);
    tx.try_send(vec![32; VOICE]).unwrap();
    drop(tx);
    assert_eq!(
        local_v2(
            service,
            "test".into(),
            SpeechSessionConfig::default(),
            pcm,
            events,
            stopped
        )
        .await,
        Err(LiveV2Code::Overloaded)
    );
    assert_eq!(backend.cancelled.lock().unwrap().len(), 1);
    assert!(backend.finished.lock().unwrap().is_empty());
}

#[tokio::test]
async fn previews_replace_and_only_vad_end_finishes_each_item() {
    for empty_final in [false, true] {
        let backend = Arc::new(Backend {
            empty_final,
            ..Backend::default()
        });
        let (_dir, service) = service(backend.clone());
        let (tx, pcm) = mpsc::channel(2);
        let (events, mut rx) = mpsc::channel(16);
        let (_stop, stopped) = watch::channel(false);
        // At 8 kHz the packed frame fits the wire limit. The first turn has a short
        // preview (550 ms rounded up), the second has no preview yet (800 ms).
        const BURST: usize = 640;
        const SHORT: usize = 28 * 320;
        const UNKNOWN: usize = 40 * 320;
        tx.try_send(vec![32; BURST]).unwrap();
        tx.try_send([vec![0; SHORT], vec![32; BURST], vec![0; UNKNOWN]].concat())
            .unwrap();
        drop(tx);
        local_v2(
            service,
            "test".into(),
            SpeechSessionConfig {
                sample_rate_hz: 8000,
                locale: None,
            },
            pcm,
            events,
            stopped,
        )
        .await
        .unwrap();
        let mut items = Vec::new();
        for _ in 0..2 {
            assert!(matches!(rx.try_recv(), Ok(LocalEvent::Speech(true))));
            let mut preview = None;
            loop {
                match rx.try_recv().unwrap() {
                    LocalEvent::Caption {
                        item,
                        op: LiveV2Op::Replace,
                        text,
                    } => {
                        assert_eq!(text, "preview");
                        assert_eq!(preview.get_or_insert(item.clone()), &item);
                    }
                    LocalEvent::Speech(false) => break,
                    _ => panic!("unexpected event before speech end"),
                }
            }
            let LocalEvent::Caption { item, op, text } = rx.try_recv().unwrap() else {
                panic!("missing terminal caption");
            };
            assert_eq!(preview.as_ref(), Some(&item));
            if empty_final {
                assert_eq!(op, LiveV2Op::Discard);
                assert!(text.is_empty());
            } else {
                assert_eq!(op, LiveV2Op::Final);
                assert_eq!(text, "done");
            }
            items.push(item);
        }
        assert_ne!(items[0], items[1]);
        assert!(rx.try_recv().is_err());
        let finished = backend.finished.lock().unwrap();
        assert_eq!(finished.len(), 2);
        assert_ne!(finished[0].0, finished[1].0);
        assert_eq!(finished[0].1, (BURST + SHORT) as u64);
        assert_eq!(finished[1].1, (BURST + UNKNOWN) as u64);
        assert!(backend.cancelled.lock().unwrap().is_empty());
    }
}

async fn captions(text: &'static str, frames: usize) -> (Vec<(LiveV2Op, String)>, u64) {
    run_audio(
        text,
        vec![vec![32; 640 * frames], vec![0; 640 * 40], vec![0; 640 * 40]],
    )
    .await
}

async fn run_audio(text: &'static str, audio: Vec<Vec<u8>>) -> (Vec<(LiveV2Op, String)>, u64) {
    let backend = Arc::new(Backend {
        transcript: Some(text),
        ..Default::default()
    });
    let (_dir, service) = service(backend.clone());
    let (tx, pcm) = mpsc::channel(audio.len());
    let (events, mut rx) = mpsc::channel(16);
    let (_stop, stopped) = watch::channel(false);
    for frame in audio {
        tx.try_send(frame).unwrap();
    }
    drop(tx);
    local_v2(
        service,
        "test".into(),
        SpeechSessionConfig::default(),
        pcm,
        events,
        stopped,
    )
    .await
    .unwrap();
    let mut captions = Vec::new();
    while let Ok(event) = rx.try_recv() {
        if let LocalEvent::Caption { op, text, .. } = event {
            captions.push((op, text));
        }
    }
    let finished = backend.finished.lock().unwrap();
    assert_eq!(finished.len(), 1);
    (captions, finished[0].1)
}

#[tokio::test]
async fn local_waits_for_unfinished_phrases_and_counts_only_voiced_frames() {
    for (text, frames, quiet) in [
        ("도착하면", 2, 70),
        ("because", 3, 70),
        ("네", 41, 28),
        ("두 단어", 34, 28),
        ("두 단어", 35, 40),
        ("끝났어요", 40, 33),
        ("", 2, 40),
    ] {
        let (_, bytes) = captions(text, frames).await;
        assert_eq!(bytes, (640 * (frames + quiet)) as u64, "{text}");
    }
}

#[tokio::test]
async fn local_suppresses_phantom_previews_and_discards_finals() {
    for text in [
        "시청해 주셔서 감사합니다!",
        "Thanks for watching.",
        "♪...",
        "one two three four five six seven",
    ] {
        assert_eq!(
            captions(text, 12).await.0,
            [(LiveV2Op::Discard, String::new())]
        );
    }
}

#[tokio::test]
async fn local_collapses_repeating_phrases_in_previews_and_finals() {
    let (events, _) = captions("한 번 한 번 한 번", 15).await;
    assert_eq!(events.first(), Some(&(LiveV2Op::Replace, "한 번".into())));
    assert_eq!(events.last(), Some(&(LiveV2Op::Final, "한 번".into())));
}

#[tokio::test]
async fn local_bridges_a_mid_sentence_pause_over_a_steady_noise_bed() {
    let bed = 328_i16.to_le_bytes().repeat(320);
    let voice = 2068_i16.to_le_bytes().repeat(640);
    let (_, bytes) = run_audio(
        "도착하면",
        vec![
            bed.repeat(50),
            bed.repeat(50),
            bed.repeat(50),
            voice.clone(),
            bed.repeat(40),
            voice,
            bed.repeat(40),
            bed.repeat(30),
        ],
    )
    .await;
    // Two pre-roll frames, two bursts of two, one 800 ms pause and one 1400 ms tail.
    assert_eq!(bytes, 640 * (2 + 4 + 40 + 70));
}
