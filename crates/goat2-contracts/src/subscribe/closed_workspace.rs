//! Closed decoders of workspace file, browse and search frames, and the snooze timestamp check.

use super::*;

/// A workspace file path as v1 checks it: non-empty and at most
/// [crate::limits::WORKSPACE_FILE_PATH_MAX_UTF16] UTF-16 units (no NUL, which no host path holds).
pub(super) fn valid_workspace_file_path(path: &str) -> bool {
    !path.is_empty()
        && !path.contains('\0')
        && path.encode_utf16().count() <= crate::limits::WORKSPACE_FILE_PATH_MAX_UTF16
}

pub(super) type WorkspaceReadFileFields = (
    String,
    String,
    crate::ProjectText,
    String,
    Option<bool>,
    Option<crate::workspace_files::WorkspaceFileRange>,
    Option<ThreadId>,
    Option<crate::MachineRef>,
);
/// A `browse_directory` path: trimmed of ECMAScript whitespace (v1 `TrimmedNonEmptyString`), then
/// non-empty and at most [crate::limits::BROWSE_PATH_MAX_UTF16] UTF-16 units.
pub(super) fn browse_path(raw: String) -> Option<String> {
    let trimmed = raw.trim_matches(crate::serde_util::is_ecmascript_whitespace);
    let units = trimmed.encode_utf16().count();
    (1..=crate::limits::BROWSE_PATH_MAX_UTF16)
        .contains(&units)
        .then(|| trimmed.to_owned())
}

pub(super) type BrowseDirectoryFields = (
    String,
    String,
    String,
    Option<String>,
    Option<crate::MachineRef>,
);
/// `browse_directory` is closed; both paths are trimmed and bounded (no value is echoed on refusal).
pub(super) fn closed_browse_directory<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<BrowseDirectoryFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        partial_path: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        cwd: Option<String>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let partial_path = browse_path(r.partial_path).ok_or_else(invalid)?;
    let cwd = match r.cwd {
        Some(cwd) => Some(browse_path(cwd).ok_or_else(invalid)?),
        None => None,
    };
    Ok((r.req_id, r.client_request_id, partial_path, cwd, r.machine))
}

closed_frame!(closed_workspace_list_entries, (String, String, String, String, Option<ThreadId>, Option<crate::MachineRef>), {
    #[serde(deserialize_with = "client_frame_id")] req_id: String,
    #[serde(deserialize_with = "client_frame_id")] client_request_id: String,
    cwd: String, directory_path: String,
    #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")] thread_id: Option<ThreadId>,
    #[serde(default, deserialize_with = "closed_optional_machine_ref")] machine: Option<crate::MachineRef>
}, |r: Raw| (r.req_id, r.client_request_id, r.cwd, r.directory_path, r.thread_id, r.machine));

/// `workspace_read_file` is closed; the path and range are bounded (no value is echoed on refusal).
pub(super) fn closed_workspace_read_file<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<WorkspaceReadFileFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        relative_path: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        allow_missing: Option<bool>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        range: Option<crate::workspace_files::WorkspaceFileRange>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let range_ok = r.range.is_none_or(|range| {
        range.length >= 1
            && range.length as usize <= crate::limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES
    });
    if !valid_workspace_file_path(&r.relative_path) || !range_ok {
        return Err(invalid());
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.relative_path,
        r.allow_missing,
        r.range,
        r.thread_id,
        r.machine,
    ))
}

pub(super) type WorkspaceWriteFileFields = (
    String,
    String,
    crate::ProjectText,
    ThreadId,
    Option<crate::MachineRef>,
    String,
    String,
    Option<String>,
    Option<crate::workspace_files::WorkspaceTextFormat>,
);
/// `workspace_write_file` is closed; path, contents and version are bounded.
pub(super) fn closed_workspace_write_file<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<WorkspaceWriteFileFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        thread_id: ThreadId,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
        relative_path: String,
        contents: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        expected_version: Option<String>,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        text_format: Option<crate::workspace_files::WorkspaceTextFormat>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let version_ok = r.expected_version.as_ref().is_none_or(|v| {
        !v.is_empty() && v.len() <= crate::limits::WORKSPACE_FILE_VERSION_MAX_BYTES
    });
    if !valid_workspace_file_path(&r.relative_path)
        || r.contents.len() > crate::limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES
        || !version_ok
    {
        return Err(invalid());
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.thread_id,
        r.machine,
        r.relative_path,
        r.contents,
        r.expected_version,
        r.text_format,
    ))
}

