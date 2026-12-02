//! MCP `workspace.*` handlers (`search`, `write`, `read`, `list`).

use goat2_contracts::{ThreadId, ThreadKind};
use serde_json::json;

use super::helpers::{agent_path_refusal, err, internal, private_data, private_data_refusal};
use crate::api::{
    Caller, ErrorCode, SurfaceError, SurfaceResult, WorkspaceListArgs, WorkspaceReadArgs,
    WorkspaceSearchArgs, WorkspaceWriteArgs,
};
use crate::core::Host;

impl Host {
    fn workspace_root(
        &self,
        caller: &Caller,
        thread: Option<&ThreadId>,
        project: Option<&goat2_contracts::ProjectId>,
    ) -> Result<(String, Vec<std::path::PathBuf>), Box<SurfaceResult>> {
        let caller_card = self.inner.store.card(&caller.thread_id).ok_or_else(|| {
            Box::new(err(
                ErrorCode::NotFound,
                "thread_not_found",
                "calling thread not found",
            ))
        })?;
        let card = match thread {
            Some(id) if id != &caller.thread_id => self.own_child(caller, id)?,
            _ => caller_card.clone(),
        };
        let mut known: Vec<std::path::PathBuf> = self
            .inner
            .store
            .cards()
            .into_iter()
            .flat_map(|card| {
                let person = card.kind == ThreadKind::User;
                let workspace = card
                    .workspace
                    .map(|w| std::iter::once(w.root).chain(w.worktree_path));
                person
                    .then_some(card.engine.cwd)
                    .into_iter()
                    .chain(workspace.into_iter().flatten())
            })
            .filter(|p| !p.is_empty())
            .map(std::path::PathBuf::from)
            .collect();
        let root = if let Some(project) = project {
            if caller_card.project_id.as_ref() != Some(project) {
                return Err(Box::new(err(
                    ErrorCode::PermissionDenied,
                    "not_your_project",
                    "a thread may only access its own project",
                )));
            }
            let projects = self.inner.projects.as_ref().map_err(|_| {
                Box::new(err(
                    ErrorCode::Unavailable,
                    "projects_unavailable",
                    "Projects service unavailable",
                ))
            })?;
            let project = projects.get(project, false).ok_or_else(|| {
                Box::new(err(ErrorCode::NotFound, "not_found", "Project not found"))
            })?;
            let root = project.workspace_root.as_str().to_owned();
            known.push(root.clone().into());
            root
        } else if let Some(workspace) = card.workspace {
            workspace.worktree_path.unwrap_or(workspace.root)
        } else if card.kind == ThreadKind::User {
            card.engine.cwd
        } else {
            return Err(Box::new(err(
                ErrorCode::FailedPrecondition,
                "workspace_unavailable",
                "Thread has no workspace",
            )));
        };
        Ok((root, known))
    }

    fn workspace_write_root(
        &self,
        caller: &Caller,
        args: &WorkspaceWriteArgs,
    ) -> Result<(String, Vec<std::path::PathBuf>), Box<SurfaceResult>> {
        let root =
            self.workspace_root(caller, args.thread_id.as_ref(), args.project_id.as_ref())?;
        let card = self.inner.store.card(&caller.thread_id).ok_or_else(|| {
            Box::new(err(
                ErrorCode::NotFound,
                "thread_not_found",
                "calling thread not found",
            ))
        })?;
        if !matches!(
            card.engine.runtime_mode,
            goat2_contracts::RuntimeMode::AutoAcceptEdits
                | goat2_contracts::RuntimeMode::Auto
                | goat2_contracts::RuntimeMode::FullAccess
        ) {
            return Err(Box::new(err(
                ErrorCode::PermissionDenied,
                "edit_mode_required",
                "An edit-permitting runtime mode is required",
            )));
        }
        Ok(root)
    }

