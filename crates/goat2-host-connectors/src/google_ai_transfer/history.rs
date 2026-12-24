//! Finds Google Workspace data in a thread's stored log, for threads older than the recorded set.

use std::collections::{BTreeMap, BTreeSet};

use goat2_contracts::{LogEvent, LogLine, TurnItem, TurnItemBody};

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

/// The connectors one tool item names.
fn connectors_in_item(item: &TurnItem, known: &KnownServers) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    let TurnItemBody::DynamicTool {
        tool_name, input, ..
    } = &item.body
    else {
        return found;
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
    for label in label.into_iter().chain(named) {
        found.extend(connectors_of_label(label, known));
    }
    found
}

/// The connectors a tool item names on a server the engine brought itself. GOAT mounts a server as
/// `<name>_goat` and the gateway marks the thread for a call it lets through. A call it refused is
/// reported by the engine all the same, and must not mark an ordinary chat.
pub fn unchecked_connectors_in_item(item: &TurnItem, known: &KnownServers) -> BTreeSet<String> {
    let through_goat = |label: &str| {
        label
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| word.eq_ignore_ascii_case("goat"))
    };
    if let TurnItemBody::DynamicTool { tool_name, .. } = &item.body
        && tool_name
            .as_deref()
            .or(item.title.as_deref())
            .is_some_and(through_goat)
    {
        return BTreeSet::new();
    }
    connectors_in_item(item, known)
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
