//! Pure-Rust energy/RMS Voice Activity Detection (VAD) for PCM16/f32 audio.
//!
//! Zero native/C dependencies: computes per-frame RMS energy with Schmitt-trigger onset/release
//! thresholds, onset debounce, hangover hysteresis, pre-roll preservation, leading/trailing
//! silence trimming, and end-of-speech detection.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

/// Default VAD sample rate in Hz.
pub const DEFAULT_VAD_SAMPLE_RATE_HZ: u32 = 16_000;
/// Default VAD analysis frame duration in milliseconds (20 ms = 320 samples at 16 kHz).
pub const DEFAULT_VAD_FRAME_DURATION_MS: u32 = 20;
/// Default normalized RMS threshold (`[0.0, 1.0]`) to detect speech onset (~ -36.5 dBFS).
pub const DEFAULT_SPEECH_RMS_THRESHOLD: f32 = 0.015;
/// Default lower normalized RMS release threshold for Schmitt-trigger hysteresis (~ -40 dBFS).
pub const DEFAULT_SILENCE_RMS_THRESHOLD: f32 = 0.010;
/// Default consecutive active frames required to confirm speech onset (2 * 20ms = 40ms).
pub const DEFAULT_MIN_SPEECH_FRAMES: usize = 2;
/// Default consecutive quiet frames held before transitioning to end-of-speech (15 * 20ms = 300ms).
pub const DEFAULT_HANGOVER_FRAMES: usize = 15;
/// Default pre-roll frames kept ahead of speech onset so initial consonants are preserved (40ms).
pub const DEFAULT_PRE_ROLL_FRAMES: usize = 2;
/// Floor used when converting near-zero RMS amplitude to dBFS.
const MIN_RMS_FOR_DBFS: f32 = 1e-6;
/// Maximum pre-roll frames accepted to keep ring-buffer memory strictly bounded.
const MAX_PRE_ROLL_FRAMES: usize = 50;

/// Configuration for [`EnergyVad`] and silence trimming helpers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VadConfig {
    pub sample_rate_hz: u32,
    pub frame_duration_ms: u32,
    pub speech_rms_threshold: f32,
    pub silence_rms_threshold: f32,
    pub min_speech_frames: usize,
    pub hangover_frames: usize,
    pub pre_roll_frames: usize,
    /// Learn the background level from idle frames in streaming mode only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub adaptive_noise_floor: bool,
}

impl Default for VadConfig {
    fn default() -> Self {
        Self {
            sample_rate_hz: DEFAULT_VAD_SAMPLE_RATE_HZ,
            frame_duration_ms: DEFAULT_VAD_FRAME_DURATION_MS,
            speech_rms_threshold: DEFAULT_SPEECH_RMS_THRESHOLD,
            silence_rms_threshold: DEFAULT_SILENCE_RMS_THRESHOLD,
            min_speech_frames: DEFAULT_MIN_SPEECH_FRAMES,
            hangover_frames: DEFAULT_HANGOVER_FRAMES,
            pre_roll_frames: DEFAULT_PRE_ROLL_FRAMES,
            adaptive_noise_floor: false,
        }
    }
}

impl VadConfig {
    /// Returns a default configuration tuned for `sample_rate_hz`.
    #[must_use]
    pub fn for_sample_rate(sample_rate_hz: u32) -> Self {
        Self {
            sample_rate_hz,
            ..Self::default()
        }
    }

