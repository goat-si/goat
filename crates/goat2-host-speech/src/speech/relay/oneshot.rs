//! One-shot PCM16 transcription for callers outside the WebSocket relay, plus WAV parsing.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

use crate::speech::{SPEECH_PCM_BACKPRESSURE_MAX_BYTES, SpeechService, SpeechSessionConfig};

use super::session::{ConsumerStop, finish_with_fallback, transcribe_with_fallback};
use super::{MAX_SAMPLE_RATE_HZ, MIN_SAMPLE_RATE_HZ, wait_opt_true, wait_true};

/// Errors returned by [`transcribe_pcm16_oneshot`].
#[derive(Debug)]
pub enum OneshotTranscribeError {
    Cancelled,
    Failed(String),
}

/// Validates a mono 16-bit PCM RIFF/WAVE payload and returns `(sample_rate_hz, pcm16_data)`.
pub fn parse_pcm16_wav(bytes: &[u8]) -> Result<(u32, &[u8]), &'static str> {
    if bytes.len() <= 44 {
        return Err("WAV payload is shorter than the 44-byte RIFF header.");
    }
    if &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err("WAV payload is missing the RIFF/WAVE header.");
    }
    let riff_size = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let limit = riff_size
        .checked_add(8)
        .ok_or("RIFF chunk size overflow.")?;
    if riff_size < 36 || limit > bytes.len() {
        return Err("RIFF chunk size exceeds WAV buffer bounds.");
    }

    let mut sample_rate_hz: Option<u32> = None;
    let mut pcm_data: Option<&[u8]> = None;
    let mut offset = 12usize;

    while offset + 8 <= limit {
        let chunk_id = &bytes[offset..offset + 4];
        let chunk_size = u32::from_le_bytes([
            bytes[offset + 4],
            bytes[offset + 5],
            bytes[offset + 6],
            bytes[offset + 7],
        ]) as usize;
        let data_start = offset + 8;
        let data_end = data_start
            .checked_add(chunk_size)
            .ok_or("WAV chunk size overflow.")?;
        let next_offset = data_end
            .checked_add(chunk_size % 2)
            .ok_or("WAV chunk offset overflow.")?;
        if data_end > limit {
            return Err("WAV chunk exceeds RIFF bounds.");
        }

        if chunk_id == b"fmt " {
            if chunk_size < 16 {
                return Err("WAV fmt chunk is smaller than 16 bytes.");
            }
            let fmt = &bytes[data_start..data_end];
            let audio_format = u16::from_le_bytes([fmt[0], fmt[1]]);
            let num_channels = u16::from_le_bytes([fmt[2], fmt[3]]);
            let sample_rate = u32::from_le_bytes([fmt[4], fmt[5], fmt[6], fmt[7]]);
            let byte_rate = u32::from_le_bytes([fmt[8], fmt[9], fmt[10], fmt[11]]);
            let block_align = u16::from_le_bytes([fmt[12], fmt[13]]);
            let bits_per_sample = u16::from_le_bytes([fmt[14], fmt[15]]);
            if audio_format != 1 {
                return Err("WAV audioFormat must be linear PCM (1).");
            }
            if num_channels != 1 {
                return Err("WAV audio must be mono (1 channel).");
            }
            if !(MIN_SAMPLE_RATE_HZ..=MAX_SAMPLE_RATE_HZ).contains(&sample_rate) {
                return Err("WAV sampleRateHz must be between 8000 and 48000 Hz.");
            }
            if bits_per_sample != 16 || block_align != 2 || byte_rate != sample_rate * 2 {
                return Err("WAV format must be 16-bit mono PCM.");
            }
            sample_rate_hz = Some(sample_rate);
        } else if chunk_id == b"data" {
            pcm_data = Some(&bytes[data_start..data_end]);
            break;
        }

        if next_offset > limit {
            break;
        }
        offset = next_offset;
    }

    let rate = sample_rate_hz.ok_or("WAV payload is missing a valid fmt chunk.")?;
    let data = pcm_data.ok_or("WAV payload is missing a data chunk.")?;
    if data.is_empty() || data.len() % 2 != 0 {
        return Err("WAV data chunk must contain a positive, even number of PCM16 bytes.");
    }
    Ok((rate, data))
}

