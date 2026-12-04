//! `environment.read` arguments (moved from goat2-host `mcp/environment.rs`, PART_HOT Wave 2 W2-mcp):
//! the router validates with them, the host handler decodes them.

use serde::{Deserialize, Serialize};

/// `environment.read` arguments.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct EnvironmentReadArgs {
    #[serde(default)]
    pub include_toolchains: Option<bool>,
}