    /// Returns a sanitized copy with clamped thresholds and non-zero frame geometry.
    #[must_use]
    pub fn normalized(&self) -> Self {
        let sample_rate_hz = self.sample_rate_hz.clamp(8_000, 48_000);
        let frame_duration_ms = self.frame_duration_ms.clamp(5, 100);
        let speech_rms_threshold = if self.speech_rms_threshold.is_finite() {
            self.speech_rms_threshold.clamp(0.0001, 1.0)
        } else {
            DEFAULT_SPEECH_RMS_THRESHOLD
        };
        let raw_silence = if self.silence_rms_threshold.is_finite() {
            self.silence_rms_threshold.clamp(0.0, 1.0)
        } else {
            DEFAULT_SILENCE_RMS_THRESHOLD
        };
        let silence_rms_threshold = raw_silence.min(speech_rms_threshold);
        let min_speech_frames = self.min_speech_frames.max(1);
        let pre_roll_frames = self.pre_roll_frames.min(MAX_PRE_ROLL_FRAMES);
        Self {
            sample_rate_hz,
            frame_duration_ms,
            speech_rms_threshold,
            silence_rms_threshold,
            min_speech_frames,
            hangover_frames: self.hangover_frames,
            pre_roll_frames,
            adaptive_noise_floor: self.adaptive_noise_floor,
        }
    }

    /// Number of mono samples in a single VAD analysis frame.
    #[must_use]
    pub fn frame_samples(&self) -> usize {
        let cfg = self.normalized();
        let samples = (u64::from(cfg.sample_rate_hz) * u64::from(cfg.frame_duration_ms)) / 1000;
        usize::try_from(samples).unwrap_or(320).max(1)
    }

    /// Number of little-endian PCM16 bytes in a single VAD analysis frame.
    #[must_use]
    pub fn frame_bytes(&self) -> usize {
        self.frame_samples().saturating_mul(2)
    }
}

/// Optional per-session VAD settings negotiated on `/ws/speech/{session_id}` `start` frames.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VadSessionOptions {
    /// Enables energy/RMS VAD tracking and event emission for the session.
    #[serde(default)]
    pub enabled: bool,
    /// When `true`, skips forwarding pure-silence frames outside speech/pre-roll/hangover windows.
    #[serde(default)]
    pub trim_silence: bool,
    /// When `true`, requests session finish automatically when [`VadEventKind::EndOfSpeech`] fires.
    #[serde(default)]
    pub auto_finish_on_end_of_speech: bool,
    /// Optional RMS speech activation threshold override (`0.0001..=1.0`).
    #[serde(default)]
    pub speech_rms_threshold: Option<f32>,
    /// Optional hangover duration in milliseconds before emitting `EndOfSpeech`.
    #[serde(default)]
    pub hangover_ms: Option<u32>,
}

impl VadSessionOptions {
    /// Builds a [`VadConfig`] for `sample_rate_hz` applying any valid client overrides.
    #[must_use]
    pub fn to_vad_config(&self, sample_rate_hz: u32) -> VadConfig {
        let mut cfg = VadConfig::for_sample_rate(sample_rate_hz);
        if let Some(threshold) = self.speech_rms_threshold
            && threshold.is_finite()
        {
            cfg.speech_rms_threshold = threshold.clamp(0.0001, 1.0);
            cfg.silence_rms_threshold =
                (cfg.speech_rms_threshold * 0.67).min(cfg.speech_rms_threshold);
        }
        if let Some(hangover_ms) = self.hangover_ms {
            let clamped = hangover_ms.min(10_000);
            cfg.hangover_frames = (clamped / cfg.frame_duration_ms.max(1)) as usize;
        }
        cfg.normalized()
    }
}

/// Discrete VAD state machine phase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VadState {
    Silence,
    Speech,
    Hangover { quiet_frames: usize },
}

impl VadState {
    /// Returns `true` when audio should be kept as active speech (including hangover tail).
    #[must_use]
    pub fn is_speech_active(self) -> bool {
        matches!(self, Self::Speech | Self::Hangover { .. })
    }
}

/// High-level VAD transition emitted on speech boundaries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VadEventKind {
    SpeechStart,
    EndOfSpeech,
}

