//! Streaming: feed text as it arrives, drain revisioned block patches once per UI frame.

use crate::block::BlockParser;
use crate::model::Block;
use crate::render::render_block;
use crate::span::Utf16Index;

/// One change to the block list. Apply the patches of a batch in order: each `index` is a position in
/// the list as left by the patches before it. Only the tail (blocks after the last closed one) changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BlockPatch {
    /// Insert `block` at `index` (a new id). The block may already be closed.
    InsertBlock { index: u32, block: Block },
    /// The open block at `index` (same id) has new content.
    UpdateTailBlock { index: u32, block: Block },
    /// The block at `index` (same id) is final: no later patch names it again.
    CloseBlock { index: u32, block: Block },
    /// The open block at `index` is gone (for example a partial `-` that became a heading underline).
    RemoveTailBlock { index: u32, id: u64 },
    /// Replace the whole list (after [MarkdownStream::reset], or new text after [MarkdownStream::finish]).
    ResetBlocks { blocks: Vec<Block> },
}

/// The patches of one drain. `revision` grows by one for every non-empty batch.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PatchBatch {
    pub revision: u64,
    pub patches: Vec<BlockPatch>,
}

/// Work counters: proof that settled text is never parsed again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ParseStats {
    /// Bytes of complete lines given to the block parser; each source byte is counted once.
    pub bytes_fed: u64,
    pub lines_fed: u64,
    /// Closed blocks rendered: exactly one per closed block.
    pub closed_renders: u64,
    /// Open (tail) blocks rendered by drains.
    pub tail_renders: u64,
    /// Source bytes covered by those tail renders.
    pub tail_bytes: u64,
    pub resets: u64,
}

/// An incrementally parsed Markdown message.
///
/// `push` costs O(delta): each complete line is parsed once, and a top-level block is rendered once when
/// it closes. `drain` costs O(open tail): it renders the open blocks (plus the line still arriving) and
/// diffs them against the previous drain. Call `push` per token and `drain` per frame, or `append` for
/// both.
#[derive(Debug)]
pub struct MarkdownStream {
    source: String,
    utf16: Utf16Index,
    parser: BlockParser,
    /// Bytes consumed as complete lines.
    fed: usize,
    /// No line ending in `[fed, scan)`.
    scan: usize,
    closed: Vec<Block>,
    pending_closed: Vec<Block>,
    tail: Vec<Block>,
    next_id: u64,
    revision: u64,
    finished: bool,
    dirty: bool,
    reset_pending: bool,
    stats: ParseStats,
}

impl Default for MarkdownStream {
    fn default() -> Self {
        Self::new()
    }
}

impl MarkdownStream {
    pub fn new() -> Self {
        Self {
            source: String::new(),
            utf16: Utf16Index::default(),
            parser: BlockParser::new(),
            fed: 0,
            scan: 0,
            closed: Vec::new(),
            pending_closed: Vec::new(),
            tail: Vec::new(),
            next_id: 1,
            revision: 0,
            finished: false,
            dirty: false,
            reset_pending: false,
            stats: ParseStats::default(),
        }
    }

    /// The text received so far.
    pub fn source(&self) -> &str {
        &self.source
    }

