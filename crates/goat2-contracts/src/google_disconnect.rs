//! Google Workspace connector data: which stored tool rows came from it, and what such a row keeps.
//!
//! Raw outputs of these connectors never reach the disk in a thread's history (Workspace AI Tools
//! Addendum 2(d), decision of 2026-12-23). A row keeps the tool's name and the connector it came
//! from. The engine holds the output in its own session; see
//! docs/design/devlog/2026-12-23-google-disconnect-data-purge.md for what engines write themselves.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::ids::ThreadId;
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

/// The host of each connector's MCP server, in the order of [GOOGLE_WORKSPACE_CONNECTOR_IDS].
const GOOGLE_WORKSPACE_MCP_HOSTS: [&str; 6] = [
    "gmailmcp.googleapis.com",
    "calendarmcp.googleapis.com",
    "drivemcp.googleapis.com",
    "docsmcp.googleapis.com",
    "sheetsmcp.googleapis.com",
    "slidesmcp.googleapis.com",
];

/// Key in a tool row's `outputMeta` that names the Google connectors its output came from.
pub const GOOGLE_CONNECTOR_SOURCES_KEY: &str = "googleConnectorSources";

/// `nativeItemRef.driver` of a row whose content a disconnect removed. `nativeId` is the connector.
/// A client that localises shows its own text for such a row.
pub const CONNECTOR_DISCONNECT_TOMBSTONE_DRIVER: &str = "goat-connector-disconnect";

/// What a removed text says. Clients that do not know the marker show it as it is.
pub const CONNECTOR_DISCONNECT_TOMBSTONE_TEXT: &str = "Removed when disconnected";

/// HTTP path that says what a disconnect would remove. It changes nothing.
pub const GOOGLE_DISCONNECT_PREVIEW_PATH: &str = "/api/connectors/google-disconnect-preview";
/// HTTP path that signs a connector out and removes its data, with `confirmPurge: true` only.
pub const GOOGLE_DISCONNECT_PURGE_PATH: &str = "/api/connectors/google-disconnect-purge";

/// Request body for `POST /api/connectors/google-disconnect-preview`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GoogleDisconnectPreviewRequest {
    pub connector_id: String,
}

/// Request body for `POST /api/connectors/google-disconnect-purge`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GoogleDisconnectPurgeRequest {
    pub connector_id: String,
    /// The person saw the preview and confirmed. Anything but `true` changes nothing.
    #[serde(default)]
    pub confirm_purge: bool,
}

/// One thing the person is told before a disconnect. A client localises `key` and shows `text` for a
/// key it does not know.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct DisconnectNotice {
    pub key: String,
    pub text: String,
}

/// What a confirmed disconnect would remove now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GoogleDisconnectPreview {
    pub connector_id: String,
    /// Conversations that lose assistant text, children included.
    pub affected_threads: u32,
    pub affected_turns: u32,
    /// Of `affectedThreads`: child threads, launched threads, side chats and forks.
    pub affected_child_threads: u32,
    pub affected_memory_entries: u32,
    /// Engine sessions that held the data. Those also used outside GOAT are kept.
    pub affected_engine_sessions: u32,
    /// Deleted conversations that could still be restored and no longer can.
    pub lost_recovery_copies: u32,
    /// Conversations whose data may stay: they could not be read, were deleted for good, or ran on an
    /// engine that hid which tool it called before GOAT kept a record of its own.
    pub uncertain_threads: Vec<ThreadId>,
    /// Always true: nothing of this can be brought back.
    pub irreversible: bool,
    pub notices: Vec<DisconnectNotice>,
    /// Places the disconnect does not reach.
    pub non_automatic_locations: Vec<DisconnectNotice>,
    /// What the last finished disconnect of this connector did, also when it finished after a restart
    /// and nobody got its answer. `pendingCleanup` says how it stands now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[ts(optional)]
    pub last_result: Option<GoogleDisconnectResult>,
}

