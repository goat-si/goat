//! Test-only: lane A's store, counting the log lines handed out by `read_after` and the paged
//! reads, so a test can prove a path reads a bounded part of a thread's log (P1-03.7 (c)).

use std::sync::atomic::{AtomicUsize, Ordering};

use goat2_contracts::log::Fold;
use goat2_contracts::{
    BlobRef, CardCursor, Epoch, FollowUpMode, LogEvent, LogLine, RunId, ThreadCard, ThreadChanged,
    ThreadCreated, ThreadCursor, ThreadId, ThreadKind,
};

use crate::store::{Appended, CardsAfter, LaneAStore, StoreCardUpdate, StoreResult, ThreadStore};

/// A plain person thread.
pub fn created() -> ThreadCreated {
    let card: ThreadCard = serde_json::from_str(include_str!(
        "../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    ThreadCreated {
        capability_ceiling: None,
        kind: ThreadKind::User,
        bot_work_kind: None,
        title: "long thread".into(),
        project_id: None,
        bot_id: None,
        parent: None,
        launched_by: None,
        side_chat_of: None,
        forked_from: None,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
        engine: card.engine,
        follow_up_mode: FollowUpMode::Steer,
        google_workspace_connectors: None,
    }
}

/// `n` log lines of about 250 bytes that no reader under test looks at.
pub fn filler(n: usize) -> Vec<LogEvent> {
    (0..n)
        .map(|i| {
            LogEvent::ThreadChanged(Box::new(ThreadChanged {
                title: Some(format!("title {i} {}", "x".repeat(200))),
                ..Default::default()
            }))
        })
        .collect()
}

pub struct Counting {
    pub inner: LaneAStore,
    pub lines_read: AtomicUsize,
    /// How often the whole card set was copied out.
    pub card_copies: AtomicUsize,
    /// The most lines one `read_after` handed out on each thread.
    largest_reads: std::sync::Mutex<std::collections::HashMap<std::thread::ThreadId, usize>>,
    pub fail_fallback_appends: AtomicUsize,
    /// Runs once, right after the next `read_after` returned: a thread replaced between a
    /// reader's read and its decision.
    #[allow(clippy::type_complexity)]
    pub after_read: std::sync::Mutex<Option<Box<dyn FnOnce(&LaneAStore) + Send>>>,
}

impl Counting {
    pub fn open(dir: &std::path::Path) -> Self {
        Self::over(LaneAStore::open(dir).unwrap().0)
    }

    pub fn over(inner: LaneAStore) -> Self {
        Counting {
            inner,
            lines_read: AtomicUsize::new(0),
            card_copies: AtomicUsize::new(0),
            largest_reads: Default::default(),
            fail_fallback_appends: AtomicUsize::new(0),
            after_read: std::sync::Mutex::new(None),
        }
    }

    /// Lines read since the last call.
    pub fn take_read(&self) -> usize {
        self.lines_read.swap(0, Ordering::SeqCst)
    }

    /// The most lines one `read_after` handed out on the calling thread since the last call.
    pub fn take_largest_read_here(&self) -> usize {
        self.largest_reads
            .lock()
            .unwrap()
            .remove(&std::thread::current().id())
            .unwrap_or(0)
    }

    /// Whole card set copies since the last call.
    pub fn take_card_copies(&self) -> usize {
        self.card_copies.swap(0, Ordering::SeqCst)
    }

    fn count(&self, n: usize) {
        self.lines_read.fetch_add(n, Ordering::SeqCst);
    }
}

impl ThreadStore for Counting {
    fn index_epoch(&self) -> Epoch {
        self.inner.index_epoch()
    }
    fn create(&self, id: &ThreadId, created: ThreadCreated) -> StoreResult<Appended> {
        self.inner.create(id, created)
    }
    fn append(&self, id: &ThreadId, events: Vec<LogEvent>) -> StoreResult<Appended> {
        if events.iter().any(|event| matches!(event, LogEvent::UserNotified(n) if n.source == Some(goat2_contracts::NotificationSource::Fallback)))
            && self.fail_fallback_appends.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1)).is_ok()
        {
            return Err(crate::store::StoreError::Io(std::io::Error::other("injected fallback append failure")));
        }
        self.inner.append(id, events)
    }
    fn append_if(
        &self,
        id: &ThreadId,
        expected: &ThreadCursor,
        events: Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        self.inner.append_if(id, expected, events)
    }
    fn append_decided(
        &self,
        id: &ThreadId,
        build: &mut dyn FnMut(&ThreadCard) -> Vec<LogEvent>,
    ) -> StoreResult<Option<Appended>> {
        self.inner.append_decided(id, build)
    }
    fn card(&self, id: &ThreadId) -> Option<ThreadCard> {
        self.inner.card(id)
    }
    fn fold(&self, id: &ThreadId) -> Option<Fold> {
        self.inner.fold(id)
    }
    fn cards(&self) -> Vec<ThreadCard> {
        self.card_copies.fetch_add(1, Ordering::SeqCst);
        self.inner.cards()
    }
    fn any_card(&self, pred: &mut dyn FnMut(&ThreadCard) -> bool) -> bool {
        self.inner.any_card(pred)
    }
    fn cards_where(&self, pred: &mut dyn FnMut(&ThreadCard) -> bool) -> Vec<ThreadCard> {
        self.inner.cards_where(pred)
    }
    fn cards_after(&self, after: Option<&CardCursor>) -> CardsAfter {
        if after.is_none() {
            self.card_copies.fetch_add(1, Ordering::SeqCst);
        }
        self.inner.cards_after(after)
    }
    fn subscribe_cards(
        &self,
        after: Option<&CardCursor>,
    ) -> (CardsAfter, std::sync::mpsc::Receiver<StoreCardUpdate>) {
        self.inner.subscribe_cards(after)
    }
    fn delete(&self, id: &ThreadId) -> StoreResult<()> {
        self.inner.delete(id)
    }
    fn restore_from_staged_dir(
        &self,
        id: &ThreadId,
        staged_dir: &std::path::Path,
    ) -> StoreResult<ThreadCard> {
        self.inner.restore_from_staged_dir(id, staged_dir)
    }
    fn with_thread_write_gate(
        &self,
        id: &ThreadId,
        write: &mut dyn FnMut(&std::path::Path),
    ) -> StoreResult<()> {
        self.inner.with_thread_write_gate(id, write)
    }
    fn write_refusal(&self) -> Option<String> {
        self.inner.write_refusal()
    }
    fn thread_epoch(&self, id: &ThreadId) -> Option<Epoch> {
        self.inner.thread_epoch(id)
    }
    fn thread_incarnation(&self, id: &ThreadId) -> Option<u64> {
        self.inner.thread_incarnation(id)
    }
    fn last_seq(&self, id: &ThreadId) -> Option<u64> {
        self.inner.last_seq(id)
    }
    fn read_after(&self, id: &ThreadId, after: u64) -> StoreResult<Vec<LogLine>> {
        let lines = self.inner.read_after(id, after)?;
        self.count(lines.len());
        self.largest_reads
            .lock()
            .unwrap()
            .entry(std::thread::current().id())
            .and_modify(|largest| *largest = lines.len().max(*largest))
            .or_insert(lines.len());
        let hook = self.after_read.lock().unwrap().take();
        if let Some(hook) = hook {
            hook(&self.inner);
        }
        Ok(lines)
    }
    fn read_page(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<(Vec<LogLine>, bool)> {
        let page = self.inner.read_page(id, before, limit)?;
        self.count(page.0.len());
        Ok(page)
    }
    fn read_page_cursor(
        &self,
        id: &ThreadId,
        before: u64,
        limit: usize,
    ) -> StoreResult<(Vec<LogLine>, bool, Option<u64>)> {
        let page = self.inner.read_page_cursor(id, before, limit)?;
        self.count(page.0.len());
        Ok(page)
    }
    fn read_blob(&self, id: &ThreadId, blob: &BlobRef) -> StoreResult<Vec<u8>> {
        self.inner.read_blob(id, blob)
    }
    fn latest_checkpoint_seq(&self, id: &ThreadId) -> StoreResult<Option<u64>> {
        self.inner.latest_checkpoint_seq(id)
    }
    fn latest_run_started(&self, id: &ThreadId) -> StoreResult<Option<RunId>> {
        self.inner.latest_run_started(id)
    }
    fn flush(&self) -> StoreResult<()> {
        self.inner.flush()
    }
}
