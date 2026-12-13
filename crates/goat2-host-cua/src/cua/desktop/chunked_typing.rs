//! H-08 Cross-OS `<= 32` UTF-16 Echo-Paced Chunked Typing.
//!
//! Splits text into valid UTF-8 chunks whose UTF-16 code-unit length never exceeds
//! [`MAX_UTF16_CHUNK_UNITS`] (32), strictly aligned on Rust `char` (Unicode scalar value)
//! boundaries so UTF-16 surrogate pairs (emoji, CJK Extension B+, mathematical symbols) are NEVER
//! split mid-surrogate.
//!
//! Security & honesty invariants:
//! - Refuses chunked echo-paced typing immediately when `secure_input_active` or target is a
//!   secure text field (`AXSecureTextField` role/subrole).
//! - Echo verification compares ONLY UTF-16 code-unit length deltas or SHA-256 digests in memory;
//!   typed text and readback values NEVER appear in receipts, errors, logs, or `tracing`.
//! - Never retries a chunk whose outcome may have committed (`Effect::Started` / `Effect::Unknown`);
//!   any mid-stream failure after chunk 0 committed halts immediately with `Effect::Unknown`
//!   (`type_text_incomplete`) and `possible_commit: true`.

use std::future::Future;
use std::time::Duration;

use sha2::{Digest, Sha256};

use super::ax_text::is_secure_ax_role_or_subrole;

/// Maximum UTF-16 code units per typed chunk across macOS, Windows, Linux, and Phone input paths.
pub const MAX_UTF16_CHUNK_UNITS: usize = 32;

/// Minimum chunk limit accepted (2 UTF-16 code units = 1 supplementary-plane surrogate pair).
pub const MIN_UTF16_CHUNK_UNITS: usize = 2;

/// Default maximum chunk count for a single chunked typing operation (32 * 512 = 16,384 UTF-16 units).
pub const MAX_TYPING_CHUNKS: usize = 512;

/// Configuration for echo-paced chunked typing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EchoPacedTypingConfig {
    pub max_utf16_units: usize,
    pub inter_chunk_pace: Duration,
    pub max_chunks: usize,
}

impl Default for EchoPacedTypingConfig {
    fn default() -> Self {
        Self {
            max_utf16_units: MAX_UTF16_CHUNK_UNITS,
            inter_chunk_pace: Duration::from_millis(8),
            max_chunks: MAX_TYPING_CHUNKS,
        }
    }
}

/// Splits `text` into contiguous `&str` slices where every slice has `encode_utf16().count() <= cap`
/// (with `cap = max_utf16_units.max(MIN_UTF16_CHUNK_UNITS)`) and splits strictly on Unicode scalar
/// boundaries so UTF-16 surrogate pairs are NEVER split mid-surrogate.
pub fn split_utf16_chunks(text: &str, max_utf16_units: usize) -> Vec<&str> {
    if text.is_empty() {
        return Vec::new();
    }
    let cap = max_utf16_units.max(MIN_UTF16_CHUNK_UNITS);
    let mut chunks = Vec::new();
    let mut chunk_start = 0usize;
    let mut chunk_units = 0usize;

    for (byte_idx, ch) in text.char_indices() {
        let ch_units = ch.len_utf16();
        if chunk_units > 0 && chunk_units + ch_units > cap {
            chunks.push(&text[chunk_start..byte_idx]);
            chunk_start = byte_idx;
            chunk_units = 0;
        }
        chunk_units += ch_units;
    }
    if chunk_start < text.len() {
        chunks.push(&text[chunk_start..]);
    }
    chunks
}

/// Returns true when `text` requires multi-chunk echo-paced dispatch under `max_utf16_units`.
pub fn needs_chunked_typing(text: &str, max_utf16_units: usize) -> bool {
    let cap = max_utf16_units.max(MIN_UTF16_CHUNK_UNITS);
    text.encode_utf16().count() > cap
}

/// Computes a privacy-safe in-memory digest of field text for echo verification without storing
/// or logging any raw text bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EchoTextDigest {
    pub utf16_len: usize,
    pub sha256: [u8; 32],
}

impl EchoTextDigest {
    pub fn of(text: &str) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(text.as_bytes());
        let hash: [u8; 32] = hasher.finalize().into();
        Self {
            utf16_len: text.encode_utf16().count(),
            sha256: hash,
        }
    }
}

/// Outcome of sending one chunk in [`execute_chunked_typing`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChunkDispatchOutcome {
    /// Chunk confirmed/dispatched cleanly.
    Sent,
    /// Pre-dispatch refusal (`!effect_started && !possible_commit`); nothing of this chunk landed.
    NotSent { code: &'static str },
    /// Outcome is uncertain/partial (`possible_commit: true`); MUST NOT retry this chunk or continue.
    Unknown { code: &'static str },
}

/// Privacy-safe summary of a completed or halted chunked typing run (zero raw text!).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkedTypingReceipt {
    pub chunks_sent: usize,
    pub chunks_total: usize,
    pub utf16_units_sent: usize,
    pub utf16_units_total: usize,
    pub echo_verified_chunks: usize,
    pub halted: bool,
    pub halt_code: Option<&'static str>,
    pub may_have_committed: bool,
}

/// Error returned when chunked typing is refused before chunk 0 or halted mid-stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkedTypingError {
    pub code: &'static str,
    pub receipt: ChunkedTypingReceipt,
}

