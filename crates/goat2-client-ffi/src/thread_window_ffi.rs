//! UniFFI surface of [goat2_client_core::thread_window]: saved thread pages, lines still missing, why a thread did not
//! open, and how much to ask for on this connection. Swift and Kotlin call the same rules instead of each keeping its own.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use goat2_client_cache::{CacheWrite, SavedPage, SavedPageMeta};
use goat2_client_core::thread_window::coverage::{PageSource, ThreadCoverage};
use goat2_client_core::thread_window::inherited::{self, InheritedPages};
use goat2_client_core::thread_window::join::{
    self, JoinOutcome, KeepReason, PageJoin, ReplaceReason,
};
use goat2_client_core::thread_window::link_quality::{LinkPath, LinkQuality, LinkSample, LinkTier};
use goat2_client_core::thread_window::open_state::{
    self, LinkFacts, LinkState, OpenError, OpenFailure, ShownLink,
};
use goat2_client_core::thread_window::{SeqRange, ThreadPage};
use serde_json::Value;

use crate::cache::{
    CacheReadClass, CacheWriteClass, ConversationCache, ConversationCacheError,
    thread_baseline_scope_key,
};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error, uniffi::Error)]
pub enum FfiThreadWindowError {
    #[error("not a thread page: {reason}")]
    InvalidPage { reason: String },
}

fn invalid(reason: &str) -> FfiThreadWindowError {
    FfiThreadWindowError::InvalidPage {
        reason: reason.to_owned(),
    }
}

// ---- Pages ----

/// Lines `from_seq` to `to_seq`, both included.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiSeqRange {
    pub from_seq: u64,
    pub to_seq: u64,
}

impl From<SeqRange> for FfiSeqRange {
    fn from(range: SeqRange) -> Self {
        FfiSeqRange {
            from_seq: range.from,
            to_seq: range.to,
        }
    }
}

/// What a page holds, without reading its lines again.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadPageMeta {
    /// The log the lines come from. `nil` for a page of an older host or one an older app version saved.
    pub epoch: Option<String>,
    pub min_seq: Option<u64>,
    pub max_seq: Option<u64>,
    /// When the host last confirmed a saved page, in Unix milliseconds.
    pub saved_at_ms: Option<u64>,
    pub line_count: u32,
    /// The thread has lines before `min_seq`.
    pub has_more: bool,
}

