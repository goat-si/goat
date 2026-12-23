// Parity-Pair: packages/goat2-client/src/testing/inboxFleet.ts
//! The Inbox lists of every paired computer, kept apart, and the one list a person sees.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

use super::actions::InboxRequestFacts;
use super::is_owner_only_request;
use super::record::{self, Record};
use crate::indexes::decode_remote_machine_thread_id;

/// Most bytes one computer's list may hold.
pub const MAX_INBOX_LIST_JSON_BYTES: usize = 32 * 1024 * 1024;

/// How far a listed request is from being answered, before anything of its thread was read.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum InboxReadiness {
    /// The list holds the whole request.
    Ready,
    /// The list holds a summary or a shortened copy. The request itself is in its thread.
    #[default]
    NeedsLoading,
    /// Only the app of the computer that asks takes this answer.
    OwnerOnly,
    /// This version cannot answer it. The thread shows it.
    Unsupported,
}

/// A computer this device is paired with.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxComputer {
    pub environment_id: String,
    /// The id a hub uses for this computer.
    #[serde(default)]
    pub node_id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    pub is_connected: bool,
}

/// The computer that asks, as a command to a hub names it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxMachineRef {
    pub node_id: String,
    pub name: String,
}

/// One request, listed once however many computers know of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxRow {
    /// Names the request, whichever computer's record is shown.
    pub key: String,
    /// The computer whose record is shown, and the record's item id.
    pub environment_id: String,
    pub item_id: String,
    /// The computer that asks: its environment id when this device is paired with it, else its node id.
    pub owner_id: String,
    pub owner_name: Option<String>,
    /// The thread's id on the computer that asks.
    pub thread_id: String,
    /// None while only the thread names the request.
    pub request_id: Option<String>,
    pub title: String,
    pub created_at: String,
    pub readiness: InboxReadiness,
    /// Changes when a summary stands for the thread's next request. For [super::InboxRequestEvent::Listed].
    pub revision: String,
    pub facts: InboxRequestFacts,
    /// Asked of the parent agent first, so it does not count as waiting for the person.
    pub routed_to_parent: bool,
    /// The computer that takes the answer, and the `machine` the command names when that one is a hub.
    pub route_environment_id: String,
    pub route_machine: Option<InboxMachineRef>,
    /// False when the computer that takes the answer is known to be disconnected.
    pub is_connected: bool,
}

/// What a card, a notification or a link knows about a request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct InboxRequestRef {
    /// The computer that listed or announced it.
    pub environment_id: Option<String>,
    /// The thread, with or without the `goat2-remote:` form of another computer's thread.
    pub thread_id: Option<String>,
    /// An item id. An id that names no item is read as a request id.
    pub item_id: Option<String>,
    pub request_id: Option<String>,
}

/// Where one answer goes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InboxAnswerTarget {
    pub environment_id: String,
    pub machine: Option<InboxMachineRef>,
    pub thread_id: String,
    pub request_id: String,
    /// The row the answer belongs to.
    pub key: String,
    pub is_connected: bool,
}

