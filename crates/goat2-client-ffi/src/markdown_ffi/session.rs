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
    FfiMarkdownFrontmatter, FfiMarkdownParseStats, FfiMarkdownSnapshot, FfiMarkdownSpan,
    FfiRichMarkdownBlock, FfiRichMarkdownDocument, FfiRichMarkdownNodeKind, FfiRichMarkdownOptions,
    FfiRichMarkdownText, MAX_MARKDOWN_DOCUMENT_BYTES,
};

struct RichSnapshotCache {
    options: FfiRichMarkdownOptions,
    frontmatter_settled: bool,
    frontmatter: Option<FfiMarkdownFrontmatter>,
    settled_byte_end: usize,
    settled_utf16_end: u64,
    settled_blocks: Vec<FfiRichMarkdownBlock>,
    settled_next_id: u64,
    cached_revision: Option<u64>,
    cached_doc: Option<FfiRichMarkdownDocument>,
    #[cfg(test)]
    tail_bytes_parsed: usize,
}

impl RichSnapshotCache {
    fn new(options: FfiRichMarkdownOptions) -> Self {
        Self {
            options,
            frontmatter_settled: false,
            frontmatter: None,
            settled_byte_end: 0,
            settled_utf16_end: 0,
            settled_blocks: Vec::new(),
            settled_next_id: 1,
            cached_revision: None,
            cached_doc: None,
            #[cfg(test)]
            tail_bytes_parsed: 0,
        }
    }
}

fn options_eq(a: &FfiRichMarkdownOptions, b: &FfiRichMarkdownOptions) -> bool {
    a.mask_frontmatter == b.mask_frontmatter
        && a.enable_details == b.enable_details
        && a.enable_math == b.enable_math
        && a.enable_github_alerts == b.enable_github_alerts
}

fn utf16_units(s: &str) -> u64 {
    s.encode_utf16().count() as u64
}

fn shift_span(span: &mut FfiMarkdownSpan, byte_off: u64, utf16_off: u64) {
    span.byte_start = span.byte_start.saturating_add(byte_off);
    span.byte_end = span.byte_end.saturating_add(byte_off);
    span.utf16_start = span.utf16_start.saturating_add(utf16_off);
    span.utf16_end = span.utf16_end.saturating_add(utf16_off);
}

fn shift_rich_text(text: &mut FfiRichMarkdownText, byte_off: u64, utf16_off: u64) {
    for run in &mut text.runs {
        shift_span(&mut run.source, byte_off, utf16_off);
    }
    for link in &mut text.links {
        shift_span(&mut link.source, byte_off, utf16_off);
    }
    for m in &mut text.math_ranges {
        shift_span(&mut m.source, byte_off, utf16_off);
    }
}

fn shift_rich_block(block: &mut FfiRichMarkdownBlock, id_off: u64, byte_off: u64, utf16_off: u64) {
    block.id = block.id.saturating_add(id_off);
    shift_span(&mut block.span, byte_off, utf16_off);
    for node in &mut block.nodes {
        shift_span(&mut node.span, byte_off, utf16_off);
        match &mut node.kind {
            FfiRichMarkdownNodeKind::Paragraph { text }
            | FfiRichMarkdownNodeKind::Heading { text, .. } => {
                shift_rich_text(text, byte_off, utf16_off);
            }
            FfiRichMarkdownNodeKind::ListItem { task: Some(task) } => {
                shift_span(&mut task.marker_span, byte_off, utf16_off);
            }
            FfiRichMarkdownNodeKind::Table { header, rows, .. } => {
                for cell in header {
                    shift_span(&mut cell.span, byte_off, utf16_off);
                    shift_rich_text(&mut cell.text, byte_off, utf16_off);
                }
                for row in rows {
                    for cell in &mut row.cells {
                        shift_span(&mut cell.span, byte_off, utf16_off);
                        shift_rich_text(&mut cell.text, byte_off, utf16_off);
                    }
                }
            }
            FfiRichMarkdownNodeKind::Details {
                summary_text: Some(text),
                ..
            } => {
                shift_rich_text(text, byte_off, utf16_off);
            }
            _ => {}
        }
    }
}

