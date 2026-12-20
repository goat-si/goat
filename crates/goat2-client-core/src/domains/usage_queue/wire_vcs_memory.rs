//! Closed-schema wire builders for Git, PR Diff, VCS, Workspace, Forge & Memory (`PAR-13` + `PAR-08`).

use serde_json::{Map, Value, json};

use super::UsageQueueError;
use super::wire_common::{
    MAX_SEARCH_CONTENTS_LIMIT, MAX_VCS_PATCH_PATHS, MAX_WORKSPACE_FILE_CONTENTS_BYTES,
    MAX_WORKSPACE_FILE_VERSION_BYTES, WireFrameOutput, WireMachineRef, build_frame_output,
    parse_closed_params, validate_browse_path, validate_frame_id, validate_optional_frame_id,
    validate_optional_machine, validate_positive_i32_bounded, validate_project_text,
    validate_trimmed_bounded, validate_workspace_relative_path,
};
use super::wire_vcs_memory_types::*;

/// All 16 `PAR-13` + `PAR-08` Git/PR/VCS/Workspace/Forge/Memory frame discriminants.
pub const SUPPORTED_VCS_MEMORY_FRAME_TYPES: &[&str] = &[
    "git_delete_branch",
    "git_prepare_pull_request_thread",
    "pull_request_diff_file_contents",
    "vcs_refresh_upstream",
    "vcs_commits",
    "vcs_patch",
    "workspace_git_status",
    "workspace_search_contents",
    "workspace_write_file",
    "browse_directory",
    "forge_providers",
    "publish_repository",
    "memory_search",
    "memory_effective_prompt",
    "memory_external_sources",
    "memory_list_history_runs",
];

fn insert_opt_machine(
    obj: &mut Map<String, Value>,
    machine: Option<WireMachineRef>,
) -> Result<(), UsageQueueError> {
    if let Some(m) = validate_optional_machine(machine)? {
        let v = serde_json::to_value(m)
            .map_err(|err| UsageQueueError::invalid_json(err.to_string()))?;
        obj.insert("machine".to_owned(), v);
    }
    Ok(())
}