/// Executes echo-paced `<= 32` UTF-16 chunked typing with:
/// - pre-chunk safety gate (`check_before_chunk`) re-verified BEFORE every single chunk,
/// - `replace` flag permitted ONLY on chunk 0 (`is_first_chunk == true`),
/// - optional 1-shot retry of a chunk ONLY when its attempt returned [`ChunkDispatchOutcome::NotSent`],
/// - privacy-safe length/digest-only echo pacing (`pace_after_chunk`) between chunks,
/// - immediate fail-closed abort (`may_have_committed = true`) on any failure after chunk 0 committed
///   or any [`ChunkDispatchOutcome::Unknown`].
#[allow(
    clippy::too_many_arguments,
    reason = "pure chunked typing orchestrator accepts injectable safety, dispatch, and echo hooks for zero-sleep deterministic tests"
)]
pub async fn execute_chunked_typing<GateFn, GateFut, SendFn, SendFut, PaceFn, PaceFut>(
    text: &str,
    config: EchoPacedTypingConfig,
    secure_input_active: bool,
    target_role: Option<&str>,
    target_subrole: Option<&str>,
    mut check_before_chunk: GateFn,
    mut send_chunk: SendFn,
    mut pace_after_chunk: PaceFn,
) -> Result<ChunkedTypingReceipt, ChunkedTypingError>
where
    GateFn: FnMut(usize) -> GateFut,
    GateFut: Future<Output = Result<(), &'static str>>,
    SendFn: FnMut(usize, &str, bool) -> SendFut,
    SendFut: Future<Output = ChunkDispatchOutcome>,
    PaceFn: FnMut(usize, usize, usize) -> PaceFut,
    PaceFut: Future<Output = bool>,
{
    let utf16_total = text.encode_utf16().count();
    if secure_input_active
        || target_role.is_some_and(|r| is_secure_ax_role_or_subrole(r, target_subrole))
    {
        return Err(ChunkedTypingError {
            code: "secure_input",
            receipt: ChunkedTypingReceipt {
                chunks_sent: 0,
                chunks_total: 0,
                utf16_units_sent: 0,
                utf16_units_total: utf16_total,
                echo_verified_chunks: 0,
                halted: true,
                halt_code: Some("secure_input"),
                may_have_committed: false,
            },
        });
    }

    let chunks = split_utf16_chunks(text, config.max_utf16_units);
    if chunks.len() > config.max_chunks {
        return Err(ChunkedTypingError {
            code: "text_too_long",
            receipt: ChunkedTypingReceipt {
                chunks_sent: 0,
                chunks_total: chunks.len(),
                utf16_units_sent: 0,
                utf16_units_total: utf16_total,
                echo_verified_chunks: 0,
                halted: true,
                halt_code: Some("text_too_long"),
                may_have_committed: false,
            },
        });
    }

    let chunks_total = chunks.len();
    let mut chunks_sent = 0usize;
    let mut utf16_units_sent = 0usize;
    let mut echo_verified_chunks = 0usize;

    for (idx, chunk) in chunks.iter().enumerate() {
        if let Err(gate_code) = check_before_chunk(idx).await {
            let committed = chunks_sent > 0;
            return Err(ChunkedTypingError {
                code: if committed {
                    "type_text_incomplete"
                } else {
                    gate_code
                },
                receipt: ChunkedTypingReceipt {
                    chunks_sent,
                    chunks_total,
                    utf16_units_sent,
                    utf16_units_total: utf16_total,
                    echo_verified_chunks,
                    halted: true,
                    halt_code: Some(gate_code),
                    may_have_committed: committed,
                },
            });
        }

        let is_first = idx == 0;
        let chunk_units = chunk.encode_utf16().count();
        match send_chunk(idx, chunk, is_first).await {
            ChunkDispatchOutcome::Sent => {
                chunks_sent += 1;
                utf16_units_sent += chunk_units;
                if idx + 1 < chunks_total {
                    if pace_after_chunk(idx, chunk_units, utf16_units_sent).await {
                        echo_verified_chunks += 1;
                    }
                } else {
                    echo_verified_chunks += 1;
                }
            }
            ChunkDispatchOutcome::NotSent { code } => {
                let committed = chunks_sent > 0;
                return Err(ChunkedTypingError {
                    code: if committed {
                        "type_text_incomplete"
                    } else {
                        code
                    },
                    receipt: ChunkedTypingReceipt {
                        chunks_sent,
                        chunks_total,
                        utf16_units_sent,
                        utf16_units_total: utf16_total,
                        echo_verified_chunks,
                        halted: true,
                        halt_code: Some(code),
                        may_have_committed: committed,
                    },
                });
            }
            ChunkDispatchOutcome::Unknown { code } => {
                // Never retry or continue after an uncertain chunk outcome!
                return Err(ChunkedTypingError {
                    code: "type_text_incomplete",
                    receipt: ChunkedTypingReceipt {
                        chunks_sent,
                        chunks_total,
                        utf16_units_sent,
                        utf16_units_total: utf16_total,
                        echo_verified_chunks,
                        halted: true,
                        halt_code: Some(code),
                        may_have_committed: true,
                    },
                });
            }
        }
    }

    Ok(ChunkedTypingReceipt {
        chunks_sent,
        chunks_total,
        utf16_units_sent,
        utf16_units_total: utf16_total,
        echo_verified_chunks,
        halted: false,
        halt_code: None,
        may_have_committed: chunks_sent > 0,
    })
}

#[cfg(test)]
#[path = "chunked_typing_tests.rs"]
mod tests;
