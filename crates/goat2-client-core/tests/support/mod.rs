//! Shared test helpers: a consumer that rebuilds state from drained change batches, and scopes.

#![allow(dead_code)] // discipline-allow: suppression-reason each test binary uses a different subset of these helpers

use goat2_client_core::{
    Change, ChangeBatch, ClientCore, ItemKey, StreamKind, StreamLane, StreamScope, ThreadKey,
    utf16_len,
};
use std::collections::BTreeMap;

pub fn thread_scope(thread_id: &str) -> StreamScope {
    StreamScope::thread(ThreadKey {
        account_generation: 1,
        environment_id: "env-local".to_owned(),
        machine_id: None,
        thread_id: thread_id.to_owned(),
    })
}

/// One held lane of one item, as a consumer sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Held {
    pub kind: StreamKind,
    pub base: u64,
    pub text: String,
    pub rev: u64,
    pub finished_run_id: Option<String>,
}

type Key = (StreamScope, ItemKey, StreamLane);

/// Applies batches exactly as the contract in `goat2_client_core::changes` describes.
#[derive(Debug, Default)]
pub struct Consumer {
    pub held: BTreeMap<Key, Held>,
    pub revision: u64,
    pub resyncs: Vec<(StreamScope, ItemKey, StreamLane)>,
}

impl Consumer {
    pub fn apply(&mut self, batch: &ChangeBatch) {
        assert_eq!(batch.from_revision, self.revision, "batches are contiguous");
        assert!(batch.revision >= self.revision, "revision never goes back");
        self.revision = batch.revision;
        for change in &batch.changes {
            self.apply_change(change);
        }
    }

    pub fn apply_change(&mut self, change: &Change) {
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
                assert!(
                    base <= offset,
                    "an append never starts before its base: {change:?}"
                );
                let held = self
                    .held
                    .get_mut(&(scope.clone(), item.clone(), *lane))
                    .unwrap_or_else(|| {
                        panic!("append to an item the consumer does not hold: {change:?}")
                    });
                assert_eq!(
                    held.base + utf16_len(&held.text),
                    *offset,
                    "append at the held end: {change:?}"
                );
                held.text.push_str(text);
                drop_front_units(&mut held.text, base - held.base);
                held.base = *base;
                held.kind = kind.clone();
                held.rev = *rev;
            }
            Change::ItemCleared { scope, item, lane } => {
                assert!(
                    self.held
                        .remove(&(scope.clone(), item.clone(), *lane))
                        .is_some(),
                    "clear of an item the consumer does not hold: {change:?}"
                );
            }
            Change::ToolOutputFinished {
                scope,
                item,
                finished_run_id,
            } => {
                let held = self
                    .held
                    .get_mut(&(scope.clone(), item.clone(), StreamLane::ToolOutput))
                    .unwrap_or_else(|| {
                        panic!("finish of an output the consumer does not hold: {change:?}")
                    });
                held.finished_run_id = Some(finished_run_id.clone());
            }
            Change::SourceReset {
                scope,
                source_thread,
            } => {
                self.held.retain(|(s, item, _), _| {
                    !(s == scope && &item.source_thread == source_thread)
                });
            }
            Change::ScopeRemoved { scope } => self.held.retain(|(s, _, _), _| s != scope),
            Change::ResyncNeeded { scope, item, lane } => {
                self.resyncs.push((scope.clone(), item.clone(), *lane));
            }
        }
    }

    /// Drain everything the core queued, `budget` at a time.
    pub fn drain_all(&mut self, core: &mut ClientCore, budget: u64) -> usize {
        let mut batches = 0;
        loop {
            let batch = core.drain_changes(budget);
            self.apply(&batch);
            batches += 1;
            if !batch.has_more {
                assert_eq!(
                    batch.revision,
                    core.revision(),
                    "a drained queue reports the core revision"
                );
                return batches;
            }
            assert!(!batch.changes.is_empty(), "every drain makes progress");
        }
    }
}

/// What the core holds, in the consumer's shape.
pub fn core_view(core: &ClientCore) -> BTreeMap<Key, Held> {
    let mut view = BTreeMap::new();
    for scope in core.scopes() {
        for source in core.source_threads(&scope) {
            for text in core.texts(&scope, &source) {
                view.insert(
                    (scope.clone(), text.item, StreamLane::Text),
                    Held {
                        kind: text.kind,
                        base: 0,
                        text: text.text,
                        rev: 0,
                        finished_run_id: None,
                    },
                );
            }
            for output in core.tool_outputs(&scope, &source) {
                view.insert(
                    (scope.clone(), output.item, StreamLane::ToolOutput),
                    Held {
                        kind: output.kind,
                        base: output.base,
                        text: output.text,
                        rev: output.rev,
                        finished_run_id: output.finished_run_id,
                    },
                );
            }
        }
    }
    view
}

fn drop_front_units(text: &mut String, units: u64) {
    let mut seen = 0u64;
    let mut cut = text.len();
    for (byte, c) in text.char_indices() {
        if seen >= units {
            cut = byte;
            break;
        }
        seen += c.len_utf16() as u64;
    }
    assert!(seen >= units, "dropping past the held text");
    if seen == units && cut == text.len() && units > 0 {
        text.clear();
        return;
    }
    assert_eq!(seen, units, "the base never splits a surrogate pair");
    text.drain(..cut);
}
