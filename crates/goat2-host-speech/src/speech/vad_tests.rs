use std::f64::consts::PI;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use futures_util::{SinkExt, StreamExt};
use serde_json::json;
use tokio_tungstenite::tungstenite::Message as ClientMsg;

use super::*;
use crate::speech::{
    AccelerationPreference, AccelerationStateMachine, ActiveAccelerator, SpeechBackend,
    SpeechBackendError, SpeechServerEvent, SpeechService, SpeechSessionConfig, router,
};

fn silence_pcm16(frames: usize, sample_rate_hz: u32, frame_ms: u32) -> Vec<u8> {
    let samples = frames * ((sample_rate_hz as usize * frame_ms as usize) / 1000);
    vec![0u8; samples * 2]
}

fn sine_pcm16(
    frames: usize,
    sample_rate_hz: u32,
    frame_ms: u32,
    freq_hz: f64,
    amplitude: f64,
) -> Vec<u8> {
    let total_samples = frames * ((sample_rate_hz as usize * frame_ms as usize) / 1000);
    let mut out = Vec::with_capacity(total_samples * 2);
    for i in 0..total_samples {
        let t = i as f64 / f64::from(sample_rate_hz);
        let value = (2.0 * PI * freq_hz * t).sin() * amplitude;
        let sample = (value * 32767.0).round().clamp(-32768.0, 32767.0) as i16;
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

fn sine_f32(
    frames: usize,
    sample_rate_hz: u32,
    frame_ms: u32,
    freq_hz: f64,
    amplitude: f32,
) -> Vec<f32> {
    let total_samples = frames * ((sample_rate_hz as usize * frame_ms as usize) / 1000);
    (0..total_samples)
        .map(|i| {
            let t = i as f64 / f64::from(sample_rate_hz);
            ((2.0 * PI * freq_hz * t).sin() as f32) * amplitude
        })
        .collect()
}

#[test]
fn rms_computation_matches_analytical_values_and_handles_edge_cases() {
    assert_eq!(frame_rms_i16(&[]), 0.0);
    assert_eq!(frame_rms_pcm16_le(&[]), 0.0);
    assert_eq!(frame_rms_pcm16_le(&[0x42]), 0.0);
    assert_eq!(frame_rms_f32(&[]), 0.0);

    let silence = silence_pcm16(1, 16_000, 20);
    assert_eq!(frame_rms_pcm16_le(&silence), 0.0);
    assert!((rms_to_dbfs(0.0) - (-120.0)).abs() < 0.01);

    // 400 Hz sine wave over 20 ms (8 exact cycles) has analytical RMS = A / sqrt(2).
    let tone = sine_pcm16(1, 16_000, 20, 400.0, 0.5);
    let expected = 0.5 / std::f32::consts::SQRT_2;
    let measured = frame_rms_pcm16_le(&tone);
    assert!(
        (measured - expected).abs() < 0.002,
        "measured={measured}, expected={expected}"
    );

    // Non-finite f32 samples never poison RMS.
    assert_eq!(frame_rms_f32(&[f32::NAN, f32::INFINITY, 0.0]), 0.0);
    assert!(rms_to_dbfs(f32::NAN).is_finite());
}

#[test]
fn energy_vad_onset_debounce_ignores_single_frame_click_and_emits_preroll() {
    let cfg = VadConfig {
        sample_rate_hz: 16_000,
        frame_duration_ms: 20,
        adaptive_noise_floor: false,
        speech_rms_threshold: 0.05,
        silence_rms_threshold: 0.03,
        min_speech_frames: 2,
        hangover_frames: 3,
        pre_roll_frames: 2,
    };
    let frame_bytes = cfg.frame_bytes();
    let mut vad = EnergyVad::new(cfg);

    // Leading silence (3 frames) + 1-frame click + silence: must NOT trigger speech onset.
    let mut click_stream = silence_pcm16(3, 16_000, 20);
    click_stream.extend_from_slice(&sine_pcm16(1, 16_000, 20, 400.0, 0.4));
    click_stream.extend_from_slice(&silence_pcm16(2, 16_000, 20));
    let click_summary = vad.push_pcm16(&click_stream);
    assert!(!click_summary.speech_started);
    assert!(!click_summary.is_speech_active);
    assert!(click_summary.voiced_pcm16.is_empty());
    assert_eq!(vad.state(), VadState::Silence);

    // Sustained speech (3 frames) triggers onset on frame 2 and outputs 2 pre-roll + 3 speech frames.
    let speech = sine_pcm16(3, 16_000, 20, 400.0, 0.4);
    let onset_summary = vad.push_pcm16(&speech);
    assert!(onset_summary.speech_started);
    assert!(!onset_summary.end_of_speech);
    assert!(onset_summary.is_speech_active);
    assert_eq!(onset_summary.speech_frames, 3);
    assert_eq!(onset_summary.voiced_pcm16.len(), 5 * frame_bytes);
    assert_eq!(vad.state(), VadState::Speech);
}

#[test]
fn energy_vad_hangover_hysteresis_bridges_brief_pause_and_detects_end_of_speech() {
    let cfg = VadConfig {
        sample_rate_hz: 16_000,
        frame_duration_ms: 20,
        adaptive_noise_floor: false,
        speech_rms_threshold: 0.05,
        silence_rms_threshold: 0.03,
        min_speech_frames: 2,
        hangover_frames: 4,
        pre_roll_frames: 0,
    };
    let mut vad = EnergyVad::new(cfg);

    // Enter speech.
    let s1 = vad.push_pcm16(&sine_pcm16(3, 16_000, 20, 400.0, 0.3));
    assert!(s1.speech_started);
    assert_eq!(vad.state(), VadState::Speech);

    // Mid-level audio between silence_rms_threshold (0.03) and speech_rms_threshold (0.05) stays
    // in Speech due to Schmitt-trigger hysteresis.
    let mid = vad.push_pcm16(&sine_pcm16(2, 16_000, 20, 400.0, 0.056)); // RMS ~ 0.04
    assert!(!mid.end_of_speech);
    assert_eq!(vad.state(), VadState::Speech);

    // Brief silence (3 frames < 4 hangover frames) keeps speech active without EndOfSpeech.
    let brief_pause = vad.push_pcm16(&silence_pcm16(3, 16_000, 20));
    assert!(!brief_pause.end_of_speech);
    assert!(brief_pause.is_speech_active);
    assert_eq!(vad.state(), VadState::Hangover { quiet_frames: 3 });

    // Resuming speech during hangover bridges cleanly back to Speech.
    let resume = vad.push_pcm16(&sine_pcm16(2, 16_000, 20, 400.0, 0.3));
    assert!(!resume.speech_started);
    assert!(!resume.end_of_speech);
    assert_eq!(vad.state(), VadState::Speech);

    // Sustained silence (4 frames == hangover_frames) fires EndOfSpeech and returns to Silence.
    let eos = vad.push_pcm16(&silence_pcm16(4, 16_000, 20));
    assert!(eos.end_of_speech);
    assert!(!eos.is_speech_active);
    assert_eq!(vad.state(), VadState::Silence);
    assert!(vad.has_detected_speech());
}

#[test]
fn energy_vad_produces_identical_output_across_unaligned_chunk_splits() {
    let cfg = VadConfig {
        sample_rate_hz: 16_000,
        frame_duration_ms: 20,
        adaptive_noise_floor: false,
        speech_rms_threshold: 0.04,
        silence_rms_threshold: 0.025,
        min_speech_frames: 2,
        hangover_frames: 3,
        pre_roll_frames: 1,
    };
    let mut full = silence_pcm16(4, 16_000, 20);
    full.extend_from_slice(&sine_pcm16(5, 16_000, 20, 400.0, 0.3));
    full.extend_from_slice(&silence_pcm16(5, 16_000, 20));

    let mut framed_vad = EnergyVad::new(cfg.clone());
    let framed = framed_vad.push_pcm16(&full);

    let mut unaligned_vad = EnergyVad::new(cfg);
    let mut unaligned_voiced = Vec::new();
    let mut saw_start = false;
    let mut saw_eos = false;
    for chunk in full.chunks(137) {
        let s = unaligned_vad.push_pcm16(chunk);
        saw_start |= s.speech_started;
        saw_eos |= s.end_of_speech;
        unaligned_voiced.extend_from_slice(&s.voiced_pcm16);
    }

    assert!(framed.speech_started && saw_start);
    assert!(framed.end_of_speech && saw_eos);
    assert_eq!(framed.voiced_pcm16, unaligned_voiced);
}

#[test]
fn trim_silence_pcm16_and_f32_trim_edges_and_detect_pure_silence() {
    let cfg = VadConfig {
        sample_rate_hz: 16_000,
        frame_duration_ms: 20,
        adaptive_noise_floor: false,
        speech_rms_threshold: 0.05,
        silence_rms_threshold: 0.03,
        min_speech_frames: 2,
        hangover_frames: 2,
        pre_roll_frames: 1,
    };
    let frame_bytes = cfg.frame_bytes();
    let frame_samples = cfg.frame_samples();

    // All silence returns empty slice and speech_detected = false.
    let pure_silence = silence_pcm16(10, 16_000, 20);
    let silent_res = trim_silence_pcm16(&pure_silence, &cfg);
    assert!(!silent_res.speech_detected);
    assert!(silent_res.trimmed.is_empty());
    assert_eq!(silent_res.leading_trimmed_bytes, pure_silence.len());

    // 5 silent + 4 speech + 6 silent frames -> keeps 1 pre-roll + 4 speech + 2 hangover = 7 frames.
    let mut pcm = silence_pcm16(5, 16_000, 20);
    pcm.extend_from_slice(&sine_pcm16(4, 16_000, 20, 400.0, 0.35));
    pcm.extend_from_slice(&silence_pcm16(6, 16_000, 20));
    let trimmed = trim_silence_pcm16(&pcm, &cfg);
    assert!(trimmed.speech_detected);
    assert_eq!(trimmed.leading_trimmed_bytes, 4 * frame_bytes);
    assert_eq!(trimmed.trailing_trimmed_bytes, 4 * frame_bytes);
    assert_eq!(trimmed.trimmed.len(), 7 * frame_bytes);

    // Matching f32 silence trim.
    let mut f32_audio = vec![0.0f32; 5 * frame_samples];
    f32_audio.extend_from_slice(&sine_f32(4, 16_000, 20, 400.0, 0.35));
    f32_audio.extend(std::iter::repeat_n(0.0f32, 6 * frame_samples));
    let (start, end, detected) = trim_silence_f32(&f32_audio, &cfg);
    assert!(detected);
    assert_eq!(start, 4 * frame_samples);
    assert_eq!(end, 11 * frame_samples);
}

struct CountingBackend {
    chunk_calls: AtomicUsize,
    chunk_bytes: AtomicUsize,
}

impl CountingBackend {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            chunk_calls: AtomicUsize::new(0),
            chunk_bytes: AtomicUsize::new(0),
        })
    }
}

