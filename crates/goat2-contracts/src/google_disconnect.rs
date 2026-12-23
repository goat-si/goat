//! Google Workspace connector data: which stored tool rows came from it, and what such a row keeps.
//!
//! Raw outputs of these connectors never reach the disk in a thread's history (Workspace AI Tools
//! Addendum 2(d), decision of 2026-12-23). A row keeps the tool's name and the connector it came
//! from. The engine holds the output in its own session; see
//! docs/design/devlog/2026-12-23-google-disconnect-data-purge.md for what engines write themselves.

use serde_json::Value;

use crate::tool_output_meta::CompactToolOutput;
use crate::turn_item::{TurnItem, TurnItemBody};

/// The Google Workspace connectors, by their catalogue id.
pub const GOOGLE_WORKSPACE_CONNECTOR_IDS: [&str; 6] = [
    "gmail",
    "google-calendar",
    "google-drive",
    "google-docs",
    "google-sheets",
    "google-slides",
];

/// Key in a tool row's `outputMeta` that names the Google connectors its output came from.
pub const GOOGLE_CONNECTOR_SOURCES_KEY: &str = "googleConnectorSources";

/// `nativeItemRef.driver` of a row whose content a disconnect removed. `nativeId` is the connector.
/// A client that localises shows its own text for such a row.
pub const CONNECTOR_DISCONNECT_TOMBSTONE_DRIVER: &str = "goat-connector-disconnect";

/// What a removed text says. Clients that do not know the marker show it as it is.
pub const CONNECTOR_DISCONNECT_TOMBSTONE_TEXT: &str = "Removed when disconnected";

/// The connector whose disconnect removed this row's content, if one did.
pub fn connector_disconnect_tombstone(item: &TurnItem) -> Option<&str> {
    item.native_item_ref
        .as_ref()
        .filter(|native| native.driver == CONNECTOR_DISCONNECT_TOMBSTONE_DRIVER)
        .and_then(|native| native.native_id.as_deref())
}

/// The catalogue id `id` names, or none when it is not a Google Workspace connector.
pub fn google_workspace_connector(id: &str) -> Option<&'static str> {
    GOOGLE_WORKSPACE_CONNECTOR_IDS
        .into_iter()
        .find(|known| *known == id)
}

/// The Google Workspace connector a stored tool name belongs to. Engines write the server and the
/// tool as `<server>.<tool>`, `mcp__<server>__<tool>`, `mcp::<server>::<tool>` or
/// `<server>_<tool>`, some with `_` for the `-` of the server. The whole server name must match:
/// `gmail-archive.search` and `google_drive_backup.list` are other servers.
pub fn google_connector_of_tool_name(name: &str) -> Option<&'static str> {
    let lower = name.trim().to_ascii_lowercase();
    let rest = ["mcp__", "mcp::"]
        .into_iter()
        .find_map(|prefix| lower.strip_prefix(prefix))
        .unwrap_or(&lower);
    GOOGLE_WORKSPACE_CONNECTOR_IDS.into_iter().find(|id| {
        [(*id).to_owned(), id.replace('-', "_")]
            .iter()
            .filter_map(|server| rest.strip_prefix(server.as_str()))
            .any(separated_tool)
    })
}

/// Whether `rest`, the text after a server name, is a separator and a tool name.
fn separated_tool(rest: &str) -> bool {
    if ["__", "::", ".", "/", ":"]
        .into_iter()
        .filter_map(|separator| rest.strip_prefix(separator))
        .any(|tool| !tool.is_empty())
    {
        return true;
    }
    // One underscore may also continue a longer server name, which a stronger separator then ends.
    rest.strip_prefix('_').is_some_and(|tool| {
        !tool.is_empty()
            && !tool.starts_with('_')
            && !tool.contains(['.', '/', ':'])
            && !tool.contains("__")
    })
}

/// The Google Workspace connectors a tool row came from: the marker written with it, else its name.
pub fn google_connector_sources(item: &TurnItem) -> Vec<&'static str> {
    let TurnItemBody::DynamicTool {
        tool_name,
        output_meta,
        ..
    } = &item.body
    else {
        return Vec::new();
    };
    let mut sources: Vec<&'static str> = output_meta
        .as_deref()
        .and_then(|meta| meta.extra.get(GOOGLE_CONNECTOR_SOURCES_KEY))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(google_workspace_connector)
        .collect();
    if let Some(named) = tool_name.as_deref().and_then(google_connector_of_tool_name) {
        sources.push(named);
    }
    sources.sort_unstable();
    sources.dedup();
    sources
}

