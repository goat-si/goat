// Parity-Pair: packages/goat2-client/runtime/shared/turnThreadTargets.ts
//! Titles of other threads that the loaded feed itself names. A card for a thread no list holds finds its title here, so
//! a missing title never costs a request.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use super::child_kind::trim_opt;
use super::turn_thread_cards::{
    TurnThreadItemInput, TurnThreadTarget, collect_targets, read_goat_thread_call,
};
use crate::indexes::decode_remote_machine_thread_id;
use crate::internal_delivery::{parse_child_completion_wake_header, short_thread_id_label};

/// What one loaded feed row says about another thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedThreadName {
    pub thread_id: String,
    pub title: Option<String>,
    /// Name of the machine the thread is on, when the row says so.
    pub host: Option<String>,
    pub node_id: Option<String>,
    /// The title is only what a message calls its sender. A real title goes before it.
    #[serde(default)]
    pub is_sender_label: bool,
}

/// One loaded feed row, in feed order. Rows that say nothing about another thread can be left out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "value", rename_all = "camelCase")]
pub enum CrossThreadFeedEntry {
    /// A turn item: a tool call or a thread_created item.
    Item(TurnThreadItemInput),
    /// The text of a message the host or an agent wrote, such as a child thread's report. Never pass a person's message:
    /// a person can paste a report header.
    HostMessage(String),
    /// A row the app already read, such as a subagent, a bot card or the sender of a message.
    Name(FeedThreadName),
}

struct HeldName {
    title: String,
    host: Option<String>,
    node_id: Option<String>,
    is_sender_label: bool,
}

impl HeldName {
    /// Two machines can hold the same thread id, so machines that are both named have to match.
    fn can_be_on(&self, host: Option<&str>, node_id: Option<&str>) -> bool {
        if let (Some(held), Some(asked)) = (self.node_id.as_deref(), node_id) {
            return held == asked;
        }
        match (self.host.as_deref(), host) {
            (Some(held), Some(asked)) => held.to_lowercase() == asked.to_lowercase(),
            _ => true,
        }
    }
}

/// The thread's id on its own machine, and that machine when the id names it.
fn raw_thread(thread_id: &str) -> (String, Option<String>) {
    let id = thread_id.trim();
    let id = id.split_once("::").map_or(id, |(_, raw)| raw).trim();
    match decode_remote_machine_thread_id(id) {
        Some(remote) => (remote.thread_id, Some(remote.node_id)),
        None => (id.to_owned(), None),
    }
}

/// The titles the loaded feed gives other threads. Build it again when the feed changes.
#[derive(Default)]
pub struct FeedThreadTitleIndex {
    names: HashMap<String, Vec<HeldName>>,
}

impl FeedThreadTitleIndex {
    pub fn build(entries: &[CrossThreadFeedEntry]) -> Self {
        let mut index = Self::default();
        for entry in entries {
            match entry {
                CrossThreadFeedEntry::Item(item) => index.add_item(item),
                CrossThreadFeedEntry::HostMessage(text) => {
                    if let Some(report) = parse_child_completion_wake_header(text.trim_start()) {
                        index.add(
                            &report.child_thread_id,
                            Some(&report.title),
                            None,
                            None,
                            false,
                        );
                    }
                }
                CrossThreadFeedEntry::Name(name) => index.add(
                    &name.thread_id,
                    name.title.as_deref(),
                    name.host.as_deref(),
                    name.node_id.as_deref(),
                    name.is_sender_label,
                ),
            }
        }
        index
    }

    fn add_item(&mut self, item: &TurnThreadItemInput) {
        if item.item_type == "thread_created" {
            if let Some(thread_id) = item.target_thread_id.as_deref() {
                self.add(
                    thread_id,
                    item.title.as_deref(),
                    item.target_machine_name.as_deref(),
                    item.target_machine_node_id.as_deref(),
                    false,
                );
            }
            return;
        }
        for thread in read_goat_thread_call(item)
            .into_iter()
            .flat_map(|c| c.threads)
        {
            self.add(
                &thread.thread_id,
                thread.title.as_deref().or(thread.recorded_title.as_deref()),
                thread.host.as_deref(),
                thread.node_id.as_deref(),
                false,
            );
        }
    }

    fn add(
        &mut self,
        thread_id: &str,
        title: Option<&str>,
        host: Option<&str>,
        node_id: Option<&str>,
        is_sender_label: bool,
    ) {
        let (id, id_node) = raw_thread(thread_id);
        let Some(title) = trim_opt(title) else {
            return;
        };
        // An id in place of a title is what a row shows when it has none.
        if id.is_empty() || title == id || title == short_thread_id_label(&id) {
            return;
        }
        self.names.entry(id).or_default().push(HeldName {
            title: title.to_owned(),
            host: trim_opt(host).map(str::to_owned),
            node_id: trim_opt(node_id).map(str::to_owned).or(id_node),
            is_sender_label,
        });
    }

    /// The newest title the feed gives the thread. The id can carry its machine (env::id, goat2-remote:node:id).
    pub fn title_of(
        &self,
        thread_id: &str,
        host: Option<&str>,
        node_id: Option<&str>,
    ) -> Option<&str> {
        let (id, id_node) = raw_thread(thread_id);
        let host = trim_opt(host);
        let node_id = trim_opt(node_id).or(id_node.as_deref());
        let names = self.names.get(&id)?;
        let newest = |label: bool| {
            names
                .iter()
                .rev()
                .find(|name| name.is_sender_label == label && name.can_be_on(host, node_id))
        };
        newest(false)
            .or_else(|| newest(true))
            .map(|name| name.title.as_str())
    }
}

/// The threads each run started or messaged, as collect_turn_thread_targets finds them, with every title the loaded feed
/// can give. An app calls this once for its feed.
pub fn collect_cross_thread_targets(entries: &[CrossThreadFeedEntry]) -> Vec<TurnThreadTarget> {
    let mut targets = collect_targets(entries.iter().filter_map(|entry| match entry {
        CrossThreadFeedEntry::Item(item) => Some(item),
        _ => None,
    }));
    if targets.iter().any(|target| target.title.is_none()) {
        let index = FeedThreadTitleIndex::build(entries);
        for target in targets.iter_mut().filter(|target| target.title.is_none()) {
            target.title = index
                .title_of(
                    &target.thread_id,
                    target.host.as_deref(),
                    target.node_id.as_deref(),
                )
                .map(str::to_owned);
        }
    }
    targets
}
