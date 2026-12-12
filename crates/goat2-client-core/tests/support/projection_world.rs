//! A projector test world: a real `ClientCore` and `CardIndexes`, one `RowProjector`, and the ported native feed
//! (`feed_reducer.rs`). [World::pump] drains the core into the projector and the projector into the feed (as JSON), and
//! checks after every pump that the feed accepted every batch and holds exactly the projector's rows.

#![allow(dead_code)] // discipline-allow: suppression-reason each test binary uses a different subset of these helpers

#[path = "feed_reducer.rs"]
pub mod feed_reducer;

use feed_reducer::NativeFeed;
use goat2_client_core::projection::{OpCounts, ProjectorOptions};
use goat2_client_core::{
    AppendOutcome, CardIndexes, ChildCard, ClientCore, FeedEntry, IndexNotifications, LogEvent,
    RowProjector, StreamKind, StreamScope, TextAppendInput, ThreadKey,
};
use serde_json::Value;

pub fn thread_scope(thread_id: &str) -> StreamScope {
    StreamScope::thread(ThreadKey {
        account_generation: 1,
        environment_id: "env-local".to_owned(),
        machine_id: None,
        thread_id: thread_id.to_owned(),
    })
}

pub fn bot_scope(bot_id: &str) -> StreamScope {
    StreamScope::GoatBot {
        account_generation: 1,
        environment_id: "env-local".to_owned(),
        machine_id: None,
        bot_id: bot_id.to_owned(),
    }
}

pub fn card(
    id: &str,
    parent: Option<&str>,
    status: &str,
    running: bool,
    excerpt: &str,
) -> ChildCard {
    ChildCard {
        id: id.to_owned(),
        node_id: None,
        parent_thread_id: parent.map(str::to_owned),
        launched_by: None,
        title: format!("title {id}"),
        status: status.to_owned(),
        active_run_id: running.then(|| format!("run-{id}")),
        active_run_started_at: None,
        latest_run_completed_at: None,
        latest_run_outcome: None,
        latest_answer_excerpt: excerpt.to_owned(),
        archived_at: None,
        fenced: false,
        needs_you_kind: None,
        open_asks: 0,
        provider_instance_id: "codex".to_owned(),
        model: "m".to_owned(),
    }
}

pub struct World {
    pub core: ClientCore,
    pub indexes: CardIndexes,
    pub proj: RowProjector,
    pub feed: NativeFeed,
    pub scope: StreamScope,
    /// Byte budget of each projector drain.
    pub budget: u64,
    /// Byte budget of each core drain.
    pub core_budget: u64,
    pub batches: Vec<String>,
    pub keep_batches: bool,
    /// The last structural list handed to the projector.
    pub entries: Vec<FeedEntry>,
    /// Compare every row after every n-th pump (1: always); the feed still applies and accepts every batch.
    pub check_every: u64,
    pumps: u64,
    seq: u64,
}

impl World {
    pub fn new(scope: StreamScope, options: ProjectorOptions) -> Self {
        let mut core = ClientCore::new();
        core.open_scope(&scope);
        Self {
            core,
            indexes: CardIndexes::new(None),
            proj: RowProjector::with_options(scope.clone(), options),
            feed: NativeFeed::default(),
            scope,
            budget: 1 << 20,
            core_budget: 1 << 20,
            batches: Vec::new(),
            keep_batches: false,
            entries: Vec::new(),
            check_every: 1,
            pumps: 0,
            seq: 0,
        }
    }

    pub fn thread(thread_id: &str) -> Self {
        Self::new(thread_scope(thread_id), ProjectorOptions::default())
    }

    pub fn set(&mut self, entries: Vec<FeedEntry>) {
        self.entries = entries.clone();
        self.proj
            .set_entries(entries, &self.indexes)
            .expect("entries are valid");
    }

    pub fn frame(
        &mut self,
        source: &str,
        item: &str,
        offset: u64,
        text: &str,
        kind: StreamKind,
    ) -> AppendOutcome {
        self.core.apply_text_append(
            &self.scope,
            &TextAppendInput {
                source_thread: source.to_owned(),
                item_id: item.to_owned(),
                offset,
                text: text.to_owned(),
                replace: false,
                stream_kind: Some(kind),
            },
        )
    }

    /// Appends `text` at the end of what the core holds for the item's live text.
    pub fn say(&mut self, source: &str, item: &str, text: &str) -> AppendOutcome {
        let offset = self
            .held_text(source, item)
            .map_or(0, |t| t.encode_utf16().count() as u64);
        self.frame(source, item, offset, text, StreamKind::AssistantText)
    }

    pub fn held_text(&self, source: &str, item: &str) -> Option<String> {
        self.core
            .texts(&self.scope, source)
            .into_iter()
            .find(|t| t.item.item_id == item)
            .map(|t| t.text)
    }

    pub fn log(&mut self, source: &str, event: LogEvent) {
        self.core.apply_log_event(&self.scope, source, &event);
    }

    pub fn next_seq(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }

    pub fn run_started(&mut self, source: &str, run: &str) {
        let seq = self.next_seq();
        self.log(
            source,
            LogEvent::RunStarted {
                seq,
                run_id: run.to_owned(),
            },
        );
    }

    pub fn item_completed(&mut self, source: &str, run: &str, item: &str) {
        let seq = self.next_seq();
        self.log(
            source,
            LogEvent::ItemCompleted {
                seq,
                run_id: run.to_owned(),
                item_id: item.to_owned(),
                output_persisted: false,
            },
        );
    }

    pub fn cards(&mut self, cards: Vec<ChildCard>) -> IndexNotifications {
        let told = self.indexes.record_cards(cards);
        self.proj.apply_index_notifications(&self.indexes, &told);
        told
    }