fn match_opening_fence(line: &[u8]) -> Option<(u8, usize)> {
    let lead = line.iter().take_while(|&&b| b == b' ').count();
    if lead > 3 {
        return None;
    }
    let rest = &line[lead..];
    let first = *rest.first()?;
    if first != b'`' && first != b'~' {
        return None;
    }
    let count = rest.iter().take_while(|&&b| b == first).count();
    if count < 3 {
        return None;
    }
    if first == b'`' && rest[count..].contains(&b'`') {
        return None;
    }
    Some((first, count))
}

fn is_closing_fence(line: &[u8], fence_char: u8, min_len: usize) -> bool {
    let lead = line.iter().take_while(|&&b| b == b' ').count();
    if lead > 3 {
        return false;
    }
    let rest = &line[lead..];
    let count = rest.iter().take_while(|&&b| b == fence_char).count();
    if count < min_len {
        return false;
    }
    rest[count..].iter().all(|&b| b == b' ' || b == b'\t')
}

fn trim_end_spaces_tabs(mut bytes: &[u8]) -> &[u8] {
    while let Some(&last) = bytes.last() {
        if last == b' ' || last == b'\t' {
            bytes = &bytes[..bytes.len() - 1];
        } else {
            break;
        }
    }
    bytes
}

fn unescaped_delim_at(bytes: &[u8], pos: usize) -> bool {
    let mut slashes = 0usize;
    let mut i = pos;
    while i > 0 && bytes[i - 1] == b'\\' {
        slashes += 1;
        i -= 1;
    }
    slashes.is_multiple_of(2)
}

fn contains_unescaped(bytes: &[u8], delim: &[u8; 2]) -> bool {
    if bytes.len() < 2 {
        return false;
    }
    for i in 0..=bytes.len() - 2 {
        if &bytes[i..i + 2] == delim && unescaped_delim_at(bytes, i) {
            return true;
        }
    }
    false
}

/// Checks if leading YAML frontmatter is permanently settled (either disabled, impossible from
/// line 1, or closed with a trailing `\n` so later appends cannot invalidate the closing line).
fn settle_frontmatter(
    source: &str,
    mask_frontmatter: bool,
) -> Option<(Option<FfiMarkdownFrontmatter>, usize)> {
    if !mask_frontmatter {
        return Some((None, 0));
    }
    let bytes = source.as_bytes();
    let start = if source.starts_with('\u{FEFF}') {
        '\u{FEFF}'.len_utf8()
    } else {
        0
    };
    if start >= bytes.len() {
        return None;
    }
    // Need a complete first line (ending in `\n`, or `\r` followed by another byte) to decide.
    let mut i = start;
    while i < bytes.len() && bytes[i] != b'\n' && bytes[i] != b'\r' {
        i += 1;
    }
    if i >= bytes.len() {
        return None;
    }
    if bytes[i] == b'\r' && i + 1 >= bytes.len() {
        return None;
    }
    let first_line = &bytes[start..i];
    let looks_like_opener =
        first_line.starts_with(b"---") && first_line[3..].iter().all(|&b| b == b' ' || b == b'\t');
    if !looks_like_opener {
        return Some((None, 0));
    }
    // Wait until a closing delimiter is followed by `\n` (not at EOF where `"x"` would break it).
    let fm = goat2_client_markdown::find_frontmatter(source)?;
    let block_end = fm.span.byte_end as usize;
    let body_start =
        if bytes.get(block_end) == Some(&b'\r') && bytes.get(block_end + 1) == Some(&b'\n') {
            block_end + 2
        } else if bytes.get(block_end) == Some(&b'\n') {
            block_end + 1
        } else {
            return None;
        };
    Some((Some((&fm).into()), body_start))
}

