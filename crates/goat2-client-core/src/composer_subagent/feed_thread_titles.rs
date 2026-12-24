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
    Item(Box<TurnThreadItemInput>),
    /// The text of a message the host or an agent wrote, such as a child thread's report. Never pass a person's message:
    /// a person can paste a report header.
    HostMessage(String),
    /// A row the app already read, such as a subagent, a bot card or the sender of a message.
    Name(FeedThreadName),
}

/// Which machine a row or a card means. Two machines can hold the same thread id, so a title belongs to an id and a place.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Place {
    Unknown,
    /// The machine this feed's thread runs on.
    Here,
    Machine {
        host: Option<String>,
        node_id: Option<String>,
    },
}

impl Place {
    fn named(host: Option<&str>, node_id: Option<&str>) -> Self {
        let host = trim_opt(host).map(str::to_lowercase);
        let node_id = trim_opt(node_id).map(str::to_owned);
        if host.is_none() && node_id.is_none() {
            Self::Unknown
        } else {
            Self::Machine { host, node_id }
        }
    }

    /// Whether both are one machine, or None when that cannot be told.
    fn same(&self, other: &Self) -> Option<bool> {
        match (self, other) {
            (Self::Unknown, _) | (_, Self::Unknown) => None,
            (Self::Here, Self::Here) => Some(true),
            (Self::Here, _) | (_, Self::Here) => Some(false),
            (
                Self::Machine { host, node_id },
                Self::Machine {
                    host: other_host,
                    node_id: other_node,
                },
            ) => match (node_id, other_node, host, other_host) {
                (Some(a), Some(b), _, _) => Some(a == b),
                (_, _, Some(a), Some(b)) => Some(a == b),
                _ => None,
            },
        }
    }
}

/// The newest names one place gives a thread, each with its position in the feed.
struct PlacedNames {
    place: Place,
    title: Option<(usize, String)>,
    sender_label: Option<(usize, String)>,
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
    names: HashMap<String, Vec<PlacedNames>>,
}

impl FeedThreadTitleIndex {
    pub fn build(entries: &[CrossThreadFeedEntry]) -> Self {
        let mut index = Self::default();
        for (position, entry) in entries.iter().enumerate() {
            match entry {
                CrossThreadFeedEntry::Item(item) => index.add_item(position, item),
                CrossThreadFeedEntry::HostMessage(text) => {
                    if let Some(report) = parse_child_completion_wake_header(text.trim_start()) {
                        let title = Some(report.title.as_str());
                        index.add(
                            position,
                            &report.child_thread_id,
                            title,
                            Place::Unknown,
                            false,
                        );
                    }
                }
                CrossThreadFeedEntry::Name(name) => index.add(
                    position,
                    &name.thread_id,
                    name.title.as_deref(),
                    Place::named(name.host.as_deref(), name.node_id.as_deref()),
                    name.is_sender_label,
                ),
            }
        }
        index
    }

    fn add_item(&mut self, position: usize, item: &TurnThreadItemInput) {
        if item.item_type == "thread_created" {
            if let Some(thread_id) = item.target_thread_id.as_deref() {
                let place = Place::named(
                    item.target_machine_name.as_deref(),
                    item.target_machine_node_id.as_deref(),
                );
                self.add(position, thread_id, item.title.as_deref(), place, false);
            }
            return;
        }
        for thread in read_goat_thread_call(item)
            .into_iter()
            .flat_map(|c| c.threads)
        {
            let place = if thread.is_here {
                Place::Here
            } else {
                Place::named(thread.host.as_deref(), thread.node_id.as_deref())
            };
            let title = thread.title.as_deref().or(thread.recorded_title.as_deref());
            self.add(position, &thread.thread_id, title, place, false);
        }
    }

    fn add(
        &mut self,
        position: usize,
        thread_id: &str,
        title: Option<&str>,
        place: Place,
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
        let place = match place {
            Place::Unknown => Place::named(None, id_node.as_deref()),
            known => known,
        };
        let places = self.names.entry(id).or_default();
        let at = places
            .iter()
            .position(|held| held.place == place)
            .unwrap_or_else(|| {
                places.push(PlacedNames {
                    place,
                    title: None,
                    sender_label: None,
                });
                places.len() - 1
            });
        let name = Some((position, title.to_owned()));
        if is_sender_label {
            places[at].sender_label = name;
        } else {
            places[at].title = name;
        }
    }

    /// The newest title the feed gives the thread. The id can carry its machine (env::id, goat2-remote:node:id).
    ///
    /// When the feed knows the id from different machines, only the asked machine's own names count, and a question
    /// that names no machine has no answer: the titles of two threads never mix.
    pub fn title_of(
        &self,
        thread_id: &str,
        host: Option<&str>,
        node_id: Option<&str>,
    ) -> Option<&str> {
        self.title_at(thread_id, Place::named(host, node_id))
    }

    fn title_at(&self, thread_id: &str, asked: Place) -> Option<&str> {
        let (id, id_node) = raw_thread(thread_id);
        let asked = match asked {
            Place::Unknown => Place::named(None, id_node.as_deref()),
            known => known,
        };
        let places = self.names.get(&id)?;
        let differ = |a: &Place, b: &Place| a.same(b) == Some(false);
        let mixed = places.iter().enumerate().any(|(at, held)| {
            differ(&held.place, &asked)
                || places[at + 1..]
                    .iter()
                    .any(|next| differ(&held.place, &next.place))
        });
        let newest = |name: fn(&PlacedNames) -> Option<&(usize, String)>| {
            places
                .iter()
                .filter(|held| !mixed || held.place.same(&asked) == Some(true))
                .filter_map(name)
                .max_by_key(|(position, _)| *position)
        };
        newest(|held| held.title.as_ref())
            .or_else(|| newest(|held| held.sender_label.as_ref()))
            .map(|(_, title)| title.as_str())
    }
}

/// The threads each run started or messaged, as collect_turn_thread_targets finds them, with every title the loaded feed
/// can give. An app calls this once for its feed.
pub fn collect_cross_thread_targets(entries: &[CrossThreadFeedEntry]) -> Vec<TurnThreadTarget> {
    let mut targets = collect_targets(entries.iter().filter_map(|entry| match entry {
        CrossThreadFeedEntry::Item(item) => Some(item.as_ref()),
        _ => None,
    }));
    if targets.iter().any(|target| target.title.is_none()) {
        let index = FeedThreadTitleIndex::build(entries);
        for target in targets.iter_mut().filter(|target| target.title.is_none()) {
            // A whole result without a machine says the thread runs on this one.
            let place = match Place::named(target.host.as_deref(), target.node_id.as_deref()) {
                Place::Unknown if target.placed => Place::Here,
                place => place,
            };
            target.title = index.title_at(&target.thread_id, place).map(str::to_owned);
        }
    }
    targets
}
