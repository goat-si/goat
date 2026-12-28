//! A person's commands from GOAT's window.

use std::sync::Arc;

use goat2_contracts::{
    AgentSurfaceErrorCode, ClientFrame, CommandError, CommandValue, ProjectServerAction,
    ProjectServersReply,
};

use super::{ProjectServerError, ProjectServers, Result};

impl From<ProjectServerError> for CommandError {
    fn from(error: ProjectServerError) -> Self {
        Self {
            code: error.surface_code(),
            retryable: error.code == "unavailable",
            reason: error.code.to_owned(),
            message: error.message,
            details: None,
        }
    }
}

impl ProjectServerError {
    /// The class of the error for clients and agents.
    pub fn surface_code(&self) -> AgentSurfaceErrorCode {
        match self.code {
            "not_found" | "project_not_found" => AgentSurfaceErrorCode::NotFound,
            "invalid_params" | "invalid_workspace_path" => AgentSurfaceErrorCode::InvalidRequest,
            "loopback_only_policy" | "vault_fence" => AgentSurfaceErrorCode::PermissionDenied,
            "project_limit_reached" | "global_limit_reached" | "no_free_port" => {
                AgentSurfaceErrorCode::ResourceExhausted
            }
            "unavailable" | "not_supported" => AgentSurfaceErrorCode::Unavailable,
            "internal" => AgentSurfaceErrorCode::Internal,
            _ => AgentSurfaceErrorCode::FailedPrecondition,
        }
    }
}

impl ProjectServers {
    /// Runs a project_server_* command.
    pub async fn command(
        self: &Arc<Self>,
        frame: ClientFrame,
    ) -> Result<CommandValue, CommandError> {
        let (servers, logs) = self.run_command(frame).await?;
        Ok(CommandValue {
            project_servers: Some(Box::new(ProjectServersReply { servers, logs })),
            ..CommandValue::default()
        })
    }

    async fn run_command(
        self: &Arc<Self>,
        frame: ClientFrame,
    ) -> Result<(Vec<goat2_contracts::ProjectServer>, Option<String>)> {
        let servers = match frame {
            ClientFrame::ProjectServerList { project_id, .. } => self.list(project_id.as_ref())?,
            ClientFrame::ProjectServerLogs { server_id, .. } => {
                let (server, logs) = self.logs(&server_id, None).await?;
                return Ok((vec![server], Some(logs)));
            }
            ClientFrame::ProjectServerAction {
                server_id, action, ..
            } => match action {
                ProjectServerAction::Open => vec![self.open(&server_id, None)?],
                ProjectServerAction::Restart => vec![self.restart(&server_id, None).await?],
                ProjectServerAction::Stop => vec![self.stop(&server_id, None).await?],
                ProjectServerAction::Remove => {
                    self.remove(&server_id).await?;
                    Vec::new()
                }
            },
            ClientFrame::ProjectServerSetKeepRunning {
                server_id,
                keep_running,
                ..
            } => {
                vec![self.set_keep_running(&server_id, keep_running).await?]
            }
            ClientFrame::ProjectServerStopAll { project_id, .. } => {
                self.stop_all(project_id.as_ref(), true).await?.stopped
            }
            _ => {
                return Err(ProjectServerError::new(
                    "internal",
                    "not a project server command",
                ));
            }
        };
        Ok((servers, None))
    }
}