struct AbortOnDrop(tokio::task::JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

struct CancelSessionOnDrop {
    service: Arc<SpeechService>,
    session_id: String,
    armed: bool,
}

impl CancelSessionOnDrop {
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for CancelSessionOnDrop {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        let service = self.service.clone();
        let session_id = std::mem::take(&mut self.session_id);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                if let Some(backend) = service.current_backend() {
                    backend.cancel_session(&session_id).await;
                }
            });
        }
    }
}

/// Runs a one-shot HTTP transcription over a registered [`SpeechService`] session, chunking
/// PCM16 payloads and applying the same GPU-to-CPU fallback and cancellation semantics as
/// `/ws/speech/{session_id}`.
pub async fn transcribe_pcm16_oneshot(
    service: &Arc<SpeechService>,
    session_id: &str,
    config: &SpeechSessionConfig,
    pcm16: &[u8],
    extra_cancel: Option<watch::Receiver<bool>>,
) -> Result<String, OneshotTranscribeError> {
    let Some(backend) = service.current_backend() else {
        return Err(OneshotTranscribeError::Failed(
            "speech transcription backend is not available".to_owned(),
        ));
    };
    if backend.supports_direct_oneshot() {
        let mut shutdown = service.subscribe_shutdown();
        let mut extra = extra_cancel;
        return tokio::select! {
            () = wait_true(&mut shutdown) => Err(OneshotTranscribeError::Cancelled),
            () = wait_opt_true(&mut extra) => Err(OneshotTranscribeError::Cancelled),
            result = tokio::time::timeout(Duration::from_secs(120), backend.transcribe_oneshot(config, pcm16)) => match result {
                Ok(Ok(text)) => Ok(text),
                Ok(Err(error)) => Err(OneshotTranscribeError::Failed(error.to_string())),
                Err(_) => Err(OneshotTranscribeError::Failed("Speech transcription timed out.".into())),
            }
        };
    }
    let (cancel_tx, mut cancel_rx) = watch::channel(false);
    let mut shutdown_rx = service.subscribe_shutdown();
    let mut extra_rx = extra_cancel;
    let _cancel_bridge_guard = AbortOnDrop(tokio::spawn(async move {
        tokio::select! {
            biased;
            () = wait_true(&mut shutdown_rx) => {
                let _ = cancel_tx.send(true);
            }
            () = wait_opt_true(&mut extra_rx) => {
                let _ = cancel_tx.send(true);
            }
        }
    }));
    let mut cancel_session_guard = CancelSessionOnDrop {
        service: service.clone(),
        session_id: session_id.to_owned(),
        armed: true,
    };

    let mut total_bytes: u64 = 0;

    for chunk in pcm16.chunks(SPEECH_PCM_BACKPRESSURE_MAX_BYTES) {
        match transcribe_with_fallback(
            service,
            backend.as_ref(),
            session_id,
            config,
            chunk,
            None,
            &mut cancel_rx,
        )
        .await
        {
            Ok(_) => {
                total_bytes = total_bytes.saturating_add(chunk.len() as u64);
            }
            Err(ConsumerStop::Cancelled) => {
                cancel_session_guard.disarm();
                backend.cancel_session(session_id).await;
                return Err(OneshotTranscribeError::Cancelled);
            }
            Err(ConsumerStop::Error(msg)) => {
                cancel_session_guard.disarm();
                backend.cancel_session(session_id).await;
                return Err(OneshotTranscribeError::Failed(msg));
            }
        }
    }

    match finish_with_fallback(
        service,
        backend.as_ref(),
        session_id,
        config,
        total_bytes,
        None,
        &mut cancel_rx,
    )
    .await
    {
        Ok((text, _accel)) => {
            cancel_session_guard.disarm();
            Ok(text)
        }
        Err(ConsumerStop::Cancelled) => {
            cancel_session_guard.disarm();
            backend.cancel_session(session_id).await;
            Err(OneshotTranscribeError::Cancelled)
        }
        Err(ConsumerStop::Error(msg)) => {
            cancel_session_guard.disarm();
            backend.cancel_session(session_id).await;
            Err(OneshotTranscribeError::Failed(msg))
        }
    }
}