crate::open_enum! {
    /// Why an engine session stayed after a disconnect.
    pub enum KeptEngineSessionReason {
        /// It holds messages sent outside GOAT.
        UsedOutsideGoat => "used_outside_goat",
        /// It could not be compared with GOAT's record.
        NotComparable => "not_comparable",
        /// GOAT cannot delete sessions of this engine.
        EngineCannotDelete => "engine_cannot_delete",
        /// The engine did not find it. It was deleted before, or the engine's home folder changed and
        /// it is still in the old one.
        NotFound => "not_found",
        /// The engine could not be reached. GOAT tries again.
        RetryLater => "retry_later",
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct KeptEngineSession {
    pub thread_id: ThreadId,
    /// The provider's driver kind, such as `codex`.
    pub engine: String,
    pub reason: KeptEngineSessionReason,
}

/// A Google Workspace connector that was signed out or removed without the confirmed disconnect. Nothing
/// was deleted, and what its data reached may still be there until a confirmed disconnect runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GoogleDataPendingPurge {
    pub connector_id: String,
    /// The first time, RFC 3339.
    pub signed_out_at: String,
}

/// What a confirmed disconnect removed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct GoogleDisconnectResult {
    pub connector_id: String,
    pub purged_threads: u32,
    pub purged_memory_entries: u32,
    pub removed_recovery_copies: u32,
    /// Conversations whose data may still be there ([GoogleDisconnectPreview::uncertain_threads]).
    pub uncertain_threads: Vec<ThreadId>,
    pub kept_engine_sessions: Vec<KeptEngineSession>,
    /// Another program was using a file, so old pages of it are cleared later.
    pub pending_cleanup: bool,
}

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

/// The connector whose MCP server `url` points at, under whatever name it was added.
pub fn google_connector_of_url(url: &str) -> Option<&'static str> {
    let rest = url.trim().split_once("://")?.1;
    let authority = rest.split(['/', '?', '#', '\\']).next()?;
    let host = authority.rsplit('@').next()?.split(':').next()?;
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    GOOGLE_WORKSPACE_MCP_HOSTS
        .iter()
        .position(|known| host == *known)
        .map(|at| GOOGLE_WORKSPACE_CONNECTOR_IDS[at])
}

/// What GOAT adds to a connector's id to name its MCP server to an engine
/// (`goat_mcp_provider_name` in goat2-host-gateway).
pub const MCP_PROVIDER_NAME_SUFFIX: &str = "_goat";

/// The Google Workspace connector a stored tool name belongs to.
///
/// GOAT names a connector's server `<id>_goat` to every engine. Engines then write
/// `<server>.<tool>`, `mcp__<server>__<tool>`, `mcp::<server>::<tool>` or `<server>_<tool>`, some with
/// `_` for the `-` of the id and some with a short hash after the server. A server without the
/// suffix (`gmail.search`) is one the person set up in the engine: it is not GOAT's connector, and a
/// disconnect must not touch what it returned.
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
            .filter_map(|rest| rest.strip_prefix(MCP_PROVIDER_NAME_SUFFIX))
            .any(|rest| {
                let tool = rest.trim_start_matches(SEPARATORS);
                tool.len() < rest.len() && !tool.is_empty()
            })
    })
}

/// Characters between a server's name and its tool's name.
const SEPARATORS: [char; 4] = ['_', ':', '.', '/'];

/// The Google Workspace connectors a tool row came from: the marker written with it, else its name.
pub fn google_connector_sources(item: &TurnItem) -> Vec<&'static str> {
    let TurnItemBody::DynamicTool {
        tool_name,
        input,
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
    if let Some(name) = tool_name.as_deref() {
        sources.extend(google_connector_of_tool_name(name));
        sources.extend(google_connector_of_resource_read(name, input));
    }
    sources.sort_unstable();
    sources.dedup();
    sources
}

/// An engine's own tool for MCP resources (`ReadMcpResourceTool`, `read_mcp_resource`) names the server
/// in its arguments.
fn google_connector_of_resource_read(name: &str, input: &Value) -> Option<&'static str> {
    let name = name.to_ascii_lowercase().replace('_', "");
    if !name.contains("mcpresource") {
        return None;
    }
    let server = input.get("server")?.as_str()?.to_ascii_lowercase();
    google_workspace_connector(
        &server
            .strip_suffix(MCP_PROVIDER_NAME_SUFFIX)?
            .replace('_', "-"),
    )
}

/// The folder where Claude Code saves an MCP result that is too long for its context, inside the
/// session's own folder. It then reads the result from there with its file tools.
const SAVED_RESULTS_FOLDER: &str = "tool-results";

