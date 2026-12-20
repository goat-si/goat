//! `repo.map` (`goat_repo_map`) arguments: the router checks them, the host handler and the owning
//! machine of a remote call decode them. The bounds match the catalog's input schema and
//! goat2-repo-map's own checks (the handler's tests keep the three in step).

use goat2_contracts::{ProjectId, ThreadId};
use serde::{Deserialize, Serialize};

/// Token budget bounds and default.
pub const MIN_BUDGET_TOKENS: u32 = 256;
pub const MAX_BUDGET_TOKENS: u32 = 8192;
pub const DEFAULT_BUDGET_TOKENS: u32 = 2048;
/// Largest `maxFiles`.
pub const MAX_FILES: u32 = 1000;
/// Most `focusFiles` / `focusIdents` entries.
pub const MAX_FOCUS_ENTRIES: usize = 64;
/// Longest `path` or `focusFiles` entry, in bytes.
pub const MAX_PATH_BYTES: usize = 4096;
/// Longest `focusIdents` entry, in bytes.
pub const MAX_IDENT_BYTES: usize = 256;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RepoMapArgs {
    /// The machine that owns the thread (a peer's node id or name); omit for this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<ProjectId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread_id: Option<ThreadId>,
    /// Folder or file to map: workspace-relative inside the target thread/project, or an explicit
    /// absolute path to an external repository when permitted by the caller's mode and policy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget_tokens: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_files: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub focus_idents: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exclude_unranked: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_files: Option<u32>,
}

impl RepoMapArgs {
    /// The input schema's bounds; the message names the argument.
    pub fn validate(&self) -> Result<(), String> {
        if self.thread_id.is_some() && self.project_id.is_some() {
            return Err("pass either threadId or projectId, not both".into());
        }
        if self
            .thread_id
            .as_ref()
            .is_some_and(|t| t.as_str().trim().is_empty())
        {
            return Err("threadId must not be empty".into());
        }
        if self
            .project_id
            .as_ref()
            .is_some_and(|p| p.as_str().trim().is_empty())
        {
            return Err("projectId must not be empty".into());
        }
        if self
            .budget_tokens
            .is_some_and(|b| !(MIN_BUDGET_TOKENS..=MAX_BUDGET_TOKENS).contains(&b))
        {
            return Err(format!(
                "budgetTokens must be {MIN_BUDGET_TOKENS}..={MAX_BUDGET_TOKENS}"
            ));
        }
        if self
            .max_files
            .is_some_and(|m| !(1..=MAX_FILES).contains(&m))
        {
            return Err(format!("maxFiles must be 1..={MAX_FILES}"));
        }
        if self
            .path
            .as_ref()
            .is_some_and(|p| p.len() > MAX_PATH_BYTES || p.contains('\0'))
        {
            return Err("path is too long or not text".into());
        }
        for (field, list, max) in [
            ("focusFiles", &self.focus_files, MAX_PATH_BYTES),
            ("focusIdents", &self.focus_idents, MAX_IDENT_BYTES),
        ] {
            let Some(list) = list else {
                continue;
            };
            if list.len() > MAX_FOCUS_ENTRIES {
                return Err(format!("{field} takes at most {MAX_FOCUS_ENTRIES} entries"));
            }
            if list
                .iter()
                .any(|e| e.is_empty() || e.len() > max || e.contains('\0'))
            {
                return Err(format!("{field} entries are 1..={max} bytes of text"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn arguments_decode_strictly_and_keep_the_schema_bounds() {
        let ok: RepoMapArgs = serde_json::from_value(json!({
            "threadId": "t1", "path": "src", "budgetTokens": 256,
            "focusFiles": ["src/a.rs"], "focusIdents": ["Engine"], "excludeUnranked": true, "maxFiles": 1000
        }))
        .unwrap();
        assert_eq!(ok.validate(), Ok(()));
        assert!(serde_json::from_value::<RepoMapArgs>(json!({"unknown": 1})).is_err());
        for bad in [
            json!({"threadId": "t1", "projectId": "p1"}),
            json!({"threadId": "   "}),
            json!({"projectId": ""}),
            json!({"budgetTokens": 255}),
            json!({"budgetTokens": 8193}),
            json!({"maxFiles": 0}),
            json!({"maxFiles": 1001}),
            json!({"focusIdents": [""]}),
            json!({"focusIdents": ["x".repeat(257)]}),
            json!({"focusFiles": vec!["a"; 65]}),
            json!({"path": "a\u{0}b"}),
        ] {
            let args: RepoMapArgs = serde_json::from_value(bad.clone()).unwrap();
            assert!(args.validate().is_err(), "{bad}");
        }
    }
}
