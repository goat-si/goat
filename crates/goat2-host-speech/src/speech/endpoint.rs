//! Live turn boundaries. Classify only accepted previews, once per update.
use super::{EnergyVad, VadChunkSummary, VadConfig, transcript_guard::guard};

const UNFINISHED: &[&str] = &[
    "고", "는데", "은데", "면서", "지만", "서", "니까", "면", "거나", "다가", "도록", "려고", "은",
    "는", "이", "가", "을", "를", "에", "에서", "으로", "로", "와", "과", "하고", "랑", "의", "도",
];
const FINAL: &[&str] = &["다", "요", "죠", "까", "니다", "네", "지"];
const MAX_SILENCE_MS: u32 = 2000;

const TRAILING_WORDS: &[&str] = &[
    "and", "but", "so", "or", "because", "the", "a", "to", "of", "with", "um", "uh",
];
const REPLIES: &[&str] = &["네", "응", "아니", "어", "yes", "no", "yeah", "okay"];

#[derive(Default)]
enum Ending {
    #[default]
    Unknown,
    Unfinished,
    Reply,
    Other {
        brief: bool,
        complete: bool,
    },
}

impl Ending {
    fn classify(preview: &str) -> Self {
        let text =
            preview.trim_end_matches(|c: char| c.is_whitespace() || "\"'”’»)]}」』".contains(c));
        let words = text.trim_matches(|c: char| !c.is_alphanumeric());
        let Some(last) = words.split_whitespace().next_back() else {
            return Self::Unknown;
        };
        let lower = last.to_ascii_lowercase();
        let punctuated = text.ends_with(['.', '?', '!', '。', '？', '！']);
        if text.ends_with([',', '，', '、', '…']) || text.ends_with("...") {
            return Self::Unfinished;
        }
        // Only exempt the exact standalone answer. A longer phrase ending in
        // the same syllables may still be a connective or a particle.
        let standalone = matches!(words, "사과" | "보고서" | "여기서");
        if !punctuated
            && !standalone
            && (UNFINISHED.iter().any(|suffix| last.ends_with(suffix))
                || TRAILING_WORDS.contains(&lower.as_str()))
        {
            return Self::Unfinished;
        }
        if words == last && REPLIES.contains(&lower.as_str()) {
            return Self::Reply;
        }
        Self::Other {
            brief: words.split_whitespace().nth(2).is_none(),
            complete: punctuated || FINAL.iter().any(|suffix| last.ends_with(suffix)),
        }
    }

    fn silence_ms(&self, voiced_ms: u32) -> u32 {
        let ms = match self {
            Self::Unfinished => 1400,
            Self::Reply => 550,
            Self::Other { brief: true, .. } if voiced_ms < 700 => 550,
            Self::Other { complete: true, .. } => 650,
            _ => 800,
        };
        ms.min(MAX_SILENCE_MS)
    }
}

pub(super) fn live_vad(sample_rate_hz: u32) -> EnergyVad {
    EnergyVad::new(VadConfig {
        adaptive_noise_floor: true,
        ..VadConfig::for_sample_rate(sample_rate_hz)
    })
}

/// Keep the current preview's timing decisions, without retaining transcript text.
/// Neither pre-roll nor quiet hangover frames count towards the duration.
#[derive(Default)]
pub(super) struct LiveTurn {
    voiced_ms: u32,
    ending: Ending,
}

impl LiveTurn {
    pub(super) fn push(&mut self, vad: &mut EnergyVad, pcm: &[u8]) -> VadChunkSummary {
        vad.set_hangover_ms(self.ending.silence_ms(self.voiced_ms));
        let chunk = vad.push_pcm16_with_options(pcm, true);
        self.voiced_ms = self.voiced_ms.saturating_add(
            chunk
                .voiced_frames
                .saturating_mul(vad.config().frame_duration_ms),
        );
        chunk
    }

    pub(super) fn restart_with(&mut self, vad: &EnergyVad, chunk: &VadChunkSummary) {
        self.ending = Ending::Unknown;
        self.voiced_ms = chunk
            .voiced_frames
            .saturating_mul(vad.config().frame_duration_ms);
    }

    pub(super) fn preview(&mut self, text: &str) -> Option<String> {
        let clean = guard(text, self.voiced_ms)?;
        self.ending = Ending::classify(&clean);
        Some(clean)
    }

    pub(super) fn finish(self, text: &str) -> Option<String> {
        guard(text, self.voiced_ms)
    }
}

#[cfg(test)]
#[path = "endpoint_tests.rs"]
mod tests;
