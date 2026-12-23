//! Reads of a thread's log from a cursor to its head.
//!
//! Paging back through a compacted log decompresses a segment from its start for every page. These
//! reads take one snapshot under the thread lock (the open hot file up to its head, and the sealed
//! segments that belong to it) and then decode each segment once. The answer is the lines the pages
//! give, in one state of the log: appends and compactions after the snapshot change nothing in it.
//!
//! Two answers differ from paging when lines are damaged. A read decodes no line of `goat.jsonl` at or
//! before its cursor except the one that ends the scan, where a page went on to its full size, so
//! damage further back goes unnoticed. And a bounded read can answer "exceeded" where a page met a
//! damaged line first ([segment_after]). Neither returns a line that paging would not.

use super::*;

#[cfg(test)]
thread_local! {
    /// Runs once, after the next read on this thread took its snapshot and released the thread lock.
    pub(super) static AFTER_SNAPSHOT: std::cell::RefCell<Option<Box<dyn FnOnce()>>> =
        const { std::cell::RefCell::new(None) };
}

/// A log line and its raw JSONL byte size (`raw.len() + 1`).
type SizedLine = (LogLine, usize);

/// The most lines and raw bytes a read may return.
#[derive(Clone, Copy)]
struct Limits {
    events: usize,
    bytes: usize,
}

/// Lines collected in one direction within [Limits].
struct Collected {
    lines: Vec<SizedLine>,
    bytes: usize,
    limits: Limits,
}

impl Collected {
    fn new(limits: Limits) -> Self {
        Collected {
            lines: Vec::new(),
            bytes: 0,
            limits,
        }
    }

    /// Keeps a line; false when it does not fit the limits.
    fn push(&mut self, line: LogLine, size: usize) -> bool {
        self.bytes = self.bytes.saturating_add(size);
        if self.lines.len() >= self.limits.events || self.bytes > self.limits.bytes {
            return false;
        }
        self.lines.push((line, size));
        true
    }

    /// What still fits.
    fn room(&self) -> Limits {
        Limits {
            events: self.limits.events.saturating_sub(self.lines.len()),
            bytes: self.limits.bytes.saturating_sub(self.bytes),
        }
    }
}

/// Where a scan back through the hot file ended.
enum HotStop {
    /// At the cursor: every requested line is collected.
    Cursor,
    /// The limits are exceeded.
    Over,
    /// After one page, at the line starting at this offset.
    Page(u64),
    /// At the first line of the hot file, which has this seq (None: nothing was scanned).
    Start(Option<u64>),
}

impl Store {
    /// Every line with seq > `after`, oldest first. Lines this build does not know are left out.
    pub fn read_after(&self, id: &ThreadId, after: u64) -> Result<Vec<LogLine>> {
        let everything = Limits {
            events: usize::MAX,
            bytes: usize::MAX,
        };
        let lines = self.read_after_within(id, after, everything)?;
        Ok(lines
            .unwrap_or_default()
            .into_iter()
            .map(|(line, _)| line)
            .collect())
    }

    /// [Self::read_after] with each line's raw JSONL byte size, or `None` as soon as more than
    /// `max_events` lines or `max_bytes` raw bytes lie after `after`.
    pub fn read_after_bounded_sized(
        &self,
        id: &ThreadId,
        after: u64,
        max_events: usize,
        max_bytes: usize,
    ) -> Result<Option<Vec<(LogLine, usize)>>> {
        self.read_after_within(
            id,
            after,
            Limits {
                events: max_events,
                bytes: max_bytes,
            },
        )
    }

    fn read_after_within(
        &self,
        id: &ThreadId,
        after: u64,
        limits: Limits,
    ) -> Result<Option<Vec<SizedLine>>> {
        let slot = self
            .slot(id)
            .ok_or_else(|| StoreError::ThreadMissing(id.to_string()))?;
        // Quarantine the slot this read used, never a thread recreated under the same id since.
        self.read_after_inner(&slot, after, limits)
            .map_err(|e| quarantine(&mut lock(&slot), replaced_outside(id, e)))
    }

