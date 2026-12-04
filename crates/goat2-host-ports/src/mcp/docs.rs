//! `docs.search` / `docs.read` arguments (moved from goat2-host `mcp/docs.rs`, PART_HOT Wave 2
//! W2-mcp): the router validates with them, the host handlers decode them.

use serde::{Deserialize, Serialize};

/// Scope filter for `docs.search`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DocsScope {
    #[default]
    All,
    Bundled,
    Workspace,
}

impl DocsScope {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Bundled => "bundled",
            Self::Workspace => "workspace",
        }
    }
}

/// `docs.search` arguments.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DocsSearchArgs {
    pub query: String,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub scope: Option<DocsScope>,
    #[serde(default)]
    pub cursor: Option<String>,
}

/// `docs.read` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DocsReadArgs {
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub page: Option<String>,
    #[serde(default)]
    pub section: Option<String>,
    #[serde(default)]
    pub cursor: Option<String>,
    #[serde(default)]
    pub start_line: Option<u32>,
    #[serde(default)]
    pub max_lines: Option<u32>,
    #[serde(default)]
    pub max_bytes: Option<u32>,
}