/// Summary of processing one PCM16 chunk through [`EnergyVad`].
#[derive(Debug, Clone, PartialEq)]
pub struct VadChunkSummary {
    pub frames_processed: usize,
    pub speech_frames: usize,
    /// Debounced speech, excluding pre-roll and the entire quiet tail.
    pub voiced_frames: u32,
    pub peak_rms: f32,
    pub mean_rms: f32,
    pub speech_started: bool,
    pub end_of_speech: bool,
    pub is_speech_active: bool,
    /// Ordered VAD boundary transitions observed while processing this chunk.
    pub events: Vec<VadEventKind>,
    /// Number of bytes from the processed complete frames up to the stop point (equal to all
    /// complete frame bytes unless stopped early at `EndOfSpeech`).
    pub processed_bytes: usize,
    /// Filtered PCM16 bytes containing only speech, pre-roll, and hangover frames.
    pub voiced_pcm16: Vec<u8>,
}

impl VadChunkSummary {
    /// Peak frame energy in decibels relative to full scale (`<= 0.0 dBFS`).
    #[must_use]
    pub fn peak_dbfs(&self) -> f32 {
        rms_to_dbfs(self.peak_rms)
    }
}

/// Result of trimming leading and trailing silence from a complete PCM16 buffer.
#[derive(Debug, Clone, PartialEq)]
pub struct SilenceTrimResult<'a> {
    pub trimmed: &'a [u8],
    pub speech_detected: bool,
    pub leading_trimmed_bytes: usize,
    pub trailing_trimmed_bytes: usize,
    pub peak_rms: f32,
}

/// Computes normalized RMS energy (`[0.0, 1.0]`) for mono `i16` samples.
#[must_use]
pub fn frame_rms_i16(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples
        .iter()
        .map(|&s| {
            let norm = f64::from(s) / 32768.0;
            norm * norm
        })
        .sum();
    (sum_sq / samples.len() as f64).sqrt() as f32
}

/// Computes normalized RMS energy (`[0.0, 1.0]`) for little-endian mono PCM16 bytes.
/// Any trailing odd byte is ignored safely.
#[must_use]
pub fn frame_rms_pcm16_le(pcm16_le: &[u8]) -> f32 {
    let sample_count = pcm16_le.len() / 2;
    if sample_count == 0 {
        return 0.0;
    }
    let sum_sq: f64 = pcm16_le
        .chunks_exact(2)
        .map(|pair| {
            let sample = i16::from_le_bytes([pair[0], pair[1]]);
            let norm = f64::from(sample) / 32768.0;
            norm * norm
        })
        .sum();
    (sum_sq / sample_count as f64).sqrt() as f32
}

/// Computes normalized RMS energy for `f32` audio samples in `[-1.0, 1.0]`.
#[must_use]
pub fn frame_rms_f32(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples
        .iter()
        .map(|&s| {
            let v = if s.is_finite() { f64::from(s) } else { 0.0 };
            v * v
        })
        .sum();
    (sum_sq / samples.len() as f64).sqrt() as f32
}

/// Converts normalized RMS amplitude into dBFS (floored at [`MIN_RMS_FOR_DBFS`]).
#[must_use]
pub fn rms_to_dbfs(rms: f32) -> f32 {
    let clamped = if rms.is_finite() {
        rms.max(MIN_RMS_FOR_DBFS)
    } else {
        MIN_RMS_FOR_DBFS
    };
    20.0 * clamped.log10()
}

// -50 to -34 dBFS. Even at the ceiling a -24 dBFS voice clears onset.
const MIN_NOISE_RMS: f32 = 0.003162;
const MAX_NOISE_RMS: f32 = 0.019953;

/// Streaming pure-Rust energy/RMS voice activity detector with onset debounce, hangover
/// hysteresis, pre-roll ring buffer, and end-of-speech detection.
#[derive(Debug, Clone)]
pub struct EnergyVad {
    config: VadConfig,
    frame_bytes: usize,
    state: VadState,
    noise_floor: f32,
    onset_frames: usize,
    detected_any_speech: bool,
    pending_bytes: Vec<u8>,
    pre_roll: VecDeque<Vec<u8>>,
    onset_buffer: Vec<Vec<u8>>,
}