    fn read_after_inner(
        &self,
        slot: &Arc<Mutex<Slot>>,
        after: u64,
        limits: Limits,
    ) -> Result<Option<Vec<SizedLine>>> {
        // Newest first until the end.
        let mut out = Collected::new(limits);
        #[cfg(windows)]
        let (snapshots, _snapshot);
        let (file, header_end, rest, segments, id) = {
            let mut slot = lock(slot);
            self.ensure_ready(&mut slot)?;
            if after >= slot.card.applied_seq {
                return Ok(Some(Vec::new()));
            }
            #[cfg(windows)]
            {
                snapshots = slot.log_snapshots.clone();
                _snapshot = snapshots.read().unwrap_or_else(|p| p.into_inner());
            }
            let id = slot.id.to_string();
            let file = self.open_log_read(&slot.log_path())?;
            // A read near the head ends within one page and needs nothing else.
            let mut hints = Vec::new();
            let (header_end, len) = (slot.header_end, slot.len);
            let stop = scan_hot(
                &file,
                &id,
                header_end..len,
                after,
                true,
                &mut hints,
                &mut out,
            )?;
            slot.hints.extend(hints);
            let (hot_first, rest) = match stop {
                HotStop::Cursor => return Ok(Some(oldest_first(out))),
                HotStop::Over => return Ok(None),
                HotStop::Start(Some(first)) => (first, None),
                HotStop::Start(None) => (self.hot_lines_in(&file, &slot.id, None)?.0, None),
                HotStop::Page(at) => (self.hot_lines_in(&file, &slot.id, None)?.0, Some(at)),
            };
            let segments = if hot_first > after.saturating_add(1) {
                self.segments_for_read(&slot, hot_first)?
            } else {
                Vec::new()
            };
            (file, header_end, rest, segments, id)
        };
        #[cfg(test)]
        if let Some(hook) = AFTER_SNAPSHOT.take() {
            hook();
        }
        if let Some(end) = rest {
            let hints = &mut Vec::new();
            match scan_hot(&file, &id, header_end..end, after, false, hints, &mut out)? {
                HotStop::Cursor => return Ok(Some(oldest_first(out))),
                HotStop::Over => return Ok(None),
                HotStop::Page(_) | HotStop::Start(_) => {}
            }
        }
        for seg in segments.iter().rev().take_while(|seg| seg.last > after) {
            let Some(lines) = segment_after(&id, seg, after, out.room())? else {
                return Ok(None);
            };
            out.bytes = out.bytes.saturating_add(lines.bytes);
            out.lines.extend(lines.lines.into_iter().rev());
        }
        Ok(Some(oldest_first(out)))
    }
}

fn oldest_first(newest_first: Collected) -> Vec<SizedLine> {
    let mut lines = newest_first.lines;
    lines.reverse();
    lines
}

/// Collects the hot file's lines with seq > `after` from the end of `range` back, at most one
/// page of them with `one_page`.
fn scan_hot(
    file: &File,
    id: &str,
    range: std::ops::Range<u64>,
    after: u64,
    one_page: bool,
    hints: &mut Vec<(u64, u64)>,
    out: &mut Collected,
) -> Result<HotStop> {
    let mut stop = HotStop::Start(None);
    let (mut page_lines, mut page_bytes) = (0, 0);
    log::scan_back(file, range.start, range.end, |start, raw| -> Result<bool> {
        let parsed = line::decode(raw).map_err(|detail| StoreError::CorruptLog {
            thread: id.to_owned(),
            detail,
        })?;
        let seq = parsed.seq();
        if seq.is_multiple_of(HINT_EVERY) {
            hints.push((seq, start));
        }
        if seq <= after {
            stop = HotStop::Cursor;
            return Ok(false);
        }
        if let Parsed::Event(line) = parsed
            && !out.push(*line, raw.len() + 1)
        {
            stop = HotStop::Over;
            return Ok(false);
        }
        if seq == after.saturating_add(1) {
            stop = HotStop::Cursor;
            return Ok(false);
        }
        page_lines += 1;
        page_bytes += raw.len() + 1;
        if one_page && (page_lines >= PAGE_MAX || page_bytes >= REPLAY_MAX_BYTES) {
            stop = HotStop::Page(start);
            return Ok(false);
        }
        stop = HotStop::Start(Some(seq));
        Ok(true)
    })?;
    Ok(stop)
}

/// The lines of `seg` with seq > `after`, oldest first, or `None` when they exceed `limits`. The
/// segment is decompressed once and held to its declared range. Of several damaged lines the newest
/// is reported, as a read back from the head finds it first.
fn segment_after(
    id: &str,
    seg: &segment::Segment,
    after: u64,
    limits: Limits,
) -> Result<Option<Collected>> {
    let corrupt = |detail: String| StoreError::CorruptLog {
        thread: id.to_owned(),
        detail: format!("segment {}-{}: {detail}", seg.first, seg.last),
    };
    // Segment lines are contiguous from seg.first: a line's seq is its position.
    let mut seq = seg.first;
    let mut out = Collected::new(limits);
    let mut over = false;
    let mut damaged = None;
    segment::for_each_line_bounded(
        seg,
        Some(MAX_RECOVERY_LINE_BYTES),
        segment_read_decompressed_cap(seg.first, seg.last),
        corrupt,
        |raw| -> Result<bool> {
            if seq > seg.last {
                return Err(corrupt("segment has more lines than declared range".into()));
            }
            let at = seq;
            seq += 1;
            if at <= after {
                return Ok(true);
            }
            let error = match line::decode(raw) {
                Ok(parsed) if parsed.seq() != at => {
                    corrupt(format!("expected seq {at}, found {}", parsed.seq()))
                }
                Ok(Parsed::Event(line)) => {
                    over = !out.push(*line, raw.len() + 1);
                    return Ok(!over);
                }
                Ok(_) => return Ok(true),
                Err(detail) => StoreError::CorruptLog {
                    thread: id.to_owned(),
                    detail,
                },
            };
            damaged = Some(error);
            // Lines collected before the damage no longer count: it is reported unless the newer lines
            // alone exceed the limits. When the older ones exceeded them, this read ended before it got
            // here and answered "exceeded", where paging back meets the damage first.
            out = Collected::new(limits);
            Ok(true)
        },
    )?;
    if over {
        return Ok(None);
    }
    if seq <= seg.last {
        return Err(corrupt(format!(
            "ends at seq {} instead of {}",
            seq - 1,
            seg.last
        )));
    }
    match damaged {
        Some(error) => Err(error),
        None => Ok(Some(out)),
    }
}
