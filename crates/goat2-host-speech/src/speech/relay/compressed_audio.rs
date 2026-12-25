//! M4A (AAC) and Ogg Opus dictation, decoded in pure Rust to the mono 16 kHz PCM16 the engines take.
//!
//! Nothing a file says about itself is trusted: the type is checked against its first bytes, and the
//! length is counted while decoding. Samples are mixed and resampled as they arrive, so memory stays
//! near the size of the result, which is at most five minutes.
use std::io::Cursor;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use opus_pure::{MAX_PACKET_SAMPLES, OggOpusReader, OggPacket, Trim};
use symphonia::core::codecs::audio::AudioDecoderOptions;
use symphonia::core::codecs::audio::well_known::CODEC_ID_AAC;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, TrackType};
use symphonia::core::io::MediaSourceStream;
use symphonia::core::meta::MetadataOptions;

pub(super) const MAX_COMPRESSED_AUDIO_BYTES: usize = 10 * 1024 * 1024;
pub(super) const OUTPUT_RATE_HZ: u32 = 16_000;
const OPUS_RATE_HZ: i32 = 48_000;
const MAX_SECONDS: usize = 300;
/// Encoders add up to about 0.2 s of silence around a recording. That much is cut, not refused.
const ENCODER_PADDING_MS: usize = 200;
const TIME_LIMIT: Duration = Duration::from_secs(30);
/// Five minutes of the shortest Opus packets (2.5 ms) is 120,000. Empty packets count too.
const MAX_PACKETS: usize = 200_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CompressedKind {
    M4a,
    OggOpus,
}

impl CompressedKind {
    pub(super) fn from_content_type(content_type: &str) -> Option<Self> {
        match content_type {
            "audio/mp4" | "audio/m4a" | "audio/x-m4a" => Some(Self::M4a),
            "audio/ogg" | "audio/opus" => Some(Self::OggOpus),
            _ => None,
        }
    }

