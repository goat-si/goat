//! Shared test helpers: frames, a manual clock, a recording listener, a deadlock guard, and a mirror that
//! rebuilds a scope from a `snapshot_window` plus later drained changes, as `ScopeWindow` documents.

#![allow(dead_code)] // discipline-allow: suppression-reason each test binary uses a different subset of these helpers

use goat2_client_core::{
    Change, ItemKey, LogEvent, StreamKind, StreamLane, StreamScope, TextAppendInput, ThreadCursor,
    ThreadKey, utf16_len,
};
use goat2_client_ffi::{
    ActivityListener, ChangeListener, ChangeSignal, ClientCoreEngine, IngestFrame, ListenerError,
    MonotonicClock, TransportActivity, WindowCursor, WindowEntry, WindowRequest,
};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

pub fn scope(thread_id: &str) -> StreamScope {
    StreamScope::thread(ThreadKey {
        account_generation: 1,
        environment_id: "env-local".to_owned(),
        machine_id: None,
        thread_id: thread_id.to_owned(),
    })
}

pub fn append(source: &str, item: &str, offset: u64, text: &str) -> IngestFrame {
    IngestFrame::TextAppend {
        frame: TextAppendInput {
            source_thread: source.to_owned(),
            item_id: item.to_owned(),
            offset,
            text: text.to_owned(),
            replace: false,
            stream_kind: None,
        },
    }
}

pub fn replace(source: &str, item: &str, text: &str) -> IngestFrame {
    replace_at(source, item, 0, text)
}

/// A `replace` frame that restarts the item's text at stream offset `offset`.
pub fn replace_at(source: &str, item: &str, offset: u64, text: &str) -> IngestFrame {
    IngestFrame::TextAppend {
        frame: TextAppendInput {
            source_thread: source.to_owned(),
            item_id: item.to_owned(),
            offset,
            text: text.to_owned(),
            replace: true,
            stream_kind: None,
        },
    }
}

pub fn command_output(source: &str, item: &str, offset: u64, text: &str) -> IngestFrame {
    IngestFrame::TextAppend {
        frame: TextAppendInput {
            source_thread: source.to_owned(),
            item_id: item.to_owned(),
            offset,
            text: text.to_owned(),
            replace: false,
            stream_kind: Some(StreamKind::CommandOutput),
        },
    }
}

pub fn log(source: &str, event: LogEvent) -> IngestFrame {
    IngestFrame::Log {
        source_thread: source.to_owned(),
        event,
    }
}

pub fn cursor(source: &str, epoch: &str, seq: u64) -> IngestFrame {
    IngestFrame::Cursor {
        source_thread: source.to_owned(),
        cursor: ThreadCursor {
            epoch: epoch.to_owned(),
            seq,
        },
    }
}

/// A clock the test moves by hand.
#[derive(Clone, Default)]
pub struct ManualClock(pub Arc<AtomicU64>);

impl ManualClock {
    pub fn set(&self, ms: u64) {
        self.0.store(ms, Ordering::SeqCst);
    }
}

impl MonotonicClock for ManualClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

/// Records every call it gets.
#[derive(Default)]
pub struct Recorder {
    pub wakes: Mutex<Vec<ChangeSignal>>,
    pub beats: Mutex<Vec<TransportActivity>>,
}

impl Recorder {
    pub fn wakes(&self) -> Vec<ChangeSignal> {
        self.wakes.lock().unwrap().clone()
    }

    pub fn beats(&self) -> Vec<TransportActivity> {
        self.beats.lock().unwrap().clone()
    }
}

impl ChangeListener for Recorder {
    fn on_changes_available(&self, signal: ChangeSignal) -> Result<(), ListenerError> {
        self.wakes.lock().unwrap().push(signal);
        Ok(())
    }
}

impl ActivityListener for Recorder {
    fn on_transport_activity(&self, activity: TransportActivity) -> Result<(), ListenerError> {
        self.beats.lock().unwrap().push(activity);
        Ok(())
    }
}

/// Run `body` on its own thread and fail (instead of hanging) when it does not finish: a lock held across a
/// listener call deadlocks a re-entrant call.
pub fn within_deadline<T: Send + 'static>(body: impl FnOnce() -> T + Send + 'static) -> T {
    let (done, finished) = mpsc::channel();
    std::thread::spawn(move || {
        let _ = done.send(body());
    });
    finished
        .recv_timeout(Duration::from_secs(20))
        .expect("the engine deadlocked or the body panicked")
}

/// One held lane of one item. Live text compares by kind, base and text: `TextSnapshot` carries no rev.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    pub kind: StreamKind,
    pub base: u64,
    pub text: String,
    pub rev: u64,
    pub finished_run_id: Option<String>,
}

pub type Key = (StreamScope, ItemKey, StreamLane);

/// What a client rebuilds from windows and changes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mirror {
    pub held: BTreeMap<Key, Held>,
}

impl Mirror {
    /// Apply one window page (`after`: the previous page's cursor); returns the page's continuation.
    pub fn window_page(
        &mut self,
        engine: &ClientCoreEngine,
        scope: &StreamScope,
        after: Option<WindowCursor>,
        page_bytes: u64,
    ) -> PageNext {
        let page = engine
            .snapshot_window(
                scope.clone(),
                WindowRequest {
                    source_thread: None,
                    after,
                    byte_budget: page_bytes,
                },
            )
            .unwrap();
        let entries = page.entries.clone();
        self.insert_entries(scope, page.entries);
        PageNext {
            entries,
            next: page.next,
        }
    }

