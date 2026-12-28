//! `ClientFrame` variants: the local servers of projects ([crate::ProjectServer]). Sent only when
//! `host_status.projectServers`, by this machine's own window. Passes the accumulated variants to `client_frame_board!`.

macro_rules! client_frame_project_servers {
    ($($variants:tt)*) => {
        client_frame_board! {
            $($variants)*
            /// The servers of one project, or of all. Answer: `command_result` with `projectServers`.
            #[serde(deserialize_with = "closed_project_server_scope")]
            #[schemars(extend("additionalProperties" = false))]
            ProjectServerList {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::ProjectId")]
                project_id: Option<crate::ProjectId>,
            },
            /// The end of a server's output, redacted. Counts as use. Answer: `projectServers` with `logs`.
            #[serde(deserialize_with = "closed_project_server_logs")]
            #[schemars(extend("additionalProperties" = false))]
            ProjectServerLogs {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                server_id: String,
            },
            /// Opens, restarts, stops or removes one server.
            #[serde(deserialize_with = "closed_project_server_action")]
            #[schemars(extend("additionalProperties" = false))]
            ProjectServerAction {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                server_id: String,
                action: crate::ProjectServerAction,
            },
            /// Keeps a server past the idle limit, or lets it go. A person's choice: no agent tool has it.
            #[serde(deserialize_with = "closed_project_server_keep")]
            #[schemars(extend("additionalProperties" = false))]
            ProjectServerSetKeepRunning {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                server_id: String,
                keep_running: bool,
            },
            /// Stops every server of one project, or of all, also those that are kept running.
            #[serde(deserialize_with = "closed_project_server_scope")]
            #[schemars(extend("additionalProperties" = false))]
            ProjectServerStopAll {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::ProjectId")]
                project_id: Option<crate::ProjectId>,
            },
        }
    };
}
