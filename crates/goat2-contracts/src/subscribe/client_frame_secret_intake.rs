macro_rules! client_frame_secret_intake {
    ($($variants:tt)*) => {
        client_frame_providers_bots! {
            $($variants)*
            /// Ask the machine of a pending secret request for a key to seal the answer to. Answered by
            /// `command_result` with `secretIntake`. Send it only when the host status has `secretIntake`.
            OpenSecretIntake {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                /// The thread's machine when it runs on another one.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                request_id: crate::ids::RequestId,
            },
            /// A person's answer, sealed for the machine that asked. Machines in between pass it on unread.
            /// Answered by `command_result` with `secretReceipt`. One envelope uses the request up, also when it
            /// cannot be opened.
            AnswerSecretEnvelope {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                /// The thread's machine when it runs on another one.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                request_id: crate::ids::RequestId,
                #[serde(deserialize_with = "crate::secret_envelope::frame_envelope")]
                envelope: Box<crate::SealedSecretEnvelope>,
            },
            /// A pending secret request whose item may be saved on another machine. Answered by `command_result`,
            /// with `remoteVault` for locate. Send it only when the host status has `remoteVault`.
            RemoteVault {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                /// The thread's machine when it runs on another one.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                request_id: crate::ids::RequestId,
                action: crate::RemoteVaultAction,
            },
            /// One step of the check with six digits between a paired phone and this machine. Answered by `command_result`
            /// with `machineCheck`. Send it only when the host status has `machineCheck`. It names no other machine.
            MachineCheck {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                request: crate::MachineCheckRequest,
            },
            /// The 1Password accounts of a machine: list, set, remove, test, where used. Answered by `command_result` with
            /// `secretProviders`. Send it only when the host status has `secretProviders`.
            SecretProviders {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// Another Pen-linked machine whose accounts are meant.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                request: crate::SecretProvidersRequest,
            },
        }
    };
}