impl FfiThreadPageMeta {
    fn of(saved: &SavedPage) -> Self {
        let SavedPageMeta {
            epoch,
            min_seq,
            max_seq,
            saved_at_ms,
        } = saved.meta.clone();
        let lines = saved.page["lines"].as_array().map_or(0, Vec::len);
        FfiThreadPageMeta {
            epoch,
            min_seq,
            max_seq,
            saved_at_ms,
            line_count: u32::try_from(lines).unwrap_or(u32::MAX),
            has_more: saved.page.get("hasMore") == Some(&Value::Bool(true)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiSavedThreadPage {
    /// The host's `page` frame, or several of them joined.
    pub page_json: String,
    pub meta: FfiThreadPageMeta,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiThreadPageOutcome {
    /// Nothing was saved.
    First,
    /// The page holds the lines of both.
    Joined,
    /// The incoming page brought no line. `reason` says why.
    KeptSaved,
    /// The saved lines are gone. `reason` says why. Rows of the old page must leave the screen.
    Replaced,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiThreadPageReason {
    /// Replaced: the host wrote the log anew.
    EpochChanged,
    /// Replaced: lines between the two pages are missing. `gap` names them.
    Gap,
    /// Replaced: nothing proves that both pages are from the same log.
    Unproven,
    /// Kept: the reply has no line.
    EmptyReply,
    /// Kept: a newer reply was faster.
    LateReply,
    /// Kept: the lines are from another log. Load the newest page again.
    OtherLog,
    /// Kept: the lines do not touch the page where they were requested.
    NotAdjacent,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadPageJoin {
    pub page_json: String,
    pub meta: FfiThreadPageMeta,
    pub outcome: FfiThreadPageOutcome,
    pub reason: Option<FfiThreadPageReason>,
    pub gap: Option<FfiSeqRange>,
}

fn reason_of(outcome: JoinOutcome) -> (FfiThreadPageOutcome, Option<FfiThreadPageReason>) {
    match outcome {
        JoinOutcome::First => (FfiThreadPageOutcome::First, None),
        JoinOutcome::Joined => (FfiThreadPageOutcome::Joined, None),
        JoinOutcome::KeptSaved(reason) => (
            FfiThreadPageOutcome::KeptSaved,
            Some(match reason {
                KeepReason::Empty => FfiThreadPageReason::EmptyReply,
                KeepReason::Late => FfiThreadPageReason::LateReply,
                KeepReason::OtherLog => FfiThreadPageReason::OtherLog,
                KeepReason::NotAdjacent => FfiThreadPageReason::NotAdjacent,
            }),
        ),
        JoinOutcome::Replaced(reason) => (
            FfiThreadPageOutcome::Replaced,
            Some(match reason {
                ReplaceReason::EpochChanged => FfiThreadPageReason::EpochChanged,
                ReplaceReason::Gap => FfiThreadPageReason::Gap,
                ReplaceReason::Unproven => FfiThreadPageReason::Unproven,
            }),
        ),
    }
}

/// A page and the time beside it, ready to join.
fn decode(payload: &[u8]) -> Option<(ThreadPage, Option<u64>)> {
    let SavedPage { meta, page } = SavedPage::decode(payload)?;
    let mut page = ThreadPage::from_json(page)?;
    page.epoch = meta.epoch;
    Some((page, meta.saved_at_ms))
}

fn decode_reply(page_json: &str) -> Result<ThreadPage, FfiThreadWindowError> {
    let (page, _) = decode(page_json.as_bytes())
        .ok_or_else(|| invalid("no JSON object of type page with a lines array"))?;
    Ok(page)
}

fn encode(page: ThreadPage, saved_at_ms: Option<u64>) -> (SavedPage, String) {
    // `into_json` always writes the line array `from_page` looks for.
    let mut saved = SavedPage::from_page(page.into_json()).unwrap_or(SavedPage {
        meta: SavedPageMeta::default(),
        page: serde_json::Map::new(),
    });
    saved.meta.saved_at_ms = saved_at_ms;
    let json = String::from_utf8_lossy(&saved.encode()).into_owned();
    (saved, json)
}

fn export(joined: PageJoin, saved_at_ms: Option<u64>) -> FfiThreadPageJoin {
    let (outcome, reason) = reason_of(joined.outcome);
    let (saved, page_json) = encode(joined.page, saved_at_ms);
    FfiThreadPageJoin {
        page_json,
        meta: FfiThreadPageMeta::of(&saved),
        outcome,
        reason,
        gap: joined.gap.map(Into::into),
    }
}

/// Joins the newest page the host sent with the one this phone holds. Lines of another log never stay under the new ones.
/// A `held_json` that is no page counts as nothing held.
#[uniffi::export]
pub fn thread_page_join_newest(
    held_json: Option<String>,
    page_json: String,
) -> Result<FfiThreadPageJoin, FfiThreadWindowError> {
    let incoming = decode_reply(&page_json)?;
    let held = held_json.and_then(|json| decode(json.as_bytes()));
    let held_at = held.as_ref().and_then(|(_, at)| *at);
    let joined = join::join_newest(held.map(|(page, _)| page), incoming);
    let kept = matches!(joined.outcome, JoinOutcome::KeptSaved(_));
    Ok(export(joined, held_at.filter(|_| kept)))
}

/// Puts older lines in front of the page this phone holds. `requested_before` is the `before` of the request they answer.
/// While the page does not name its log, request `before = min_seq + 1`: the line both have shows a rewritten log.
/// When such a reply brings only that line (`LateReply`), request `before = min_seq`.
#[uniffi::export]
pub fn thread_page_join_older(
    held_json: String,
    older_json: String,
    requested_before: u64,
) -> Result<FfiThreadPageJoin, FfiThreadWindowError> {
    let (held, held_at) =
        decode(held_json.as_bytes()).ok_or_else(|| invalid("the held page is no page"))?;
    let joined = join::join_older(held, decode_reply(&older_json)?, requested_before);
    Ok(export(joined, held_at))
}

/// Puts lines into the page this phone holds that lie inside it: a folded turn, or lines a replay left out. `requested` is
/// the whole range. When that took several requests, pass all of it with the last one, which unfolds the turn.
#[uniffi::export]
pub fn thread_page_join_range(
    held_json: String,
    part_json: String,
    requested: FfiSeqRange,
) -> Result<FfiThreadPageJoin, FfiThreadWindowError> {
    let (held, held_at) =
        decode(held_json.as_bytes()).ok_or_else(|| invalid("the held page is no page"))?;
    let requested = SeqRange::new(requested.from_seq, requested.to_seq)
        .ok_or_else(|| invalid("the requested range is empty"))?;
    let joined = join::join_range(held, decode_reply(&part_json)?, requested);
    Ok(export(joined, held_at))
}

/// What a page holds. `nil` when `page_json` is no page.
#[uniffi::export]
pub fn thread_page_meta(page_json: String) -> Option<FfiThreadPageMeta> {
    SavedPage::decode(page_json.as_bytes()).map(|saved| FfiThreadPageMeta::of(&saved))
}

/// Whether a saved page may show for a thread whose card names this log and newest line. Pass `nil` for what is not known.
#[uniffi::export]
pub fn thread_saved_page_is_current(
    meta: FfiThreadPageMeta,
    card_epoch: Option<String>,
    card_newest_seq: Option<u64>,
) -> bool {
    join::is_saved_page_current(
        meta.epoch.as_deref(),
        meta.max_seq,
        card_epoch.as_deref(),
        card_newest_seq,
    )
}

fn parse_inherited(json: &str) -> Result<InheritedPages, FfiThreadWindowError> {
    serde_json::from_str(json)
        .ok()
        .and_then(InheritedPages::from_json)
        .ok_or_else(|| invalid("inherited history is no JSON object"))
}

/// Joins the `inheritedHistory` of a newest page or of `thread_caught_up` with the parts already loaded.
#[uniffi::export]
pub fn thread_inherited_join_newest(
    held_json: Option<String>,
    incoming_json: String,
) -> Result<String, FfiThreadWindowError> {
    let incoming = parse_inherited(&incoming_json)?;
    let held = held_json.and_then(|json| parse_inherited(&json).ok());
    let joined = inherited::join_newest_inherited(held, Some(incoming)).unwrap_or_default();
    Ok(joined.into_json().to_string())
}

/// Puts an older part of the `inheritedHistory` in front of the parts already loaded.
#[uniffi::export]
pub fn thread_inherited_join_older(
    held_json: Option<String>,
    older_json: String,
) -> Result<String, FfiThreadWindowError> {
    let older = parse_inherited(&older_json)?;
    let held = held_json.and_then(|json| parse_inherited(&json).ok());
    let joined = inherited::join_older_inherited(held, Some(older)).unwrap_or_default();
    Ok(joined.into_json().to_string())
}

/// The history as a screen may show it: without requests that were still open in the thread it comes from, because nobody
/// can answer them here. Pass every loaded part at once.
#[uniffi::export]
pub fn thread_inherited_for_display(
    inherited_json: String,
) -> Result<String, FfiThreadWindowError> {
    let shown = inherited::without_open_requests(parse_inherited(&inherited_json)?);
    Ok(shown.into_json().to_string())
}

// ---- Saved pages ----

/// Page saves take turns, so that two of one thread do not overtake each other until one gives up. No file lock is held
/// while a save waits here.
static PAGE_SAVES: Mutex<()> = Mutex::new(());

/// How often a save starts again because something else wrote the row, such as [ConversationCache::save_thread_baseline].
const MAX_SAVE_ATTEMPTS: u32 = 5;

fn page_scope(environment_id: String, thread_id: String) -> Result<String, ConversationCacheError> {
    let is_usable = |id: &str| !id.trim().is_empty() && !id.contains('\0');
    if !is_usable(&environment_id) || !is_usable(&thread_id) {
        return Err(ConversationCacheError::InvalidInput {
            reason: "environment_id and thread_id must be non-empty without NUL".into(),
        });
    }
    Ok(thread_baseline_scope_key(environment_id, thread_id))
}

impl ConversationCache {
    /// Reads the saved page, joins it and writes the result, unless `join` has nothing to write. Another write in between
    /// makes it start again from the page that one left.
    fn update_thread_page(
        &self,
        generation: u64,
        kind: CacheWriteClass,
        scope: &str,
        join: impl Fn(Option<(ThreadPage, Option<u64>)>) -> Option<(PageJoin, Option<u64>)>,
    ) -> Result<Option<FfiThreadPageJoin>, ConversationCacheError> {
        let is_essential = kind == CacheWriteClass::Essential;
        let read = if is_essential {
            CacheReadClass::Required
        } else {
            CacheReadClass::Speculative
        };
        let _turn = PAGE_SAVES.lock().unwrap_or_else(PoisonError::into_inner);
        let mut attempt = 1;
        loop {
            let cache = self.cache_for(generation, is_essential)?;
            let row = cache.peek_scope(generation, read.into(), scope)?.value;
            let row = row.map(|row| (row.baseline_seq, row.baseline));
            let saved = row.as_ref().and_then(|(_, payload)| decode(payload));
            let Some((joined, saved_at_ms)) = join(saved) else {
                return Ok(None);
            };
            let changes = !matches!(joined.outcome, JoinOutcome::KeptSaved(_));
            let result = export(joined, saved_at_ms);
            if !changes {
                return Ok(Some(result));
            }
            let write = CacheWrite::ReplaceThreadPage {
                scope: scope.to_owned(),
                expected: row,
                seq: result.meta.max_seq.unwrap_or(0),
                payload: result.page_json.clone().into_bytes(),
            };
            match self.commit(generation, kind, write) {
                Ok(_) => return Ok(Some(result)),
                Err(ConversationCacheError::CursorMismatch { .. })
                    if attempt < MAX_SAVE_ATTEMPTS =>
                {
                    attempt += 1;
                }
                Err(error) => return Err(error),
            }
        }
    }
}

fn invalid_page(error: FfiThreadWindowError) -> ConversationCacheError {
    ConversationCacheError::InvalidInput {
        reason: error.to_string(),
    }
}

#[uniffi::export]
impl ConversationCache {
    /// The page saved for a thread. `nil` when none is saved, or when the row holds something else than a page with content.
    pub fn load_thread_page(
        &self,
        generation: u64,
        kind: CacheReadClass,
        environment_id: String,
        thread_id: String,
    ) -> Result<Option<FfiSavedThreadPage>, ConversationCacheError> {
        let row = self.load_thread_baseline(generation, kind, environment_id, thread_id)?;
        let saved = row.and_then(|row| decode(&row.baseline));
        Ok(saved
            .filter(|(page, _)| page.has_content())
            .map(|(page, saved_at_ms)| {
                let (saved, page_json) = encode(page, saved_at_ms);
                FfiSavedThreadPage {
                    page_json,
                    meta: FfiThreadPageMeta::of(&saved),
                }
            }))
    }

    /// Joins the newest page the host sent with the saved copy, and returns it joined with `held_json`, the page on the
    /// screen. Without one the result is the saved copy before it is cut to the newest 256 KiB. `saved_at_ms` is now, in
    /// Unix milliseconds.
    #[allow(
        clippy::too_many_arguments,
        reason = "each argument is a named parameter in Swift and Kotlin"
    )]
    pub fn save_newest_thread_page(
        &self,
        generation: u64,
        kind: CacheWriteClass,
        environment_id: String,
        thread_id: String,
        held_json: Option<String>,
        page_json: String,
        saved_at_ms: u64,
    ) -> Result<FfiThreadPageJoin, ConversationCacheError> {
        let scope = page_scope(environment_id, thread_id)?;
        let incoming = decode_reply(&page_json).map_err(invalid_page)?;
        let joined = self.update_thread_page(generation, kind, &scope, |saved| {
            let (saved, held_at) = saved.unzip();
            let joined = join::join_newest(saved, incoming.clone());
            let is_kept = matches!(joined.outcome, JoinOutcome::KeptSaved(_));
            let at = if is_kept {
                held_at.flatten()
            } else {
                Some(saved_at_ms)
            };
            Some((joined, at))
        })?;
        let joined = joined.ok_or_else(|| ConversationCacheError::Storage {
            reason: "a newest page always has a result".into(),
        })?;
        // The saved copy can be shorter than the page on the screen, so that one is joined for itself.
        let Some((held, held_at)) = held_json.and_then(|json| decode(json.as_bytes())) else {
            return Ok(joined);
        };
        let shown = join::join_newest(Some(held), incoming);
        let is_kept = matches!(shown.outcome, JoinOutcome::KeptSaved(_));
        Ok(export(
            shown,
            if is_kept { held_at } else { Some(saved_at_ms) },
        ))
    }

    /// Puts older lines in front of `held_json`, the page on the screen, and returns it. The saved copy takes them too when
    /// they touch it, and keeps its age. `requested_before` is the `before` of the request they answer, see
    /// [thread_page_join_older], which also gives the page to show when saving fails.
    #[allow(
        clippy::too_many_arguments,
        reason = "each argument is a named parameter in Swift and Kotlin"
    )]
    pub fn save_older_thread_page(
        &self,
        generation: u64,
        kind: CacheWriteClass,
        environment_id: String,
        thread_id: String,
        held_json: String,
        older_json: String,
        requested_before: u64,
    ) -> Result<FfiThreadPageJoin, ConversationCacheError> {
        let scope = page_scope(environment_id, thread_id)?;
        let older = decode_reply(&older_json).map_err(invalid_page)?;
        let (held, held_at) = decode(held_json.as_bytes())
            .ok_or_else(|| invalid_page(invalid("the held page is no page")))?;
        let shown = join::join_older(held.clone(), older.clone(), requested_before);
        if !matches!(shown.outcome, JoinOutcome::KeptSaved(_)) {
            self.update_thread_page(generation, kind, &scope, |saved| {
                let (saved, saved_at) = saved?;
                // Inherited parts have no numbers that show a hole. They fit only where the screen and the copy agree.
                if older.inherited.is_some() && saved.inherited != held.inherited {
                    return None;
                }
                let joined = join::join_older(saved, older.clone(), requested_before);
                Some((joined, saved_at))
            })?;
        }
        Ok(export(shown, held_at))
    }
}

// ---- Coverage ----

/// Where a newest page comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiThreadPageSource {
    Saved,
    /// The first page the host sent since a saved one.
    FirstFromHost,
    LaterFromHost,
}

impl From<FfiThreadPageSource> for PageSource {
    fn from(source: FfiThreadPageSource) -> Self {
        match source {
            FfiThreadPageSource::Saved => PageSource::Saved,
            FfiThreadPageSource::FirstFromHost => PageSource::FirstFromHost,
            FfiThreadPageSource::LaterFromHost => PageSource::LaterFromHost,
        }
    }
}

/// What a batch of lines means for its thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiReceivedLines {
    /// The newest line before this batch. Starts and ends of turns up to here only complete what is known about them.
    pub known_before_seq: u64,
    /// The first lines of a replay follow what was there. Append them.
    pub joins_page: bool,
    /// The first lines of a replay, while only a saved page shows. Pass them to [thread_page_join_newest] as a page and show
    /// its result, because the host may have rewritten the log. Append the lines after them.
    pub joins_as_page: bool,
    /// Lines the replay left out. Request them, newest first.
    pub gap: Option<FfiSeqRange>,
}

/// The `after` position for `subscribe_thread`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadResumePoint {
    pub epoch: String,
    pub seq: u64,
}

