//! `ClientFrame` variants, last part: the artifact library (host status `artifactLibrary`). Calls
//! `client_frame_enum!` in `subscribe.rs`.

macro_rules! client_frame_artifacts {
    ($($variants:tt)*) => {
        client_frame_enum! {
            $($variants)*
            /// One page of the artifact library, filtered and sorted. Answer: `command_result` with
            /// `artifactQuery`. `artifact_list` keeps answering as before.
            #[serde(deserialize_with = "closed_artifact_query")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactQuery {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// Default `all`.
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")]
                #[ts(optional)]
                view: Option<crate::ArtifactView>,
                /// Every word must occur; at most 200 characters.
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")]
                #[ts(optional)]
                query: Option<String>,
                /// Default `title`.
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull", rename = "in")]
                #[ts(optional)]
                search_in: Option<crate::ArtifactSearchIn>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")]
                #[ts(optional)]
                kind: Option<crate::ArtifactKind>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")]
                #[ts(optional)]
                purpose: Option<crate::ArtifactPurpose>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")]
                #[ts(optional)]
                project_id: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")]
                #[ts(optional)]
                thread_id: Option<ThreadId>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")]
                #[ts(optional)]
                source_kind: Option<crate::ArtifactSourceKind>,
                /// Default `updated`.
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")]
                #[ts(optional)]
                sort: Option<crate::ArtifactSort>,
                /// 1 to 60, default 40.
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")]
                #[ts(optional)]
                limit: Option<u32>,
                /// `nextCursor` of the page before; another filter or sort refuses it (`invalid_request`).
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")]
                #[ts(optional)]
                cursor: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// How many artifacts each view, kind, purpose and project shows under the same filters as
            /// `artifact_query`. Answer: `command_result` with `artifactFacets`.
            #[serde(deserialize_with = "closed_artifact_facets")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactFacets {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// Default `all`.
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")]
                #[ts(optional)]
                view: Option<crate::ArtifactView>,
                /// Every word must occur; at most 200 characters.
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")]
                #[ts(optional)]
                query: Option<String>,
                /// Default `title`.
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull", rename = "in")]
                #[ts(optional)]
                search_in: Option<crate::ArtifactSearchIn>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")]
                #[ts(optional)]
                kind: Option<crate::ArtifactKind>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")]
                #[ts(optional)]
                purpose: Option<crate::ArtifactPurpose>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")]
                #[ts(optional)]
                project_id: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")]
                #[ts(optional)]
                thread_id: Option<ThreadId>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull")]
                #[ts(optional)]
                source_kind: Option<crate::ArtifactSourceKind>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Archive an artifact or bring it back; its versions and updated time stay. Answer:
            /// `command_result` with `artifactDetail`.
            #[serde(deserialize_with = "closed_artifact_set_archived")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactSetArchived {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                artifact_id: crate::ArtifactId,
                archived: bool,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Set what an artifact is for, as a person; null goes back to the automatic rule. Answer:
            /// `command_result` with `artifactDetail`.
            #[serde(deserialize_with = "closed_artifact_set_purpose")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactSetPurpose {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                artifact_id: crate::ArtifactId,
                #[serde(deserialize_with = "crate::serde_util::required_nullable")]
                #[schemars(with = "crate::serde_util::Nullable<crate::ArtifactPurpose>")]
                purpose: Option<crate::ArtifactPurpose>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// A person opened the artifact: it moves to the top of the `opened` view, and its updated
            /// time stays. Answer: `command_result` with `artifactDetail`.
            #[serde(deserialize_with = "closed_artifact_mark_opened")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactMarkOpened {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                artifact_id: crate::ArtifactId,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Shares one version by link, lists the links or ends one, from a window on this machine
            /// only (`host_status.artifactShares`). Answer: `command_result` with `artifactShares`.
            #[serde(deserialize_with = "closed_artifact_share")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactShare {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                artifact_id: crate::ArtifactId,
                action: crate::ArtifactShareAction,
            },
            /// Short summaries of 1 to 40 versions. Answer: `command_result` with `artifactPreviews`.
            #[serde(deserialize_with = "closed_artifact_previews")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactPreviews {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(length(min = 1, max = 40))]
                version_ids: Vec<crate::ArtifactVersionId>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
        }
    };
}