    fn matches(self, raw: &[u8]) -> bool {
        match self {
            Self::M4a => raw.get(4..8) == Some(b"ftyp"),
            // The identification header is alone on the first page: 27 bytes, one lacing value, the packet.
            Self::OggOpus => {
                raw.get(..4) == Some(b"OggS")
                    && raw.get(26) == Some(&1)
                    && raw.get(28..36) == Some(b"OpusHead")
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum CompressedAudioError {
    TooLarge,
    TooLong,
    Invalid(&'static str),
    Cancelled,
}

type Decoded<T> = Result<T, CompressedAudioError>;

const DAMAGED: CompressedAudioError =
    CompressedAudioError::Invalid("the audio could not be decoded");

/// Decodes on the calling thread, which must be allowed to block. Returns little-endian mono PCM16.
pub(super) fn decode(raw: Vec<u8>, kind: CompressedKind, cancel: &AtomicBool) -> Decoded<Vec<u8>> {
    if raw.len() > MAX_COMPRESSED_AUDIO_BYTES {
        return Err(CompressedAudioError::TooLarge);
    }
    if !kind.matches(&raw) {
        return Err(CompressedAudioError::Invalid(
            "the audio does not match its content type",
        ));
    }
    let mut budget = Budget::new(cancel);
    let mut out = Output::default();
    match kind {
        CompressedKind::M4a => decode_aac(raw, &mut budget, &mut out)?,
        CompressedKind::OggOpus => decode_opus(&raw, &mut budget, &mut out)?,
    }
    out.finish()
}

/// Bounds the work a file can ask for, whatever its packets hold.
struct Budget<'a> {
    packets: usize,
    started: Instant,
    cancel: &'a AtomicBool,
}

impl<'a> Budget<'a> {
    fn new(cancel: &'a AtomicBool) -> Self {
        Self {
            packets: 0,
            started: Instant::now(),
            cancel,
        }
    }

    fn spend(&mut self) -> Decoded<()> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(CompressedAudioError::Cancelled);
        }
        self.packets += 1;
        if self.packets > MAX_PACKETS || self.started.elapsed() > TIME_LIMIT {
            return Err(CompressedAudioError::Invalid(
                "the audio takes too long to decode",
            ));
        }
        Ok(())
    }
}

/// The first audio track of the file. Other tracks (cover art, chapters) are skipped.
fn decode_aac(raw: Vec<u8>, budget: &mut Budget<'_>, out: &mut Output) -> Decoded<()> {
    let unsupported = CompressedAudioError::Invalid("the file does not contain AAC-LC audio");
    let source = MediaSourceStream::new(Box::new(Cursor::new(raw)), Default::default());
    let mut hint = Hint::new();
    hint.with_extension("m4a");
    let mut format = symphonia::default::get_probe()
        .probe(
            &hint,
            source,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|_| DAMAGED)?;
    let track = format
        .default_track(TrackType::Audio)
        .ok_or(CompressedAudioError::Invalid("the file has no audio"))?;
    let id = track.id;
    let params = track
        .codec_params
        .as_ref()
        .and_then(|params| params.audio())
        .filter(|params| params.codec == CODEC_ID_AAC)
        .ok_or(unsupported)?;
    let mut decoder = symphonia::default::get_codecs()
        .make_audio_decoder(params, &AudioDecoderOptions::default())
        .map_err(|_| unsupported)?;
    let mut samples: Vec<f32> = Vec::new();
    while let Some(packet) = format.next_packet().map_err(|_| DAMAGED)? {
        budget.spend()?;
        if packet.track_id != id {
            continue;
        }
        let buffer = decoder.decode(&packet).map_err(|_| DAMAGED)?;
        let (rate, channels) = (buffer.spec().rate(), buffer.num_planes());
        buffer.copy_to_vec_interleaved(&mut samples);
        out.push(&samples, channels, rate)?;
    }
    Ok(())
}

/// One Opus stream, decoded at its native 48 kHz: at a lower rate the decoder only drops samples, which
/// folds high noise into speech. It applies the header's gain, and the encoder's delay and padding are
/// trimmed.
fn decode_opus(raw: &[u8], budget: &mut Budget<'_>, out: &mut Output) -> Decoded<()> {
    let mut reader = OggOpusReader::new(raw).map_err(|_| DAMAGED)?;
    let head = reader.head().clone();
    let channels = usize::from(head.channel_count);
    if !(1..=2).contains(&channels) {
        return Err(CompressedAudioError::Invalid(
            "only mono and stereo audio is supported",
        ));
    }
    let mut decoder = head.decoder(OPUS_RATE_HZ).map_err(|_| DAMAGED)?;
    let mut trim = Trim::new(&head, OPUS_RATE_HZ, channels).map_err(|_| DAMAGED)?;
    let mut samples = vec![0.0f32; MAX_PACKET_SAMPLES * channels];
    let mut packet = OggPacket::default();
    while reader.read_packet_into(&mut packet).map_err(|_| DAMAGED)? {
        budget.spend()?;
        let count = decoder
            .decode(&packet.data, MAX_PACKET_SAMPLES, &mut samples)
            .map_err(|_| DAMAGED)?;
        let kept = trim.keep(&packet, &samples[..count * channels]);
        out.push(kept, channels, OPUS_RATE_HZ as u32)?;
    }
    Ok(())
}

/// Counts, mixes, resamples and stores. Refuses the first sample past the limit.
#[derive(Default)]
struct Output {
    rate: u32,
    frames: usize,
    mono: Vec<f32>,
    resampler: Option<Resampler>,
    pcm: Vec<u8>,
}

impl Output {
    fn push(&mut self, interleaved: &[f32], channels: usize, rate: u32) -> Decoded<()> {
        if !(1..=2).contains(&channels) {
            return Err(CompressedAudioError::Invalid(
                "only mono and stereo audio is supported",
            ));
        }
        if self.rate == 0 {
            if !(8_000..=96_000).contains(&rate) {
                return Err(CompressedAudioError::Invalid("unsupported sample rate"));
            }
            self.rate = rate;
            self.resampler = (rate != OUTPUT_RATE_HZ).then(|| Resampler::new(rate));
        } else if self.rate != rate {
            return Err(DAMAGED);
        }
        self.frames += interleaved.len() / channels;
        let limit = rate as usize * MAX_SECONDS + rate as usize * ENCODER_PADDING_MS / 1000;
        if self.frames > limit {
            return Err(CompressedAudioError::TooLong);
        }
        self.mono.clear();
        self.mono.extend(
            interleaved
                .chunks_exact(channels)
                .map(|frame| frame.iter().sum::<f32>() / channels as f32),
        );
        match &mut self.resampler {
            Some(resampler) => resampler.push(&self.mono, &mut self.pcm),
            None => self.mono.iter().for_each(|&s| write(s, &mut self.pcm)),
        }
        Ok(())
    }

    fn finish(mut self) -> Decoded<Vec<u8>> {
        if let Some(resampler) = &mut self.resampler {
            resampler.finish(&mut self.pcm);
        }
        self.pcm.truncate(OUTPUT_RATE_HZ as usize * MAX_SECONDS * 2);
        if self.pcm.is_empty() {
            return Err(CompressedAudioError::Invalid("the file has no audio"));
        }
        Ok(self.pcm)
    }
}

fn write(sample: f32, pcm: &mut Vec<u8>) {
    let sample = (sample * 32_767.0).clamp(-32_768.0, 32_767.0) as i16;
    pcm.extend_from_slice(&sample.to_le_bytes());
}

/// A windowed-sinc filter at a rational rate. Its pass band ends below both half rates, so what the
/// output rate cannot hold is removed and does not fold into the speech band.
struct Resampler {
    /// Output step in input samples is down / up.
    up: usize,
    down: usize,
    /// Input samples used on each side of an output sample.
    half: usize,
    /// One filter of 2 * half values per position between two input samples.
    table: Vec<f32>,
    input: Vec<f32>,
    /// Input position of the next output sample, relative to the buffer, in units of 1 / up.
    at: usize,
}

impl Resampler {
    fn new(rate: u32) -> Self {
        fn gcd(a: usize, b: usize) -> usize {
            if b == 0 { a } else { gcd(b, a % b) }
        }
        const ZERO_CROSSINGS: f64 = 12.0;
        let (rate, out) = (rate as usize, OUTPUT_RATE_HZ as usize);
        let common = gcd(rate, out);
        let (up, down) = (out / common, rate / common);
        // Pass band as a share of the input rate, twice over: 1.0 is the input's half rate.
        let band = 0.92 * (out as f64 / rate as f64).min(1.0);
        let half = (ZERO_CROSSINGS / band).ceil() as usize;
        let mut table = Vec::with_capacity(up * half * 2);
        for phase in 0..up {
            let offset = phase as f64 / up as f64;
            let filter: Vec<f64> = (0..half * 2)
                .map(|tap| {
                    let distance = tap as f64 - (half as f64 - 1.0) - offset;
                    let x = std::f64::consts::PI * band * distance;
                    let sinc = if x.abs() < 1e-9 { 1.0 } else { x.sin() / x };
                    let edge = std::f64::consts::PI * distance / half as f64;
                    sinc * (0.5 + 0.5 * edge.cos())
                })
                .collect();
            let gain: f64 = filter.iter().sum();
            table.extend(filter.iter().map(|value| (value / gain) as f32));
        }
        Self {
            up,
            down,
            half,
            table,
            // Silence before the first sample.
            input: vec![0.0; half - 1],
            at: (half - 1) * up,
        }
    }

    fn push(&mut self, samples: &[f32], pcm: &mut Vec<u8>) {
        self.input.extend_from_slice(samples);
        let width = self.half * 2;
        loop {
            let index = self.at / self.up;
            let first = index + 1 - self.half;
            let Some(window) = self.input.get(first..first + width) else {
                break;
            };
            let phase = self.at % self.up;
            let filter = &self.table[phase * width..(phase + 1) * width];
            write(window.iter().zip(filter).map(|(a, b)| a * b).sum(), pcm);
            self.at += self.down;
        }
        let used = (self.at / self.up + 1 - self.half).min(self.input.len());
        self.input.drain(..used);
        self.at -= used * self.up;
    }

    fn finish(&mut self, pcm: &mut Vec<u8>) {
        let silence = vec![0.0; self.half];
        self.push(&silence, pcm);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TONE_M4A: &[u8] = include_bytes!("fixtures/tone-1s.m4a");
    const TONE_OPUS: &[u8] = include_bytes!("fixtures/tone-1s.opus.ogg");
    const LONG_M4A: &[u8] = include_bytes!("fixtures/silence-302s.m4a");
    const LONG_OPUS: &[u8] = include_bytes!("fixtures/silence-302s.opus.ogg");

    fn run(raw: &[u8], kind: CompressedKind) -> Decoded<Vec<i16>> {
        decode(raw.to_vec(), kind, &AtomicBool::new(false)).map(|pcm| {
            pcm.chunks_exact(2)
                .map(|b| i16::from_le_bytes([b[0], b[1]]))
                .collect()
        })
    }

    /// The share of the energy at one frequency (1.0 for a pure tone).
    fn share(samples: &[i16], hz: f64) -> f64 {
        let (mut re, mut im, mut total) = (0.0, 0.0, 0.0);
        for (n, &sample) in samples.iter().enumerate() {
            let angle = std::f64::consts::TAU * hz * n as f64 / f64::from(OUTPUT_RATE_HZ);
            let x = f64::from(sample);
            re += x * angle.cos();
            im += x * angle.sin();
            total += x * x;
        }
        2.0 * (re * re + im * im) / (total * samples.len() as f64)
    }

    #[test]
    fn decodes_m4a_and_ogg_opus_to_the_same_mono_tone() {
        for (raw, kind) in [
            (TONE_M4A, CompressedKind::M4a),
            (TONE_OPUS, CompressedKind::OggOpus),
        ] {
            let samples = run(raw, kind).unwrap();
            assert!(
                (15_900..=17_400).contains(&samples.len()),
                "{kind:?}: {} samples",
                samples.len()
            );
            let middle = &samples[4_000..12_000];
            assert!(share(middle, 440.0) > 0.98, "{kind:?} keeps the tone");
        }
    }

    #[test]
    fn refuses_a_type_that_does_not_match_the_bytes() {
        let wrong = Err(CompressedAudioError::Invalid(
            "the audio does not match its content type",
        ));
        assert_eq!(run(TONE_M4A, CompressedKind::OggOpus), wrong);
        assert_eq!(run(TONE_OPUS, CompressedKind::M4a), wrong);
        for short in [&b""[..], b"OggS", b"\0\0\0\x20ftyp", b"RIFF....WAVE"] {
            for kind in [CompressedKind::M4a, CompressedKind::OggOpus] {
                assert!(matches!(
                    run(short, kind),
                    Err(CompressedAudioError::Invalid(_))
                ));
            }
        }
    }

    #[test]
    fn stops_at_five_minutes_and_ten_megabytes() {
        assert_eq!(
            run(LONG_M4A, CompressedKind::M4a),
            Err(CompressedAudioError::TooLong)
        );
        assert_eq!(
            run(LONG_OPUS, CompressedKind::OggOpus),
            Err(CompressedAudioError::TooLong)
        );
        let mut large = TONE_M4A.to_vec();
        large.resize(MAX_COMPRESSED_AUDIO_BYTES + 1, 0);
        assert_eq!(
            run(&large, CompressedKind::M4a),
            Err(CompressedAudioError::TooLarge)
        );
        // Encoder padding around a full recording is cut. Anything past it is refused.
        let mut out = Output::default();
        let second = vec![0.1; OUTPUT_RATE_HZ as usize];
        for _ in 0..MAX_SECONDS {
            out.push(&second, 1, OUTPUT_RATE_HZ).unwrap();
        }
        out.push(&second[..3_000], 1, OUTPUT_RATE_HZ).unwrap();
        assert_eq!(
            out.push(&second[..1_000], 1, OUTPUT_RATE_HZ),
            Err(CompressedAudioError::TooLong)
        );
        assert_eq!(
            out.finish().unwrap().len(),
            OUTPUT_RATE_HZ as usize * MAX_SECONDS * 2
        );
    }

    #[test]
    fn stops_when_the_request_is_gone() {
        let gone = AtomicBool::new(true);
        assert_eq!(
            decode(TONE_OPUS.to_vec(), CompressedKind::OggOpus, &gone),
            Err(CompressedAudioError::Cancelled)
        );
    }

    #[test]
    fn resampling_keeps_speech_and_removes_what_would_fold_into_it() {
        for rate in [8_000u32, 11_025, 22_050, 44_100, 48_000, 96_000] {
            let tone = |hz: f64| -> Vec<i16> {
                let input: Vec<f32> = (0..rate)
                    .map(|n| {
                        let angle = std::f64::consts::TAU * hz * f64::from(n) / f64::from(rate);
                        (angle.sin() * 0.5) as f32
                    })
                    .collect();
                let mut out = Output::default();
                // Uneven pieces: the seams must not be audible.
                for piece in input.chunks(777) {
                    out.push(piece, 1, rate).unwrap();
                }
                out.finish()
                    .unwrap()
                    .chunks_exact(2)
                    .map(|b| i16::from_le_bytes([b[0], b[1]]))
                    .collect()
            };
            let kept = tone(1_000.0);
            assert!(
                kept.len().abs_diff(OUTPUT_RATE_HZ as usize) <= 32,
                "{rate}: {}",
                kept.len()
            );
            assert!(share(&kept[1_000..15_000], 1_000.0) > 0.999, "{rate}");
            if rate >= 44_100 {
                // 12 kHz cannot exist at 16 kHz. Unfiltered it would return as 4 kHz.
                let folded = tone(12_000.0);
                let peak = folded[1_000..15_000].iter().map(|s| s.unsigned_abs()).max();
                assert!(peak < Some(60), "{rate}: {peak:?}");
            }
        }
    }

    #[test]
    fn damaged_files_are_refused_or_decoded_but_never_panic_or_hang() {
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut random = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as usize
        };
        for (raw, kind) in [
            (TONE_M4A, CompressedKind::M4a),
            (TONE_OPUS, CompressedKind::OggOpus),
        ] {
            for round in 0..400 {
                let mut bad = raw.to_vec();
                if round % 4 == 0 {
                    bad.truncate(random() % raw.len());
                } else {
                    for _ in 0..=random() % 8 {
                        let at = random() % bad.len();
                        bad[at] = random() as u8;
                    }
                }
                let started = Instant::now();
                let _ = run(&bad, kind);
                assert!(started.elapsed() < Duration::from_secs(10));
            }
        }
    }
}