/// Which lines of each thread this phone received, and which are missing. One object serves all threads of the app.
#[derive(Default, uniffi::Object)]
pub struct ThreadCoverageTracker {
    threads: Mutex<HashMap<String, ThreadCoverage>>,
}

impl ThreadCoverageTracker {
    fn threads(&self) -> MutexGuard<'_, HashMap<String, ThreadCoverage>> {
        self.threads.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn update<T>(&self, thread: String, change: impl FnOnce(&mut ThreadCoverage) -> T) -> T {
        change(self.threads().entry(thread).or_default())
    }

    fn read<T: Default>(&self, thread: &str, read: impl FnOnce(&ThreadCoverage) -> T) -> T {
        self.threads().get(thread).map(read).unwrap_or_default()
    }
}

/// `thread_key` is any key that names one thread on one computer.
#[uniffi::export]
impl ThreadCoverageTracker {
    #[uniffi::constructor]
    pub fn new() -> Arc<Self> {
        Arc::default()
    }

    /// A newest page arrived or was read from this phone. `meta` is of the page itself, before it is joined
    /// ([thread_page_meta]). When the join replaced what was shown, call `older_lines_dropped` too.
    pub fn page_shown(
        &self,
        thread_key: String,
        meta: FfiThreadPageMeta,
        source: FfiThreadPageSource,
    ) {
        self.update(thread_key, |thread| {
            let lines = meta.min_seq.zip(meta.max_seq);
            let lines = lines.and_then(|(from, to)| SeqRange::new(from, to));
            thread.page(meta.epoch.as_deref(), lines, source.into());
        });
    }