impl EnergyVad {
    #[must_use]
    pub fn new(config: VadConfig) -> Self {
        let config = config.normalized();
        let frame_bytes = config.frame_bytes();
        let pre_roll_cap = config.pre_roll_frames;
        Self {
            config,
            frame_bytes,
            state: VadState::Silence,
            noise_floor: MIN_NOISE_RMS,
            onset_frames: 0,
            detected_any_speech: false,
            pending_bytes: Vec::with_capacity(frame_bytes),
            pre_roll: VecDeque::with_capacity(pre_roll_cap),
            onset_buffer: Vec::new(),
        }
    }

    #[must_use]
    pub fn config(&self) -> &VadConfig {
        &self.config
    }

    #[must_use]
    pub fn state(&self) -> VadState {
        self.state
    }

    #[must_use]
    pub fn has_detected_speech(&self) -> bool {
        self.detected_any_speech
    }

    /// Round up to complete frames. Preserve elapsed quiet time but never fire here.
    /// Even if the new limit has passed, a voiced next frame still cancels the end.
    pub fn set_hangover_ms(&mut self, ms: u32) {
        self.config.hangover_frames = ms.div_ceil(self.config.frame_duration_ms) as usize;
    }

    fn thresholds(&self) -> (f32, f32) {
        let onset = self.config.speech_rms_threshold;
        let release = self.config.silence_rms_threshold;
        if self.config.adaptive_noise_floor {
            // Linear RMS ratios for +9 dB and +5 dB respectively.
            (
                onset.max(self.noise_floor * 2.81838),
                release.max(self.noise_floor * 1.77828),
            )
        } else {
            (onset, release)
        }
    }

    fn learn_noise(&mut self, rms: f32) {
        // Slew in dB per second so frame geometry does not change the time constant.
        let seconds = self.config.frame_duration_ms as f32 / 1000.0;
        let target = rms.clamp(MIN_NOISE_RMS, MAX_NOISE_RMS);
        self.noise_floor = if target > self.noise_floor {
            target.min(self.noise_floor * 10_f32.powf(4.0 * seconds / 20.0))
        } else {
            target.max(self.noise_floor * 10_f32.powf(-32.0 * seconds / 20.0))
        };
    }

    /// Resets detector state and internal buffers for a new utterance.
    pub fn reset(&mut self) {
        self.state = VadState::Silence;
        self.noise_floor = MIN_NOISE_RMS;
        self.onset_frames = 0;
        self.detected_any_speech = false;
        self.pending_bytes.clear();
        self.pre_roll.clear();
        self.onset_buffer.clear();
    }

    /// Feeds an arbitrary chunk of little-endian PCM16 bytes, buffering sub-frame remainders
    /// across calls and returning frame metrics, ordered boundary transitions, and voiced PCM16.
    pub fn push_pcm16(&mut self, pcm16_le: &[u8]) -> VadChunkSummary {
        self.push_pcm16_with_options(pcm16_le, false)
    }