pub fn build_vcs_memory_frame(
    frame_type: &str,
    params_json: &str,
) -> Result<WireFrameOutput, UsageQueueError> {
    match frame_type.trim() {
        "git_delete_branch" => {
            let p: GitDeleteBranchParams = parse_closed_params(params_json)?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("git_delete_branch"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            obj.insert(
                "cwd".to_owned(),
                json!(validate_project_text(&p.cwd, "cwd")?),
            );
            obj.insert(
                "branch".to_owned(),
                json!(validate_trimmed_bounded(
                    &p.branch, "branch", 1, 256, false
                )?),
            );
            if let Some(force) = p.force {
                obj.insert("force".to_owned(), json!(force));
            }
            if let Some(tid) = validate_optional_frame_id(p.thread_id, "threadId")? {
                obj.insert("threadId".to_owned(), json!(tid));
            }
            if let Some(intent) = p.cwd_only_intent {
                obj.insert("cwdOnlyIntent".to_owned(), json!(intent));
            }
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("git_delete_branch", &Value::Object(obj))
        }
        "git_prepare_pull_request_thread" => {
            let p: GitPreparePrThreadParams = parse_closed_params(params_json)?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("git_prepare_pull_request_thread"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            obj.insert(
                "cwd".to_owned(),
                json!(validate_project_text(&p.cwd, "cwd")?),
            );
            obj.insert("reference".to_owned(), p.reference.validated()?);
            obj.insert("mode".to_owned(), json!(p.mode));
            if let Some(tid) = validate_optional_frame_id(p.thread_id, "threadId")? {
                obj.insert("threadId".to_owned(), json!(tid));
            }
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("git_prepare_pull_request_thread", &Value::Object(obj))
        }
        "pull_request_diff_file_contents" => {
            let p: PrDiffFileContentsParams = parse_closed_params(params_json)?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("pull_request_diff_file_contents"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            obj.insert(
                "cwd".to_owned(),
                json!(validate_project_text(&p.cwd, "cwd")?),
            );
            obj.insert(
                "pullRequest".to_owned(),
                p.pull_request.validated("pullRequest")?,
            );
            if let Some(commit) = p.commit {
                obj.insert(
                    "commit".to_owned(),
                    json!(validate_trimmed_bounded(&commit, "commit", 1, 128, false)?),
                );
            }
            obj.insert("changeType".to_owned(), json!(p.change_type));
            obj.insert(
                "oldPath".to_owned(),
                json!(validate_workspace_relative_path(&p.old_path, "oldPath")?),
            );
            obj.insert(
                "newPath".to_owned(),
                json!(validate_workspace_relative_path(&p.new_path, "newPath")?),
            );
            if let Some(tid) = validate_optional_frame_id(p.thread_id, "threadId")? {
                obj.insert("threadId".to_owned(), json!(tid));
            }
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("pull_request_diff_file_contents", &Value::Object(obj))
        }
        "vcs_refresh_upstream" => {
            let p: VcsRefreshUpstreamParams = parse_closed_params(params_json)?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("vcs_refresh_upstream"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            obj.insert(
                "cwd".to_owned(),
                json!(validate_project_text(&p.cwd, "cwd")?),
            );
            if let Some(tid) = validate_optional_frame_id(p.thread_id, "threadId")? {
                obj.insert("threadId".to_owned(), json!(tid));
            }
            if let Some(v) = p.include_pr {
                obj.insert("includePr".to_owned(), json!(v));
            }
            if let Some(v) = p.include_branch_changes {
                obj.insert("includeBranchChanges".to_owned(), json!(v));
            }
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("vcs_refresh_upstream", &Value::Object(obj))
        }
        "vcs_commits" => {
            let p: VcsCommitsParams = parse_closed_params(params_json)?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("vcs_commits"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "threadId".to_owned(),
                json!(validate_frame_id(&p.thread_id, "threadId")?),
            );
            if let Some(run_id) = validate_optional_frame_id(p.run_id, "runId")? {
                obj.insert("runId".to_owned(), json!(run_id));
            }
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("vcs_commits", &Value::Object(obj))
        }
        "vcs_patch" => {
            let p: VcsPatchParams = parse_closed_params(params_json)?;
            if p.paths.len() > MAX_VCS_PATCH_PATHS {
                return Err(UsageQueueError::invalid_input(
                    "paths",
                    format!("must contain at most {MAX_VCS_PATCH_PATHS} paths"),
                ));
            }
            for path in &p.paths {
                validate_workspace_relative_path(path, "paths")?;
            }
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("vcs_patch"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "threadId".to_owned(),
                json!(validate_frame_id(&p.thread_id, "threadId")?),
            );
            obj.insert(
                "from".to_owned(),
                json!(validate_trimmed_bounded(&p.from, "from", 1, 128, false)?),
            );
            obj.insert(
                "to".to_owned(),
                json!(validate_trimmed_bounded(&p.to, "to", 1, 128, false)?),
            );
            obj.insert("paths".to_owned(), json!(p.paths));
            if let Some(ignore_ws) = p.ignore_whitespace {
                obj.insert("ignoreWhitespace".to_owned(), json!(ignore_ws));
            }
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("vcs_patch", &Value::Object(obj))
        }
        "workspace_git_status" => {
            let p: WorkspaceGitStatusParams = parse_closed_params(params_json)?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("workspace_git_status"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            obj.insert(
                "cwd".to_owned(),
                json!(validate_project_text(&p.cwd, "cwd")?),
            );
            if let Some(tid) = validate_optional_frame_id(p.thread_id, "threadId")? {
                obj.insert("threadId".to_owned(), json!(tid));
            }
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("workspace_git_status", &Value::Object(obj))
        }
        "workspace_search_contents" => {
            let p: WorkspaceSearchContentsParams = parse_closed_params(params_json)?;
            let query_units = p.input.query.encode_utf16().count();
            if query_units == 0 || query_units > 256 {
                return Err(UsageQueueError::invalid_input(
                    "input.query",
                    "must be 1..=256 UTF-16 units",
                ));
            }
            if !(1..=MAX_SEARCH_CONTENTS_LIMIT).contains(&p.input.limit) {
                return Err(UsageQueueError::invalid_input(
                    "input.limit",
                    format!("must be in 1..={MAX_SEARCH_CONTENTS_LIMIT}"),
                ));
            }
            let input_val = json!({
                "cwd": validate_project_text(&p.input.cwd, "input.cwd")?,
                "query": p.input.query,
                "limit": p.input.limit,
                "caseSensitive": p.input.case_sensitive,
                "wholeWord": p.input.whole_word,
                "useRegex": p.input.use_regex,
            });
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("workspace_search_contents"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            obj.insert("input".to_owned(), input_val);
            if let Some(tid) = validate_optional_frame_id(p.thread_id, "threadId")? {
                obj.insert("threadId".to_owned(), json!(tid));
            }
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("workspace_search_contents", &Value::Object(obj))
        }
        "workspace_write_file" => {
            let p: WorkspaceWriteFileParams = parse_closed_params(params_json)?;
            if p.contents.len() > MAX_WORKSPACE_FILE_CONTENTS_BYTES {
                return Err(UsageQueueError::invalid_input(
                    "contents",
                    format!("must be at most {MAX_WORKSPACE_FILE_CONTENTS_BYTES} UTF-8 bytes"),
                ));
            }
            if let Some(ref ver) = p.expected_version
                && (ver.is_empty() || ver.len() > MAX_WORKSPACE_FILE_VERSION_BYTES)
            {
                return Err(UsageQueueError::invalid_input(
                    "expectedVersion",
                    format!("must be 1..={MAX_WORKSPACE_FILE_VERSION_BYTES} UTF-8 bytes"),
                ));
            }
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("workspace_write_file"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            obj.insert(
                "cwd".to_owned(),
                json!(validate_project_text(&p.cwd, "cwd")?),
            );
            obj.insert(
                "threadId".to_owned(),
                json!(validate_frame_id(&p.thread_id, "threadId")?),
            );
            obj.insert(
                "relativePath".to_owned(),
                json!(validate_workspace_relative_path(
                    &p.relative_path,
                    "relativePath"
                )?),
            );
            obj.insert("contents".to_owned(), json!(p.contents));
            if let Some(ver) = p.expected_version {
                obj.insert("expectedVersion".to_owned(), json!(ver));
            }
            if let Some(fmt) = p.text_format {
                obj.insert(
                    "textFormat".to_owned(),
                    serde_json::to_value(fmt)
                        .map_err(|err| UsageQueueError::invalid_json(err.to_string()))?,
                );
            }
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("workspace_write_file", &Value::Object(obj))
        }
        "browse_directory" => {
            let p: BrowseDirectoryParams = parse_closed_params(params_json)?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("browse_directory"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            obj.insert(
                "partialPath".to_owned(),
                json!(validate_browse_path(&p.partial_path, "partialPath")?),
            );
            if let Some(cwd) = p.cwd {
                obj.insert("cwd".to_owned(), json!(validate_browse_path(&cwd, "cwd")?));
            }
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("browse_directory", &Value::Object(obj))
        }
        "forge_providers" => {
            let p: ForgeProvidersParams = parse_closed_params(params_json)?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("forge_providers"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            if let Some(cwd) = p.cwd {
                obj.insert("cwd".to_owned(), json!(validate_project_text(&cwd, "cwd")?));
            }
            if let Some(tid) = validate_optional_frame_id(p.thread_id, "threadId")? {
                obj.insert("threadId".to_owned(), json!(tid));
            }
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("forge_providers", &Value::Object(obj))
        }
        "publish_repository" => {
            let p: PublishRepositoryParams = parse_closed_params(params_json)?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("publish_repository"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            obj.insert(
                "cwd".to_owned(),
                json!(validate_project_text(&p.cwd, "cwd")?),
            );
            obj.insert(
                "provider".to_owned(),
                json!(validate_trimmed_bounded(
                    &p.provider,
                    "provider",
                    1,
                    32,
                    false
                )?),
            );
            obj.insert(
                "repository".to_owned(),
                json!(validate_trimmed_bounded(
                    &p.repository,
                    "repository",
                    1,
                    256,
                    false
                )?),
            );
            obj.insert(
                "expectedAccount".to_owned(),
                json!(validate_trimmed_bounded(
                    &p.expected_account,
                    "expectedAccount",
                    1,
                    100,
                    false
                )?),
            );
            obj.insert("visibility".to_owned(), json!(p.visibility));
            obj.insert(
                "remoteName".to_owned(),
                json!(validate_trimmed_bounded(
                    &p.remote_name,
                    "remoteName",
                    1,
                    256,
                    false
                )?),
            );
            obj.insert("protocol".to_owned(), json!(p.protocol));
            if let Some(tid) = validate_optional_frame_id(p.thread_id, "threadId")? {
                obj.insert("threadId".to_owned(), json!(tid));
            }
            if let Some(intent) = p.cwd_only_intent {
                obj.insert("cwdOnlyIntent".to_owned(), json!(intent));
            }
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("publish_repository", &Value::Object(obj))
        }
        "memory_search" => {
            let p: MemorySearchParams = parse_closed_params(params_json)?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("memory_search"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            obj.insert("query".to_owned(), json!(p.query));
            if let Some(scope) = p.scope {
                obj.insert("scope".to_owned(), json!(scope));
            }
            if let Some(pk) = p.project_key {
                obj.insert("projectKey".to_owned(), json!(pk));
            }
            if let Some(tid) = validate_optional_frame_id(p.thread_id, "threadId")? {
                obj.insert("threadId".to_owned(), json!(tid));
            }
            if let Some(limit) = p.limit {
                let valid = validate_positive_i32_bounded(limit, "limit", i32::MAX)?;
                obj.insert("limit".to_owned(), json!(valid));
            }
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("memory_search", &Value::Object(obj))
        }
        "memory_effective_prompt" => {
            let p: MemoryEffectivePromptParams = parse_closed_params(params_json)?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("memory_effective_prompt"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            if let Some(bot_id) = p.bot_id {
                obj.insert("botId".to_owned(), json!(bot_id));
            }
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("memory_effective_prompt", &Value::Object(obj))
        }
        "memory_external_sources" => {
            let p: MemoryExternalSourcesParams = parse_closed_params(params_json)?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("memory_external_sources"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("memory_external_sources", &Value::Object(obj))
        }
        "memory_list_history_runs" => {
            let p: MemoryListHistoryRunsParams = parse_closed_params(params_json)?;
            let mut obj = Map::new();
            obj.insert("type".to_owned(), json!("memory_list_history_runs"));
            obj.insert(
                "reqId".to_owned(),
                json!(validate_frame_id(&p.req_id, "reqId")?),
            );
            obj.insert(
                "clientRequestId".to_owned(),
                json!(validate_frame_id(&p.client_request_id, "clientRequestId")?),
            );
            if let Some(limit) = p.limit {
                let valid = validate_positive_i32_bounded(limit, "limit", i32::MAX)?;
                obj.insert("limit".to_owned(), json!(valid));
            }
            if let Some(kind) = p.kind {
                obj.insert("kind".to_owned(), json!(kind));
            }
            insert_opt_machine(&mut obj, p.machine)?;
            build_frame_output("memory_list_history_runs", &Value::Object(obj))
        }
        other => Err(UsageQueueError::UnsupportedFrameType {
            frame_type: other.to_owned(),
        }),
    }
}
