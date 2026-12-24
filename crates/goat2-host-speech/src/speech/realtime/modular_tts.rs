//! Modular BYOK Speaking (Text-to-Speech) adapters & voice listing for all 4 providers:
//! - ElevenLabs Streaming TTS (`POST https://api.elevenlabs.io/v1/text-to-speech/{voice_id}/stream`, `xi-api-key`) + live `GET /v1/voices`
//! - OpenAI TTS (`POST https://api.openai.com/v1/audio/speech`, `Authorization: Bearer`)
//! - Gemini TTS (`POST https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash-preview-tts:generateContent`, `x-goog-api-key`)
//! - Grok (xAI) TTS (`POST https://api.x.ai/v1/tts`, `Authorization: Bearer`)
//!
//! All requests pin official HTTPS origins (`https_only`, `redirect::Policy::none`), use
//! `HeaderValue::set_sensitive(true)`, cap synthesized output size, and never echo upstream errors.
//!
//! A reply is synthesized sentence by sentence, a few ahead of the one being delivered. The work belongs
//! to one generation (the turn it answers): when the turn moves on, every request still open is dropped.

use std::ops::Range;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures_util::{StreamExt, stream};
use tokio::sync::{mpsc, watch};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use goat2_contracts::{LiveVoiceByokProvider, LiveVoiceVoiceOption};
use serde::Deserialize;
use serde_json::{Value, json};

use super::auth_guard::{AuthGuardError, ValidatedByokApiKey, auth_header_for_key};
use super::byok_vault::{curated_voices, default_voice, resolve_byok_api_key};
use super::modular_stt::encode_pcm16_wav;

pub const ELEVENLABS_TTS_BASE_URL: &str = "https://api.elevenlabs.io/v1/text-to-speech";
pub const ELEVENLABS_VOICES_URL: &str = "https://api.elevenlabs.io/v1/voices";
pub const OPENAI_TTS_URL: &str = "https://api.openai.com/v1/audio/speech";
pub const GEMINI_TTS_BASE_URL: &str = "https://generativelanguage.googleapis.com/v1beta/models";
pub const XAI_TTS_URL: &str = "https://api.x.ai/v1/tts";

pub const DEFAULT_ELEVENLABS_TTS_MODEL: &str = "eleven_flash_v2_5";
pub const DEFAULT_OPENAI_TTS_MODEL: &str = "gpt-4o-mini-tts";
pub const DEFAULT_GEMINI_TTS_MODEL: &str = "gemini-2.5-flash-preview-tts";

const GEMINI_TTS_RATE_HZ: u32 = 24_000;
pub const MAX_TTS_TEXT_CHARS: usize = 4096;
pub const MAX_TTS_AUDIO_BYTES: usize = 8 * 1024 * 1024;
const TTS_TIMEOUT: Duration = Duration::from_secs(30);
const VOICES_TIMEOUT: Duration = Duration::from_secs(8);

#[derive(Debug, Clone)]
pub struct SynthesizedAudio {
    pub content_type: &'static str,
    pub bytes: Vec<u8>,
}