#[async_trait]
impl SpeechBackend for CountingBackend {
    async fn transcribe_chunk(
        &self,
        _session_id: &str,
        _config: &SpeechSessionConfig,
        pcm16: &[u8],
        _accelerator: &ActiveAccelerator,
    ) -> Result<Option<String>, SpeechBackendError> {
        self.chunk_calls.fetch_add(1, Ordering::SeqCst);
        self.chunk_bytes.fetch_add(pcm16.len(), Ordering::SeqCst);
        Ok(Some(format!("voiced:{}b", pcm16.len())))
    }

    async fn finish_session(
        &self,
        _session_id: &str,
        _config: &SpeechSessionConfig,
        total_bytes: u64,
        _accelerator: &ActiveAccelerator,
    ) -> Result<String, SpeechBackendError> {
        Ok(format!("done:{total_bytes}b"))
    }
}

#[tokio::test]
async fn ws_relay_vad_emits_events_trims_silence_and_auto_finishes() {
    let tmp = tempfile::tempdir().unwrap();
    let backend = CountingBackend::new();
    let service = SpeechService::with_components(
        tmp.path().to_path_buf(),
        "vad-token".into(),
        backend.clone(),
        AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "cpu"),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = router(service.clone());
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let (mut ws, _) = tokio_tungstenite::connect_async(format!(
        "ws://127.0.0.1:{port}/ws/speech/vad-sess?token=vad-token"
    ))
    .await
    .unwrap();

    ws.send(ClientMsg::Text(
        json!({
            "type": "start",
            "sampleRateHz": 16000,
            "locale": "en",
            "vad": {
                "enabled": true,
                "trimSilence": true,
                "autoFinishOnEndOfSpeech": true,
                "speechRmsThreshold": 0.05,
                "hangoverMs": 60
            }
        })
        .to_string()
        .into(),
    ))
    .await
    .unwrap();

    // Expect Ready
    let first = tokio::time::timeout(Duration::from_secs(5), ws.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let ClientMsg::Text(ready_txt) = first else {
        panic!("expected text ready event");
    };
    assert!(matches!(
        serde_json::from_str::<SpeechServerEvent>(&ready_txt).unwrap(),
        SpeechServerEvent::Ready { .. }
    ));

    // Send 5 frames of pure silence -> must be trimmed (0 backend chunk calls).
    ws.send(ClientMsg::Binary(silence_pcm16(5, 16_000, 20).into()))
        .await
        .unwrap();
    // Send 4 frames of speech -> triggers SpeechStart + voiced transcription.
    ws.send(ClientMsg::Binary(
        sine_pcm16(4, 16_000, 20, 400.0, 0.35).into(),
    ))
    .await
    .unwrap();
    // Send 4 frames of trailing silence (>= 60ms = 3 frames) -> triggers EndOfSpeech + auto finish!
    ws.send(ClientMsg::Binary(silence_pcm16(4, 16_000, 20).into()))
        .await
        .unwrap();

    let mut saw_start = false;
    let mut saw_eos = false;
    let mut saw_final = false;
    let mut saw_closed = false;

    while let Ok(Some(Ok(msg))) = tokio::time::timeout(Duration::from_secs(5), ws.next()).await {
        if let ClientMsg::Text(txt) = msg {
            match serde_json::from_str::<SpeechServerEvent>(&txt).unwrap() {
                SpeechServerEvent::Vad {
                    event: VadEventKind::SpeechStart,
                    ..
                } => saw_start = true,
                SpeechServerEvent::Vad {
                    event: VadEventKind::EndOfSpeech,
                    ..
                } => saw_eos = true,
                SpeechServerEvent::Final {
                    text, total_bytes, ..
                } => {
                    saw_final = true;
                    assert!(text.starts_with("done:"));
                    assert!(total_bytes > 0);
                    // Leading silence was trimmed, so total bytes forwarded is strictly less than
                    // the 13 total frames (13 * 640 = 8320 bytes) sent.
                    assert!(total_bytes < 13 * 640);
                }
                SpeechServerEvent::Closed { reason, .. } => {
                    assert_eq!(reason, "finished");
                    saw_closed = true;
                    break;
                }
                _ => {}
            }
        }
    }

    assert!(saw_start, "expected SpeechStart VAD event");
    assert!(saw_eos, "expected EndOfSpeech VAD event");
    assert!(saw_final, "expected auto-finished Final event");
    assert!(saw_closed, "expected Closed event");
    assert!(backend.chunk_calls.load(Ordering::SeqCst) >= 1);

    server.abort();
}

#[tokio::test]
async fn http_transcribe_trim_silence_short_circuits_pure_silence_and_trims_speech() {
    let tmp = tempfile::tempdir().unwrap();
    let backend = CountingBackend::new();
    let service = SpeechService::with_components(
        tmp.path().to_path_buf(),
        "http-vad-tok".into(),
        backend.clone(),
        AccelerationStateMachine::new(AccelerationPreference::Cpu, false, "cpu"),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let app = router(service.clone());
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let client = reqwest::Client::new();
    let url = format!("http://127.0.0.1:{port}/api/speech/transcribe?trimSilence=true");

    // 1. Pure silence short-circuits with empty transcript and 0 backend calls.
    let silent_resp = client
        .post(&url)
        .bearer_auth("http-vad-tok")
        .header("Content-Type", "audio/pcm")
        .body(silence_pcm16(10, 16_000, 20))
        .send()
        .await
        .unwrap();
    assert_eq!(silent_resp.status(), reqwest::StatusCode::OK);
    let body: serde_json::Value = silent_resp.json().await.unwrap();
    assert_eq!(body["text"], "");
    assert_eq!(body["totalBytes"], 0);
    assert_eq!(backend.chunk_calls.load(Ordering::SeqCst), 0);

    // 2. Silence-padded speech trims excess silence before invoking backend.
    let mut padded = silence_pcm16(25, 16_000, 20);
    padded.extend_from_slice(&sine_pcm16(5, 16_000, 20, 400.0, 0.4));
    padded.extend_from_slice(&silence_pcm16(25, 16_000, 20));
    let total_raw = padded.len() as u64;
    let voiced_resp = client
        .post(&url)
        .bearer_auth("http-vad-tok")
        .header("Content-Type", "audio/pcm")
        .body(padded)
        .send()
        .await
        .unwrap();
    assert_eq!(voiced_resp.status(), reqwest::StatusCode::OK);
    let body: serde_json::Value = voiced_resp.json().await.unwrap();
    let forwarded = body["totalBytes"].as_u64().unwrap();
    assert!(forwarded > 0 && forwarded < total_raw);
    assert!(backend.chunk_calls.load(Ordering::SeqCst) >= 1);

    server.abort();
}

#[test]
fn energy_vad_hangover_one_schmitt_release_and_eos_cutoff_work_precisely() {
    // 1. hangover_frames == 1 fires EndOfSpeech on the very first quiet frame (not the second).
    let cfg_h1 = VadConfig {
        sample_rate_hz: 16_000,
        frame_duration_ms: 20,
        adaptive_noise_floor: false,
        speech_rms_threshold: 0.05,
        silence_rms_threshold: 0.03,
        min_speech_frames: 1,
        hangover_frames: 1,
        pre_roll_frames: 0,
    };
    let mut vad_h1 = EnergyVad::new(cfg_h1);
    let mut stream = sine_pcm16(2, 16_000, 20, 400.0, 0.3);
    stream.extend_from_slice(&silence_pcm16(1, 16_000, 20));
    let summary = vad_h1.push_pcm16(&stream);
    assert_eq!(
        summary.events,
        vec![VadEventKind::SpeechStart, VadEventKind::EndOfSpeech]
    );
    assert_eq!(vad_h1.state(), VadState::Silence);

    // 2. Schmitt release hysteresis in Hangover: frame between silence_rms_threshold (0.03) and
    //    speech_rms_threshold (0.05) recovers back to Speech instead of advancing quiet count.
    let cfg_schmitt = VadConfig {
        sample_rate_hz: 16_000,
        frame_duration_ms: 20,
        adaptive_noise_floor: false,
        speech_rms_threshold: 0.05,
        silence_rms_threshold: 0.03,
        min_speech_frames: 1,
        hangover_frames: 3,
        pre_roll_frames: 0,
    };
    let mut vad_schmitt = EnergyVad::new(cfg_schmitt);
    let _ = vad_schmitt.push_pcm16(&sine_pcm16(1, 16_000, 20, 400.0, 0.3));
    let _ = vad_schmitt.push_pcm16(&silence_pcm16(1, 16_000, 20));
    assert_eq!(vad_schmitt.state(), VadState::Hangover { quiet_frames: 1 });
    let recovered = vad_schmitt.push_pcm16(&sine_pcm16(1, 16_000, 20, 400.0, 0.056)); // RMS ~ 0.04
    assert!(!recovered.end_of_speech);
    assert_eq!(vad_schmitt.state(), VadState::Speech);

    // 3. stop_on_eos halts at the first EOS boundary and ignores a second utterance in the chunk.
    let cfg_eos = VadConfig {
        sample_rate_hz: 16_000,
        frame_duration_ms: 20,
        adaptive_noise_floor: false,
        speech_rms_threshold: 0.05,
        silence_rms_threshold: 0.03,
        min_speech_frames: 1,
        hangover_frames: 2,
        pre_roll_frames: 0,
    };
    let frame_bytes = cfg_eos.frame_bytes();
    let mut vad_eos = EnergyVad::new(cfg_eos);
    let mut two_utterances = sine_pcm16(2, 16_000, 20, 400.0, 0.3);
    two_utterances.extend_from_slice(&silence_pcm16(2, 16_000, 20));
    two_utterances.extend_from_slice(&sine_pcm16(3, 16_000, 20, 400.0, 0.3));
    let cut = vad_eos.push_pcm16_with_options(&two_utterances, true);
    assert_eq!(
        cut.events,
        vec![VadEventKind::SpeechStart, VadEventKind::EndOfSpeech]
    );
    assert_eq!(cut.frames_processed, 4);
    assert_eq!(cut.processed_bytes, 4 * frame_bytes);
    assert_eq!(cut.voiced_pcm16.len(), 4 * frame_bytes);
}

#[test]
fn energy_vad_unaligned_eos_cutoff_reports_only_current_input_bytes() {
    let cfg = VadConfig {
        sample_rate_hz: 16_000,
        frame_duration_ms: 20,
        adaptive_noise_floor: false,
        speech_rms_threshold: 0.05,
        silence_rms_threshold: 0.03,
        min_speech_frames: 1,
        hangover_frames: 1,
        pre_roll_frames: 0,
    };
    let frame_bytes = cfg.frame_bytes(); // 640 bytes
    let mut vad = EnergyVad::new(cfg);

    // 1 full speech frame (640B) + 200B partial quiet remainder carried over in pending_bytes.
    let mut chunk1 = sine_pcm16(1, 16_000, 20, 400.0, 0.35);
    chunk1.extend_from_slice(&[0u8; 200]);
    let s1 = vad.push_pcm16_with_options(&chunk1, true);
    assert!(s1.speech_started && !s1.end_of_speech);

    // Next chunk: 440B quiet bytes complete the 1st hangover frame (triggering EOS at 440B of this
    // chunk), followed by 560B of a second utterance that must NOT leak past the EOS cutoff.
    let mut chunk2 = vec![0u8; frame_bytes - 200];
    chunk2.extend_from_slice(&sine_pcm16(1, 16_000, 20, 400.0, 0.35)[..560]);
    assert_eq!(chunk2.len(), 1000);
    let s2 = vad.push_pcm16_with_options(&chunk2, true);
    assert!(s2.end_of_speech);
    assert_eq!(s2.frames_processed, 1);
    assert_eq!(
        s2.processed_bytes, 440,
        "must report only current-chunk bytes up to EOS (640 - 200 prior = 440), not 640"
    );
}

#[test]
fn adaptive_floor_releases_over_noise_and_still_hears_speech() {
    let mut value = serde_json::to_value(VadConfig::default()).unwrap();
    value["adaptiveNoiseFloor"] = json!(true);
    let mut vad = EnergyVad::new(serde_json::from_value(value).unwrap());
    let bed = 328_i16.to_le_bytes().repeat(320);
    let speech = 2068_i16.to_le_bytes().repeat(320);
    assert!(!vad.push_pcm16(&bed.repeat(150)).speech_started);
    assert!(!vad.push_pcm16(&speech).speech_started);
    assert!(vad.push_pcm16(&speech).speech_started);
    assert!(vad.push_pcm16(&bed.repeat(15)).end_of_speech);
    assert!(
        !vad.push_pcm16(&530_i16.to_le_bytes().repeat(640))
            .speech_started
    );
    vad.push_pcm16(&[0; 640 * 20]);
    assert!(
        vad.push_pcm16(&500_i16.to_le_bytes().repeat(640))
            .speech_started
    );
}

#[test]
fn changing_hangover_preserves_quiet_time_but_checks_the_next_whole_frame() {
    let mut vad = EnergyVad::new(VadConfig::default());
    let loud = [32; 640];
    let quiet = [0; 640];
    assert_eq!(vad.push_pcm16(&loud.repeat(2)).voiced_frames, 2);
    assert_eq!(vad.push_pcm16(&quiet.repeat(10)).voiced_frames, 0);
    vad.set_hangover_ms(60);
    assert_eq!(vad.state(), VadState::Hangover { quiet_frames: 10 });
    assert!(!vad.push_pcm16(&loud[..160]).end_of_speech);
    assert_eq!(vad.push_pcm16(&loud[160..]).voiced_frames, 1);
    assert_eq!(vad.state(), VadState::Speech);
    vad.push_pcm16(&quiet.repeat(2));
    vad.set_hangover_ms(81);
    assert!(!vad.push_pcm16(&quiet.repeat(2)).end_of_speech);
    assert!(vad.push_pcm16(&quiet).end_of_speech);
    vad.push_pcm16(&loud.repeat(2));
    vad.push_pcm16(&quiet.repeat(3));
    vad.set_hangover_ms(20);
    assert!(!vad.push_pcm16(&quiet[..100]).end_of_speech);
    assert!(vad.push_pcm16(&quiet[100..]).end_of_speech);
}

#[test]
fn adaptive_floor_is_opt_in_bounded_and_frozen_during_speech() {
    let legacy = serde_json::to_value(VadConfig::default()).unwrap();
    assert!(legacy.get("adaptiveNoiseFloor").is_none());
    let mut fixed = EnergyVad::new(serde_json::from_value(legacy).unwrap());
    let bed = 328_i16.to_le_bytes().repeat(320);
    fixed.push_pcm16(&bed.repeat(150));
    assert!(
        fixed
            .push_pcm16(&500_i16.to_le_bytes().repeat(640))
            .speech_started
    );
    assert!(!fixed.push_pcm16(&bed.repeat(15)).end_of_speech);

    let mut vad = EnergyVad::new(VadConfig {
        adaptive_noise_floor: true,
        ..Default::default()
    });
    vad.push_pcm16(&bed.repeat(50));
    assert!((rms_to_dbfs(vad.noise_floor) + 46.0).abs() < 0.1);
    vad.push_pcm16(&bed.repeat(100));
    let floor = vad.noise_floor;
    vad.push_pcm16(&[32; 640 * 30]);
    vad.push_pcm16(&[0; 640 * 14]);
    assert_eq!(vad.noise_floor, floor);
    vad.push_pcm16(&[0; 640]);
    vad.push_pcm16(&700_i16.to_le_bytes().repeat(320 * 150));
    assert_eq!(vad.noise_floor, MAX_NOISE_RMS);
    assert!(
        vad.push_pcm16(&2068_i16.to_le_bytes().repeat(640))
            .speech_started
    );
}
