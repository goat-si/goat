//! Threads that hold content read through a Google Workspace connector (calendar events, mail,
//! files).
//!
//! That content must not reach long-term memory unless the person asks for it. Once it is in a
//! thread's context any later answer can repeat it, so the mark belongs to the thread, stays for good
//! and survives a restart. The file holds thread ids only, never content.

use std::collections::BTreeSet;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

use goat2_contracts::ConnectorCatalogCategory;
use serde_json::Value;

use crate::ConnectorService;
use crate::catalog::find_catalog_entry;

/// One thread id per line, append only, below the host data directory.
const FILE_NAME: &str = "connector-private-output-threads.log";

/// Upper bound on directed propagation edges buffered while the mark file is unreadable.
pub(crate) const MAX_PENDING_EDGES: usize = 4_096;

/// Requests whose answer never holds the person's content. Anything else counts as content, so a
/// method this list does not know is treated as private.
const CONTENT_FREE_METHODS: [&str; 5] = [
    "initialize",
    "ping",
    "tools/list",
    "prompts/list",
    "logging/setLevel",
];

/// How engines spell a Google Workspace server or tool, with every separator folded to a dash.
const GOOGLE_WORKSPACE_NAMES: [&str; 10] = [
    "gmail",
    "google-calendar",
    "googlecalendar",
    "google-drive",
    "googledrive",
    "google-docs",
    "google-sheets",
    "google-slides",
    "google-workspace",
    "googleapis",
];

/// Whether a connector reads a person's Google Workspace data, by its address, its catalog preset
/// or its id.
pub fn is_google_workspace_source(
    server: &str,
    upstream_url: Option<&str>,
    preset: Option<&str>,
) -> bool {
    let by_address = upstream_url
        .and_then(|raw| url::Url::parse(raw).ok())
        .and_then(|url| url.host_str().map(str::to_ascii_lowercase))
        .is_some_and(|host| {
            let host = host.trim_end_matches('.');
            host == "googleapis.com" || host.ends_with(".googleapis.com")
        });
    by_address
        || [Some(server), preset].into_iter().flatten().any(|id| {
            find_catalog_entry(id)
                .is_some_and(|entry| entry.category == ConnectorCatalogCategory::GoogleWorkspace)
        })
}

/// Whether an engine's tool name names a Google Workspace connector, GOAT's or the engine's own.
pub fn names_google_workspace_tool(tool_name: &str) -> bool {
    let folded: String = tool_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    GOOGLE_WORKSPACE_NAMES
        .iter()
        .any(|name| folded.contains(name))
}

/// Whether the answer to this gateway request can hold content. A request without a body only
/// can when it resumes an earlier stream: a fresh one carries no responses (MCP Streamable HTTP).
pub fn can_return_content(payload: Option<&Value>, resumes_stream: bool) -> bool {
    let content = |item: &Value| {
        // An item without a method answers the server and gets nothing back.
        item.get("method")
            .and_then(Value::as_str)
            .is_some_and(|method| {
                !CONTENT_FREE_METHODS.contains(&method) && !method.starts_with("notifications/")
            })
    };
    match payload {
        None => resumes_stream,
        Some(Value::Array(items)) => items.iter().any(content),
        Some(item) => content(item),
    }
}

/// The threads a card names as its parent, launcher, fork source and side chat owner. Content moves
/// both ways over each: tasks and history down, results and merge-backs up.
pub fn linked_threads(card: &goat2_contracts::ThreadCard) -> impl Iterator<Item = String> + use<> {
    [
        card.parent
            .as_ref()
            .map(|p| p.thread_id.as_str().to_owned()),
        card.launched_by
            .as_ref()
            .map(|l| l.thread_id.as_str().to_owned()),
        card.forked_from
            .as_ref()
            .map(|f| f.thread_id.as_str().to_owned()),
        card.side_chat_of.as_ref().map(|t| t.as_str().to_owned()),
    ]
    .into_iter()
    .flatten()
}

/// Both directions of each link.
pub fn adjacency(links: Vec<(String, String)>) -> std::collections::HashMap<String, Vec<String>> {
    let mut near: std::collections::HashMap<String, Vec<String>> = Default::default();
    for (a, b) in links {
        near.entry(a.clone()).or_default().push(b.clone());
        near.entry(b).or_default().push(a);
    }
    near
}

