//! Wire types for importing Codex conversations into GOAT 2 (`list_codex_threads`,
//! `import_codex_threads`, #7315).
//!
//! The Codex home is only read. A conversation `<uuid>` becomes the GOAT 2 thread
//! `codex-<uuid>` ([codex_thread_id]), which is what makes a second import skip it and lets a
//! `codex://threads/<uuid>` link find it.

use schemars::JsonSchema;
use serde::{Deserialize, Deserializer, Serialize};
use ts_rs::TS;

use crate::{ProjectId, ThreadId};

/// Most conversations one `import_codex_threads` names.
pub const CODEX_IMPORT_MAX_THREADS: usize = 50;
/// Most conversations one `codexCatalog` page lists.
pub const CODEX_CATALOG_MAX_THREADS: usize = 2_000;
/// Longest title in a catalog row, in characters.
pub const CODEX_CATALOG_TITLE_MAX_CHARS: usize = 200;

/// The GOAT 2 thread id of a Codex conversation, or `None` when `id` is not a UUID.
pub fn codex_thread_id(id: &str) -> Option<ThreadId> {
    is_codex_session_id(id).then(|| ThreadId::new(format!("codex-{}", id.to_ascii_lowercase())))
}

/// A hyphenated UUID, the only form Codex gives a conversation.
pub fn is_codex_session_id(id: &str) -> bool {
    let mut groups = id.split('-');
    [8, 4, 4, 4, 12].iter().all(|len| {
        groups
            .next()
            .is_some_and(|g| g.len() == *len && g.bytes().all(|b| b.is_ascii_hexdigit()))
    }) && groups.next().is_none()
}

/// Where the next catalog page starts: the last row of the page before it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodexCatalogCursor {
    pub updated_at: String,
    pub id: String,
}

/// A Codex project, or the folder its conversations ran in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodexCatalogProject {
    /// Stable within one Codex home; rows name it in `projectKey`.
    pub key: String,
    pub title: String,
    pub folder: String,
    /// The folder is still there. Without it the conversations come without a project.
    pub exists: bool,
    /// The GOAT 2 project of the same folder, when there is one already.
    pub project_id: Option<ProjectId>,
}

/// A Codex conversation that is not in GOAT 2 yet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodexCatalogThread {
    pub id: String,
    pub title: String,
    /// Absent (null) for a conversation without a project.
    pub project_key: Option<String>,
    pub archived: bool,
    pub updated_at: String,
    #[serde(with = "crate::serde_util::safe_u64")]
    #[ts(as = "u64")]
    #[schemars(with = "u64")]
    pub size_bytes: u64,
}

/// Session files the catalog leaves out, by reason.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodexCatalogLeftOut {
    pub subagents: u32,
    /// `codex exec` runs.
    pub automated: u32,
    /// Sessions another app drove through Codex.
    pub other_apps: u32,
    /// Sessions a GOAT 2 thread already runs on.
    pub in_goat: u32,
    pub unreadable: u32,
}

/// One page of `list_codex_threads` (`command_result.value.codexCatalog`), newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodexCatalog {
    /// False when this computer has no Codex home.
    pub home_found: bool,
    pub threads: Vec<CodexCatalogThread>,
    /// The projects the rows of this page name.
    pub projects: Vec<CodexCatalogProject>,
    /// Null on the last page.
    pub next: Option<CodexCatalogCursor>,
    pub already_imported: u32,
    /// Imported before and deleted in GOAT 2 a short time ago: restore these instead.
    pub recently_deleted: u32,
    pub left_out: CodexCatalogLeftOut,
}

crate::open_enum! {
    /// Why one conversation was not imported.
    pub enum CodexImportProblemReason {
    /// Codex is still writing it.
    InUse => "in_use",
    NotFound => "not_found",
    TooLarge => "too_large",
    Unreadable => "unreadable",
    /// Deleted in GOAT 2 a short time ago; it can still be restored there.
    RecentlyDeleted => "recently_deleted",
    /// The drive of its folder did not answer. A later import can bring it over.
    FolderNotResponding => "folder_not_responding",
    /// GOAT 2 could not write the thread or its project.
    NotWritten => "not_written",
    }
}

/// One conversation the import did not bring over. No path and no message text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodexImportProblem {
    pub id: String,
    pub reason: CodexImportProblemReason,
}

/// Answer of `import_codex_threads` (`command_result.value.codexImport`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, TS, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CodexImportReport {
    pub imported: u32,
    pub already_present: u32,
    pub projects_created: u32,
    pub runs_imported: u32,
    pub items_imported: u32,
    /// Lines and items that could not be read or have no GOAT 2 item.
    pub items_skipped: u32,
    /// At most one for each requested id.
    pub problems: Vec<CodexImportProblem>,
    /// Ids the batch stopped before; send them again. The first id is always handled.
    pub not_reached: Vec<String>,
}

/// `import_codex_threads.threadIds`: 1 to [CODEX_IMPORT_MAX_THREADS] Codex conversation ids.
pub(crate) fn import_thread_ids<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let ids = Vec::<String>::deserialize(d)?;
    if ids.is_empty()
        || ids.len() > CODEX_IMPORT_MAX_THREADS
        || !ids.iter().all(|id| is_codex_session_id(id))
    {
        return Err(serde::de::Error::custom("invalid Codex conversation ids"));
    }
    Ok(ids)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "019B7D00-0000-7000-8000-00000000000A";

    #[test]
    fn a_thread_id_comes_only_from_a_uuid_and_is_lower_case() {
        assert_eq!(
            codex_thread_id(ID).map(|id| id.to_string()).as_deref(),
            Some("codex-019b7d00-0000-7000-8000-00000000000a")
        );
        for bad in [
            "",
            "019b7d00",
            "019b7d00-0000-7000-8000-00000000000g",
            "019b7d00-0000-7000-8000-00000000000a-1",
            "../019b7d00-0000-7000-8000-00000000000a",
        ] {
            assert_eq!(codex_thread_id(bad), None, "{bad}");
        }
    }

    #[test]
    fn an_import_names_one_to_fifty_uuids() {
        let read = |ids: Vec<&str>| {
            import_thread_ids(serde_json::to_value(ids).expect("json")).map(|ids| ids.len())
        };
        assert_eq!(read(vec![ID; CODEX_IMPORT_MAX_THREADS]).ok(), Some(50));
        assert!(read(vec![]).is_err());
        assert!(read(vec![ID; CODEX_IMPORT_MAX_THREADS + 1]).is_err());
        assert!(read(vec!["not-a-uuid"]).is_err());
    }
}
