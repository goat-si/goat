//! MCP `project.*` handlers (`list`, `create`, `update`, `read`).

use serde_json::json;

use super::helpers::{authorize_project_creator, authorize_project_updater, err, internal};
use crate::api::{Caller, ErrorCode, SurfaceError, SurfaceResult};
use crate::core::Host;

impl Host {
    pub(super) async fn op_project_list(
        &self,
        _: &Caller,
        args: goat2_contracts::ProjectListInput,
    ) -> SurfaceResult {
        if args.host.is_some() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "host is not supported",
            );
        }
        let projects = match &self.inner.projects {
            Ok(projects) => projects.list(false),
            Err(reason) => {
                return err(
                    ErrorCode::Unavailable,
                    "projects_unavailable",
                    format!("Projects service unavailable: {reason}"),
                );
            }
        };
        let start = usize::try_from(args.cursor.unwrap_or(0)).unwrap_or(usize::MAX);
        let end = start.saturating_add(args.limit.unwrap_or(20) as usize);
        let page = projects
            .iter()
            .skip(start)
            .take(args.limit.unwrap_or(20) as usize)
            .cloned()
            .collect();
        SurfaceResult::ok(goat2_contracts::ProjectListResult {
            projects: page,
            next_cursor: (end < projects.len()).then_some(end as u64),
            host: None,
        })
    }

    pub(super) async fn op_authorize_project_create(
        &self,
        caller: &Caller,
        _: &crate::api::ProjectCreateArgs,
    ) -> Result<(), SurfaceError> {
        authorize_project_creator(caller).map_err(|error| *error)
    }

    pub(super) async fn op_project_create(
        &self,
        caller: &Caller,
        args: crate::api::ProjectCreateArgs,
    ) -> SurfaceResult {
        use crate::projects::frames::{FrameAnswer, HostThreads, ProjectFrame};
        use sha2::{Digest, Sha256};
        if let Err(error) = authorize_project_creator(caller) {
            return (*error).into();
        }
        let projects = match &self.inner.projects {
            Ok(projects) => projects.clone(),
            Err(reason) => {
                return err(
                    ErrorCode::Unavailable,
                    "projects_unavailable",
                    format!("Projects service unavailable: {reason}"),
                );
            }
        };
        let digest = Sha256::digest(
            serde_json::to_vec(&(
                caller.thread_id.as_str(),
                "project.create",
                &args.client_request_id,
            ))
            .expect("serializable key"),
        );
        let key = format!(
            "mcp-{}",
            digest
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        let mut frame = serde_json::to_value(&args.input).expect("serializable input");
        let fields = frame.as_object_mut().expect("project input object");
        fields.insert("type".into(), json!("create_project"));
        fields.insert("clientRequestId".into(), json!(key));
        let decoded = match ProjectFrame::decode(&frame).expect("create frame") {
            Ok(decoded) => decoded,
            Err(error) => {
                return SurfaceError {
                    code: error.code,
                    reason: error.reason,
                    message: error.message,
                    retryable: error.retryable,
                    details: error.details,
                }
                .into();
            }
        };
        let threads = HostThreads::new(self.clone());
        match tokio::task::spawn_blocking(move || decoded.run(&projects, &threads)).await {
            Ok(Ok(FrameAnswer::Created(result))) => SurfaceResult::ok(result),
            Ok(Err(error)) => SurfaceError {
                code: error.code,
                reason: error.reason,
                message: error.message,
                retryable: error.retryable,
                details: error.details,
            }
            .into(),
            Ok(Ok(_)) => internal("unexpected project frame answer"),
            Err(error) => internal(error),
        }
    }

    pub(super) async fn op_authorize_project_update(
        &self,
        caller: &Caller,
        _: &crate::api::ProjectUpdateArgs,
    ) -> Result<(), SurfaceError> {
        authorize_project_updater(caller).map_err(|error| *error)
    }

    pub(super) async fn op_project_update(
        &self,
        caller: &Caller,
        args: crate::api::ProjectUpdateArgs,
    ) -> SurfaceResult {
        use crate::projects::frames::{FrameAnswer, HostThreads, ProjectFrame};
        use sha2::{Digest, Sha256};
        if let Err(error) = authorize_project_updater(caller) {
            return (*error).into();
        }
        let _fenced = match self.fence(caller).await {
            Ok(guard) => guard,
            Err(e) => return *e,
        };
        if let Err(error) = authorize_project_updater(caller) {
            return (*error).into();
        }
        let projects = match &self.inner.projects {
            Ok(projects) => projects.clone(),
            Err(reason) => {
                return err(
                    ErrorCode::Unavailable,
                    "projects_unavailable",
                    format!("Projects service unavailable: {reason}"),
                );
            }
        };
        let digest = Sha256::digest(
            serde_json::to_vec(&(
                caller.thread_id.as_str(),
                "project.update",
                &args.client_request_id,
            ))
            .expect("serializable key"),
        );
        let key = format!(
            "mcp-{}",
            digest
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        let mut frame = serde_json::to_value(&args.input).expect("serializable input");
        let fields = frame.as_object_mut().expect("project input object");
        fields.insert("type".into(), json!("update_project"));
        fields.insert("clientRequestId".into(), json!(key));
        let decoded = match ProjectFrame::decode(&frame).expect("update frame") {
            Ok(decoded) => decoded,
            Err(error) => {
                return SurfaceError {
                    code: error.code,
                    reason: error.reason,
                    message: error.message,
                    retryable: error.retryable,
                    details: error.details,
                }
                .into();
            }
        };
        let threads = HostThreads::new(self.clone());
        match tokio::task::spawn_blocking(move || {
            let _fenced = _fenced;
            decoded.run(&projects, &threads)
        })
        .await
        {
            Ok(Ok(FrameAnswer::Project(result))) => SurfaceResult::ok(result),
            Ok(Err(error)) => SurfaceError {
                code: error.code,
                reason: if error.reason == "project_not_found" {
                    "not_found".into()
                } else {
                    error.reason
                },
                message: error.message,
                retryable: error.retryable,
                details: error.details,
            }
            .into(),
            Ok(Ok(_)) => internal("unexpected project frame answer"),
            Err(error) => internal(error),
        }
    }

    pub(super) async fn op_project_read(
        &self,
        _: &Caller,
        args: goat2_contracts::ProjectReadInput,
    ) -> SurfaceResult {
        if args.host.is_some() {
            return err(
                ErrorCode::InvalidRequest,
                "invalid_params",
                "host is not supported",
            );
        }
        let projects = match &self.inner.projects {
            Ok(projects) => projects,
            Err(reason) => {
                return err(
                    ErrorCode::Unavailable,
                    "projects_unavailable",
                    format!("Projects service unavailable: {reason}"),
                );
            }
        };
        match projects.get(&args.project_id, false) {
            Some(project) => SurfaceResult::ok(goat2_contracts::ProjectReadResult {
                project,
                host: None,
            }),
            None => err(ErrorCode::NotFound, "not_found", "Project not found"),
        }
    }
}