#[derive(Debug, thiserror::Error)]
pub enum ModularTtsError {
    #[error("{0}")]
    Auth(#[from] AuthGuardError),
    #[error("TTS text must be non-empty and at most {MAX_TTS_TEXT_CHARS} characters")]
    InvalidText,
    #[error("invalid voice identifier")]
    InvalidVoice,
    #[error("invalid model identifier")]
    InvalidModel,
    #[error("TTS upstream rejected the request (HTTP {status})")]
    UpstreamStatus { status: u16 },
    #[error("failed to reach {provider} speech synthesis endpoint")]
    Transport { provider: &'static str },
    #[error("TTS upstream returned an invalid or oversized audio payload")]
    InvalidResponse,
}

pub(crate) fn is_safe_voice(voice: &str) -> bool {
    !voice.is_empty()
        && voice.len() <= 64
        && voice
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn is_safe_model(model: &str) -> bool {
    !model.is_empty()
        && model.len() <= 128
        && model
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

pub(crate) struct TtsRequestSpec {
    pub url: String,
    pub body: Value,
    pub accept: &'static str,
    pub output_content_type: &'static str,
}

pub(crate) fn build_tts_request_spec(
    provider: LiveVoiceByokProvider,
    text: &str,
    voice_override: Option<&str>,
    model_override: Option<&str>,
) -> Result<TtsRequestSpec, ModularTtsError> {
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.chars().count() > MAX_TTS_TEXT_CHARS {
        return Err(ModularTtsError::InvalidText);
    }
    let voice = voice_override
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| default_voice(provider));
    if !is_safe_voice(voice) {
        return Err(ModularTtsError::InvalidVoice);
    }
    let model = match (
        provider,
        model_override.map(str::trim).filter(|m| !m.is_empty()),
    ) {
        (LiveVoiceByokProvider::Elevenlabs, m) => m.unwrap_or(DEFAULT_ELEVENLABS_TTS_MODEL),
        (LiveVoiceByokProvider::Openai, m) => m.unwrap_or(DEFAULT_OPENAI_TTS_MODEL),
        (LiveVoiceByokProvider::Gemini, m) => m.unwrap_or(DEFAULT_GEMINI_TTS_MODEL),
        (LiveVoiceByokProvider::Xai, m) => m.unwrap_or("grok-voice-latest"),
    };
    if !is_safe_model(model) {
        return Err(ModularTtsError::InvalidModel);
    }

    match provider {
        LiveVoiceByokProvider::Elevenlabs => Ok(TtsRequestSpec {
            url: format!("{ELEVENLABS_TTS_BASE_URL}/{voice}/stream"),
            body: json!({
                "text": trimmed,
                "model_id": model,
            }),
            accept: "audio/mpeg",
            output_content_type: "audio/mpeg",
        }),
        LiveVoiceByokProvider::Openai => Ok(TtsRequestSpec {
            url: OPENAI_TTS_URL.to_owned(),
            body: json!({
                "model": model,
                "voice": voice,
                "input": trimmed,
                "response_format": "mp3",
            }),
            accept: "audio/mpeg",
            output_content_type: "audio/mpeg",
        }),
        LiveVoiceByokProvider::Gemini => Ok(TtsRequestSpec {
            url: format!("{GEMINI_TTS_BASE_URL}/{model}:generateContent"),
            body: json!({
                "contents": [{ "parts": [{ "text": trimmed }] }],
                "generationConfig": {
                    "responseModalities": ["AUDIO"],
                    "speechConfig": {
                        "voiceConfig": {
                            "prebuiltVoiceConfig": { "voiceName": voice }
                        }
                    }
                }
            }),
            accept: "application/json",
            output_content_type: "audio/wav",
        }),
        LiveVoiceByokProvider::Xai => Ok(TtsRequestSpec {
            url: XAI_TTS_URL.to_owned(),
            body: json!({
                "text": trimmed,
                "voice_id": voice.to_ascii_lowercase(),
                "output_format": { "codec": "mp3" },
            }),
            accept: "audio/mpeg",
            output_content_type: "audio/mpeg",
        }),
    }
}

fn build_http_client(timeout: Duration) -> Result<reqwest::Client, ModularTtsError> {
    reqwest::Client::builder()
        .https_only(true)
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|_| ModularTtsError::Transport { provider: "byok" })
}

#[derive(Deserialize)]
struct GeminiTtsResponse {
    #[serde(default)]
    candidates: Vec<GeminiTtsCandidate>,
}

#[derive(Deserialize)]
struct GeminiTtsCandidate {
    content: Option<GeminiTtsContent>,
}

#[derive(Deserialize)]
struct GeminiTtsContent {
    #[serde(default)]
    parts: Vec<GeminiTtsPart>,
}

#[derive(Deserialize)]
struct GeminiTtsPart {
    #[serde(rename = "inlineData")]
    inline_data: Option<GeminiInlineData>,
}

#[derive(Deserialize)]
struct GeminiInlineData {
    #[serde(default)]
    data: String,
}

/// Sentences requested at once: the one being delivered and the two after it.
const SENTENCES_AHEAD: usize = 3;
/// Shorter pieces join the next one. A request per "Yes." costs more time than it saves.
const MIN_SENTENCE_CHARS: usize = 24;

/// The audio of one sentence, tagged with the turn it was made for.
pub(crate) struct SpokenSentence {
    pub generation: u64,
    pub audio: Result<SynthesizedAudio, ModularTtsError>,
}

impl SpokenSentence {
    /// The next sentence of this turn. None when the work was stopped, or when it was for another turn.
    pub(crate) async fn next(
        spoken: &mut mpsc::Receiver<Self>,
        generation: u64,
    ) -> Option<Result<SynthesizedAudio, ModularTtsError>> {
        let sentence = spoken.recv().await?;
        (sentence.generation == generation).then_some(sentence.audio)
    }
}

/// Where the sentences of a reply are. Every character belongs to exactly one, apart from outer space.
pub(crate) fn sentence_ranges(text: &str) -> Vec<Range<usize>> {
    let mut ranges: Vec<Range<usize>> = Vec::new();
    let (mut start, mut ended, mut chars) = (0, false, 0);
    let mut close = |range: Range<usize>, long: bool| {
        let piece = &text[range.clone()];
        let from = range.start + (piece.len() - piece.trim_start().len());
        let to = from + piece.trim().len();
        if to == from {
            return;
        }
        if long {
            ranges.push(from..to);
        } else if let Some(last) = ranges.last_mut() {
            // Only the last piece can still be short.
            last.end = to;
        } else {
            ranges.push(from..to);
        }
    };
    for (at, c) in text.char_indices() {
        // A full stop ends a sentence only before space ("3.5" goes on). CJK marks need none.
        let splits = c == '\n' || (ended && c.is_whitespace());
        if splits && chars >= MIN_SENTENCE_CHARS {
            close(start..at, true);
            (start, ended, chars) = (at, false, 0);
            continue;
        }
        chars += 1;
        ended = match c {
            '.' | '!' | '?' | '\u{2026}' => true,
            // Closing marks stay with the sentence they end.
            '"' | '\'' | ')' | ']' | '\u{201d}' | '\u{2019}' => ended,
            _ => false,
        };
        if matches!(c, '\u{3002}' | '\u{ff01}' | '\u{ff1f}') && chars >= MIN_SENTENCE_CHARS {
            let end = at + c.len_utf8();
            close(start..end, true);
            (start, ended, chars) = (end, false, 0);
        }
    }
    close(start..text.len(), chars >= MIN_SENTENCE_CHARS);
    ranges
}

/// Synthesizes the sentences in order, a few ahead. The channel closes early when the turn moves on, the
/// call ends, the receiver is dropped or a sentence fails. Dropping the stream drops its open requests.
pub(crate) fn prefetch_sentences<F, Fut>(
    generation: u64,
    turns: Option<watch::Receiver<u64>>,
    sentences: Vec<String>,
    synthesize: F,
) -> mpsc::Receiver<SpokenSentence>
where
    F: Fn(String) -> Fut + Send + 'static,
    Fut: Future<Output = Result<SynthesizedAudio, ModularTtsError>> + Send + 'static,
{
    let (tx, rx) = mpsc::channel(1);
    tokio::spawn(async move {
        let superseded = async {
            match turns {
                // The call's end closes the watch, which stops the work like a new turn.
                Some(mut turns) => {
                    let _ = turns.wait_for(|turn| *turn != generation).await;
                }
                None => std::future::pending().await,
            }
        };
        let speak = async {
            let mut audio = stream::iter(sentences)
                .map(synthesize)
                .buffered(SENTENCES_AHEAD);
            while let Some(audio) = audio.next().await {
                let failed = audio.is_err();
                let sentence = SpokenSentence { generation, audio };
                if tx.send(sentence).await.is_err() || failed {
                    break;
                }
            }
        };
        // Both ways to stop also interrupt a send that waits for a slow listener.
        tokio::select! {
            biased;
            () = superseded => {}
            () = tx.closed() => {}
            () = speak => {}
        }
    });
    rx
}

/// Joins WAV pieces of this module into one file.
pub(crate) fn join_wav(pieces: &[Vec<u8>]) -> Result<Vec<u8>, ModularTtsError> {
    let mut pcm = Vec::new();
    for piece in pieces {
        pcm.extend_from_slice(piece.get(44..).ok_or(ModularTtsError::InvalidResponse)?);
    }
    encode_pcm16_wav(&pcm, GEMINI_TTS_RATE_HZ).map_err(|_| ModularTtsError::InvalidResponse)
}

/// One provider with the person's key, voice and model, ready for a series of sentences.
pub(crate) struct Synthesizer {
    key: ValidatedByokApiKey,
    client: reqwest::Client,
    voice: Option<String>,
    model: Option<String>,
}

impl Synthesizer {
    /// Refuses a request that no sentence of the text could satisfy, before anything is sent.
    pub(crate) fn new(
        provider: LiveVoiceByokProvider,
        data_dir: &Path,
        text: &str,
        voice: Option<&str>,
        model: Option<&str>,
    ) -> Result<Arc<Self>, ModularTtsError> {
        let key = resolve_byok_api_key(data_dir, provider)?;
        build_tts_request_spec(provider, text, voice, model)?;
        Ok(Arc::new(Self {
            key,
            client: build_http_client(TTS_TIMEOUT)?,
            voice: voice.map(str::to_owned),
            model: model.map(str::to_owned),
        }))
    }

    pub(crate) async fn speak(&self, text: &str) -> Result<SynthesizedAudio, ModularTtsError> {
        synthesize_tts_with_key(
            &self.client,
            &self.key,
            text,
            self.voice.as_deref(),
            self.model.as_deref(),
        )
        .await
    }
}

async fn synthesize_tts_with_key(
    client: &reqwest::Client,
    key: &ValidatedByokApiKey,
    text: &str,
    voice_override: Option<&str>,
    model_override: Option<&str>,
) -> Result<SynthesizedAudio, ModularTtsError> {
    let provider = key.provider();
    let spec = build_tts_request_spec(provider, text, voice_override, model_override)?;
    let (auth_name, auth_value) = auth_header_for_key(key)?;
    let label = match provider {
        LiveVoiceByokProvider::Elevenlabs => "ElevenLabs",
        LiveVoiceByokProvider::Openai => "OpenAI",
        LiveVoiceByokProvider::Gemini => "Gemini",
        LiveVoiceByokProvider::Xai => "Grok (xAI)",
    };

    let response = client
        .post(&spec.url)
        .header(auth_name, auth_value)
        .header(reqwest::header::ACCEPT, spec.accept)
        .json(&spec.body)
        .send()
        .await
        .map_err(|_| ModularTtsError::Transport { provider: label })?;

    let status = response.status();
    if !status.is_success() {
        // Never echo upstream response text: 401/403 bodies can reflect credentials.
        return Err(ModularTtsError::UpstreamStatus {
            status: status.as_u16(),
        });
    }

    if provider == LiveVoiceByokProvider::Gemini {
        let parsed: GeminiTtsResponse = response
            .json()
            .await
            .map_err(|_| ModularTtsError::InvalidResponse)?;
        let mut pcm = Vec::new();
        for part in parsed
            .candidates
            .into_iter()
            .filter_map(|c| c.content)
            .flat_map(|c| c.parts)
            .filter_map(|p| p.inline_data)
        {
            let decoded = STANDARD
                .decode(part.data)
                .map_err(|_| ModularTtsError::InvalidResponse)?;
            if pcm.len().saturating_add(decoded.len()) > MAX_TTS_AUDIO_BYTES {
                return Err(ModularTtsError::InvalidResponse);
            }
            pcm.extend_from_slice(&decoded);
        }
        let wav = encode_pcm16_wav(&pcm, GEMINI_TTS_RATE_HZ)
            .map_err(|_| ModularTtsError::InvalidResponse)?;
        return Ok(SynthesizedAudio {
            content_type: "audio/wav",
            bytes: wav,
        });
    }

    let bytes = response
        .bytes()
        .await
        .map_err(|_| ModularTtsError::InvalidResponse)?;
    if bytes.is_empty() || bytes.len() > MAX_TTS_AUDIO_BYTES {
        return Err(ModularTtsError::InvalidResponse);
    }
    Ok(SynthesizedAudio {
        content_type: spec.output_content_type,
        bytes: bytes.to_vec(),
    })
}

#[derive(Deserialize)]
struct ElevenLabsVoicesResponse {
    #[serde(default)]
    voices: Vec<ElevenLabsVoiceItem>,
}

#[derive(Deserialize)]
struct ElevenLabsVoiceItem {
    voice_id: String,
    name: String,
    #[serde(default)]
    category: Option<String>,
}

/// Lists available voices for a provider. For ElevenLabs with a configured key, queries the
/// user's account voices via `GET /v1/voices` and falls back to curated voices on network failure.
pub async fn list_provider_voices(
    provider: LiveVoiceByokProvider,
    data_dir: &Path,
) -> Vec<LiveVoiceVoiceOption> {
    if provider != LiveVoiceByokProvider::Elevenlabs {
        return curated_voices(provider);
    }
    let Ok(key) = resolve_byok_api_key(data_dir, provider) else {
        return curated_voices(provider);
    };
    let Ok((auth_name, auth_value)) = auth_header_for_key(&key) else {
        return curated_voices(provider);
    };
    let Ok(client) = build_http_client(VOICES_TIMEOUT) else {
        return curated_voices(provider);
    };
    let Ok(resp) = client
        .get(ELEVENLABS_VOICES_URL)
        .header(auth_name, auth_value)
        .send()
        .await
    else {
        return curated_voices(provider);
    };
    if !resp.status().is_success() {
        return curated_voices(provider);
    }
    let Ok(parsed) = resp.json::<ElevenLabsVoicesResponse>().await else {
        return curated_voices(provider);
    };
    let fetched: Vec<LiveVoiceVoiceOption> = parsed
        .voices
        .into_iter()
        .filter(|v| is_safe_voice(&v.voice_id) && !v.name.trim().is_empty())
        .take(64)
        .map(|v| LiveVoiceVoiceOption {
            id: v.voice_id,
            name: v.name.trim().to_owned(),
            category: v.category,
        })
        .collect();
    if fetched.is_empty() {
        curated_voices(provider)
    } else {
        fetched
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_official_tts_requests_for_all_four_providers() {
        let el = build_tts_request_spec(
            LiveVoiceByokProvider::Elevenlabs,
            "Hello world",
            Some("JBFqnCBsd6RMkjVDRZzb"),
            None,
        )
        .expect("elevenlabs");
        assert_eq!(
            el.url,
            "https://api.elevenlabs.io/v1/text-to-speech/JBFqnCBsd6RMkjVDRZzb/stream"
        );
        assert_eq!(el.body["model_id"], "eleven_flash_v2_5");
        assert_eq!(el.output_content_type, "audio/mpeg");

        let oa = build_tts_request_spec(
            LiveVoiceByokProvider::Openai,
            "Hello world",
            Some("cedar"),
            None,
        )
        .expect("openai");
        assert_eq!(oa.url, "https://api.openai.com/v1/audio/speech");
        assert_eq!(oa.body["voice"], "cedar");
        assert_eq!(oa.body["model"], "gpt-4o-mini-tts");

        let gm = build_tts_request_spec(
            LiveVoiceByokProvider::Gemini,
            "Hello world",
            Some("Puck"),
            None,
        )
        .expect("gemini");
        assert_eq!(
            gm.url,
            "https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash-preview-tts:generateContent"
        );
        assert_eq!(
            gm.body["generationConfig"]["speechConfig"]["voiceConfig"]["prebuiltVoiceConfig"]["voiceName"],
            "Puck"
        );
        assert_eq!(gm.output_content_type, "audio/wav");

        let xai =
            build_tts_request_spec(LiveVoiceByokProvider::Xai, "Hello world", Some("Ara"), None)
                .expect("xai");
        assert_eq!(xai.url, "https://api.x.ai/v1/tts");
        assert_eq!(xai.body["voice_id"], "ara");
        assert_eq!(xai.output_content_type, "audio/mpeg");
    }

    #[test]
    fn rejects_path_traversal_voices_and_empty_or_oversized_text() {
        assert!(matches!(
            build_tts_request_spec(
                LiveVoiceByokProvider::Elevenlabs,
                "hi",
                Some("../voices"),
                None,
            ),
            Err(ModularTtsError::InvalidVoice)
        ));
        assert!(matches!(
            build_tts_request_spec(LiveVoiceByokProvider::Openai, "   ", None, None),
            Err(ModularTtsError::InvalidText)
        ));
        let too_long = "a".repeat(MAX_TTS_TEXT_CHARS + 1);
        assert!(matches!(
            build_tts_request_spec(LiveVoiceByokProvider::Openai, &too_long, None, None),
            Err(ModularTtsError::InvalidText)
        ));
    }

    fn sentences(text: &str) -> Vec<&str> {
        sentence_ranges(text)
            .into_iter()
            .map(|range| &text[range])
            .collect()
    }

    #[test]
    fn splits_at_sentences_and_never_inside_a_number_or_a_short_answer() {
        assert_eq!(
            sentences(
                "  The build passed in 3.5 minutes on Linux. Yes. The macOS job is still running (\"slow\"). Done.  "
            ),
            [
                "The build passed in 3.5 minutes on Linux.",
                "Yes. The macOS job is still running (\"slow\"). Done."
            ]
        );
        let korean = "오늘 배포는 테스트가 모두 끝난 다음에 시작할게요. 지금은 두 개의 스레드가 아직 실행 중이라서 조금 기다려야 해요!";
        assert_eq!(sentences(korean).len(), 2);
        let japanese = "今日のデプロイはテストがすべて終わってから開始します。今はまだ二つのスレッドが実行中なので少し待ちます。";
        assert_eq!(sentences(japanese).concat(), japanese);
        assert_eq!(sentences(japanese).len(), 2);
        assert_eq!(
            sentences("one line without any end at all\nand a second line").len(),
            1
        );
        assert_eq!(
            sentences("one line without any end at all\nand a second line that is long").len(),
            2
        );
        assert_eq!(sentences("Yes."), ["Yes."]);
        assert!(sentences(" \n ").is_empty());
        // Nothing is lost or said twice.
        let long = "Sentence number one is here. ".repeat(100);
        assert_eq!(sentences(&long).join(" "), long.trim());
    }

    fn audio(text: &str) -> Result<SynthesizedAudio, ModularTtsError> {
        Ok(SynthesizedAudio {
            content_type: "audio/mpeg",
            bytes: text.as_bytes().to_vec(),
        })
    }

    /// Counts the requests that are open, which a dropped future gives back.
    #[derive(Clone, Default)]
    struct Open(Arc<std::sync::atomic::AtomicUsize>);
    impl Open {
        fn enter(&self) -> Self {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            self.clone()
        }
        fn leave(self) {
            self.0.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
        }
        async fn reaches(&self, count: usize) {
            tokio::time::timeout(Duration::from_secs(3), async {
                while self.0.load(std::sync::atomic::Ordering::SeqCst) != count {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .expect("open requests");
        }
    }
    struct Request(Option<Open>);
    impl Drop for Request {
        fn drop(&mut self) {
            if let Some(open) = self.0.take() {
                open.leave();
            }
        }
    }

    fn many(count: usize) -> Vec<String> {
        (0..count).map(|n| n.to_string()).collect()
    }

    #[tokio::test(start_paused = true)]
    async fn sentences_arrive_in_order_and_are_requested_ahead() {
        let (_turn, turns) = watch::channel(7);
        let started = tokio::time::Instant::now();
        let mut spoken = prefetch_sentences(7, Some(turns), many(6), |text| async move {
            // The first is the slowest: later ones must still wait their turn.
            let wait = if text == "0" { 900 } else { 300 };
            tokio::time::sleep(Duration::from_millis(wait)).await;
            audio(&text)
        });
        for expected in 0..6 {
            let sentence = spoken.recv().await.unwrap();
            assert_eq!(sentence.generation, 7);
            assert_eq!(
                sentence.audio.unwrap().bytes,
                expected.to_string().as_bytes()
            );
        }
        assert!(spoken.recv().await.is_none());
        // One after another would take 2.4 s.
        assert!(started.elapsed() < Duration::from_millis(1_600));
    }

    #[tokio::test]
    async fn a_barge_in_drops_every_open_request_at_once_even_with_a_stalled_listener() {
        for stalled in [false, true] {
            let open = Open::default();
            let (turn, turns) = watch::channel(3);
            let requests = open.clone();
            let mut spoken = prefetch_sentences(3, Some(turns), many(9), move |text| {
                let request = Request(Some(requests.enter()));
                async move {
                    let _request = request;
                    if !stalled {
                        std::future::pending::<()>().await;
                    }
                    if text.parse::<usize>().unwrap() > 1 {
                        std::future::pending::<()>().await;
                    }
                    audio(&text)
                }
            });
            // Stalled: two finished sentences wait for a listener who does not read, two more are open.
            open.reaches(if stalled { 2 } else { 3 }).await;
            turn.send_replace(4);
            open.reaches(0).await;
            let mut late = 0;
            while spoken.recv().await.is_some() {
                late += 1;
            }
            assert!(late <= 1, "only what was already handed over");
        }
    }

    #[tokio::test]
    async fn a_gone_listener_an_ended_call_and_a_failure_stop_the_rest() {
        let open = Open::default();
        let waiting = |open: &Open| {
            let requests = open.clone();
            move |_: String| {
                let request = Request(Some(requests.enter()));
                async move {
                    let _request = request;
                    std::future::pending().await
                }
            }
        };
        let spoken = prefetch_sentences(0, None, many(5), waiting(&open));
        open.reaches(3).await;
        drop(spoken);
        open.reaches(0).await;
        let (turn, turns) = watch::channel(1);
        let mut spoken = prefetch_sentences(1, Some(turns), many(5), waiting(&open));
        open.reaches(3).await;
        drop(turn);
        assert!(spoken.recv().await.is_none());
        open.reaches(0).await;
        let mut spoken = prefetch_sentences(0, None, many(5), |text| async move {
            if text == "1" {
                Err(ModularTtsError::InvalidResponse)
            } else {
                audio(&text)
            }
        });
        assert!(spoken.recv().await.unwrap().audio.is_ok());
        assert!(spoken.recv().await.unwrap().audio.is_err());
        assert!(spoken.recv().await.is_none());
    }

    #[test]
    fn wav_pieces_become_one_file() {
        let piece = |value: u8| encode_pcm16_wav(&[value; 4], GEMINI_TTS_RATE_HZ).unwrap();
        let joined = join_wav(&[piece(1), piece(2)]).unwrap();
        assert_eq!(
            joined,
            encode_pcm16_wav(&[1, 1, 1, 1, 2, 2, 2, 2], GEMINI_TTS_RATE_HZ).unwrap()
        );
        assert!(join_wav(&[vec![0; 10]]).is_err());
    }
}