    /// A subscription starts, with or without an `after` position.
    pub fn subscribed(&self, thread_key: String, has_position: bool) {
        self.update(thread_key, |thread| thread.subscribed(has_position));
    }

    /// Live or replayed lines arrived. `nil` when the range is empty or starts at 0.
    pub fn lines_received(
        &self,
        thread_key: String,
        lines: FfiSeqRange,
    ) -> Option<FfiReceivedLines> {
        let lines = SeqRange::new(lines.from_seq, lines.to_seq)?;
        let received = self.update(thread_key, |thread| thread.received(lines));
        Some(FfiReceivedLines {
            known_before_seq: received.known_before,
            joins_page: received.joins_page,
            joins_as_page: received.joins_as_page,
            gap: received.gap.map(Into::into),
        })
    }

    /// `thread_caught_up` arrived with this cursor and `replayGap`. Returns the lines that are missing now.
    pub fn caught_up(
        &self,
        thread_key: String,
        epoch: String,
        newest_seq: u64,
        replay_gap: Option<FfiSeqRange>,
    ) -> Option<FfiSeqRange> {
        let gap = replay_gap.and_then(|gap| SeqRange::new(gap.from_seq, gap.to_seq));
        self.update(thread_key, |thread| {
            thread.caught_up(&epoch, newest_seq, gap);
            thread.gap().map(Into::into)
        })
    }

