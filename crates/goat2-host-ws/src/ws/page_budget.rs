//! The byte limit of a `read_page` (SN-H3a) and the frames that answer page reads, with the epoch they were read
//! from. The UI connection and the peer router answer through the same functions.

use super::replay_gap::local_history_backfill;
use super::*;

/// `read_page.maxBytes` as the host applies it: the same bounds as `subscribe_thread.maxBytes`.
pub(super) fn page_bytes(max_bytes: u32) -> usize {
    (max_bytes as usize).clamp(MIN_REQUESTED_BYTES, limits::REPLAY_MAX_BYTES)
}

/// The thread's own lines of a page under `max_bytes`: the newest lines before `before` that fit, always at least
/// one, sanitized, oldest first, and whether older ones remain. It is the `history_backfill` slice of the whole log.
pub(super) fn own_lines(
    store: &dyn ThreadStore,
    id: &ThreadId,
    before: u64,
    limit: u32,
    max_bytes: usize,
) -> Result<(Vec<LogLine>, bool), String> {
    if before <= 1 {
        return Ok((Vec::new(), false));
    }
    let max_bytes = u32::try_from(max_bytes).unwrap_or(u32::MAX);
    let (lines, more, _) = local_history_backfill(store, id, 1, before, limit, Some(max_bytes))?;
    Ok((lines, more))
}

/// Runs `read` and names the epoch it read. A thread deleted and recreated under the same id meanwhile would mix two
/// logs: read again, once, as [super::replay::replay] does; if it moved again the answer names no epoch.
fn with_epoch<T>(
    store: &dyn ThreadStore,
    id: &ThreadId,
    read: impl Fn() -> Result<T, String>,
) -> Result<(T, Option<Epoch>), String> {
    let mut epoch = store.thread_epoch(id);
    let mut answer = read()?;
    if store.thread_epoch(id) != epoch {
        epoch = store.thread_epoch(id);
        answer = read()?;
        if store.thread_epoch(id) != epoch {
            epoch = None;
        }
    }
    Ok((answer, epoch))
}

/// What a `read_page` asks for.
pub(super) struct PageRequest {
    pub(super) before: u64,
    pub(super) limit: u32,
    pub(super) max_bytes: Option<u32>,
    pub(super) include_inherited: Option<bool>,
    pub(super) inherited_cursor: Option<goat2_contracts::InheritedHistoryCursor>,
}

/// The `page` that answers `ask` from this host's own log.
pub(super) fn page_answer(
    store: &dyn ThreadStore,
    req_id: String,
    thread_id: ThreadId,
    ask: &PageRequest,
) -> Result<HostFrame, String> {
    let ((lines, has_more, inherited_history), epoch) = with_epoch(store, &thread_id, || {
        local_page(
            store,
            &thread_id,
            ask.before,
            ask.limit,
            ask.max_bytes,
            ask.include_inherited,
            ask.inherited_cursor.clone(),
        )
    })?;
    Ok(HostFrame::Page {
        machine: None,
        req_id,
        thread_id,
        lines,
        has_more,
        inherited_history,
        epoch,
    })
}

/// The `history_backfill` answer for `[range.start, range.end)` from this host's own log.
pub(super) fn backfill_answer(
    store: &dyn ThreadStore,
    req_id: String,
    thread_id: ThreadId,
    range: std::ops::Range<u64>,
    limit: u32,
    max_bytes: Option<u32>,
) -> Result<HostFrame, String> {
    let ((lines, has_more, next_before_seq), epoch) = with_epoch(store, &thread_id, || {
        local_history_backfill(store, &thread_id, range.start, range.end, limit, max_bytes)
    })?;
    Ok(HostFrame::HistoryBackfill {
        machine: None,
        req_id,
        thread_id,
        lines,
        has_more,
        next_before_seq,
        epoch,
    })
}
