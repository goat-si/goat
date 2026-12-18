//! Stateful incremental Markdown session (`StreamingMarkdownSession`) for 120Hz native feeds.
//!
//! Tracks a strictly monotonic `revision: u64`, enforces optimistic `base: u64` ordering on every
//! `append_delta(base, chunk)` and `finish(base)` call, and caches converted FFI records for all
//! committed (closed) blocks so each streaming frame only converts newly closed blocks and the
//! active open tail.

use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex};

use goat2_client_markdown::{BlockPatch, MarkdownStream, PatchBatch};

use super::types::{
    FfiMarkdownBlock, FfiMarkdownBlockPatch, FfiMarkdownDeltaResult, FfiMarkdownError,
    FfiMarkdownParseStats, FfiMarkdownSnapshot, MAX_MARKDOWN_DOCUMENT_BYTES,
};

struct SessionState {
    stream: MarkdownStream,
    revision: u64,
    max_bytes: u64,
    /// Cached FFI representations of committed immutable blocks (exact prefix matching
    /// `stream.closed_blocks()`). Never reconverted unless `reset()` or post-finish reset occurs.
    committed_cache: Vec<FfiMarkdownBlock>,
    /// Cached FFI representations of the current open tail blocks.
    tail_cache: Vec<FfiMarkdownBlock>,
}

impl SessionState {
    fn new(max_bytes: u64) -> Self {
        Self {
            stream: MarkdownStream::new(),
            revision: 0,
            max_bytes,
            committed_cache: Vec::new(),
            tail_cache: Vec::new(),
        }
    }

    fn next_revision(&self) -> Result<u64, FfiMarkdownError> {
        self.revision
            .checked_add(1)
            .ok_or(FfiMarkdownError::RevisionOverflow)
    }

    fn check_base(&self, base: u64) -> Result<(), FfiMarkdownError> {
        if base != self.revision {
            return Err(FfiMarkdownError::RevisionMismatch {
                expected: self.revision,
                got: base,
            });
        }
        Ok(())
    }

    fn check_size(&self, total_bytes: u64) -> Result<(), FfiMarkdownError> {
        if total_bytes > self.max_bytes {
            return Err(FfiMarkdownError::InputTooLarge {
                bytes: total_bytes,
                max: self.max_bytes,
            });
        }
        Ok(())
    }

    fn sync_caches_from_batch(&mut self, batch: &PatchBatch) -> (bool, Vec<FfiMarkdownBlock>) {
        let did_reset = batch
            .patches
            .iter()
            .any(|p| matches!(p, BlockPatch::ResetBlocks { .. }));

        let newly_committed = if did_reset {
            self.committed_cache = self
                .stream
                .closed_blocks()
                .iter()
                .map(FfiMarkdownBlock::from)
                .collect();
            self.committed_cache.clone()
        } else {
            let prev_len = self.committed_cache.len();
            let closed = self.stream.closed_blocks();
            let mut added = Vec::new();
            if closed.len() > prev_len {
                added.reserve(closed.len() - prev_len);
                for block in &closed[prev_len..] {
                    let ffi_block = FfiMarkdownBlock::from(block);
                    self.committed_cache.push(ffi_block.clone());
                    added.push(ffi_block);
                }
            }
            added
        };

        self.tail_cache = self
            .stream
            .tail_blocks()
            .iter()
            .map(FfiMarkdownBlock::from)
            .collect();

        (did_reset, newly_committed)
    }

    fn make_snapshot(&self) -> FfiMarkdownSnapshot {
        FfiMarkdownSnapshot {
            revision: self.revision,
            finished: self.stream.is_finished(),
            committed_blocks: self.committed_cache.clone(),
            tail_blocks: self.tail_cache.clone(),
            stats: self.stream.stats().into(),
        }
    }
}

/// Incremental streaming Markdown session with monotonic `base: u64` revision tracking.
///
/// Safe to share across threads; every exported method is synchronous and catches panics at the
/// FFI boundary.
#[derive(uniffi::Object)]
pub struct StreamingMarkdownSession {
    state: Mutex<SessionState>,
}

impl StreamingMarkdownSession {
    fn with_guard<T>(
        &self,
        f: impl FnOnce(&mut SessionState) -> Result<T, FfiMarkdownError>,
    ) -> Result<T, FfiMarkdownError> {
        match std::panic::catch_unwind(AssertUnwindSafe(|| {
            let mut guard = self.state.lock().map_err(|_| FfiMarkdownError::Poisoned)?;
            f(&mut guard)
        })) {
            Ok(result) => result,
            Err(_) => Err(FfiMarkdownError::Internal),
        }
    }
}