    /// A part of the missing lines arrived. Request them newest first. Returns what is still missing.
    pub fn gap_filled(&self, thread_key: String, part: FfiSeqRange) -> Option<FfiSeqRange> {
        let part = SeqRange::new(part.from_seq, part.to_seq);
        self.update(thread_key, |thread| match part {
            Some(part) => thread.filled(part),
            None => thread.gap(),
        })
        .map(Into::into)
    }

    /// Nothing below the missing lines shows any more.
    pub fn older_lines_dropped(&self, thread_key: String) {
        self.update(thread_key, ThreadCoverage::dropped_older_lines);
    }

    pub fn gap(&self, thread_key: String) -> Option<FfiSeqRange> {
        self.read(&thread_key, ThreadCoverage::gap).map(Into::into)
    }

    /// The newest line that arrived. 0 when none did.
    pub fn newest_seq(&self, thread_key: String) -> u64 {
        self.read(&thread_key, ThreadCoverage::newest)
    }

    /// Where a subscription can continue without leaving anything out. `nil` while the log of the lines is not certain.
    pub fn resume_point(&self, thread_key: String) -> Option<FfiThreadResumePoint> {
        let point = self.read(&thread_key, ThreadCoverage::resume_point)?;
        Some(FfiThreadResumePoint {
            epoch: point.epoch,
            seq: point.seq,
        })
    }