/// Every other thread reachable from `seed`.
pub fn connected_component(
    seed: &str,
    near: &std::collections::HashMap<String, Vec<String>>,
) -> Vec<String> {
    let mut seen = std::collections::BTreeSet::from([seed.to_owned()]);
    let mut open = vec![seed.to_owned()];
    let mut others = Vec::new();
    while let Some(current) = open.pop() {
        if let Some(neighbors) = near.get(&current) {
            for next in neighbors {
                if seen.insert(next.clone()) {
                    others.push(next.clone());
                    open.push(next.clone());
                }
            }
        }
    }
    others
}

/// The ids of `known` threads that `value` names.
pub fn collect_known_thread_ids(
    value: &serde_json::Value,
    except: &str,
    known: &std::collections::BTreeSet<String>,
    out: &mut std::collections::BTreeSet<String>,
) {
    match value {
        serde_json::Value::String(text) if text != except && known.contains(text) => {
            out.insert(text.clone());
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_known_thread_ids(item, except, known, out);
            }
        }
        serde_json::Value::Object(fields) => {
            for item in fields.values() {
                collect_known_thread_ids(item, except, known, out);
            }
        }
        _ => {}
    }
}

/// Outcome of checking whether a thread holds private connector output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrivateOutputStatus {
    /// The mark file was read cleanly and neither the thread nor any linked thread is marked.
    Clean,
    /// This thread or a thread linked to it has a confirmed private-output mark.
    Marked,
    /// The mark file could not be read: fail closed on memory extraction without persisting
    /// permanent marks for unconfirmed threads.
    Unreadable,
}

impl PrivateOutputStatus {
    /// True when automatic memory extraction must be skipped (confirmed mark or unreadable file).
    pub fn blocks_memory(self) -> bool {
        !matches!(self, Self::Clean)
    }

    /// True only when a confirmed private-output mark exists and should be persisted/propagated.
    pub fn is_confirmed_mark(self) -> bool {
        matches!(self, Self::Marked)
    }
}

#[derive(Default)]
struct Marks {
    loaded: bool,
    /// The file is there and could not be read on the last attempt: fail closed and retry later.
    unreadable: bool,
    /// Pending-edge buffer reached `MAX_PENDING_EDGES` during an unreadable window: fail closed
    /// until restart rather than silently dropping taint propagation edges.
    pending_overflow: bool,
    threads: BTreeSet<String>,
    /// Marks the file does not hold yet, written again with the next one.
    unsaved: BTreeSet<String>,
    /// Directed `(from, to)` propagation edges observed while the mark file was unreadable.
    /// Replayed transitively once the file becomes readable again.
    pending_edges: BTreeSet<(String, String)>,
}

impl Marks {
    fn is_unreadable(&self) -> bool {
        self.unreadable || self.pending_overflow
    }

    fn resolve_pending_edges(&mut self) {
        if self.pending_edges.is_empty() {
            return;
        }
        let edges = std::mem::take(&mut self.pending_edges);
        if self.threads.is_empty() {
            return;
        }
        let mut outgoing: std::collections::HashMap<String, Vec<String>> = Default::default();
        for (from, to) in edges {
            outgoing.entry(from).or_default().push(to);
        }
        let mut open: Vec<String> = self.threads.iter().cloned().collect();
        while let Some(current) = open.pop() {
            for next in outgoing.remove(&current).unwrap_or_default() {
                if !next.is_empty()
                    && !next.contains(['\n', '\r'])
                    && self.threads.insert(next.clone())
                {
                    self.unsaved.insert(next.clone());
                    open.push(next);
                }
            }
        }
    }
}

/// The marked threads of one host, read from disk on first use.
#[derive(Default)]
pub struct PrivateOutputThreads(Mutex<Marks>);