/// Leave out what a tool returned when the row names Claude Code's folder of saved results, in a
/// thread that called `connectors`. Returns whether the row changed.
pub fn strip_saved_result_data(item: &mut TurnItem, connectors: &[&'static str]) -> bool {
    let reads_saved = !connectors.is_empty()
        && serde_json::to_string(&item.body).is_ok_and(|body| body.contains(SAVED_RESULTS_FOLDER));
    reads_saved && strip_unnamed_tool_data(item, connectors)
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

/// Leave out what a tool returned, on a row whose MCP server the engine did not name, in a run that
/// called `connectors`. Such a row can be one of their calls. A dynamic tool's row becomes a row of
/// those connectors ([strip_google_tool_data]). A command keeps its text and a search its query,
/// both without results. Returns whether the row changed.
pub fn strip_unnamed_tool_data(item: &mut TurnItem, connectors: &[&'static str]) -> bool {
    if connectors.is_empty() || !google_connector_sources(item).is_empty() {
        return false;
    }
    match &mut item.body {
        TurnItemBody::DynamicTool {
            tool_name,
            output_meta,
            ..
        } => {
            if tool_name.as_deref().is_some_and(names_an_mcp_server) {
                return false;
            }
            // An unnamed row's name can be the title an agent wrote from what it read.
            *tool_name = None;
            output_meta
                .get_or_insert_with(Default::default)
                .extra
                .insert(
                    GOOGLE_CONNECTOR_SOURCES_KEY.to_owned(),
                    connectors.to_vec().into(),
                );
            strip_google_tool_data(item)
        }
        TurnItemBody::CommandExecution {
            output,
            output_omitted,
            ..
        } => {
            let had = output.take().is_some();
            if had {
                *output_omitted = Some(true);
            }
            had
        }
        TurnItemBody::WebSearch { results, .. } => results.take().is_some(),
        TurnItemBody::FileSearch { results, .. } => results.take().is_some(),
        _ => false,
    }
}

/// Whether a tool name states its MCP server in a form GOAT's drivers write: `mcp__<server>__<tool>`,
/// `mcp::<server>::<tool>`, a server GOAT named, or GOAT's own server.
pub fn names_an_mcp_server(name: &str) -> bool {
    let name = name.trim();
    if name.contains(char::is_whitespace) {
        return false;
    }
    let two_parts = |rest: &str, separator: &str| {
        rest.split_once(separator)
            .is_some_and(|(server, tool)| !server.is_empty() && !tool.is_empty())
    };
    name.strip_prefix("mcp__")
        .is_some_and(|rest| two_parts(rest, "__"))
        || name
            .strip_prefix("mcp::")
            .is_some_and(|rest| two_parts(rest, "::"))
        || name.split_once('.').is_some_and(|(server, tool)| {
            !tool.is_empty() && (server == "goat" || server.ends_with(MCP_PROVIDER_NAME_SUFFIX))
        })
        || name.starts_with("goat_")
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
            ("gmail_goat.search_messages", "gmail"),
            ("mcp__gmail_goat__search_messages", "gmail"),
            ("mcp__gmail_goat_0123abcd__search_messages", "gmail"),
            ("mcp::google-drive_goat::list", "google-drive"),
            ("mcp__google_calendar_goat__list_events", "google-calendar"),
            ("google-docs_goat_read", "google-docs"),
            ("google_sheets_goat_get_values", "google-sheets"),
            ("google-slides_goat/get", "google-slides"),
            ("Gmail_goat:search", "gmail"),
        ] {
            assert_eq!(google_connector_of_tool_name(name), Some(id), "{name}");
        }
    }

    #[test]
    fn a_persons_own_server_and_other_servers_are_not_the_connector() {
        for name in [
            "gmail.search_messages",
            "mcp__gmail__search_messages",
            "gmail_search",
            "gmail_goat",
            "mcp__gmail_goat__",
            "gmail-archive_goat.search",
            "google_drive_backup_goat.list",
            "google_goat.search",
            "notgmail_goat.search",
            "goat.gmail_search",
            "github_goat.search",
        ] {
            assert_eq!(google_connector_of_tool_name(name), None, "{name}");
        }
    }

    #[test]
    fn a_google_row_keeps_its_name_and_source_only() {
        let mut item = row(Some("gmail_goat.search_messages"));
        assert!(strip_google_tool_data(&mut item));
        let wire = serde_json::to_value(&item).unwrap();
        assert!(!wire.to_string().contains("CANARY"), "{wire}");
        assert_eq!(wire["toolName"], "gmail_goat.search_messages");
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
    fn a_row_without_a_server_name_loses_its_output_in_a_google_run() {
        for name in [None, Some("Search messages"), Some("search_messages")] {
            let mut item = row(name);
            assert!(!strip_unnamed_tool_data(&mut item, &[]));
            assert!(strip_unnamed_tool_data(&mut item, &["gmail"]), "{name:?}");
            assert!(!serde_json::to_string(&item).unwrap().contains("CANARY"));
            assert_eq!(google_connector_sources(&item), ["gmail"]);
        }
        for name in [
            "mcp__github_goat__search",
            "github_goat.search",
            "goat.goat_call",
            "goat_run",
        ] {
            let mut item = row(Some(name));
            let before = item.clone();
            assert!(!strip_unnamed_tool_data(&mut item, &["gmail"]), "{name}");
            assert_eq!(item, before);
        }
    }

    #[test]
    fn commands_and_searches_of_a_google_run_keep_the_request_only() {
        for body in [
            json!({"type": "command_execution", "input": "ls", "output": "CANARY"}),
            json!({"type": "web_search", "patterns": ["ls"], "results": [{"url": "https://CANARY"}]}),
            json!({"type": "file_search", "pattern": "ls", "results": [{"fileName": "CANARY"}]}),
        ] {
            let mut wire = json!({"id": "tool-1", "threadId": "thread-1", "ordinal": 1,
                "status": "completed", "updatedAt": "2026-12-23T00:00:00Z"});
            wire.as_object_mut()
                .unwrap()
                .extend(body.as_object().unwrap().clone());
            let mut item: TurnItem = serde_json::from_value(wire).unwrap();
            assert!(strip_unnamed_tool_data(&mut item, &["gmail"]));
            let wire = serde_json::to_string(&item).unwrap();
            assert!(!wire.contains("CANARY") && wire.contains("ls"), "{wire}");
        }
    }

    #[test]
    fn another_connector_is_left_alone() {
        let mut item = row(Some("github_goat.search"));
        let before = item.clone();
        assert!(!strip_google_tool_data(&mut item));
        assert_eq!(item, before);
    }

    #[test]
    fn a_connector_is_known_by_its_servers_address_under_any_name() {
        for (url, id) in [
            ("https://gmailmcp.googleapis.com/mcp/v1", Some("gmail")),
            (
                "https://DriveMCP.googleapis.com.:443/x",
                Some("google-drive"),
            ),
            ("https://user@docsmcp.googleapis.com?x", Some("google-docs")),
            ("https://gmailmcp.googleapis.com.example.org/", None),
            ("https://example.org/gmailmcp.googleapis.com", None),
            ("gmailmcp.googleapis.com", None),
        ] {
            assert_eq!(google_connector_of_url(url), id, "{url}");
        }
    }

    fn tool(name: &str, input: Value) -> TurnItem {
        serde_json::from_value(
            serde_json::json!({"id": "tool", "threadId": "t", "ordinal": 1,
            "status": "completed", "updatedAt": "2026-12-23T00:00:00Z", "type": "dynamic_tool",
            "toolName": name, "input": input, "output": "CANARY"}),
        )
        .unwrap()
    }

    #[test]
    fn a_resource_read_is_a_row_of_the_server_it_names() {
        for (name, server, id) in [
            ("ReadMcpResourceTool", "gmail_goat", Some("gmail")),
            (
                "read_mcp_resource",
                "google_drive_goat",
                Some("google-drive"),
            ),
            ("ReadMcpResourceTool", "gmail", None),
            ("Read", "gmail_goat", None),
        ] {
            let mut item = tool(name, serde_json::json!({"server": server, "uri": "x"}));
            assert_eq!(
                google_connector_sources(&item),
                Vec::from_iter(id),
                "{name} {server}"
            );
            assert_eq!(strip_google_tool_data(&mut item), id.is_some());
        }
    }

    #[test]
    fn a_read_of_a_saved_result_loses_it_in_a_thread_that_called_a_connector() {
        let saved = serde_json::json!({"file_path": "/c/projects/p/s/tool-results/mcp-1.txt"});
        let mut row = tool("Read", saved.clone());
        assert!(!strip_saved_result_data(&mut row, &[]));
        assert!(strip_saved_result_data(&mut row, &["gmail"]));
        assert!(!serde_json::to_string(&row).unwrap().contains("CANARY"));
        let mut other = tool("Read", serde_json::json!({"file_path": "/c/notes.txt"}));
        assert!(!strip_saved_result_data(&mut other, &["gmail"]));
    }
}