    pub fn forget(&self, thread_key: String) {
        self.threads().remove(&thread_key);
    }

    pub fn forget_all(&self) {
        self.threads().clear();
    }
}

// ---- Open state ----

/// How a request for messages ended without them.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum FfiThreadOpenError {
    /// The host, or the hub in front of it, answered with an error frame.
    Refused {
        code: String,
        message: String,
    },
    TimedOut,
    ConnectionLost,
    /// The computer ended this phone's session.
    SessionEnded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiThreadOpenFailure {
    Slow,
    Offline,
    /// The hub cannot reach the thread's own computer.
    Unreachable,
    SignInRequired,
    /// The computer confirmed that the thread is gone. The only failure that may take messages off the screen.
    Deleted,
    HostError,
}

impl From<OpenFailure> for FfiThreadOpenFailure {
    fn from(failure: OpenFailure) -> Self {
        match failure {
            OpenFailure::Slow => FfiThreadOpenFailure::Slow,
            OpenFailure::Offline => FfiThreadOpenFailure::Offline,
            OpenFailure::Unreachable => FfiThreadOpenFailure::Unreachable,
            OpenFailure::SignInRequired => FfiThreadOpenFailure::SignInRequired,
            OpenFailure::Deleted => FfiThreadOpenFailure::Deleted,
            OpenFailure::HostError => FfiThreadOpenFailure::HostError,
        }
    }
}