    /// Core -> projector (every batch, until nothing is queued).
    pub fn pump_core(&mut self) {
        loop {
            let batch = self.core.drain_changes(self.core_budget);
            self.proj
                .apply_change_batch(&batch)
                .expect("contiguous core batches");
            if !batch.has_more {
                break;
            }
        }
    }

    /// Projector -> feed, then check the feed equals the projector.
    pub fn pump_feed(&mut self) -> u64 {
        let mut n = 0;
        while let Some(batch) = self.proj.drain(self.budget) {
            let json = batch.to_json();
            self.feed.apply_json(&json);
            if self.keep_batches {
                self.batches.push(json);
            }
            n += 1;
        }
        self.pumps += 1;
        if self.pumps.is_multiple_of(self.check_every.max(1)) {
            self.check();
        }
        n
    }

    pub fn pump(&mut self) -> u64 {
        self.pump_core();
        self.pump_feed()
    }

    pub fn projected_rows(&self) -> Vec<Value> {
        self.proj
            .rows()
            .iter()
            .map(|row| serde_json::from_str(&row.to_json()).unwrap())
            .collect()
    }

    pub fn check(&self) {
        assert_eq!(
            self.feed.state.revision,
            self.proj.revision(),
            "feed and projector revisions"
        );
        assert_eq!(
            self.feed.rows(),
            self.projected_rows(),
            "feed rows equal the projector's rows"
        );
        // The contract reads an absent lane as {0, ""} and no op removes a lane, so the two are the same state.
        let normal = |rows: Vec<goat2_client_core::FeedRow>| -> Vec<goat2_client_core::FeedRow> {
            rows.into_iter()
                .map(|mut row| {
                    for lane in [&mut row.text, &mut row.output] {
                        if lane
                            .as_ref()
                            .is_some_and(|l| l.base == 0 && l.value.is_empty())
                        {
                            *lane = None;
                        }
                    }
                    row
                })
                .collect()
        };
        let (have, want) = (normal(self.proj.rows()), normal(self.proj.wanted_rows()));
        if have != want {
            panic!(
                "incremental rows differ from the rows worked out from scratch: {}",
                first_difference(&have, &want)
            );
        }
    }

    pub fn ids(&self) -> Vec<String> {
        self.feed
            .state
            .rows
            .iter()
            .map(|r| r["id"].as_str().unwrap().to_owned())
            .collect()
    }

    pub fn row(&self, id: &str) -> Value {
        self.feed
            .rows()
            .into_iter()
            .find(|r| r["id"] == id)
            .unwrap_or_else(|| panic!("no row {id}: {:?}", self.ids()))
    }

    pub fn text_of(&self, id: &str) -> Value {
        self.row(id)["text"]["value"].clone()
    }

    pub fn text_of_lane(&self, id: &str, lane: &str) -> Value {
        self.row(id)[lane]["value"].clone()
    }

    pub fn ops(&self) -> OpCounts {
        self.proj.stats().ops
    }
}

/// Ops made between two counts.
pub fn delta(before: OpCounts, after: OpCounts) -> OpCounts {
    OpCounts {
        insert: after.insert - before.insert,
        append_text: after.append_text - before.append_text,
        replace_text: after.replace_text - before.replace_text,
        update_item: after.update_item - before.update_item,
        remove: after.remove - before.remove,
        reset_window: after.reset_window - before.reset_window,
    }
}

fn lane_summary(lane: &Option<goat2_client_core::TextLane>) -> String {
    match lane {
        None => "-".to_owned(),
        Some(l) => format!("[{}, {} units]", l.base, l.value.encode_utf16().count()),
    }
}

/// The first row where two row lists differ, short enough to read.
pub fn first_difference(
    have: &[goat2_client_core::FeedRow],
    want: &[goat2_client_core::FeedRow],
) -> String {
    let ids =
        |rows: &[goat2_client_core::FeedRow]| rows.iter().map(|r| r.id.clone()).collect::<Vec<_>>();
    if ids(have) != ids(want) {
        return format!("order {:?} vs {:?}", ids(have), ids(want));
    }
    for (a, b) in have.iter().zip(want) {
        if a == b {
            continue;
        }
        let mut out = format!("row {}: ", a.id);
        if a.body != b.body {
            out.push_str(&format!("body {:?} vs {:?}; ", a.body, b.body));
        }
        for (name, x, y) in [("text", &a.text, &b.text), ("output", &a.output, &b.output)] {
            if x != y {
                let at = match (x, y) {
                    (Some(x), Some(y)) => x
                        .value
                        .chars()
                        .zip(y.value.chars())
                        .take_while(|(p, q)| p == q)
                        .count()
                        .to_string(),
                    _ => "-".to_owned(),
                };
                out.push_str(&format!(
                    "{name} {} vs {} (same for {at} chars); ",
                    lane_summary(x),
                    lane_summary(y)
                ));
            }
        }
        return out;
    }
    "no difference".to_owned()
}

impl World {
    /// An independent check of the card-backed rows: a fresh projector given only the same structural list and
    /// indexes must show the same child and follow rows (no cached card state can hide a stale row).
    pub fn check_cards_from_scratch(&self, options: ProjectorOptions) {
        let mut fresh = RowProjector::with_options(self.scope.clone(), options);
        fresh
            .set_entries(self.entries.clone(), &self.indexes)
            .expect("the same list");
        let cards = |rows: Vec<goat2_client_core::FeedRow>| -> Vec<goat2_client_core::FeedRow> {
            rows.into_iter()
                .filter(|row| row.id.starts_with("child:") || row.id.starts_with("follow:"))
                .collect()
        };
        assert_eq!(
            cards(self.proj.rows()),
            cards(fresh.rows()),
            "card rows equal a fresh projection"
        );
    }
}