/// Computes line-start byte offsets inside `tail` where splitting `tail` is guaranteed not to
fn line_is_unclosed_math_opener(lb: &[u8]) -> bool {
    let lead = lb.iter().take_while(|&&b| b == b' ').count();
    if lead > 3 {
        return false;
    }
    let rest = trim_end_spaces_tabs(&lb[lead..]);
    if let Some(after) = rest.strip_prefix(b"$$") {
        !contains_unescaped(after, b"$$")
    } else if let Some(after) = rest.strip_prefix(b"\\[") {
        !contains_unescaped(after, b"\\]")
    } else {
        false
    }
}

fn trim_start_spaces_tabs(mut bytes: &[u8]) -> &[u8] {
    while let Some(&first) = bytes.first() {
        if first == b' ' || first == b'\t' {
            bytes = &bytes[1..];
        } else {
            break;
        }
    }
    bytes
}

fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

/// Returns byte offsets in `tail` that begin a new line (`tail[pos - 1] == b'\n'`) and do NOT
/// cross an open fenced code block, an unclosed line-start HTML comment, or an unmatched
/// display-math opener (`$$` / `\[`).
///
/// Closed top-level `<details>` and `MathBlock` ranges from `tail_blocks` are already matched and
/// isolated by `details::split_details` / `math::split_display_math`, so they are jumped over
/// cleanly (preventing false-positive `<details>`/`<!--` text in prose or inline code from
/// blinding math tracking, and preventing empty `$$\n\n$$` pairs from prematurely clearing
/// unclosed-opener state).
fn safe_split_line_starts(
    tail: &str,
    tail_blocks: &[FfiRichMarkdownBlock],
    enable_details: bool,
    enable_math: bool,
) -> std::collections::HashSet<usize> {
    let mut safe = std::collections::HashSet::new();
    let bytes = tail.as_bytes();
    let opaque_ranges: Vec<(usize, usize)> = tail_blocks
        .iter()
        .filter_map(|b| {
            let root = b.nodes.first()?;
            let is_closed_opaque = matches!(
                root.kind,
                FfiRichMarkdownNodeKind::Details { closed: true, .. }
                    | FfiRichMarkdownNodeKind::MathBlock { closed: true, .. }
            );
            is_closed_opaque.then_some((b.span.byte_start as usize, b.span.byte_end as usize))
        })
        .collect();
    let mut opaque_idx = 0usize;
    let mut pos = 0usize;
    let mut active_fence: Option<(u8, usize)> = None;
    let mut in_html_comment = false;
    let mut unclosed_math_opener = false;

    while pos < bytes.len() {
        if pos > 0
            && bytes[pos - 1] == b'\n'
            && active_fence.is_none()
            && !in_html_comment
            && !unclosed_math_opener
        {
            safe.insert(pos);
        }
        let mut line_end = pos;
        while line_end < bytes.len() && bytes[line_end] != b'\n' && bytes[line_end] != b'\r' {
            line_end += 1;
        }
        let next_pos = if line_end >= bytes.len() {
            bytes.len()
        } else if bytes[line_end] == b'\r' && bytes.get(line_end + 1) == Some(&b'\n') {
            line_end + 2
        } else {
            line_end + 1
        };

        while opaque_idx < opaque_ranges.len() && opaque_ranges[opaque_idx].1 <= pos {
            opaque_idx += 1;
        }
        if let Some(&(start, end)) = opaque_ranges.get(opaque_idx)
            && active_fence.is_none()
            && !in_html_comment
            && start < next_pos
            && end > pos
        {
            let mut jump = end.min(bytes.len());
            while jump < bytes.len() && bytes[jump] != b'\n' && bytes[jump] != b'\r' {
                jump += 1;
            }
            pos = if jump >= bytes.len() {
                bytes.len()
            } else if bytes[jump] == b'\r' && bytes.get(jump + 1) == Some(&b'\n') {
                jump + 2
            } else {
                jump + 1
            };
            continue;
        }

        let lb = &bytes[pos..line_end];

        if let Some((fc, flen)) = active_fence {
            if is_closing_fence(lb, fc, flen) {
                active_fence = None;
            }
        } else if let Some(fence) = match_opening_fence(lb) {
            active_fence = Some(fence);
            // Per `math::split_display_math`, a fenced code block prevents any earlier unclosed
            // `$$` / `\[` opener from matching past it.
            unclosed_math_opener = false;
        } else {
            if enable_details {
                if in_html_comment {
                    if contains_subslice(lb, b"-->") {
                        in_html_comment = false;
                    }
                } else {
                    let trimmed = trim_start_spaces_tabs(lb);
                    if let Some(after) = trimmed.strip_prefix(b"<!--")
                        && !contains_subslice(after, b"-->")
                    {
                        in_html_comment = true;
                    }
                }
            }
            // Track unmatched display-math openers independently of HTML comments because
            // `math::split_display_math` runs on every `DetailSegment::Markdown`. Any matched
            // `MathBlock` was already skipped above, so any `$$` / `\[` opener line seen here
            // is currently unmatched and could retroactively absorb future lines until closed
            // or blocked by a fenced code block.
            if enable_math && line_is_unclosed_math_opener(lb) {
                unclosed_math_opener = true;
            }
        }
        pos = next_pos;
    }
    safe
}