impl From<FfiThreadOpenFailure> for OpenFailure {
    fn from(failure: FfiThreadOpenFailure) -> Self {
        match failure {
            FfiThreadOpenFailure::Slow => OpenFailure::Slow,
            FfiThreadOpenFailure::Offline => OpenFailure::Offline,
            FfiThreadOpenFailure::Unreachable => OpenFailure::Unreachable,
            FfiThreadOpenFailure::SignInRequired => OpenFailure::SignInRequired,
            FfiThreadOpenFailure::Deleted => OpenFailure::Deleted,
            FfiThreadOpenFailure::HostError => OpenFailure::HostError,
        }
    }
}

/// Why messages did not arrive. `wire_thread_id` is the thread id the request carried, without the app's own prefixes: the
/// host names the missing thread, which can be another one.
#[uniffi::export]
pub fn classify_thread_open_failure(
    error: FfiThreadOpenError,
    wire_thread_id: String,
) -> FfiThreadOpenFailure {
    let error = match &error {
        FfiThreadOpenError::Refused { code, message } => OpenError::Refused { code, message },
        FfiThreadOpenError::TimedOut => OpenError::TimedOut,
        FfiThreadOpenError::ConnectionLost => OpenError::ConnectionLost,
        FfiThreadOpenError::SessionEnded => OpenError::SessionEnded,
    };
    open_state::classify_open_failure(&error, &wire_thread_id).into()
}

/// What the screen says about the connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiThreadLinkState {
    /// Nothing, which is what a healthy thread shows.
    Quiet,
    Syncing,
    Slow,
    Stale,
    Offline,
    Reconnecting,
    SignInRequired,
}

impl From<LinkState> for FfiThreadLinkState {
    fn from(state: LinkState) -> Self {
        match state {
            LinkState::Quiet => FfiThreadLinkState::Quiet,
            LinkState::Syncing => FfiThreadLinkState::Syncing,
            LinkState::Slow => FfiThreadLinkState::Slow,
            LinkState::Stale => FfiThreadLinkState::Stale,
            LinkState::Offline => FfiThreadLinkState::Offline,
            LinkState::Reconnecting => FfiThreadLinkState::Reconnecting,
            LinkState::SignInRequired => FfiThreadLinkState::SignInRequired,
        }
    }
}

impl From<FfiThreadLinkState> for LinkState {
    fn from(state: FfiThreadLinkState) -> Self {
        match state {
            FfiThreadLinkState::Quiet => LinkState::Quiet,
            FfiThreadLinkState::Syncing => LinkState::Syncing,
            FfiThreadLinkState::Slow => LinkState::Slow,
            FfiThreadLinkState::Stale => LinkState::Stale,
            FfiThreadLinkState::Offline => LinkState::Offline,
            FfiThreadLinkState::Reconnecting => LinkState::Reconnecting,
            FfiThreadLinkState::SignInRequired => LinkState::SignInRequired,
        }
    }
}

/// What is known about the connection now. Every time comes from one clock that only moves forward.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadLinkFacts {
    /// When the oldest request that is still open started.
    pub waiting_since_ms: Option<u64>,
    /// The same for requests the person waits for.
    pub syncing_since_ms: Option<u64>,
    pub socket_down_since_ms: Option<u64>,
    /// The person asked to connect again.
    pub is_reconnecting: bool,
    /// How the last load failed, until one succeeds.
    pub failure: Option<FfiThreadOpenFailure>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadLinkStep {
    pub state: FfiThreadLinkState,
    /// When this state was entered. Pass both back with the next call.
    pub since_ms: u64,
    /// When to look again. `nil` when only a new fact can change the state.
    pub next_check_ms: Option<u64>,
}