    /// Feeds little-endian PCM16 bytes; when `stop_on_eos` is `true`, halts immediately at the
    /// first [`VadEventKind::EndOfSpeech`] boundary and discards any trailing frames/remainder in
    /// the chunk so a subsequent utterance cannot bleed into an auto-finishing turn.
    pub fn push_pcm16_with_options(
        &mut self,
        pcm16_le: &[u8],
        stop_on_eos: bool,
    ) -> VadChunkSummary {
        let mut summary = VadChunkSummary {
            frames_processed: 0,
            speech_frames: 0,
            voiced_frames: 0,
            peak_rms: 0.0,
            mean_rms: 0.0,
            speech_started: false,
            end_of_speech: false,
            is_speech_active: self.state.is_speech_active(),
            events: Vec::new(),
            processed_bytes: 0,
            voiced_pcm16: Vec::new(),
        };
        if pcm16_le.is_empty() {
            return summary;
        }

        let mut rms_sum = 0.0f64;
        let prior_pending = self.pending_bytes.len();
        self.pending_bytes.extend_from_slice(pcm16_le);

        let full_bytes = (self.pending_bytes.len() / self.frame_bytes) * self.frame_bytes;
        if full_bytes == 0 {
            return summary;
        }

        // Drain complete frames while preserving any trailing sub-frame remainder.
        let remainder = self.pending_bytes.split_off(full_bytes);
        let frames = std::mem::replace(&mut self.pending_bytes, remainder);
        let mut frame_bytes_processed = 0usize;

        for frame in frames.chunks_exact(self.frame_bytes) {
            let rms = frame_rms_pcm16_le(frame);
            summary.frames_processed = summary.frames_processed.saturating_add(1);
            frame_bytes_processed = frame_bytes_processed.saturating_add(frame.len());
            if rms > summary.peak_rms {
                summary.peak_rms = rms;
            }
            rms_sum += f64::from(rms);

            let eos_hit = self.process_frame(frame, rms, &mut summary);
            if stop_on_eos && eos_hit {
                self.pending_bytes.clear();
                break;
            }
        }

        // Express consumed bytes strictly in terms of the current `pcm16_le` input (excluding bytes
        // carried over from `prior_pending`) and keep it PCM16 sample-aligned.
        let consumed_from_current = frame_bytes_processed
            .saturating_sub(prior_pending)
            .min(pcm16_le.len());
        summary.processed_bytes = (consumed_from_current / 2) * 2;

        if summary.frames_processed > 0 {
            summary.mean_rms = (rms_sum / summary.frames_processed as f64) as f32;
        }
        summary.is_speech_active = self.state.is_speech_active();
        summary
    }

    /// Flushes any trailing buffered partial frame at end-of-stream (returns voiced bytes if the
    /// detector is currently active in speech/hangover).
    pub fn flush_remainder(&mut self) -> Vec<u8> {
        let usable = (self.pending_bytes.len() / 2) * 2;
        let out = if usable > 0 && self.state.is_speech_active() {
            self.pending_bytes[..usable].to_vec()
        } else {
            Vec::new()
        };
        self.pending_bytes.clear();
        out
    }