    pub fn stats(&self) -> ParseStats {
        self.stats
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// Settled blocks, as of the last drain.
    pub fn closed_blocks(&self) -> &[Block] {
        &self.closed
    }

    /// Open blocks, as of the last drain.
    pub fn tail_blocks(&self) -> &[Block] {
        &self.tail
    }

    /// Every block, as of the last drain.
    pub fn blocks(&self) -> Vec<Block> {
        self.closed.iter().chain(&self.tail).cloned().collect()
    }

    /// Adds streamed text. Nothing is reported until the next [MarkdownStream::drain].
    pub fn push(&mut self, delta: &str) {
        if delta.is_empty() {
            return;
        }
        self.source.push_str(delta);
        if self.finished || self.reset_pending {
            // A finished message was extended: its last blocks were closed as if the text ended.
            self.reset_pending = true;
            return;
        }
        self.utf16.extend(&self.source);
        self.feed_lines(false);
        self.dirty = true;
    }

    /// `push` then `drain`.
    pub fn append(&mut self, delta: &str) -> PatchBatch {
        self.push(delta);
        self.drain()
    }

    /// The patches since the last drain.
    pub fn drain(&mut self) -> PatchBatch {
        if self.reset_pending {
            let text = std::mem::take(&mut self.source);
            return self.reset(&text);
        }
        let patches = self.diff();
        if !patches.is_empty() {
            self.revision += 1;
        }
        PatchBatch {
            revision: self.revision,
            patches,
        }
    }

    /// End of the message: the last line is complete and every block closes.
    pub fn finish(&mut self) -> PatchBatch {
        // Text pushed after an earlier finish: the feed must first replace its list, then see the closes.
        let mut patches = Vec::new();
        let revision = self.revision;
        if self.reset_pending {
            let text = std::mem::take(&mut self.source);
            patches = self.reset(&text).patches;
        }
        if self.finished {
            return PatchBatch {
                revision: self.revision,
                patches,
            };
        }
        self.feed_lines(true);
        self.parser.finalize_all();
        self.collect_closed();
        self.finished = true;
        self.dirty = true;
        let mut batch = self.drain();
        patches.append(&mut batch.patches);
        if !patches.is_empty() {
            // One batch, one revision, even when it holds the reset and the closes.
            self.revision = revision + 1;
        }
        batch.revision = self.revision;
        batch.patches = patches;
        batch
    }

    /// Replaces the whole text (a resync): one `ResetBlocks` with fresh ids.
    pub fn reset(&mut self, text: &str) -> PatchBatch {
        let (next_id, revision, mut stats) = (self.next_id, self.revision, self.stats);
        stats.resets += 1;
        *self = Self::new();
        self.next_id = next_id;
        self.revision = revision;
        self.stats = stats;
        self.source.push_str(text);
        self.utf16.extend(&self.source);
        self.feed_lines(false);
        self.dirty = true;
        let _ = self.diff();
        self.revision += 1;
        PatchBatch {
            revision: self.revision,
            patches: vec![BlockPatch::ResetBlocks {
                blocks: self.blocks(),
            }],
        }
    }

    /// The full text so far: appends when it extends the current text of an unfinished message, else
    /// resets.
    pub fn set_text(&mut self, text: &str) -> PatchBatch {
        if !self.finished && !self.reset_pending && text.starts_with(self.source.as_str()) {
            let delta = &text[self.source.len()..];
            self.append(delta)
        } else {
            self.reset(text)
        }
    }

    fn feed_lines(&mut self, at_end: bool) {
        let b = self.source.as_bytes();
        let len = b.len();
        let mut lines = Vec::new();
        let mut i = self.scan.max(self.fed);
        let mut fed = self.fed;
        loop {
            let Some(off) = b[i..].iter().position(|&c| c == b'\n' || c == b'\r') else {
                i = len;
                break;
            };
            let t = i + off;
            let next = if b[t] == b'\n' {
                t + 1
            } else if t + 1 < len {
                if b[t + 1] == b'\n' { t + 2 } else { t + 1 }
            } else if at_end {
                t + 1
            } else {
                // A trailing CR may be the first half of CRLF.
                i = t;
                break;
            };
            lines.push((fed, t, next));
            fed = next;
            i = next;
        }
        if at_end && fed < len {
            lines.push((fed, len, len));
            i = len;
        }
        self.scan = i;
        for (start, end, next) in lines {
            self.parser.feed(&self.source, start, end, false);
            self.stats.lines_fed += 1;
            self.stats.bytes_fed += (next - start) as u64;
            self.fed = next;
            self.collect_closed();
        }
    }

    fn collect_closed(&mut self) {
        let closed = self.parser.closed_top();
        if closed.is_empty() {
            return;
        }
        for idx in closed {
            let (span, nodes) = render_block(&self.parser.nodes, idx, &self.source, &self.utf16);
            self.stats.closed_renders += 1;
            self.pending_closed.push(Block {
                id: 0,
                rev: 0,
                closed: true,
                span,
                nodes,
            });
        }
        self.parser.compact();
    }

    fn diff(&mut self) -> Vec<crate::stream::BlockPatch> {
        if !self.dirty {
            return Vec::new();
        }
        self.dirty = false;
        let mut provisional = Vec::new();
        if !self.finished {
            let mut clone = self.parser.clone();
            let len = self.source.len();
            let end = if self.source.ends_with('\r') {
                len - 1
            } else {
                len
            };
            if self.fed < end {
                clone.feed(&self.source, self.fed, end, true);
            }
            clone.finalize_all();
            for &idx in clone.top() {
                let (span, nodes) = render_block(&clone.nodes, idx, &self.source, &self.utf16);
                self.stats.tail_renders += 1;
                self.stats.tail_bytes += span.byte_len();
                provisional.push(Block {
                    id: 0,
                    rev: 0,
                    closed: false,
                    span,
                    nodes,
                });
            }
        }
        let targets: Vec<Block> = std::mem::take(&mut self.pending_closed)
            .into_iter()
            .chain(provisional)
            .collect();
        let old = std::mem::take(&mut self.tail);
        let mut patches = Vec::new();
        let mut index = self.closed.len() as u32;
        let mut j = 0;
        for mut block in targets {
            while j < old.len() && old[j].span.byte_start < block.span.byte_start {
                patches.push(BlockPatch::RemoveTailBlock {
                    index,
                    id: old[j].id,
                });
                j += 1;
            }
            if j < old.len() && old[j].span.byte_start == block.span.byte_start {
                let prev = &old[j];
                block.id = prev.id;
                block.rev = prev.rev;
                if block.closed {
                    block.rev += 1;
                    patches.push(BlockPatch::CloseBlock {
                        index,
                        block: block.clone(),
                    });
                } else if !prev.same_content(&block) {
                    block.rev += 1;
                    patches.push(BlockPatch::UpdateTailBlock {
                        index,
                        block: block.clone(),
                    });
                }
                j += 1;
            } else {
                block.id = self.next_id;
                self.next_id += 1;
                block.rev = 1;
                patches.push(BlockPatch::InsertBlock {
                    index,
                    block: block.clone(),
                });
            }
            if block.closed {
                self.closed.push(block);
            } else {
                self.tail.push(block);
            }
            index += 1;
        }
        while j < old.len() {
            patches.push(BlockPatch::RemoveTailBlock {
                index,
                id: old[j].id,
            });
            j += 1;
        }
        patches
    }
}

/// Parses a whole message at once: every block closed.
pub fn parse(text: &str) -> Vec<Block> {
    let mut stream = MarkdownStream::new();
    stream.push(text);
    let _ = stream.finish();
    stream.blocks()
}

/// Applies a batch to a list of blocks the way a feed would (`index` positions are sequential).
pub fn apply_patches(blocks: &mut Vec<Block>, batch: &PatchBatch) {
    for patch in &batch.patches {
        match patch {
            BlockPatch::InsertBlock { index, block } => {
                blocks.insert(*index as usize, block.clone())
            }
            BlockPatch::UpdateTailBlock { index, block }
            | BlockPatch::CloseBlock { index, block } => {
                blocks[*index as usize] = block.clone();
            }
            BlockPatch::RemoveTailBlock { index, .. } => {
                blocks.remove(*index as usize);
            }
            BlockPatch::ResetBlocks { blocks: all } => *blocks = all.clone(),
        }
    }
}