/// Leave only the tool's name, its failure flag and the connector it came from on a row of a
/// Google Workspace connector: no output, arguments, title, summary or other metadata. Returns
/// whether the row is one. Doing it twice changes nothing.
pub fn strip_google_tool_data(item: &mut TurnItem) -> bool {
    let sources = google_connector_sources(item);
    if sources.is_empty() {
        return false;
    }
    let TurnItemBody::DynamicTool {
        input,
        output,
        output_omitted,
        tool_summary,
        output_meta,
        ..
    } = &mut item.body
    else {
        return false;
    };
    *input = Value::Null;
    *output = None;
    *output_omitted = Some(true);
    *tool_summary = None;
    let mut kept = CompactToolOutput {
        is_error: output_meta.as_deref().and_then(|meta| meta.is_error),
        ..CompactToolOutput::default()
    };
    kept.extra
        .insert(GOOGLE_CONNECTOR_SOURCES_KEY.to_owned(), sources.into());
    *output_meta = Some(Box::new(kept));
    item.title = None;
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(name: Option<&str>) -> TurnItem {
        serde_json::from_value(json!({
            "id": "tool-1", "threadId": "thread-1", "ordinal": 1, "status": "completed",
            "updatedAt": "2026-12-23T00:00:00Z", "title": "CANARY title", "type": "dynamic_tool",
            "toolName": name, "input": {"q": "CANARY input"},
            "output": {"content": [{"type": "text", "text": "CANARY output"}]},
            "toolSummary": "CANARY summary",
            "outputMeta": {"isError": false, "messageId": "CANARY id"}
        }))
        .unwrap()
    }

    #[test]
    fn every_engine_spelling_names_its_connector() {
        for (name, id) in [
            ("gmail.search_messages", "gmail"),
            ("mcp__gmail__search_messages", "gmail"),
            ("mcp::google-drive::list", "google-drive"),
            ("mcp__google_calendar__list_events", "google-calendar"),
            ("google-docs_read", "google-docs"),
            ("google_sheets_get_values", "google-sheets"),
            ("google-slides/get", "google-slides"),
            ("Gmail:search", "gmail"),
        ] {
            assert_eq!(google_connector_of_tool_name(name), Some(id), "{name}");
        }
    }

    #[test]
    fn other_servers_and_tools_are_not_google() {
        for name in [
            "gmail",
            "gmail.",
            "mcp__gmail__",
            "gmail-archive.search",
            "mcp__gmail-archive__search",
            "google_drive_backup.list",
            "mcp__google_drive_backup__list",
            "google.search",
            "notgmail.search",
            "goat.gmail_search",
            "github.search",
        ] {
            assert_eq!(google_connector_of_tool_name(name), None, "{name}");
        }
    }

    #[test]
    fn a_google_row_keeps_its_name_and_source_only() {
        let mut item = row(Some("gmail.search_messages"));
        assert!(strip_google_tool_data(&mut item));
        let wire = serde_json::to_value(&item).unwrap();
        assert!(!wire.to_string().contains("CANARY"), "{wire}");
        assert_eq!(wire["toolName"], "gmail.search_messages");
        assert_eq!(wire["outputOmitted"], true);
        assert_eq!(
            wire["outputMeta"],
            json!({"isError": false, "googleConnectorSources": ["gmail"]})
        );
        let once = item.clone();
        assert!(strip_google_tool_data(&mut item));
        assert_eq!(item, once);
        assert_eq!(serde_json::from_value::<TurnItem>(wire).unwrap(), item);
    }

    #[test]
    fn the_marker_alone_identifies_a_row_whose_name_was_lost() {
        let mut item = row(None);
        assert!(!strip_google_tool_data(&mut item));
        let TurnItemBody::DynamicTool {
            output_meta: Some(meta),
            ..
        } = &mut item.body
        else {
            unreachable!("the fixture is a tool row with metadata")
        };
        meta.extra.insert(
            GOOGLE_CONNECTOR_SOURCES_KEY.to_owned(),
            json!(["google-drive", "not-google"]),
        );
        assert_eq!(google_connector_sources(&item), ["google-drive"]);
        assert!(strip_google_tool_data(&mut item));
        assert!(!serde_json::to_string(&item).unwrap().contains("CANARY"));
    }

    #[test]
    fn another_connector_is_left_alone() {
        let mut item = row(Some("github.search"));
        let before = item.clone();
        assert!(!strip_google_tool_data(&mut item));
        assert_eq!(item, before);
    }
}
