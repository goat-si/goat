//! Stateful incremental Markdown session (`StreamingMarkdownSession`) for 120Hz native feeds.
//!
//! Tracks a strictly monotonic `revision: u64`, enforces optimistic `base: u64` ordering on every
//! `append_delta(base, chunk)` and `finish(base)` call, and applies patches directly into cached
//! FFI committed/tail vectors so each changed block is converted at most once per delta.

use std::panic::AssertUnwindSafe;
use std::sync::{Arc, Mutex};

use goat2_client_markdown::{BlockPatch, MarkdownStream, PatchBatch};

use super::convert::{convert_block, convert_rich_document};
use super::types::{
    FfiMarkdownBlock, FfiMarkdownBlockPatch, FfiMarkdownDeltaResult, FfiMarkdownError,
    FfiMarkdownParseStats, FfiMarkdownSnapshot, FfiRichMarkdownDocument, FfiRichMarkdownOptions,
    MAX_MARKDOWN_DOCUMENT_BYTES,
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

    /// Converts every changed block in `batch` exactly once, updates `committed_cache` and
    /// `tail_cache` directly from the converted patches, and returns `(did_reset, newly_committed,
    /// ffi_patches)`.
    fn apply_batch_single_pass(
        &mut self,
        batch: &PatchBatch,
    ) -> (bool, Vec<FfiMarkdownBlock>, Vec<FfiMarkdownBlockPatch>) {
        let source = self.stream.source();
        let mut did_reset = false;
        let mut newly_committed = Vec::new();
        let mut ffi_patches = Vec::with_capacity(batch.patches.len());

        // Maintain unified view of committed + tail caches via sequential patch indices so each
        // Block is converted exactly once.
        for patch in &batch.patches {
            match patch {
                BlockPatch::ResetBlocks { blocks } => {
                    did_reset = true;
                    self.committed_cache.clear();
                    self.tail_cache.clear();
                    let converted: Vec<FfiMarkdownBlock> = blocks
                        .iter()
                        .map(|b| convert_block(b, Some(source)))
                        .collect();
                    for b in &converted {
                        if b.closed {
                            self.committed_cache.push(b.clone());
                        } else {
                            self.tail_cache.push(b.clone());
                        }
                    }
                    newly_committed = self.committed_cache.clone();
                    ffi_patches.push(FfiMarkdownBlockPatch::ResetBlocks { blocks: converted });
                }
                BlockPatch::InsertBlock { index, block } => {
                    let ffi_block = convert_block(block, Some(source));
                    let idx = *index as usize;
                    if ffi_block.closed {
                        let pos = idx.min(self.committed_cache.len());
                        self.committed_cache.insert(pos, ffi_block.clone());
                        newly_committed.push(ffi_block.clone());
                    } else {
                        let tail_idx = idx.saturating_sub(self.committed_cache.len());
                        let pos = tail_idx.min(self.tail_cache.len());
                        self.tail_cache.insert(pos, ffi_block.clone());
                    }
                    ffi_patches.push(FfiMarkdownBlockPatch::InsertBlock {
                        index: *index,
                        block: ffi_block,
                    });
                }
                BlockPatch::UpdateTailBlock { index, block } => {
                    let ffi_block = convert_block(block, Some(source));
                    let tail_idx = (*index as usize).saturating_sub(self.committed_cache.len());
                    if let Some(slot) = self.tail_cache.get_mut(tail_idx) {
                        *slot = ffi_block.clone();
                    } else {
                        self.tail_cache.push(ffi_block.clone());
                    }
                    ffi_patches.push(FfiMarkdownBlockPatch::UpdateTailBlock {
                        index: *index,
                        block: ffi_block,
                    });
                }
                BlockPatch::CloseBlock { index, block } => {
                    let ffi_block = convert_block(block, Some(source));
                    let tail_idx = (*index as usize).saturating_sub(self.committed_cache.len());
                    if tail_idx < self.tail_cache.len() {
                        self.tail_cache.remove(tail_idx);
                    }
                    self.committed_cache.push(ffi_block.clone());
                    newly_committed.push(ffi_block.clone());
                    ffi_patches.push(FfiMarkdownBlockPatch::CloseBlock {
                        index: *index,
                        block: ffi_block,
                    });
                }
                BlockPatch::RemoveTailBlock { index, id } => {
                    let tail_idx = (*index as usize).saturating_sub(self.committed_cache.len());
                    if tail_idx < self.tail_cache.len() {
                        self.tail_cache.remove(tail_idx);
                    }
                    ffi_patches.push(FfiMarkdownBlockPatch::RemoveTailBlock {
                        index: *index,
                        id: *id,
                    });
                }
            }
        }

        (did_reset, newly_committed, ffi_patches)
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
    /// Crate-internal atomic append + optional finish under a single session lock (`M1-INT`),
    /// eliminating concurrent `revision()` -> `append_delta()` TOCTOU races.
    pub(crate) fn append_and_maybe_finish(
        &self,
        chunk: &str,
        is_final: bool,
    ) -> Result<(), FfiMarkdownError> {
        self.with_guard(|s| {
            if !chunk.is_empty() {
                let new_total = (s.stream.source().len() as u64)
                    .checked_add(chunk.len() as u64)
                    .ok_or(FfiMarkdownError::InputTooLarge {
                        bytes: u64::MAX,
                        max: s.max_bytes,
                    })?;
                s.check_size(new_total)?;
                let next_rev = s.next_revision()?;
                let batch = s.stream.append(chunk);
                s.revision = next_rev;
                let _ = s.apply_batch_single_pass(&batch);
            }
            if is_final && !s.stream.is_finished() {
                let next_rev = s.next_revision()?;
                let batch = s.stream.finish();
                s.revision = next_rev;
                let _ = s.apply_batch_single_pass(&batch);
            }
            Ok(())
        })
    }

    /// Crate-internal atomic replace + optional finish under a single session lock (`M1-INT`).
    pub(crate) fn reset_and_maybe_finish(
        &self,
        full_text: &str,
        is_final: bool,
    ) -> Result<(), FfiMarkdownError> {
        self.with_guard(|s| {
            s.check_size(full_text.len() as u64)?;
            let next_rev = s.next_revision()?;
            let batch = s.stream.reset(full_text);
            s.revision = next_rev;
            let _ = s.apply_batch_single_pass(&batch);
            if is_final && !s.stream.is_finished() {
                let next_rev = s.next_revision()?;
                let batch = s.stream.finish();
                s.revision = next_rev;
                let _ = s.apply_batch_single_pass(&batch);
            }
            Ok(())
        })
    }

    /// Crate-internal check for whether this session has already been finished.
    pub(crate) fn is_finished(&self) -> Result<bool, FfiMarkdownError> {
        self.with_guard(|s| Ok(s.stream.is_finished()))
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
            let (did_reset, newly_committed, patches) = s.apply_batch_single_pass(&batch);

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
            let (did_reset, newly_committed, patches) = s.apply_batch_single_pass(&batch);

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
            let _ = s.apply_batch_single_pass(&batch);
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

    /// Parses the session's current source text into the unified rich Markdown AST (frontmatter,
    /// `<details>` folds, GitHub alerts, currency-safe display/inline math, task checkboxes with
    /// source byte offsets, backtick-safe bounded GFM tables, CJK emphasis, Hangul-stopping URLs).
    pub fn rich_snapshot(
        &self,
        options: FfiRichMarkdownOptions,
    ) -> Result<FfiRichMarkdownDocument, FfiMarkdownError> {
        self.with_guard(|s| {
            let doc =
                goat2_client_markdown::parse_rich_with_options(s.stream.source(), options.into());
            Ok(convert_rich_document(&doc))
        })
    }
}

/// Default rich Markdown parser options (all parity features enabled).
#[uniffi::export]
pub fn default_rich_markdown_options() -> FfiRichMarkdownOptions {
    FfiRichMarkdownOptions::default()
}

/// One-shot rich Markdown parse into the unified flat block/inline AST shared by Swift and Kotlin.
///
/// Includes CJK-flanking emphasis, Hangul-stopping bare URLs, backtick-safe bounded GFM tables
/// (`32 cols / 200 rows / 2000 cells`), `<details><summary>` folds, currency-safe display & inline
/// LaTeX math, GFM task checkboxes with exact source byte/UTF-16 offsets, GitHub Alerts, YAML
/// frontmatter masking, and strict link/image scheme gating.
#[uniffi::export]
pub fn parse_rich_markdown(text: String) -> Result<FfiRichMarkdownDocument, FfiMarkdownError> {
    parse_rich_markdown_with_options(text, FfiRichMarkdownOptions::default())
}

/// One-shot rich Markdown parse with explicit feature toggles.
#[uniffi::export]
pub fn parse_rich_markdown_with_options(
    text: String,
    options: FfiRichMarkdownOptions,
) -> Result<FfiRichMarkdownDocument, FfiMarkdownError> {
    match std::panic::catch_unwind(AssertUnwindSafe(|| {
        let len = text.len() as u64;
        if len > MAX_MARKDOWN_DOCUMENT_BYTES {
            return Err(FfiMarkdownError::InputTooLarge {
                bytes: len,
                max: MAX_MARKDOWN_DOCUMENT_BYTES,
            });
        }
        let doc = goat2_client_markdown::parse_rich_with_options(&text, options.into());
        Ok(convert_rich_document(&doc))
    })) {
        Ok(result) => result,
        Err(_) => Err(FfiMarkdownError::Internal),
    }
}

/// Masks a leading YAML frontmatter block (`--- ... ---` / `--- ... ...`) with spaces while
/// preserving line breaks and exact UTF-8 byte offsets for task checkbox toggling.
#[uniffi::export]
pub fn mask_markdown_frontmatter(text: String) -> String {
    std::panic::catch_unwind(AssertUnwindSafe(|| {
        goat2_client_markdown::mask_frontmatter(&text)
    }))
    .unwrap_or(text)
}

/// Toggles a GFM task checkbox (`[ ]` / `[x]` / `[X]`) at `marker_byte_offset` in `text`.
/// Returns `text` unchanged if the offset does not point to a valid 3-byte task marker.
#[uniffi::export]
pub fn toggle_markdown_task_checkbox(
    text: String,
    marker_byte_offset: u64,
    checked: bool,
) -> String {
    std::panic::catch_unwind(AssertUnwindSafe(|| {
        let Ok(offset) = usize::try_from(marker_byte_offset) else {
            return text.clone();
        };
        goat2_client_markdown::toggle_task_checkbox(&text, offset, checked)
    }))
    .unwrap_or(text)
}