/// Why no answer can be sent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Error)]
#[serde(rename_all = "camelCase")]
pub enum InboxAnswerRefusal {
    #[error("no list holds this request")]
    NotFound,
    #[error("more than one request fits")]
    Ambiguous,
    #[error("only the computer that asks takes this answer")]
    OwnerOnly,
    #[error("the request has to be read from its thread first")]
    NeedsLoading,
    #[error("the list names another request now")]
    RequestChanged,
    #[error("this version cannot answer the request")]
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum InboxListError {
    #[error("the list is over {max_bytes} bytes")]
    TooLarge { max_bytes: u64 },
    #[error("the list is not a JSON array: {reason}")]
    InvalidJson { reason: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InboxListReport {
    /// False when the list says the same as the one before.
    pub changed: bool,
    /// Open requests in the list.
    pub listed: u32,
}

/// Every computer's Inbox list. See the module docs of [super].
#[derive(Debug, Clone, Default)]
pub struct InboxFleet {
    computers: BTreeMap<String, InboxComputer>,
    lists: BTreeMap<String, Vec<Record>>,
}

/// One record as one computer lists it.
#[derive(Clone, Copy)]
struct View<'a> {
    environment_id: &'a str,
    owner_id: &'a str,
    record: &'a Record,
}

impl View<'_> {
    fn is_direct(&self) -> bool {
        self.owner_id == self.environment_id
    }

    fn is_whole(&self) -> bool {
        self.record.readiness == InboxReadiness::Ready
    }

    fn key(&self) -> String {
        let record = self.record;
        match &record.request_id {
            Some(request) => format!("{}\u{1f}{}\u{1f}{request}", self.owner_id, record.thread_id),
            None => format!(
                "{}\u{1f}{}\u{1f}\u{1f}{}",
                self.owner_id, record.thread_id, record.item_id
            ),
        }
    }

    fn is_same_ask(&self, other: &View<'_>) -> bool {
        self.owner_id == other.owner_id
            && self.record.thread_id == other.record.thread_id
            && self.record.facts.kind == other.record.facts.kind
    }

    /// The better record of one request first: a whole one, then the asking computer's own, then a fixed order.
    fn rank(&self, other: &View<'_>) -> Ordering {
        other
            .is_whole()
            .cmp(&self.is_whole())
            .then_with(|| other.is_direct().cmp(&self.is_direct()))
            .then_with(|| self.environment_id.cmp(other.environment_id))
            .then_with(|| self.record.item_id.cmp(&other.record.item_id))
    }
}

/// False when an item id names another thread. A host writes `pending:<thread>:<request>` and `decision:<thread>:<request>`.
fn fits_item(item_id: &str, thread_id: &str) -> bool {
    ["pending:", "decision:"]
        .iter()
        .find_map(|prefix| item_id.strip_prefix(prefix))
        .and_then(|rest| {
            rest.strip_prefix(thread_id)
                .map(|rest| rest.starts_with(':'))
                .or(Some(false))
        })
        .unwrap_or(true)
}

/// A summary that another record already covers. The computer that asks speaks for its own threads, and of two hubs the one
/// that names the request wins.
fn is_covered(view: &View<'_>, all: &[View<'_>]) -> bool {
    if view.is_direct() || view.is_whole() {
        return false;
    }
    all.iter().any(|other| {
        (other.is_direct()
            && other.owner_id == view.owner_id
            && other.record.thread_id == view.record.thread_id)
            || (view.record.request_id.is_none()
                && view.is_same_ask(other)
                && (other.record.request_id.is_some()
                    || (other.record.request_id.is_none() && other.rank(view).is_lt())))
    })
}

impl InboxFleet {
    pub fn new() -> Self {
        Self::default()
    }

    /// Replaces what is known about the paired computers. Lists stay: only [Self::remove_computer] drops one. A computer that
    /// is missing here counts as connected, because its list came over a connection. Returns whether anything changed.
    pub fn set_computers(&mut self, computers: Vec<InboxComputer>) -> bool {
        let next: BTreeMap<String, InboxComputer> = computers
            .into_iter()
            .filter(|computer| !computer.environment_id.is_empty())
            .map(|computer| (computer.environment_id.clone(), computer))
            .collect();
        let changed = next != self.computers;
        self.computers = next;
        changed
    }

    /// Takes the whole list of one computer in place of its last one.
    pub fn apply_list(&mut self, environment_id: &str, items: &[Value]) -> InboxListReport {
        let records: Vec<Record> = items.iter().filter_map(record::read).collect();
        let listed = u32::try_from(records.len()).unwrap_or(u32::MAX);
        let changed = self.lists.get(environment_id) != Some(&records);
        self.lists.insert(environment_id.to_owned(), records);
        InboxListReport { changed, listed }
    }