fn block_has_unclosed_container(block: &FfiRichMarkdownBlock) -> bool {
    block.nodes.iter().any(|n| {
        matches!(
            n.kind,
            FfiRichMarkdownNodeKind::Details { closed: false, .. }
                | FfiRichMarkdownNodeKind::MathBlock { closed: false, .. }
                | FfiRichMarkdownNodeKind::CodeBlock {
                    fenced: true,
                    fence_closed: false,
                    ..
                }
        )
    })
}

fn line_start_of(s: &str, byte_offset: usize) -> usize {
    let bytes = s.as_bytes();
    let mut i = byte_offset.min(bytes.len());
    while i > 0 && bytes[i - 1] != b'\n' {
        i -= 1;
    }
    i
}

struct SessionState {
    stream: MarkdownStream,
    revision: u64,
    max_bytes: u64,
    /// Cached FFI representations of committed immutable blocks (exact prefix matching
    /// `stream.closed_blocks()`). Never reconverted unless `reset()` or post-finish reset occurs.
    committed_cache: Vec<FfiMarkdownBlock>,
    /// Cached FFI representations of the current open tail blocks.
    tail_cache: Vec<FfiMarkdownBlock>,
    /// Incremental settled-prefix cache for `rich_snapshot` (eliminates O(N^2) reparsing during
    /// streaming while preserving exact AST equality with `parse_rich_with_options`).
    rich_cache: Option<RichSnapshotCache>,
}