    fn process_frame(&mut self, frame: &[u8], rms: f32, summary: &mut VadChunkSummary) -> bool {
        let (onset, release) = self.thresholds();
        match self.state {
            VadState::Silence => {
                if rms >= onset {
                    self.onset_frames = self.onset_frames.saturating_add(1);
                    self.onset_buffer.push(frame.to_vec());
                    if self.onset_frames >= self.config.min_speech_frames {
                        self.state = VadState::Speech;
                        self.onset_frames = 0;
                        self.detected_any_speech = true;
                        summary.speech_started = true;
                        summary.events.push(VadEventKind::SpeechStart);
                        for pre in self.pre_roll.drain(..) {
                            summary.voiced_pcm16.extend_from_slice(&pre);
                        }
                        let buffered = self.onset_buffer.len();
                        summary.voiced_frames =
                            summary.voiced_frames.saturating_add(buffered as u32);
                        for onset_frame in self.onset_buffer.drain(..) {
                            summary.voiced_pcm16.extend_from_slice(&onset_frame);
                        }
                        summary.speech_frames = summary.speech_frames.saturating_add(buffered);
                    }
                } else {
                    if self.config.adaptive_noise_floor {
                        self.learn_noise(rms);
                    }
                    self.onset_frames = 0;
                    let cap = self.config.pre_roll_frames;
                    for cancelled in self.onset_buffer.drain(..) {
                        push_pre_roll_frame(&mut self.pre_roll, cap, cancelled);
                    }
                    push_pre_roll_frame(&mut self.pre_roll, cap, frame.to_vec());
                }
                false
            }
            VadState::Speech => {
                if rms < release {
                    if self.config.hangover_frames == 0 {
                        self.state = VadState::Silence;
                        summary.end_of_speech = true;
                        summary.events.push(VadEventKind::EndOfSpeech);
                        return true;
                    }
                    summary.speech_frames = summary.speech_frames.saturating_add(1);
                    summary.voiced_pcm16.extend_from_slice(frame);
                    if self.config.hangover_frames == 1 {
                        self.state = VadState::Silence;
                        summary.end_of_speech = true;
                        summary.events.push(VadEventKind::EndOfSpeech);
                        return true;
                    }
                    self.state = VadState::Hangover { quiet_frames: 1 };
                    return false;
                }
                summary.voiced_frames = summary.voiced_frames.saturating_add(1);
                summary.speech_frames = summary.speech_frames.saturating_add(1);
                summary.voiced_pcm16.extend_from_slice(frame);
                false
            }
            VadState::Hangover { quiet_frames } => {
                // Schmitt-trigger release hysteresis: while active/in hangover, any frame at or
                // above the lower release threshold keeps speech active rather than counting as
                // quiet.
                if rms >= release {
                    summary.voiced_frames = summary.voiced_frames.saturating_add(1);
                    self.state = VadState::Speech;
                    summary.speech_frames = summary.speech_frames.saturating_add(1);
                    summary.voiced_pcm16.extend_from_slice(frame);
                    false
                } else {
                    let next_quiet = quiet_frames.saturating_add(1);
                    summary.speech_frames = summary.speech_frames.saturating_add(1);
                    summary.voiced_pcm16.extend_from_slice(frame);
                    if next_quiet >= self.config.hangover_frames {
                        self.state = VadState::Silence;
                        summary.end_of_speech = true;
                        summary.events.push(VadEventKind::EndOfSpeech);
                        true
                    } else {
                        self.state = VadState::Hangover {
                            quiet_frames: next_quiet,
                        };
                        false
                    }
                }
            }
        }
    }
}

fn push_pre_roll_frame(pre_roll: &mut VecDeque<Vec<u8>>, cap: usize, frame: Vec<u8>) {
    if cap == 0 {
        return;
    }
    while pre_roll.len() >= cap {
        pre_roll.pop_front();
    }
    pre_roll.push_back(frame);
}

/// Trims leading and trailing silence from a complete little-endian mono PCM16 buffer while
/// preserving `pre_roll_frames` ahead of the first confirmed speech frame and `hangover_frames`
/// after the last active speech frame.
///
/// Returns an empty slice with `speech_detected: false` when the entire buffer is silence.
#[must_use]
pub fn trim_silence_pcm16<'a>(pcm16_le: &'a [u8], config: &VadConfig) -> SilenceTrimResult<'a> {
    let cfg = config.normalized();
    let aligned_len = (pcm16_le.len() / 2) * 2;
    let aligned = &pcm16_le[..aligned_len];
    if aligned.is_empty() {
        return SilenceTrimResult {
            trimmed: &[],
            speech_detected: false,
            leading_trimmed_bytes: 0,
            trailing_trimmed_bytes: 0,
            peak_rms: 0.0,
        };
    }

    let frame_bytes = cfg.frame_bytes();
    let frame_count = aligned.len().div_ceil(frame_bytes);
    let mut rms_per_frame = Vec::with_capacity(frame_count);
    let mut peak_rms = 0.0f32;
    for chunk in aligned.chunks(frame_bytes) {
        let rms = frame_rms_pcm16_le(chunk);
        if rms > peak_rms {
            peak_rms = rms;
        }
        rms_per_frame.push(rms);
    }

    let Some((start_frame, end_frame_exclusive)) = find_speech_frame_bounds(&rms_per_frame, &cfg)
    else {
        return SilenceTrimResult {
            trimmed: &[],
            speech_detected: false,
            leading_trimmed_bytes: aligned.len(),
            trailing_trimmed_bytes: 0,
            peak_rms,
        };
    };

    let start_byte = start_frame.saturating_mul(frame_bytes).min(aligned.len());
    let end_byte = end_frame_exclusive
        .saturating_mul(frame_bytes)
        .min(aligned.len());
    let trimmed = &aligned[start_byte..end_byte];
    SilenceTrimResult {
        trimmed,
        speech_detected: !trimmed.is_empty(),
        leading_trimmed_bytes: start_byte,
        trailing_trimmed_bytes: aligned.len().saturating_sub(end_byte),
        peak_rms,
    }
}