    /// [Self::apply_list] from the JSON array of items. A list that cannot be read changes nothing.
    pub fn apply_list_json(
        &mut self,
        environment_id: &str,
        items_json: &str,
    ) -> Result<InboxListReport, InboxListError> {
        if items_json.len() > MAX_INBOX_LIST_JSON_BYTES {
            return Err(InboxListError::TooLarge {
                max_bytes: MAX_INBOX_LIST_JSON_BYTES as u64,
            });
        }
        let items: Vec<Value> =
            serde_json::from_str(items_json).map_err(|error| InboxListError::InvalidJson {
                // The position only. The text of a list never goes to a log.
                reason: format!("line {} column {}", error.line(), error.column()),
            })?;
        Ok(self.apply_list(environment_id, &items))
    }

    /// Drops one computer and its list, and nothing that another computer listed.
    pub fn remove_computer(&mut self, environment_id: &str) -> bool {
        let known = self.computers.remove(environment_id).is_some();
        self.lists.remove(environment_id).is_some() || known
    }

    fn is_connected(&self, environment_id: &str) -> bool {
        match self.computers.get(environment_id) {
            Some(computer) => computer.is_connected,
            None => self.lists.contains_key(environment_id),
        }
    }

    fn owner_of<'a>(&'a self, environment_id: &'a str, record: &'a Record) -> &'a str {
        let Some(node) = record.machine_node.as_deref() else {
            return environment_id;
        };
        self.environment_of(node).unwrap_or(node)
    }

    fn environment_of(&self, node: &str) -> Option<&str> {
        self.computers
            .values()
            .find(|computer| {
                computer.environment_id == node || computer.node_id.as_deref() == Some(node)
            })
            .map(|computer| computer.environment_id.as_str())
    }

    fn views(&self, connected: bool) -> Vec<View<'_>> {
        self.lists
            .iter()
            .filter(|(environment_id, _)| self.is_connected(environment_id) == connected)
            .flat_map(|(environment_id, records)| {
                records.iter().map(move |record| View {
                    environment_id,
                    owner_id: self.owner_of(environment_id, record),
                    record,
                })
            })
            .collect()
    }

    fn row(&self, view: &View<'_>) -> InboxRow {
        let record = view.record;
        let own_name = self
            .computers
            .get(view.owner_id)
            .and_then(|computer| computer.name.clone())
            .filter(|name| !name.is_empty());
        let is_direct_route = view.is_direct() || self.is_connected(view.owner_id);
        let route_machine = match &record.machine_node {
            Some(node) if !is_direct_route => Some(InboxMachineRef {
                node_id: node.clone(),
                name: record.machine_name.clone().unwrap_or_else(|| node.clone()),
            }),
            _ => None,
        };
        let route_environment_id = if is_direct_route {
            view.owner_id
        } else {
            view.environment_id
        };
        InboxRow {
            key: view.key(),
            environment_id: view.environment_id.to_owned(),
            item_id: record.item_id.clone(),
            owner_id: view.owner_id.to_owned(),
            owner_name: own_name.or_else(|| record.machine_name.clone()),
            thread_id: record.thread_id.clone(),
            request_id: record.request_id.clone(),
            title: record.title.clone(),
            created_at: record.created_at.clone(),
            readiness: record.readiness,
            revision: format!("{}\u{1f}{}", record.created_at, record.title),
            facts: record.facts.clone(),
            routed_to_parent: record.routed_to_parent,
            is_connected: self.is_connected(route_environment_id),
            route_environment_id: route_environment_id.to_owned(),
            route_machine,
        }
    }

    /// The open requests of all connected computers, each once, newest first. The order in which the lists came changes
    /// nothing.
    pub fn rows(&self) -> Vec<InboxRow> {
        let all = self.views(true);
        let mut best: BTreeMap<String, View<'_>> = BTreeMap::new();
        for view in all.iter().filter(|view| !is_covered(view, &all)) {
            best.entry(view.key())
                .and_modify(|kept| {
                    if view.rank(kept).is_lt() {
                        *kept = *view;
                    }
                })
                .or_insert(*view);
        }
        let mut rows: Vec<InboxRow> = best.values().map(|view| self.row(view)).collect();
        rows.sort_by(|a, b| {
            b.created_at
                .cmp(&a.created_at)
                .then_with(|| a.item_id.cmp(&b.item_id))
                .then_with(|| a.key.cmp(&b.key))
        });
        rows
    }

    /// The row that a card, a notification or a link means. A hub's summary leads to the record of the computer that asks. A
    /// request that only a disconnected computer listed is found too.
    pub fn find(&self, wanted: &InboxRequestRef) -> Result<InboxRow, InboxAnswerRefusal> {
        use InboxAnswerRefusal::{Ambiguous, NotFound, RequestChanged};
        let connected = self.find_in(&self.views(true), wanted);
        let is_given = |id: &Option<String>| id.as_deref().is_some_and(|id| !id.is_empty());
        let row = match connected {
            Err(NotFound) => self.find_in(&self.views(false), wanted)?,
            // The id alone may also name a request of a computer that is away.
            Ok(row) if !is_given(&wanted.environment_id) && !is_given(&wanted.thread_id) => {
                match self.find_in(&self.views(false), wanted) {
                    Err(Ambiguous) => return Err(Ambiguous),
                    Ok(away)
                        if (&away.owner_id, &away.thread_id) != (&row.owner_id, &row.thread_id) =>
                    {
                        return Err(Ambiguous);
                    }
                    _ => row,
                }
            }
            found => found?,
        };
        // The summary that named no request leads to another one by now.
        let asked = wanted.request_id.as_deref().filter(|id| !id.is_empty());
        match (asked, row.request_id.as_deref()) {
            (Some(asked), Some(listed)) if asked != listed => Err(RequestChanged),
            _ => Ok(row),
        }
    }

    fn find_in(
        &self,
        all: &[View<'_>],
        wanted: &InboxRequestRef,
    ) -> Result<InboxRow, InboxAnswerRefusal> {
        let remote = wanted
            .thread_id
            .as_deref()
            .and_then(decode_remote_machine_thread_id);
        let thread = remote
            .as_ref()
            .map(|remote| remote.thread_id.as_str())
            .or(wanted.thread_id.as_deref())
            .filter(|thread| !thread.is_empty());
        let owner = remote.as_ref().map(|remote| {
            self.environment_of(&remote.node_id)
                .unwrap_or(&remote.node_id)
        });
        let fits = |view: &&View<'_>| {
            thread.is_none_or(|thread| view.record.thread_id == thread)
                && owner.is_none_or(|owner| view.owner_id == owner)
        };
        let by_request = |id: &str| -> Vec<View<'_>> {
            all.iter()
                .filter(fits)
                .filter(|view| view.record.request_id.as_deref() == Some(id))
                .copied()
                .collect()
        };
        let item = wanted.item_id.as_deref().filter(|id| !id.is_empty());
        let request = wanted.request_id.as_deref().filter(|id| !id.is_empty());
        let by_item = |unnamed_only: bool| -> Vec<View<'_>> {
            all.iter()
                .filter(fits)
                .filter(|view| Some(view.record.item_id.as_str()) == item)
                .filter(|view| !unnamed_only || view.record.request_id.is_none())
                .copied()
                .collect()
        };

        let mut found = match (request, item) {
            (Some(request), _) => {
                let mut named = by_request(request);
                named
                    .retain(|view| item.is_none_or(|item| fits_item(item, &view.record.thread_id)));
                // The item of a summary without a request id: its thread named the request.
                if named.is_empty() {
                    by_item(true)
                } else {
                    named
                }
            }
            (None, Some(item)) => {
                let listed = by_item(false);
                if listed.is_empty() {
                    by_request(item)
                } else {
                    listed
                }
            }
            (None, None) => Vec::new(),
        };

        if let Some(environment) = wanted.environment_id.as_deref().filter(|id| !id.is_empty()) {
            // An id is only unique on its own computer. A thread id is unique everywhere.
            let asked = self.environment_of(environment).unwrap_or(environment);
            let near: BTreeSet<String> = found
                .iter()
                .filter(|view| view.environment_id == asked || view.owner_id == asked)
                .map(View::key)
                .collect();
            if !near.is_empty() || thread.is_none() {
                found.retain(|view| near.contains(&view.key()));
            }
        }

        // A summary without a request id leads to the one request it can stand for.
        let mut keys: BTreeSet<String> = found
            .iter()
            .map(|view| {
                let mut named: BTreeSet<String> = all
                    .iter()
                    .filter(|other| {
                        view.record.request_id.is_none()
                            && other.record.request_id.is_some()
                            && view.is_same_ask(other)
                    })
                    .map(View::key)
                    .collect();
                match (named.pop_first(), named.is_empty()) {
                    (Some(only), true) => only,
                    _ => view.key(),
                }
            })
            .collect();
        let Some(key) = keys.pop_first() else {
            return Err(InboxAnswerRefusal::NotFound);
        };
        if !keys.is_empty() {
            return Err(InboxAnswerRefusal::Ambiguous);
        }
        all.iter()
            .filter(|view| view.key() == key)
            .min_by(|a, b| a.rank(b))
            .map(|view| self.row(view))
            .ok_or(InboxAnswerRefusal::NotFound)
    }

    /// Where an answer to `wanted` goes. `loaded_request_id` is the request that was read from the thread and is on screen,
    /// or None when the person answers from the list. An answer goes to that very request or nowhere.
    pub fn answer_target(
        &self,
        wanted: &InboxRequestRef,
        loaded_request_id: Option<&str>,
    ) -> Result<InboxAnswerTarget, InboxAnswerRefusal> {
        let loaded = loaded_request_id.filter(|id| !id.is_empty());
        if [
            loaded,
            wanted.request_id.as_deref(),
            wanted.item_id.as_deref(),
        ]
        .into_iter()
        .flatten()
        .any(is_owner_only_request)
        {
            return Err(InboxAnswerRefusal::OwnerOnly);
        }
        let row = self.find(wanted)?;
        let asked = wanted.request_id.as_deref().filter(|id| !id.is_empty());
        if let (Some(asked), Some(loaded)) = (asked, loaded)
            && asked != loaded
        {
            return Err(InboxAnswerRefusal::RequestChanged);
        }
        // The item id of a summary stays the same for the thread's next request, so it never says which one was on screen.
        let item = wanted.item_id.as_deref().filter(|id| !id.is_empty());
        let is_named = loaded.is_some()
            || wanted
                .request_id
                .as_deref()
                .is_some_and(|id| !id.is_empty())
            || item == Some(row.item_id.as_str())
            || item == row.request_id.as_deref();
        match row.readiness {
            InboxReadiness::OwnerOnly => return Err(InboxAnswerRefusal::OwnerOnly),
            InboxReadiness::Unsupported => return Err(InboxAnswerRefusal::Unsupported),
            InboxReadiness::NeedsLoading if loaded.is_none() => {
                return Err(InboxAnswerRefusal::NeedsLoading);
            }
            InboxReadiness::Ready | InboxReadiness::NeedsLoading if !is_named => {
                return Err(InboxAnswerRefusal::NeedsLoading);
            }
            InboxReadiness::Ready | InboxReadiness::NeedsLoading => {}
        }
        let request_id = match (row.request_id, loaded) {
            (Some(listed), Some(loaded)) if listed != loaded => {
                return Err(InboxAnswerRefusal::RequestChanged);
            }
            (Some(listed), _) => listed,
            (None, Some(loaded)) => loaded.to_owned(),
            (None, None) => return Err(InboxAnswerRefusal::NeedsLoading),
        };
        Ok(InboxAnswerTarget {
            environment_id: row.route_environment_id,
            machine: row.route_machine,
            thread_id: row.thread_id,
            request_id,
            key: row.key,
            is_connected: row.is_connected,
        })
    }
}
