//! Finds Google Workspace data in a thread's stored log, for threads older than the recorded set.

use std::collections::{BTreeMap, BTreeSet};

use goat2_contracts::{
    LogEvent, LogLine, TurnItem, TurnItemBody, connector_disconnect_tombstone,
    google_connector_sources, google_workspace_connector,
};

use super::servers::workspace_connectors_of;

/// Configured servers whose own name says nothing (work pointing at Google Drive), by name.
pub type KnownServers = BTreeMap<String, BTreeSet<&'static str>>;

/// The connectors one stored line shows. A server that matches nothing counts as none: a removed
/// server with a custom name and unfamiliar tool names is not found (accepted limit).
pub fn connectors_in_line(line: &LogLine, known: &KnownServers) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    match &line.event {
        LogEvent::GoogleWorkspaceData(data) => found.extend(data.connectors.iter().cloned()),
        LogEvent::ThreadCreated(created) => {
            found.extend(
                created
                    .google_workspace_connectors
                    .iter()
                    .flatten()
                    .cloned(),
            );
        }
        LogEvent::ItemCompleted(item) => found.extend(connectors_in_item(&item.item, known)),
        _ => {}
    }
    found
}

/// The connectors one stored item names. A stored row can have lost its names: then the host's own note
/// on it says where its content came from, or whose content a disconnect removed.
fn connectors_in_item(item: &TurnItem, known: &KnownServers) -> BTreeSet<String> {
    let noted = google_connector_sources(item)
        .into_iter()
        .chain(connector_disconnect_tombstone(item).and_then(google_workspace_connector))
        .map(str::to_owned);
    labels(item)
        .iter()
        .flat_map(|label| connectors_of_label(label, known))
        .chain(noted)
        .collect()
}

/// The connectors a tool item names on a server the engine brought itself. The gateway marks the
/// thread for GOAT's own mounts when it lets a call through. A call it refused is reported by the
/// engine all the same, and must not mark an ordinary chat.
pub fn unchecked_connectors_in_item(item: &TurnItem, known: &KnownServers) -> BTreeSet<String> {
    let mut labels = labels(item);
    // What a tool of GOAT's own server is asked about is no call to that server.
    if labels.first().is_some_and(|tool| is_goat_tool(tool)) {
        labels.truncate(1);
    }
    labels
        .iter()
        .filter(|label| !is_goat_mount(label))
        .flat_map(|label| connectors_of_label(label, known))
        .collect()
}

/// The threads a stored call to GOAT's own tools may have read.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ThreadsRead {
    pub threads: BTreeSet<String>,
    /// It read a board, which holds the words of threads the call does not name.
    pub any_known: bool,
}

/// GOAT tools that send words away and answer without what another thread said.
const SENDS_ONLY: [&str; 9] = [
    "thread_send",
    "thread_launch",
    "thread_start",
    "task_create",
    "thread_interrupt",
    "thread_organize",
    "thread_report_result",
    "origin_report",
    "board_post",
];

/// Which threads a stored tool call read. A call this does not know counts as a read.
pub fn threads_read_by_item(item: &TurnItem) -> ThreadsRead {
    let mut read = ThreadsRead::default();
    let TurnItemBody::DynamicTool { input, .. } = &item.body else {
        return read;
    };
    let labels = labels(item);
    let Some(tool) = labels.first().filter(|tool| is_goat_tool(tool)) else {
        return read;
    };
    // One gateway tool takes the path and arguments of the call it stands for.
    let path = input.get("path").and_then(serde_json::Value::as_str);
    let path = path.unwrap_or(tool).to_ascii_lowercase().replace('.', "_");
    let args = input.get("args").unwrap_or(input);
    let waits = args
        .get("waitForReply")
        .and_then(serde_json::Value::as_bool)
        == Some(true)
        || args.get("mode").and_then(serde_json::Value::as_str) == Some("wait");
    if !waits && SENDS_ONLY.iter().any(|name| path.ends_with(name)) {
        return read;
    }
    read.any_known = path.contains("board_");
    let mut waiting = vec![input];
    while let Some(value) = waiting.pop() {
        match value {
            serde_json::Value::String(text) => {
                let id = text.strip_prefix("brd_").unwrap_or(text);
                if id.starts_with("thr_") && !id.contains(char::is_whitespace) {
                    read.threads.insert(id.to_owned());
                }
            }
            serde_json::Value::Array(items) => waiting.extend(items),
            serde_json::Value::Object(fields) => waiting.extend(fields.values()),
            _ => {}
        }
    }
    read
}

/// Names a server as GOAT mounts it, `<name>_goat`, alone or with a tool behind it.
fn is_goat_mount(label: &str) -> bool {
    let label = label.to_ascii_lowercase();
    // Where the format separates the server, a tool's own name says nothing.
    let label = match label.strip_prefix("mcp__") {
        Some(rest) => rest.split("__").next().unwrap_or(rest),
        None => label.split(['.', '/']).next().unwrap_or(&label),
    };
    label.match_indices("_goat").any(|(at, found)| {
        let name = label[..at].trim_matches('_');
        let next = label[at + found.len()..].chars().next();
        !matches!(name, "" | "mcp") && next.is_none_or(|c| c != '-' && !c.is_ascii_alphanumeric())
    })
}

/// A tool of the host's own server or of one it mounts.
fn is_goat_tool(label: &str) -> bool {
    let mut words = label
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|word| !word.is_empty() && !word.eq_ignore_ascii_case("mcp"));
    is_goat_mount(label) || words.next().is_some_and(|w| w.eq_ignore_ascii_case("goat"))
}

/// The tool's own name first, then the servers its input names.
fn labels(item: &TurnItem) -> Vec<&str> {
    let TurnItemBody::DynamicTool {
        tool_name, input, ..
    } = &item.body
    else {
        return Vec::new();
    };
    // A title is a name only where the engine gives no other. Free text says what a tool did, for
    // example "Read Gmail tests".
    let label = tool_name.as_deref().or_else(|| {
        let title = item.title.as_deref()?;
        (!title.contains(char::is_whitespace)).then_some(title)
    });
    let named = [
        "server",
        "serverName",
        "server_name",
        "serverId",
        "mcpServer",
    ]
    .iter()
    .filter_map(|key| input.get(key).and_then(serde_json::Value::as_str));
    // An empty name keeps the tool's place, so an input is never taken for it.
    std::iter::once(label.unwrap_or_default())
        .chain(named)
        .collect()
}

fn connectors_of_label(label: &str, known: &KnownServers) -> BTreeSet<String> {
    let mut found: BTreeSet<String> = workspace_connectors_of(label, None, None)
        .into_iter()
        .map(str::to_owned)
        .collect();
    // Engines see a server as its name with _goat added. Some rewrite the separators, change the
    // case or add a short hash after it, so names are compared in one plain form.
    let tokens: Vec<String> = label
        .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_'))
        .flat_map(|part| part.split("__"))
        .map(plain)
        .collect();
    for (server, connectors) in known {
        let server = plain(server);
        if server.is_empty() {
            continue;
        }
        let mounted = format!("{server}_goat");
        let hashed = format!("{mounted}_");
        if tokens
            .iter()
            .any(|t| *t == server || *t == mounted || t.starts_with(&hashed))
        {
            found.extend(connectors.iter().map(|c| (*c).to_owned()));
        }
    }
    found
}

fn plain(name: &str) -> String {
    name.trim_matches(['-', '_'])
        .to_ascii_lowercase()
        .replace('-', "_")
}