impl SessionState {
    fn new(max_bytes: u64) -> Self {
        Self {
            stream: MarkdownStream::new(),
            revision: 0,
            max_bytes,
            committed_cache: Vec::new(),
            tail_cache: Vec::new(),
            rich_cache: None,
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
                    self.rich_cache = None;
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

    fn build_rich_snapshot(&mut self, options: FfiRichMarkdownOptions) -> FfiRichMarkdownDocument {
        let source = self.stream.source();
        let revision = self.revision;
        let reset_cache = match &self.rich_cache {
            Some(c) => !options_eq(&c.options, &options) || source.len() < c.settled_byte_end,
            None => true,
        };
        if reset_cache {
            self.rich_cache = Some(RichSnapshotCache::new(options));
        }
        let cache = self
            .rich_cache
            .get_or_insert_with(|| RichSnapshotCache::new(options));
        if cache.cached_revision == Some(revision)
            && let Some(doc) = &cache.cached_doc
        {
            return doc.clone();
        }

        if !cache.frontmatter_settled {
            if let Some((fm, body_start)) = settle_frontmatter(source, options.mask_frontmatter) {
                cache.frontmatter_settled = true;
                cache.frontmatter = fm;
                cache.settled_byte_end = body_start;
                cache.settled_utf16_end = utf16_units(&source[..body_start]);
            } else {
                #[cfg(test)]
                {
                    cache.tail_bytes_parsed = cache.tail_bytes_parsed.saturating_add(source.len());
                }
                let raw_doc =
                    goat2_client_markdown::parse_rich_with_options(source, options.into());
                let doc = convert_rich_document(&raw_doc);
                cache.cached_revision = Some(revision);
                cache.cached_doc = Some(doc.clone());
                return doc;
            }
        }

        let tail = &source[cache.settled_byte_end..];
        #[cfg(test)]
        {
            cache.tail_bytes_parsed = cache.tail_bytes_parsed.saturating_add(tail.len());
        }
        let mut tail_opts: goat2_client_markdown::RichParseOptions = options.into();
        tail_opts.mask_frontmatter = false;
        let tail_doc = goat2_client_markdown::parse_rich_with_options(tail, tail_opts);
        let mut tail_ffi_blocks = convert_rich_document(&tail_doc).blocks;

        // Promote a prefix of tail blocks whose boundary is guaranteed immutable under future appends.
        let mut settle_count = 0usize;
        let mut settle_rel_end = 0usize;
        if tail_ffi_blocks.len() >= 2 && !tail.ends_with('\r') {
            let safe_starts = safe_split_line_starts(
                tail,
                &tail_ffi_blocks,
                options.enable_details,
                options.enable_math,
            );
            for k in (1..tail_ffi_blocks.len()).rev() {
                let next_start = tail_ffi_blocks[k].span.byte_start as usize;
                // Require the subsequent block's first line to be complete (`\n` seen).
                if !tail.get(next_start..).is_some_and(|s| s.contains('\n')) {
                    continue;
                }
                let split = line_start_of(tail, next_start);
                let prev_end = tail_ffi_blocks[k - 1].span.byte_end as usize;
                if split == 0 || prev_end > split || !safe_starts.contains(&split) {
                    continue;
                }
                if tail_ffi_blocks[..k]
                    .iter()
                    .any(block_has_unclosed_container)
                {
                    continue;
                }
                settle_count = k;
                settle_rel_end = split;
                break;
            }
        }

        let id_off = cache.settled_next_id.saturating_sub(1);
        let byte_off = cache.settled_byte_end as u64;
        let utf16_off = cache.settled_utf16_end;
        for block in &mut tail_ffi_blocks {
            shift_rich_block(block, id_off, byte_off, utf16_off);
        }

        if settle_count > 0 {
            let remaining = tail_ffi_blocks.split_off(settle_count);
            cache.settled_blocks.extend(tail_ffi_blocks);
            cache.settled_next_id = cache.settled_next_id.saturating_add(settle_count as u64);
            cache.settled_byte_end = cache.settled_byte_end.saturating_add(settle_rel_end);
            cache.settled_utf16_end = cache
                .settled_utf16_end
                .saturating_add(utf16_units(&tail[..settle_rel_end]));
            tail_ffi_blocks = remaining;
        }

        let mut blocks = Vec::with_capacity(cache.settled_blocks.len() + tail_ffi_blocks.len());
        blocks.extend(cache.settled_blocks.iter().cloned());
        blocks.extend(tail_ffi_blocks);

        let doc = FfiRichMarkdownDocument {
            frontmatter: cache.frontmatter.clone(),
            blocks,
        };
        cache.cached_revision = Some(revision);
        cache.cached_doc = Some(doc.clone());
        doc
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
            s.rich_cache = None;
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

    /// Test probe: total tail bytes parsed by `rich_snapshot` across all calls on this session.
    #[cfg(test)]
    pub(crate) fn rich_snapshot_tail_bytes_parsed(&self) -> usize {
        self.with_guard(|s| Ok(s.rich_cache.as_ref().map_or(0, |c| c.tail_bytes_parsed)))
            .unwrap_or(0)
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
            s.rich_cache = None;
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
        self.with_guard(|s| Ok(s.build_rich_snapshot(options)))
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
