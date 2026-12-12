//! Why a host's `<dataDir>/settings.json` was not read as written (#5720), carried on `HostFrame::Settings` so a client
//! never takes settings the host could not fully read for the person's own.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use ts_rs::TS;

crate::open_enum! {
    /// What could not be read. A client that meets a kind it does not know treats the settings as not the file's own.
    pub enum HostSettingsReadIssueKind {
    /// The file cannot be read: the settings shown are the defaults.
    Unreadable => "unreadable",
    /// A newer GOAT wrote the file: the settings shown are the defaults.
    Newer => "newer",
    /// Only the MCP server entries named in `mcpServers` cannot be read: every other setting and server is the
    /// file's own.
    McpServers => "mcp_servers",
    }
}

/// The host refuses every settings change while it has one, so nothing it could not read is overwritten; it is read
/// again when the host starts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct HostSettingsReadIssue {
    pub kind: HostSettingsReadIssueKind,
    /// `mcp_servers`: the names of the MCP server entries this host could not read, sorted. Empty otherwise.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[ts(optional, as = "Option<Vec<String>>")]
    pub mcp_servers: Vec<String>,
}