pub(super) type WorkspaceCreateDirectoryFields = (
    String,
    String,
    crate::ProjectText,
    ThreadId,
    Option<crate::MachineRef>,
    String,
);
/// `workspace_create_directory` is closed; the path is bounded as a saved file's.
pub(super) fn closed_workspace_create_directory<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<WorkspaceCreateDirectoryFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        thread_id: ThreadId,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
        relative_path: String,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    if !valid_workspace_file_path(&r.relative_path) {
        return Err(invalid());
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.thread_id,
        r.machine,
        r.relative_path,
    ))
}

/// The longest folder name `create_directory` takes, in UTF-8 bytes (most file systems' limit).
pub(super) const FOLDER_NAME_MAX_BYTES: usize = 255;

pub(super) type CreateDirectoryFields = (String, String, String, String, Option<crate::MachineRef>);
/// `create_directory` is closed; the parent is trimmed and bounded as a browsed path, the name is
/// non-empty, at most [FOLDER_NAME_MAX_BYTES] bytes and NUL-free (the host checks the rest).
pub(super) fn closed_create_directory<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<CreateDirectoryFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        parent_path: String,
        name: String,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    let parent_path = browse_path(r.parent_path).ok_or_else(invalid)?;
    if r.name.is_empty() || r.name.len() > FOLDER_NAME_MAX_BYTES || r.name.contains('\0') {
        return Err(invalid());
    }
    Ok((
        r.req_id,
        r.client_request_id,
        parent_path,
        r.name,
        r.machine,
    ))
}

/// `workspace_asset_url` is closed; the path is bounded.
pub(super) type WorkspaceAssetUrlFields = (
    String,
    String,
    crate::ProjectText,
    String,
    Option<ThreadId>,
    Option<crate::MachineRef>,
);

pub(super) fn closed_workspace_asset_url<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<WorkspaceAssetUrlFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        relative_path: String,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let invalid = || serde::de::Error::custom("invalid client frame");
    let r = Raw::deserialize(d).map_err(|_| invalid())?;
    if !valid_workspace_file_path(&r.relative_path) {
        return Err(invalid());
    }
    Ok((
        r.req_id,
        r.client_request_id,
        r.cwd,
        r.relative_path,
        r.thread_id,
        r.machine,
    ))
}

pub(super) type WorkspaceGitStatusFields = (
    String,
    String,
    crate::ProjectText,
    Option<ThreadId>,
    Option<crate::MachineRef>,
);

pub(super) fn closed_workspace_git_status<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<WorkspaceGitStatusFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        cwd: crate::ProjectText,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    Ok((r.req_id, r.client_request_id, r.cwd, r.thread_id, r.machine))
}

pub(super) type WorkspaceSearchEntriesFields = (
    String,
    String,
    crate::project_search::ProjectSearchEntriesInput,
    Option<ThreadId>,
    Option<crate::MachineRef>,
);

pub(super) fn closed_workspace_search_entries<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<WorkspaceSearchEntriesFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        input: crate::project_search::ProjectSearchEntriesInput,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    Ok((
        r.req_id,
        r.client_request_id,
        r.input,
        r.thread_id,
        r.machine,
    ))
}

pub(super) type WorkspaceSearchContentsFields = (
    String,
    String,
    crate::project_search::ProjectSearchContentsInput,
    Option<ThreadId>,
    Option<crate::MachineRef>,
);

pub(super) fn closed_workspace_search_contents<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<WorkspaceSearchContentsFields, D::Error> {
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Raw {
        #[serde(deserialize_with = "client_frame_id")]
        req_id: String,
        #[serde(deserialize_with = "client_frame_id")]
        client_request_id: String,
        input: crate::project_search::ProjectSearchContentsInput,
        #[serde(default, deserialize_with = "crate::serde_util::present_nonnull")]
        thread_id: Option<ThreadId>,
        #[serde(default, deserialize_with = "closed_optional_machine_ref")]
        machine: Option<crate::MachineRef>,
    }
    let r = Raw::deserialize(d).map_err(|_| serde::de::Error::custom("invalid client frame"))?;
    Ok((
        r.req_id,
        r.client_request_id,
        r.input,
        r.thread_id,
        r.machine,
    ))
}

pub(super) fn valid_snooze_timestamp<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<String, D::Error> {
    let value = String::deserialize(d)?;
    if crate::serde_util::is_rfc3339(&value) {
        Ok(value)
    } else {
        Err(serde::de::Error::custom("not an RFC 3339 timestamp"))
    }
}