impl PrivateOutputThreads {
    fn with<R>(&self, data_dir: &Path, read: impl FnOnce(&mut Marks, &Path) -> R) -> R {
        let path = data_dir.join(FILE_NAME);
        let mut marks = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if !marks.loaded {
            match fs::read_to_string(&path) {
                Ok(text) => {
                    marks.threads.extend(
                        text.lines()
                            .map(str::trim)
                            .filter(|line| !line.is_empty())
                            .map(str::to_owned),
                    );
                    marks.loaded = true;
                    marks.unreadable = false;
                    marks.resolve_pending_edges();
                    if !marks.unsaved.is_empty() && append(&path, &marks.unsaved).is_ok() {
                        marks.unsaved.clear();
                    }
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    marks.loaded = true;
                    marks.unreadable = false;
                    marks.resolve_pending_edges();
                    if !marks.unsaved.is_empty() && append(&path, &marks.unsaved).is_ok() {
                        marks.unsaved.clear();
                    }
                }
                Err(err) => {
                    if !marks.unreadable {
                        tracing::warn!(kind = ?err.kind(), "private connector output marks unreadable; no answer is kept in memory");
                    }
                    marks.unreadable = true;
                }
            }
        }
        read(&mut marks, &path)
    }
}

/// Appends whole lines, starting a new one when an earlier write was cut short.
fn append(path: &Path, threads: &BTreeSet<String>) -> std::io::Result<()> {
    let torn = fs::read(path).is_ok_and(|bytes| bytes.last().is_some_and(|b| *b != b'\n'));
    let mut lines = if torn { "\n".to_owned() } else { String::new() };
    for thread in threads {
        lines.push_str(thread);
        lines.push('\n');
    }
    let mut options = fs::OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(lines.as_bytes())?;
    file.sync_data()
}