    fn insert_entries(&mut self, scope: &StreamScope, entries: Vec<WindowEntry>) {
        for entry in entries {
            match entry {
                WindowEntry::Text { snapshot } => {
                    self.held.insert(
                        (scope.clone(), snapshot.item, StreamLane::Text),
                        Held {
                            kind: snapshot.kind,
                            base: snapshot.base_utf16,
                            text: snapshot.text,
                            rev: 0,
                            finished_run_id: None,
                        },
                    );
                }
                WindowEntry::ToolOutput { snapshot } => {
                    self.held.insert(
                        (scope.clone(), snapshot.item, StreamLane::ToolOutput),
                        Held {
                            kind: snapshot.kind,
                            base: snapshot.base,
                            text: snapshot.text,
                            rev: snapshot.rev,
                            finished_run_id: snapshot.finished_run_id,
                        },
                    );
                }
            }
        }
    }

    /// Every page of a scope's window, pages of page_bytes, calling between() after each page that has a next one.
    pub fn from_window_with(
        engine: &ClientCoreEngine,
        scope: &StreamScope,
        page_bytes: u64,
        mut between: impl FnMut(),
    ) -> Self {
        let mut mirror = Self::default();
        let mut after: Option<WindowCursor> = None;
        loop {
            let page = mirror.window_page(engine, scope, after.clone(), page_bytes);
            match page.next {
                Some(next) => {
                    assert!(
                        after.as_ref().is_none_or(|a| &next > a),
                        "every page makes progress"
                    );
                    after = Some(next);
                    between();
                }
                None => return mirror,
            }
        }
    }

    /// Every page of a scope's window, with no frames between pages.
    pub fn from_window(engine: &ClientCoreEngine, scope: &StreamScope, page_bytes: u64) -> Self {
        Self::from_window_with(engine, scope, page_bytes, || {})
    }

    /// The comparable view: live text keeps kind, base and text.
    pub fn comparable(&self) -> BTreeMap<Key, Held> {
        self.held
            .iter()
            .map(|(key, held)| {
                let mut held = held.clone();
                if key.2 == StreamLane::Text {
                    held.rev = 0;
                    held.finished_run_id = None;
                }
                (key.clone(), held)
            })
            .collect()
    }

    /// Apply one change with the rules `ScopeWindow` documents for changes queued before a window.
    pub fn apply(&mut self, change: &Change) {
        match change {
            Change::TextReplaced {
                scope,
                item,
                lane,
                kind,
                base,
                text,
                rev,
            } => {
                self.held.insert(
                    (scope.clone(), item.clone(), *lane),
                    Held {
                        kind: kind.clone(),
                        base: *base,
                        text: text.clone(),
                        rev: *rev,
                        finished_run_id: None,
                    },
                );
            }
            Change::TextAppended {
                scope,
                item,
                lane,
                kind,
                offset,
                text,
                base,
                rev,
            } => {
                let Some(held) = self.held.get_mut(&(scope.clone(), item.clone(), *lane)) else {
                    return;
                };
                let end = held.base + utf16_len(&held.text);
                if *offset > end {
                    return;
                }
                if offset + utf16_len(text) <= end {
                    return;
                }
                held.text.push_str(&text[byte_at(text, end - offset)..]);
                if *base > held.base {
                    let cut = byte_at(&held.text, base - held.base);
                    held.text.drain(..cut);
                    held.base = *base;
                }
                held.kind = kind.clone();
                held.rev = *rev;
            }
            Change::ItemCleared { scope, item, lane } => {
                self.held.remove(&(scope.clone(), item.clone(), *lane));
            }
            Change::ToolOutputFinished {
                scope,
                item,
                finished_run_id,
            } => {
                if let Some(held) =
                    self.held
                        .get_mut(&(scope.clone(), item.clone(), StreamLane::ToolOutput))
                {
                    held.finished_run_id = Some(finished_run_id.clone());
                }
            }
            Change::SourceReset {
                scope,
                source_thread,
            } => self
                .held
                .retain(|(s, item, _), _| !(s == scope && &item.source_thread == source_thread)),
            Change::ScopeRemoved { scope } => self.held.retain(|(s, _, _), _| s != scope),
            Change::ResyncNeeded { .. } => {}
        }
    }

    /// Drain everything queued, `budget` at a time, applying it.
    pub fn drain_all(&mut self, engine: &ClientCoreEngine, budget: u64) -> u64 {
        loop {
            let batch = engine.drain_changes(budget).unwrap();
            for change in &batch.changes {
                self.apply(change);
            }
            if !batch.has_more {
                return batch.revision;
            }
        }
    }
}

/// Byte index of UTF-16 unit `unit` in `text` (never inside a surrogate pair in these tests).
pub fn byte_at(text: &str, unit: u64) -> usize {
    let mut seen = 0u64;
    for (byte, c) in text.char_indices() {
        if seen == unit {
            return byte;
        }
        seen += c.len_utf16() as u64;
        assert!(seen <= unit, "unit {unit} falls inside a surrogate pair");
    }
    assert_eq!(seen, unit, "unit past the end");
    text.len()
}

/// One applied window page and where the next one starts.
pub struct PageNext {
    pub entries: Vec<WindowEntry>,
    pub next: Option<WindowCursor>,
}
