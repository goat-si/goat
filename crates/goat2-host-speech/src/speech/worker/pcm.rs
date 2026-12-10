//! PCM decoding, size bounds and the long-audio split of the speech worker, as the retired TypeScript helper did
//! them (lifted from GOAT 1 apps/server/src/speech/native.ts:9-122 @ 916b5ccc1b2).
use super::{EngineErrorKind, Native};
use base64::Engine as _;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};

pub const MODEL_SAMPLE_RATE_HZ: u32 = 16_000;
const MIN_SAMPLE_RATE_HZ: u32 = 8_000;
const MAX_SAMPLE_RATE_HZ: u32 = 48_000;
/// GOAT 1 native.ts:281: a live chunk is at most 10 s of 16 kHz audio.
pub const MAX_FEED_SAMPLES: usize = MODEL_SAMPLE_RATE_HZ as usize * 10;
/// GOAT 1 native.ts:323: a one-shot recording is at most 300 s.
pub const MAX_TRANSCRIBE_SAMPLES: usize = MODEL_SAMPLE_RATE_HZ as usize * 300;
pub const FEED_SECONDS: u64 = 10;
pub const TRANSCRIBE_SECONDS: u64 = 300;
/// GOAT 1 native.ts:11,80: transcript text stays under 900,000 UTF-16 units.
pub const MAX_TEXT_UNITS: usize = 900_000;
/// No reply line is longer than this (the host reads at most 1 MiB per reply).
pub const MAX_REPLY_BYTES: usize = 1_000_000;
/// Windows shorter than this are not split again.
const MIN_SPLIT_SAMPLES: usize = 4000;
/// 20 ms at 16 kHz: the frame the split point search measures.
const FRAME_SAMPLES: usize = 320;

/// Accepts padded and unpadded base64, as Node's decoder did.
const LENIENT: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

pub fn valid_sample_rate(rate: u32) -> bool {
    (MIN_SAMPLE_RATE_HZ..=MAX_SAMPLE_RATE_HZ).contains(&rate)
}

/// Text length in UTF-16 units, the unit GOAT 1's limits count.
pub fn utf16_len(text: &str) -> usize {
    text.encode_utf16().count()
}

/// Refuses audio longer than max_seconds at its own rate before decoding anything.
pub fn bounded_pcm(
    base64: &str,
    rate: u32,
    max_seconds: u64,
    too_long: &'static str,
) -> Result<Vec<f32>, &'static str> {
    if !valid_sample_rate(rate) {
        return Err("Unsupported sample rate.");
    }
    if base64.len() as u64 > (u64::from(rate) * 2 * max_seconds).div_ceil(3) * 4 {
        return Err(too_long);
    }
    decode_pcm16(base64, rate)
}

/// Little-endian mono PCM16 (base64) to f32 at 16 kHz, resampled linearly (GOAT 1 native.ts:59-69).
pub fn decode_pcm16(base64: &str, rate: u32) -> Result<Vec<f32>, &'static str> {
    if !valid_sample_rate(rate) {
        return Err("Unsupported sample rate.");
    }
    let bytes = LENIENT
        .decode(base64)
        .map_err(|_| "Invalid speech audio length.")?;
    if bytes.is_empty() || bytes.len() % 2 != 0 {
        return Err("Invalid speech audio length.");
    }
    let count = bytes.len() / 2;
    let at = |index: usize| {
        let index = index.min(count - 1) * 2;
        f64::from(i16::from_le_bytes([bytes[index], bytes[index + 1]])) / 32768.0
    };
    if rate == MODEL_SAMPLE_RATE_HZ {
        return Ok((0..count).map(|i| at(i) as f32).collect());
    }
    let ratio = f64::from(rate) / f64::from(MODEL_SAMPLE_RATE_HZ);
    let len = ((count as f64 / ratio).floor() as usize).max(1);
    Ok((0..len)
        .map(|i| {
            let index = i as f64 * ratio;
            let left = index.floor() as usize;
            let (a, b) = (at(left), at(left + 1));
            (a + (b - a) * (index - left as f64)) as f32
        })
        .collect())
}

/// One-shot transcription (GOAT 1 native.ts:71-110): a model with an audio limit gets windows of half that
/// limit, each cut at the quietest 20 ms of its last quarter; a window the model refuses as too long or too
/// wordy is halved until it is 4,000 samples.
pub fn transcribe<N: Native>(
    native: &mut N,
    max_audio_ms: i64,
    pcm: &[f32],
    language: Option<&str>,
) -> Result<String, String> {
    let chunk = if max_audio_ms > 0 {
        usize::try_from(max_audio_ms.saturating_mul(8))
            .unwrap_or(usize::MAX)
            .max(MIN_SPLIT_SAMPLES)
    } else {
        pcm.len()
    };
    let mut texts = Vec::new();
    let mut units = 0usize;
    let mut offset = 0;
    while offset < pcm.len() {
        let mut end = offset.saturating_add(chunk).min(pcm.len());
        if end < pcm.len() {
            let window_end = end;
            let mut quietest = f64::INFINITY;
            let mut start = offset + (chunk as f64 * 0.75).floor() as usize;
            while start + FRAME_SAMPLES <= window_end {
                let energy: f64 = pcm[start..start + FRAME_SAMPLES]
                    .iter()
                    .map(|&s| f64::from(s) * f64::from(s))
                    .sum();
                if energy < quietest {
                    quietest = energy;
                    end = start + FRAME_SAMPLES / 2;
                }
                start += FRAME_SAMPLES;
            }
        }
        run_part(native, &pcm[offset..end], language, &mut texts, &mut units)?;
        offset = end;
    }
    Ok(texts.join(" ").trim().to_owned())
}

fn run_part<N: Native>(
    native: &mut N,
    part: &[f32],
    language: Option<&str>,
    texts: &mut Vec<String>,
    units: &mut usize,
) -> Result<(), String> {
    match native.run(part, language) {
        Ok(text) => {
            *units = units.saturating_add(utf16_len(&text) + 1);
            if *units > MAX_TEXT_UNITS {
                return Err("Speech response is too large.".into());
            }
            texts.push(text);
            Ok(())
        }
        Err(error)
            if matches!(
                error.kind,
                EngineErrorKind::InputTooLong | EngineErrorKind::OutputTruncated
            ) && part.len() > MIN_SPLIT_SAMPLES =>
        {
            let middle = part.len() / 2;
            run_part(native, &part[..middle], language, texts, units)?;
            run_part(native, &part[middle..], language, texts, units)
        }
        Err(error) => Err(error.message),
    }
}