/// Moves the label that shows to `now_ms`. A label waits before it shows and then stays a moment. Start with `Quiet` and 0.
#[uniffi::export]
pub fn advance_thread_link(
    shown: FfiThreadLinkState,
    shown_since_ms: u64,
    facts: FfiThreadLinkFacts,
    now_ms: u64,
) -> FfiThreadLinkStep {
    let shown = ShownLink {
        state: shown.into(),
        since_ms: shown_since_ms,
    };
    let facts = LinkFacts {
        waiting_since_ms: facts.waiting_since_ms,
        syncing_since_ms: facts.syncing_since_ms,
        socket_down_since_ms: facts.socket_down_since_ms,
        is_reconnecting: facts.is_reconnecting,
        failure: facts.failure.map(Into::into),
    };
    let step = open_state::advance_link(shown, &facts, now_ms);
    FfiThreadLinkStep {
        state: step.shown.state.into(),
        since_ms: step.shown.since_ms,
        next_check_ms: step.next_check_ms,
    }
}

// ---- Link quality ----

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FfiThreadLinkTier {
    Fast,
    /// Where every connection starts.
    Normal,
    Slow,
    Minimal,
}

impl From<LinkTier> for FfiThreadLinkTier {
    fn from(tier: LinkTier) -> Self {
        match tier {
            LinkTier::Fast => FfiThreadLinkTier::Fast,
            LinkTier::Normal => FfiThreadLinkTier::Normal,
            LinkTier::Slow => FfiThreadLinkTier::Slow,
            LinkTier::Minimal => FfiThreadLinkTier::Minimal,
        }
    }
}

/// What the system and the transport say about the path.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct FfiThreadLinkPath {
    /// The connection goes through a relay (`PenPathKind.relay`).
    pub is_relayed: bool,
    /// Expensive or metered, such as mobile data or a hotspot.
    pub is_metered: bool,
    /// The person asked the system to save data (Low Data Mode, Data Saver).
    pub is_constrained: bool,
}

impl From<FfiThreadLinkPath> for LinkPath {
    fn from(path: FfiThreadLinkPath) -> Self {
        LinkPath {
            is_relayed: path.is_relayed,
            is_metered: path.is_metered,
            is_constrained: path.is_constrained,
        }
    }
}

/// How much of a thread to ask for at once. Keep one object per connection. It steps down with the first bad answer or
/// timeout, and up one step after three good answers and 30 seconds. Times come from a clock that only moves forward.
#[derive(uniffi::Object)]
pub struct ThreadLinkQuality {
    link: Mutex<LinkQuality>,
}

impl ThreadLinkQuality {
    fn update(&self, change: impl FnOnce(&mut LinkQuality) -> LinkTier) -> FfiThreadLinkTier {
        let mut link = self.link.lock().unwrap_or_else(PoisonError::into_inner);
        change(&mut link).into()
    }
}

#[uniffi::export]
impl ThreadLinkQuality {
    #[uniffi::constructor]
    pub fn new(path: FfiThreadLinkPath) -> Arc<Self> {
        Arc::new(ThreadLinkQuality {
            link: Mutex::new(LinkQuality::new(path.into())),
        })
    }

    pub fn tier(&self) -> FfiThreadLinkTier {
        self.update(|link| link.tier())
    }

    /// Bytes of log lines to ask for now, before compression.
    pub fn page_bytes(&self) -> u32 {
        let link = self.link.lock().unwrap_or_else(PoisonError::into_inner);
        link.tier().page_bytes()
    }

    /// A request was answered. `bytes` is what crossed the network, which `PenInboundProgress.bytes` counts, and
    /// `elapsed_ms` the time from sending the request to the end of the answer.
    pub fn answered(
        &self,
        bytes: u64,
        elapsed_ms: u64,
        round_trip_ms: Option<u64>,
        now_ms: u64,
    ) -> FfiThreadLinkTier {
        let sample = LinkSample {
            bytes,
            elapsed_ms,
            round_trip_ms,
        };
        self.update(|link| link.answered(sample, now_ms))
    }

    /// A request got no answer in time.
    pub fn timed_out(&self, now_ms: u64) -> FfiThreadLinkTier {
        self.update(|link| link.timed_out(now_ms))
    }

    /// The same connection got other properties.
    pub fn path_changed(&self, path: FfiThreadLinkPath, now_ms: u64) -> FfiThreadLinkTier {
        self.update(|link| link.path_changed(path.into(), now_ms))
    }

    /// The phone moved to another network, so nothing measured before counts.
    pub fn network_changed(&self, path: FfiThreadLinkPath) -> FfiThreadLinkTier {
        self.update(|link| link.network_changed(path.into()))
    }
}

#[cfg(test)]
mod tests;