impl ConnectorService {
    /// Records that these threads hold, or are about to hold, private connector content.
    pub fn mark_private_output<'a>(&self, threads: impl IntoIterator<Item = &'a str>) {
        self.provenance.private_output.with(self.data_dir(), |marks, path| {
            for thread in threads {
                if !thread.is_empty()
                    && !thread.contains(['\n', '\r'])
                    && marks.threads.insert(thread.to_owned())
                {
                    marks.unsaved.insert(thread.to_owned());
                }
            }
            if marks.unsaved.is_empty() {
                return;
            }
            match append(path, &marks.unsaved) {
                Ok(()) => marks.unsaved.clear(),
                Err(err) => {
                    tracing::warn!(kind = ?err.kind(), "private connector output mark not saved; kept until the next one");
                }
            }
        });
    }

    /// Records directed `(from, to)` propagation edges observed while the mark file was
    /// unreadable. Replays transitively as soon as the mark file becomes readable (including
    /// immediately if it recovered on this call), bounded by `MAX_PENDING_EDGES`.
    pub fn record_pending_private_output_edges<'a>(
        &self,
        edges: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) {
        self.provenance
            .private_output
            .with(self.data_dir(), |marks, path| {
                let mut added = false;
                for (from, to) in edges {
                    if from.is_empty()
                        || to.is_empty()
                        || from == to
                        || from.contains(['\n', '\r'])
                        || to.contains(['\n', '\r'])
                    {
                        continue;
                    }
                    let edge = (from.to_owned(), to.to_owned());
                    if marks.pending_edges.contains(&edge) {
                        continue;
                    }
                    if marks.pending_edges.len() >= MAX_PENDING_EDGES {
                        if !marks.pending_overflow {
                            tracing::warn!(
                                limit = MAX_PENDING_EDGES,
                                "private connector output pending-edge buffer full while mark file unreadable; failing closed"
                            );
                            marks.pending_overflow = true;
                        }
                        break;
                    }
                    marks.pending_edges.insert(edge);
                    added = true;
                }
                if marks.loaded && added {
                    marks.resolve_pending_edges();
                    if !marks.unsaved.is_empty() && append(path, &marks.unsaved).is_ok() {
                        marks.unsaved.clear();
                    }
                }
            });
    }

    /// Whether this thread is marked. True for every thread when the marks cannot be read.
    pub fn has_private_output(&self, thread: &str) -> bool {
        self.provenance
            .private_output
            .with(self.data_dir(), |marks, _| {
                marks.is_unreadable() || marks.threads.contains(thread)
            })
    }

    /// Whether `value` holds the id of a marked thread other than `except`. Tools name a thread next
    /// to what they return of it, so a result that names a marked one may repeat its content.
    pub fn names_private_output(&self, value: &Value, except: &str) -> bool {
        self.linked_names_private_output_status(value, except, Vec::new)
            .is_confirmed_mark()
    }

    /// Whether `value` names a thread (other than `except`) that is directly marked or linked to a
    /// marked thread over `links`, keeping confirmed marks distinct from an unreadable mark file.
    pub fn linked_names_private_output_status(
        &self,
        value: &Value,
        except: &str,
        links: impl FnOnce() -> Vec<(String, String)>,
    ) -> PrivateOutputStatus {
        fn holds(value: &Value, marked: &BTreeSet<String>, except: &str) -> bool {
            match value {
                Value::String(text) => text != except && marked.contains(text),
                Value::Array(items) => items.iter().any(|item| holds(item, marked, except)),
                Value::Object(fields) => fields.values().any(|item| holds(item, marked, except)),
                _ => false,
            }
        }
        let (unreadable, marked) =
            self.provenance
                .private_output
                .with(self.data_dir(), |marks, _| {
                    let snapshot = (!marks.threads.is_empty()).then(|| marks.threads.clone());
                    (marks.is_unreadable(), snapshot)
                });
        if let Some(marked) = marked {
            if holds(value, &marked, except) {
                return PrivateOutputStatus::Marked;
            }
            let mut near: std::collections::HashMap<String, Vec<String>> = Default::default();
            for (a, b) in links() {
                near.entry(a.clone()).or_default().push(b.clone());
                near.entry(b).or_default().push(a);
            }
            let mut reachable = marked.clone();
            let mut open: Vec<String> = marked.into_iter().collect();
            while let Some(current) = open.pop() {
                for next in near.remove(&current).unwrap_or_default() {
                    if reachable.insert(next.clone()) {
                        open.push(next);
                    }
                }
            }
            if holds(value, &reachable, except) {
                return PrivateOutputStatus::Marked;
            }
        }
        if unreadable {
            PrivateOutputStatus::Unreadable
        } else {
            PrivateOutputStatus::Clean
        }
    }

    /// Whether `thread` or any thread linked to it, over any number of links, is marked, keeping
    /// confirmed marks distinct from an unreadable mark file so transient read errors fail closed
    /// without persisting false marks onto unrelated threads.
    pub fn linked_private_output_status(
        &self,
        thread: &str,
        links: impl FnOnce() -> Vec<(String, String)>,
    ) -> PrivateOutputStatus {
        let (direct, unreadable, marked) =
            self.provenance
                .private_output
                .with(self.data_dir(), |marks, _| {
                    let direct = marks.threads.contains(thread);
                    let snapshot = if direct || marks.threads.is_empty() {
                        None
                    } else {
                        Some(marks.threads.clone())
                    };
                    (direct, marks.is_unreadable(), snapshot)
                });
        if direct {
            return PrivateOutputStatus::Marked;
        }
        if let Some(marked) = marked {
            let mut near: std::collections::HashMap<String, Vec<String>> = Default::default();
            for (a, b) in links() {
                near.entry(a.clone()).or_default().push(b.clone());
                near.entry(b).or_default().push(a);
            }
            let mut seen = BTreeSet::from([thread.to_owned()]);
            let mut open = vec![thread.to_owned()];
            while let Some(current) = open.pop() {
                if marked.contains(&current) {
                    return PrivateOutputStatus::Marked;
                }
                for next in near.remove(&current).unwrap_or_default() {
                    if seen.insert(next.clone()) {
                        open.push(next);
                    }
                }
            }
        }
        if unreadable {
            PrivateOutputStatus::Unreadable
        } else {
            PrivateOutputStatus::Clean
        }
    }

    /// Whether `thread` or any thread linked to it, over any number of links, is marked (or the
    /// mark file cannot be read). `links` lists the pairs of related threads and is only read when
    /// some other thread is marked.
    pub fn has_linked_private_output(
        &self,
        thread: &str,
        links: impl FnOnce() -> Vec<(String, String)>,
    ) -> bool {
        self.linked_private_output_status(thread, links)
            .blocks_memory()
    }
}

#[cfg(test)]
#[path = "private_output_tests.rs"]
mod tests;