#[uniffi::export]
impl StreamingMarkdownSession {
    /// Creates an empty session with the default 4 MiB document size cap.
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(SessionState::new(MAX_MARKDOWN_DOCUMENT_BYTES)),
        })
    }

    /// Creates an empty session with a custom document size cap (`1..=MAX_MARKDOWN_DOCUMENT_BYTES`).
    #[uniffi::constructor]
    pub fn with_max_bytes(max_bytes: u64) -> Result<Arc<Self>, FfiMarkdownError> {
        if max_bytes == 0 || max_bytes > MAX_MARKDOWN_DOCUMENT_BYTES {
            return Err(FfiMarkdownError::InvalidConfig {
                reason: format!("max_bytes must be 1..={MAX_MARKDOWN_DOCUMENT_BYTES}"),
            });
        }
        Ok(Arc::new(Self {
            state: Mutex::new(SessionState::new(max_bytes)),
        }))
    }

    /// Returns the session's current monotonic revision.
    pub fn revision(&self) -> Result<u64, FfiMarkdownError> {
        self.with_guard(|s| Ok(s.revision))
    }

    /// Appends a streamed chunk if and only if `base` matches the session's current revision.
    ///
    /// Returns only newly committed blocks + active open tail blocks + ordered patches.
    /// An empty chunk validates `base` and returns a no-op delta without advancing `revision`.
    pub fn append_delta(
        &self,
        base: u64,
        chunk: String,
    ) -> Result<FfiMarkdownDeltaResult, FfiMarkdownError> {
        self.with_guard(|s| {
            s.check_base(base)?;
            if chunk.is_empty() {
                return Ok(FfiMarkdownDeltaResult {
                    revision: s.revision,
                    finished: s.stream.is_finished(),
                    did_reset: false,
                    committed_count: s.committed_cache.len() as u64,
                    newly_committed: Vec::new(),
                    tail_blocks: s.tail_cache.clone(),
                    patches: Vec::new(),
                    stats: s.stream.stats().into(),
                });
            }

            let new_total = (s.stream.source().len() as u64)
                .checked_add(chunk.len() as u64)
                .ok_or(FfiMarkdownError::InputTooLarge {
                    bytes: u64::MAX,
                    max: s.max_bytes,
                })?;
            s.check_size(new_total)?;

            let next_rev = s.next_revision()?;
            let batch = s.stream.append(&chunk);
            s.revision = next_rev;
            let (did_reset, newly_committed) = s.sync_caches_from_batch(&batch);
            let patches = batch
                .patches
                .iter()
                .map(FfiMarkdownBlockPatch::from)
                .collect();

            Ok(FfiMarkdownDeltaResult {
                revision: s.revision,
                finished: s.stream.is_finished(),
                did_reset,
                committed_count: s.committed_cache.len() as u64,
                newly_committed,
                tail_blocks: s.tail_cache.clone(),
                patches,
                stats: s.stream.stats().into(),
            })
        })
    }

    /// Marks the streamed message as complete, closing any remaining open tail blocks.
    ///
    /// Enforces `base == current_revision`. Calling `finish` on an already-finished session with
    /// the current `base` is an idempotent no-op.
    pub fn finish(&self, base: u64) -> Result<FfiMarkdownDeltaResult, FfiMarkdownError> {
        self.with_guard(|s| {
            s.check_base(base)?;
            if s.stream.is_finished() {
                return Ok(FfiMarkdownDeltaResult {
                    revision: s.revision,
                    finished: true,
                    did_reset: false,
                    committed_count: s.committed_cache.len() as u64,
                    newly_committed: Vec::new(),
                    tail_blocks: Vec::new(),
                    patches: Vec::new(),
                    stats: s.stream.stats().into(),
                });
            }

            let next_rev = s.next_revision()?;
            let batch = s.stream.finish();
            s.revision = next_rev;
            let (did_reset, newly_committed) = s.sync_caches_from_batch(&batch);
            let patches = batch
                .patches
                .iter()
                .map(FfiMarkdownBlockPatch::from)
                .collect();

            Ok(FfiMarkdownDeltaResult {
                revision: s.revision,
                finished: s.stream.is_finished(),
                did_reset,
                committed_count: s.committed_cache.len() as u64,
                newly_committed,
                tail_blocks: s.tail_cache.clone(),
                patches,
                stats: s.stream.stats().into(),
            })
        })
    }

    /// Replaces the entire session text (e.g. on resync) and monotonically advances `revision`.
    ///
    /// Any in-flight `append_delta` using an older `base` is subsequently rejected.
    pub fn reset(&self, full_text: String) -> Result<FfiMarkdownSnapshot, FfiMarkdownError> {
        self.with_guard(|s| {
            s.check_size(full_text.len() as u64)?;
            let next_rev = s.next_revision()?;
            let batch = s.stream.reset(&full_text);
            s.revision = next_rev;
            let _ = s.sync_caches_from_batch(&batch);
            Ok(s.make_snapshot())
        })
    }

    /// Returns the full current snapshot (committed immutable blocks + active tail) from cache
    /// without reparsing.
    pub fn snapshot(&self) -> Result<FfiMarkdownSnapshot, FfiMarkdownError> {
        self.with_guard(|s| Ok(s.make_snapshot()))
    }

    /// Returns incremental parse statistics for diagnostics and verification.
    pub fn stats(&self) -> Result<FfiMarkdownParseStats, FfiMarkdownError> {
        self.with_guard(|s| Ok(s.stream.stats().into()))
    }
}
