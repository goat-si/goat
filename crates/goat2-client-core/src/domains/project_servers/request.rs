//! The command for each thing a person does. Every step names a project or a server, so a phone never acts on all projects at once.

use goat2_contracts::ProjectServerAction;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{ProjectServersError, read};

#[derive(Debug, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "snake_case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum Step {
    List {
        project_id: String,
    },
    Logs {
        server_id: String,
    },
    Act {
        server_id: String,
        action: ProjectServerAction,
    },
    Keep {
        server_id: String,
        keep_running: bool,
    },
    StopAll {
        project_id: String,
    },
}

/// The `type` of a client frame and its own fields.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ProjectServerCommand {
    pub method: &'static str,
    pub params: Value,
}

pub fn project_server_request(
    step_json: &str,
) -> Result<ProjectServerCommand, ProjectServersError> {
    let step = read("the step", step_json).map_err(ProjectServersError::InvalidRequest)?;
    let (id, method, params) = match step {
        Step::List { project_id } => {
            let params = json!({ "projectId": project_id });
            (project_id, "project_server_list", params)
        }
        Step::Logs { server_id } => {
            let params = json!({ "serverId": server_id });
            (server_id, "project_server_logs", params)
        }
        Step::Act { server_id, action } => {
            let params = json!({ "serverId": server_id, "action": action });
            (server_id, "project_server_action", params)
        }
        Step::Keep {
            server_id,
            keep_running,
        } => {
            let params = json!({ "serverId": server_id, "keepRunning": keep_running });
            (server_id, "project_server_set_keep_running", params)
        }
        Step::StopAll { project_id } => {
            let params = json!({ "projectId": project_id });
            (project_id, "project_server_stop_all", params)
        }
    };
    if id.trim().is_empty() {
        return Err(ProjectServersError::InvalidRequest(
            "the step names nothing".to_owned(),
        ));
    }
    Ok(ProjectServerCommand { method, params })
}
