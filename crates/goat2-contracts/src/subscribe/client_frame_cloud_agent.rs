//! `ClientFrame` variants: cloud agents (`cloud_agent`). Passes the accumulated variants to `client_frame_project_servers!`.

macro_rules! client_frame_cloud_agent {
    ($($variants:tt)*) => {
        client_frame_project_servers! {
            $($variants)*
            /// One cloud agent step ([crate::CloudAgentRequest]): providers and accounts, repository access, sessions,
            /// a start or a control. Sent only when `host_status.cloudAgents`. Answer: `command_result` with
            /// `cloudAgent` ([crate::CloudAgentResult]). A start and a control run once per `clientRequestId`: their
            /// outcome is kept across a restart, and one that is not known is never sent again. Every other step
            /// runs again on a repeat and never wakes a sleeping machine. Closed, with one fixed error that never
            /// echoes input.
            #[serde(deserialize_with = "closed_cloud_agent")]
            #[schemars(extend("additionalProperties" = false))]
            CloudAgent {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                request: Box<crate::CloudAgentRequest>,
                /// The machine that holds the account, when it is another one. It answers with its own accounts and
                /// credentials, which never leave it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
        }
    };
}