    pub(super) async fn op_workspace_search(
        &self,
        caller: &Caller,
        args: WorkspaceSearchArgs,
    ) -> SurfaceResult {
        use crate::mcp::workspace_path::{
            AgentPathError, agent_workspace_path, valid_agent_relative_path,
        };
        use goat2_contracts::project_search::{
            ProjectSearchContentsInput, ProjectSearchEntriesInput,
        };
        if !args.valid() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "Invalid workspace search",
            );
        }
        let (root, known) =
            match self.workspace_root(caller, args.thread_id.as_ref(), args.project_id.as_ref()) {
                Ok(v) => v,
                Err(e) => return *e,
            };
        let data_dir = self.inner.opts.data_dir.clone();
        match tokio::task::spawn_blocking(move || {
            if !crate::files::file_io::known_workspace(&root, &known) {
                return err(
                    ErrorCode::PermissionDenied,
                    "workspace_path_outside_root",
                    "Unknown workspace",
                );
            }
            let cwd = match goat2_contracts::ProjectText::parse(&root) {
                Ok(cwd) => cwd,
                Err(_) => return internal("Invalid workspace root"),
            };
            let private = match private_data(&data_dir) {
                Ok(private) => private,
                Err(refusal) => return *refusal,
            };
            let Ok(root_real) = std::fs::canonicalize(&root) else {
                return agent_path_refusal(AgentPathError::Invalid);
            };
            // A workspace in the private part of the data folder (its worktrees/ container and
            // project folders included) is never searched.
            if private.contains(&root_real, &root_real) {
                return err(
                    ErrorCode::FailedPrecondition,
                    "workspace_contains_host_data",
                    "Search is not available in GOAT's data folder; pick a narrower workspace",
                );
            }
            // The walk itself never enters the data folder (files::search ..._excluding, by path
            // and identity), so neither matches nor the truncated flag depend on what it holds.
            // This filter stays as a second guard; what it drops for being private does not set
            // truncated, so the flag still says nothing about the data folder.
            enum Keep {
                Yes,
                Private,
                Other,
            }
            let keep = |path: &str| {
                if !valid_agent_relative_path(path, false) {
                    return Keep::Other;
                }
                let parent = path.rsplit_once('/').map_or("", |(parent, _)| parent);
                let resolve = |relative: &str| {
                    agent_workspace_path(std::path::Path::new(&root), relative, false)
                };
                match (resolve(path), parent.is_empty()) {
                    (Err(_), _) => Keep::Other,
                    (Ok(target), _) if private.contains(&root_real, &target.path) => Keep::Private,
                    (Ok(_), true) => Keep::Yes,
                    (Ok(_), false) => match resolve(parent) {
                        Ok(folder) if private.contains(&root_real, &folder.path) => Keep::Private,
                        Ok(_) => Keep::Yes,
                        Err(_) => Keep::Other,
                    },
                }
            };
            let internal_dir = Some(data_dir.as_path());
            let service = crate::files::FilesService::shared();
            let limit = u64::from(args.limit.unwrap_or(100));
            if args.kind.as_deref() == Some("content") {
                let input = ProjectSearchContentsInput {
                    cwd,
                    query: args.query,
                    limit,
                    case_sensitive: args.case_sensitive.unwrap_or(false),
                    whole_word: args.whole_word.unwrap_or(false),
                    use_regex: args.use_regex.unwrap_or(false),
                };
                match service.search_contents_excluding(&input, internal_dir) {
                    Ok(mut result) => {
                        let mut dropped = false;
                        result
                            .matches
                            .retain(|item| match keep(item.path.as_str()) {
                                Keep::Yes => true,
                                Keep::Private => false,
                                Keep::Other => {
                                    dropped = true;
                                    false
                                }
                            });
                        result.truncated |= dropped;
                        SurfaceResult::ok(json!(result))
                    }
                    Err(failure) => {
                        let e = failure.to_command_error();
                        SurfaceResult::err(e.code, &e.reason, e.message, e.retryable)
                    }
                }
            } else {
                let input = ProjectSearchEntriesInput {
                    cwd,
                    query: args.query,
                    limit,
                    kind: None,
                    image_only: None,
                };
                match service.search_entries_excluding(&input, internal_dir) {
                    Ok(mut result) => {
                        let mut dropped = false;
                        result
                            .entries
                            .retain(|item| match keep(item.path.as_str()) {
                                Keep::Yes => true,
                                Keep::Private => false,
                                Keep::Other => {
                                    dropped = true;
                                    false
                                }
                            });
                        result.truncated |= dropped;
                        result
                            .entries
                            .sort_by(|a, b| a.path.as_str().cmp(b.path.as_str()));
                        SurfaceResult::ok(json!(result))
                    }
                    Err(failure) => {
                        let e = failure.to_command_error();
                        SurfaceResult::err(e.code, &e.reason, e.message, e.retryable)
                    }
                }
            }
        })
        .await
        {
            Ok(result) => result,
            Err(_) => internal("Workspace search failed"),
        }
    }

    pub(super) async fn op_authorize_workspace_write(
        &self,
        caller: &Caller,
        args: &WorkspaceWriteArgs,
    ) -> Result<(), SurfaceError> {
        self.workspace_write_root(caller, args)
            .map(|_| ())
            .map_err(|failure| match *failure {
                SurfaceResult::Error { error } => error,
                _ => SurfaceError::new(
                    ErrorCode::Internal,
                    "internal",
                    "Authorization failed",
                    false,
                ),
            })
    }

    pub(super) async fn op_workspace_write(
        &self,
        caller: &Caller,
        args: WorkspaceWriteArgs,
    ) -> SurfaceResult {
        use crate::files::file_io::{self, FileFailure};
        use crate::mcp::workspace_path::{
            AgentPathError, agent_workspace_path, valid_agent_relative_path,
        };
        if !args.valid()
            || args.client_request_id.is_empty()
            || args.contents.len() > 32768
            || args.path.len() > 4096
            || args.path.trim().is_empty()
            || !valid_agent_relative_path(&args.path, false)
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "Invalid workspace write",
            );
        }
        let (root, known) = match self.workspace_write_root(caller, &args) {
            Ok(root) => root,
            Err(e) => return *e,
        };
        let internal_dir = self.inner.opts.data_dir.clone();
        match tokio::task::spawn_blocking(move || {
            if !file_io::known_workspace(&root, &known) {
                return err(
                    ErrorCode::PermissionDenied,
                    "workspace_path_outside_root",
                    "Unknown workspace",
                );
            }
            let target = match agent_workspace_path(std::path::Path::new(&root), &args.path, true) {
                Ok(target) => target,
                Err(e) => return agent_path_refusal(e),
            };
            match private_data(&internal_dir) {
                Ok(private) if private.contains(&target.root, &target.path) => {
                    return private_data_refusal();
                }
                Ok(_) => {}
                Err(refusal) => return *refusal,
            }
            let Some(relative) = target
                .path
                .strip_prefix(&target.root)
                .ok()
                .and_then(|p| p.to_str())
                .map(|p| p.replace(std::path::MAIN_SEPARATOR, "/"))
                .filter(|p| !p.is_empty())
            else {
                return agent_path_refusal(AgentPathError::Invalid);
            };
            let Some(cwd) = target.root.to_str() else {
                return agent_path_refusal(AgentPathError::Invalid);
            };
            let format = if let Some(version) = args.expected_version.as_deref() {
                let range = goat2_contracts::workspace_files::WorkspaceFileRange {
                    offset: 0,
                    length: 32768,
                };
                match file_io::read_anchored(
                    &target.root,
                    &relative,
                    Some(range),
                    Some(&internal_dir),
                    256 * 1024 - 4096,
                ) {
                    Ok(file) if file.version.as_deref() == Some(version) => {
                        if file.text_format.as_ref().is_some_and(|format| {
                            format.encoding
                                != goat2_contracts::workspace_files::WorkspaceTextEncoding::Utf8
                                || format.line_ending
                                    == goat2_contracts::workspace_files::WorkspaceLineEnding::Mixed
                        }) {
                            return err(
                                ErrorCode::FailedPrecondition,
                                "unsupported_text_format",
                                "This text format cannot be saved safely",
                            );
                        }
                        args.text_format.clone().or(file.text_format)
                    }
                    Ok(_) | Err(FileFailure::DeletedOnDisk) => {
                        return err(
                            ErrorCode::Conflict,
                            "changed_on_disk",
                            "The file changed or was deleted. Read it again before saving.",
                        );
                    }
                    Err(failure) => {
                        let e = failure.to_command_error();
                        return err(e.code, &e.reason, e.message);
                    }
                }
            } else {
                args.text_format.clone()
            };
            let encoded_size = match &format {
                None => args.contents.len(),
                Some(format) => {
                    let normalized = args.contents.replace("\r\n", "\n").replace('\r', "\n");
                    let extra = if format.line_ending
                        == goat2_contracts::workspace_files::WorkspaceLineEnding::Crlf
                    {
                        normalized.bytes().filter(|b| *b == b'\n').count()
                    } else {
                        0
                    };
                    normalized.len() + extra + if format.bom { 3 } else { 0 }
                }
            };
            if encoded_size > 32768 {
                return err(
                    ErrorCode::InvalidRequest,
                    "invalid_params",
                    "Encoded contents exceed 32768 bytes",
                );
            }
            let result = match args.expected_version.as_deref() {
                None => file_io::create(cwd, &relative, &args.contents, format.as_ref()),
                Some(version) => file_io::write(
                    cwd,
                    &relative,
                    &args.contents,
                    Some(version),
                    format.as_ref(),
                ),
            };
            // The Files tab's name search walks this workspace again (lane P3-F).
            if result.is_ok() {
                crate::files::FilesService::shared().search_written(cwd);
            }
            match result {
                Ok(written) => match written.version {
                    Some(version) => SurfaceResult::ok(
                        json!({"path": written.relative_path, "version": version}),
                    ),
                    None => err(
                        ErrorCode::Internal,
                        "outcome_unknown",
                        "The saved file has no version",
                    ),
                },
                Err(failure) => {
                    let conflict = matches!(
                        failure,
                        FileFailure::ChangedOnDisk | FileFailure::DeletedOnDisk
                    );
                    let e = failure.to_command_error();
                    err(
                        if conflict {
                            ErrorCode::Conflict
                        } else {
                            e.code
                        },
                        &e.reason,
                        e.message,
                    )
                }
            }
        })
        .await
        {
            Ok(result) => result,
            Err(_) => internal("Workspace write failed"),
        }
    }

    pub(super) async fn op_workspace_read(
        &self,
        caller: &Caller,
        args: WorkspaceReadArgs,
    ) -> SurfaceResult {
        use crate::files::file_io::{self, FileFailure};
        use crate::mcp::workspace_path::{
            AgentPathError, agent_workspace_path, valid_agent_relative_path,
        };
        if !valid_agent_relative_path(&args.path, false)
            || args.path.len() > 4096
            || args.path.trim().is_empty()
            || args.max_bytes.is_some_and(|n| !(1..=32768).contains(&n))
            || args.offset.is_some_and(|n| n > 9_007_199_254_740_991)
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "Invalid workspace path or page range",
            );
        }
        let (root, known) =
            match self.workspace_root(caller, args.thread_id.as_ref(), args.project_id.as_ref()) {
                Ok(v) => v,
                Err(e) => return *e,
            };
        let internal_dir = self.inner.opts.data_dir.clone();
        let result = tokio::task::spawn_blocking(move || {
            if !file_io::known_workspace(&root, &known) {
                return err(
                    ErrorCode::PermissionDenied,
                    "workspace_path_outside_root",
                    "Unknown workspace",
                );
            }
            let target = match agent_workspace_path(std::path::Path::new(&root), &args.path, true) {
                Ok(target) => target,
                Err(e) => return agent_path_refusal(e),
            };
            // read_anchored allows the whole worktrees/ folder; only an individual managed
            // worktree that is the workspace itself may be read (pre-merge review).
            match private_data(&internal_dir) {
                Ok(private) if private.contains(&target.root, &target.path) => {
                    return private_data_refusal();
                }
                Ok(_) => {}
                Err(refusal) => return *refusal,
            }
            if !target.exists {
                return err(ErrorCode::NotFound, "not_found", "File not found");
            }
            // Read the resolved file the check approved, as a path inside the resolved root.
            let Some(resolved) = target
                .path
                .strip_prefix(&target.root)
                .ok()
                .and_then(|p| p.to_str())
                .map(|p| p.replace(std::path::MAIN_SEPARATOR, "/"))
                .filter(|p| !p.is_empty())
            else {
                return agent_path_refusal(AgentPathError::Invalid);
            };
            // The read holds the resolved root and opens the file one name at a time without
            // following links (file_io::read_anchored), so a link swapped in after the check above
            // fails the read instead of leading outside the workspace or into .git (review r3 P1).
            let range = goat2_contracts::workspace_files::WorkspaceFileRange {
                offset: args.offset.unwrap_or(0),
                length: args.max_bytes.unwrap_or(8192),
            };
            match file_io::read_anchored(
                &target.root,
                &resolved,
                Some(range),
                Some(&internal_dir),
                256 * 1024 - 4096,
            ) {
                Ok(file) => {
                    let mut value = json!({
                        "path": file.relative_path,
                        "contents": file.contents,
                        "byteLength": file.byte_length,
                        "offset": file.offset.unwrap_or(0),
                        "nextOffset": file.next_offset.unwrap_or(0),
                        "eof": !file.truncated,
                        "exists": true,
                    });
                    if let Some(format) = file.text_format {
                        value["textFormat"] = json!(format);
                    }
                    if let Some(version) = file.version {
                        value["version"] = json!(version);
                    }
                    SurfaceResult::ok(value)
                }
                // Removed after the check: the same not_found a missing file gets.
                Err(FileFailure::DeletedOnDisk) => {
                    err(ErrorCode::NotFound, "not_found", "File not found")
                }
                Err(failure) => {
                    let e = failure.to_command_error();
                    err(e.code, &e.reason, e.message)
                }
            }
        })
        .await;
        match result {
            Ok(value) => value,
            Err(_) => internal(FileFailure::OperationFailed.to_command_error().message),
        }
    }

    pub(super) async fn op_workspace_list(
        &self,
        caller: &Caller,
        args: WorkspaceListArgs,
    ) -> SurfaceResult {
        use crate::mcp::workspace_path::{agent_workspace_path, valid_agent_relative_path};
        let path = args.path.unwrap_or_default();
        if !valid_agent_relative_path(&path, true)
            || path.len() > 4096
            || args.limit.is_some_and(|n| !(1..=200).contains(&n))
            || args.cursor.as_ref().is_some_and(|c| c.len() > 8192)
        {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "Invalid workspace path or page",
            );
        }
        let (root, known) =
            match self.workspace_root(caller, args.thread_id.as_ref(), args.project_id.as_ref()) {
                Ok(v) => v,
                Err(e) => return *e,
            };
        let data_dir = self.inner.opts.data_dir.clone();
        let result = tokio::task::spawn_blocking(move || {
            if !crate::files::file_io::known_workspace(&root, &known) {
                return err(
                    ErrorCode::PermissionDenied,
                    "workspace_path_outside_root",
                    "Unknown workspace",
                );
            }
            // Resolve a missing folder too, so the data-folder guard answers before not_found and
            // a missing private folder cannot be told from an existing one (review B P2).
            let target = match agent_workspace_path(std::path::Path::new(&root), &path, true) {
                Ok(target) => target,
                Err(e) => return agent_path_refusal(e),
            };
            // Never list the host data folder or anything in it, even when the workspace contains
            // it (review r6 P1); a managed worktree that is itself the workspace lists normally.
            let private = match private_data(&data_dir) {
                Ok(private) => private,
                Err(refusal) => return *refusal,
            };
            if private.contains(&target.root, &target.path) {
                return private_data_refusal();
            }
            if !target.exists {
                return err(ErrorCode::NotFound, "not_found", "Path not found");
            }
            use sha2::{Digest, Sha256};
            let target_hash = format!(
                "{:x}",
                Sha256::digest(format!("{}\0{}", target.root.display(), path).as_bytes())
            );
            #[derive(serde::Serialize, serde::Deserialize)]
            #[serde(deny_unknown_fields)]
            struct Cursor {
                target: String,
                after: String,
            }
            let after = match args.cursor.as_deref() {
                Some(cursor) => match serde_json::from_str::<Cursor>(cursor) {
                    Ok(cursor) if cursor.target == target_hash => Some(cursor.after),
                    _ => {
                        return err(
                            ErrorCode::InvalidRequest,
                            "invalid_params",
                            "The cursor is invalid or belongs to another workspace or directory",
                        );
                    }
                },
                None => None,
            };
            let mut listing = match crate::files::FilesService::shared().list(&root, &path) {
                Ok(listing) => listing,
                Err(failure) => {
                    let e = failure.to_command_error();
                    return err(e.code, &e.reason, e.message);
                }
            };
            listing.entries.retain(|entry| {
                valid_agent_relative_path(&entry.path, false)
                    && agent_workspace_path(std::path::Path::new(&root), &entry.path, false)
                        .is_ok_and(|entry| !private.contains(&target.root, &entry.path))
            });
            listing.entries.sort_by(|a, b| a.path.cmp(&b.path));
            let basename = |path: &str| path.rsplit('/').next().unwrap_or("").to_owned();
            let ordered: Vec<_> = listing
                .entries
                .into_iter()
                .filter(|entry| {
                    after
                        .as_ref()
                        .is_none_or(|after| basename(&entry.path) > *after)
                })
                .collect();
            let mut page = Vec::new();
            for entry in &ordered {
                if page.len() >= args.limit.unwrap_or(100) as usize {
                    break;
                }
                page.push(entry.clone());
                let cursor = serde_json::to_string(&Cursor {
                    target: target_hash.clone(),
                    after: basename(&entry.path),
                })
                .expect("cursor serialization");
                if serde_json::to_vec(
                    &json!({"entries": page, "truncated": true, "nextCursor": cursor}),
                )
                .expect("listing serialization")
                .len()
                    > 256 * 1024
                {
                    page.pop();
                    break;
                }
            }
            let truncated = listing.truncated || page.len() < ordered.len();
            let next = if truncated {
                page.last().map(|entry| {
                    serde_json::to_string(&Cursor {
                        target: target_hash.clone(),
                        after: basename(&entry.path),
                    })
                    .expect("cursor serialization")
                })
            } else {
                None
            };
            SurfaceResult::ok(json!({"entries": page, "truncated": truncated, "nextCursor": next}))
        })
        .await;
        match result {
            Ok(value) => value,
            Err(e) => internal(e),
        }
    }
}