/// Computes the trimmed `[start, end)` sample range for mono `f32` audio and whether speech was
/// detected.
#[must_use]
pub fn trim_silence_f32(samples: &[f32], config: &VadConfig) -> (usize, usize, bool) {
    let cfg = config.normalized();
    if samples.is_empty() {
        return (0, 0, false);
    }
    let frame_samples = cfg.frame_samples();
    let frame_count = samples.len().div_ceil(frame_samples);
    let mut rms_per_frame = Vec::with_capacity(frame_count);
    for chunk in samples.chunks(frame_samples) {
        rms_per_frame.push(frame_rms_f32(chunk));
    }
    let Some((start_frame, end_frame_exclusive)) = find_speech_frame_bounds(&rms_per_frame, &cfg)
    else {
        return (0, 0, false);
    };
    let start = start_frame.saturating_mul(frame_samples).min(samples.len());
    let end = end_frame_exclusive
        .saturating_mul(frame_samples)
        .min(samples.len());
    (start, end, start < end)
}

/// Scans per-frame RMS values with onset debounce and hysteresis, returning the inclusive start
/// frame (including pre-roll) and exclusive end frame (including hangover tail) of speech.
fn find_speech_frame_bounds(rms_per_frame: &[f32], cfg: &VadConfig) -> Option<(usize, usize)> {
    let mut state = VadState::Silence;
    let mut onset_frames = 0usize;
    let mut first_speech_frame: Option<usize> = None;
    let mut last_active_frame: Option<usize> = None;

    for (idx, &rms) in rms_per_frame.iter().enumerate() {
        match state {
            VadState::Silence => {
                if rms >= cfg.speech_rms_threshold {
                    onset_frames = onset_frames.saturating_add(1);
                    if onset_frames >= cfg.min_speech_frames {
                        let onset_start = idx.saturating_sub(onset_frames.saturating_sub(1));
                        first_speech_frame.get_or_insert(onset_start);
                        last_active_frame = Some(idx);
                        state = VadState::Speech;
                        onset_frames = 0;
                    }
                } else {
                    onset_frames = 0;
                }
            }
            VadState::Speech => {
                if rms >= cfg.silence_rms_threshold {
                    last_active_frame = Some(idx);
                } else if cfg.hangover_frames <= 1 {
                    state = VadState::Silence;
                } else {
                    state = VadState::Hangover { quiet_frames: 1 };
                }
            }
            VadState::Hangover { quiet_frames } => {
                if rms >= cfg.silence_rms_threshold {
                    state = VadState::Speech;
                    last_active_frame = Some(idx);
                } else {
                    let next = quiet_frames.saturating_add(1);
                    if next >= cfg.hangover_frames {
                        state = VadState::Silence;
                    } else {
                        state = VadState::Hangover { quiet_frames: next };
                    }
                }
            }
        }
    }

    let first = first_speech_frame?;
    let last = last_active_frame?;
    let start = first.saturating_sub(cfg.pre_roll_frames);
    let end_exclusive = last
        .saturating_add(1)
        .saturating_add(cfg.hangover_frames)
        .min(rms_per_frame.len());
    Some((start, end_exclusive))
}

#[cfg(test)]
#[path = "vad_tests.rs"]
mod tests;
