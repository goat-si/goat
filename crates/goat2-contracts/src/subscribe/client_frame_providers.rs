//! ClientFrame variants (providers/bots split, part 2 of 2): artifacts, attachments, MCP apps, providers and Codex hooks.

macro_rules! client_frame_providers {
    ($($variants:tt)*) => {
        client_frame_threads_git! {
            $($variants)*
            #[serde(deserialize_with = "closed_artifact_list")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactList {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull") ]
                #[ts(optional)]
                project_id: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull") ]
                #[ts(optional)]
                thread_id: Option<ThreadId>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull") ]
                #[ts(optional)]
                kind: Option<crate::ArtifactKind>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull") ]
                #[ts(optional)]
                limit: Option<u32>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull") ]
                #[ts(optional)]
                cursor: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref") ]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            #[serde(deserialize_with = "closed_artifact_get")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactGet {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                artifact_id: crate::ArtifactId,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref") ]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            #[serde(deserialize_with = "closed_artifact_read_text")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactReadText {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                artifact_id: crate::ArtifactId,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull") ]
                #[ts(optional)]
                version: Option<u32>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref") ]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            #[serde(deserialize_with = "closed_artifact_create")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactCreate {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                title: String,
                kind: crate::ArtifactKind,
                text: String,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull") ]
                #[ts(optional)]
                project_id: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull") ]
                #[ts(optional)]
                thread_id: Option<ThreadId>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref") ]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            #[serde(deserialize_with = "closed_artifact_promote")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactPromote {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                path: String,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull") ]
                #[ts(optional)]
                title: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "crate::serde_util::present_nonnull") ]
                #[ts(optional)]
                kind: Option<crate::ArtifactKind>,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref") ]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Change the retention pin for one immutable version.
            #[serde(deserialize_with = "closed_artifact_set_pinned")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactSetPinned {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                artifact_id: crate::ArtifactId,
                version: u32,
                pinned: bool,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            #[serde(deserialize_with = "closed_artifact_restore")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactRestore {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                artifact_id: crate::ArtifactId,
                version: u32,
                expected_version: u32,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref") ]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Delete an artifact for good, every version with it (pinned ones too). `expectedVersion`
            /// must be the latest version; a version held by a share or offline snapshot keeps the
            /// artifact (`invalid_request`). Files saved to a workspace stay. Answer: `command_result`
            /// with `artifactDeleted`; subscribers get `artifact_updated` with `deleted`.
            #[serde(deserialize_with = "closed_artifact_delete")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactDelete {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                artifact_id: crate::ArtifactId,
                expected_version: u32,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Rename an artifact (trimmed, 1-200 characters, no control characters). No new version.
            /// Answer: `command_result` with `artifactDetail`.
            #[serde(deserialize_with = "closed_artifact_rename")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactRename {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                artifact_id: crate::ArtifactId,
                title: String,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Save a person's edit of the text as a new version made from `expectedVersion` (the
            /// latest, else `version_conflict`). Answer: `command_result` with `artifactWrite`.
            #[serde(deserialize_with = "closed_artifact_update")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactUpdate {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                artifact_id: crate::ArtifactId,
                expected_version: u32,
                text: String,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Star or unstar the whole artifact (a bookmark, apart from version pins). Answer:
            /// `command_result` with `artifactDetail`.
            #[serde(deserialize_with = "closed_artifact_set_starred")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactSetStarred {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                artifact_id: crate::ArtifactId,
                starred: bool,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Write one version's text (none = the latest) to `path`, relative to the workspace of
            /// `threadId`: the reverse of `artifact_promote`. A path that leaves the workspace,
            /// passes through a link or names `.git` is refused; an existing file is replaced only
            /// with `overwrite` (else `conflict` / `file_exists`). Local UI only. Answer:
            /// `command_result` with `artifactSaved`.
            #[serde(deserialize_with = "closed_artifact_save_to_workspace")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactSaveToWorkspace {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                artifact_id: crate::ArtifactId,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                version: Option<u32>,
                thread_id: ThreadId,
                path: String,
                #[serde(default, skip_serializing_if = "crate::serde_util::is_false")]
                #[ts(as = "Option<bool>", optional)]
                overwrite: bool,
                #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "closed_optional_machine_ref")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Render one version of a durable artifact in a frame (GOAT Artifacts P1-C, capability
            /// [crate::ARTIFACTS_CAPABILITY]): the host mints `/api/artifacts/render/{token}/index.html`,
            /// served with `frame-ancestors` set to `shell`'s exact origin, and, when `capabilities` asks
            /// for a bridge the artifact declared, a bridge handle for `/api/artifacts/storage/{op}` bound to
            /// this connection, the artifact, the version, the granted bridges and a new frame generation.
            /// Answer: `command_result` with `artifactRender`; `not_available` with the store off. With
            /// `machine` the artifact lives on that machine and is read over Pen 2 and verified against its
            /// SHA-256 before anything is served. Local UI connections only. Never replayed: every open is a
            /// new frame generation.
            #[serde(deserialize_with = "closed_artifact_render_open")]
            #[schemars(extend("additionalProperties" = false))]
            ArtifactRenderOpen {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                artifact_id: crate::ArtifactId,
                /// The version to render; none = the latest.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                version: Option<u32>,
                shell: crate::ArtifactRenderShell,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                capabilities: Option<crate::ArtifactRenderCapabilities>,
                /// The machine that owns the artifact when it is another one.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Ask for a URL to upload one attachment's bytes to (C5-36; v1 `attachment.createUploadUrl`,
            /// assets.ts:110-148 @916b5ccc1b2). Answer: `command_result` with `attachmentUpload`
            /// ({attachmentId, relativeUrl, expiresAt}); `not_found` / `thread_not_found` for a missing
            /// thread (when one is named); `not_available` (passing) on a host that does not serve uploads
            /// yet. The same
            /// `clientRequestId` replays the same answer, also after the URL expired (its PUT then fails);
            /// a client that needs a fresh URL sends a new `clientRequestId` and gets a new attachment id.
            /// The upload itself is host HTTP, not a frame: `POST <relativeUrl>` (v1's method,
            /// attachmentUploadQueue.ts:166, `Content-Type` the attachment's MIME type; the host also takes
            /// `PUT` the same way) on the host's HTTP origin (same CORS as `/api/assets`), the body exactly
            /// `sizeBytes` raw bytes, before `expiresAt`.
            /// Answers: 200 with the [crate::ChatAttachment] to name in `send_input` (its `blob` set by the
            /// host); 400 when the body is not exactly `sizeBytes`; 401 or 404 for a bad or expired token;
            /// 409 when other bytes were already uploaded under it (the same bytes again answer the same);
            /// 413 when a declared `Content-Length` passes `sizeBytes` (answered before reading the body; v1
            /// answered 400), and when a streamed body passes it (the host stops reading there); 503 with `Retry-After: 1` while the host is busy with 4 uploads (the
            /// client retries) (v1 AttachmentUpload.ts:141-248). The bytes land in the thread's
            /// blobs (for a draft upload, once an input binds it to a thread); an upload no input names is
            /// removed after
            /// [crate::limits::PENDING_ATTACHMENT_MAX_AGE_MS]. Local UI only until the phone router serves
            /// the PUT route (R-D). Closed; bad input gets one fixed error that never echoes it.
            #[serde(deserialize_with = "closed_create_attachment_upload_url")]
            #[schemars(extend("additionalProperties" = false))]
            CreateAttachmentUploadUrl {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                /// The thread the bytes are for. Absent for a new-thread draft (v1 minted per environment,
                /// attachmentUploadQueue.ts:287): the upload is then bound to the thread of the first
                /// `send_input` or `start_thread` that names its id, atomically with accepting that input; any other thread
                /// naming it later, or an upload minted for a different thread, gets `not_found` /
                /// `attachment_not_uploaded`; the host reveals nothing about other threads. An unbound upload's token covers only the
                /// attachment's own id, type, name, MIME type and size. Absent-only; null is invalid.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ThreadId")]
                thread_id: Option<ThreadId>,
                attachment: crate::AttachmentUploadRequest,
            },
            /// Removes an unused pending draft upload (`attachments.delete`, #6592). Only unowned,
            /// unsent, unbound draft uploads can be removed; already-deleted uploads succeed
            /// idempotently and missing/bound/foreign ids return `not_found`.
            #[serde(deserialize_with = "closed_delete_attachment_upload")]
            #[schemars(extend("additionalProperties" = false))]
            DeleteAttachmentUpload {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                attachment_id: String,
            },
            /// One request from the McpApp of a finished tool call (`itemId`). Answer: `command_result`
            /// with `mcpCallTool`, `mcpToolInfo` or `mcpReadResource` (ok for `update_model_context`); a
            /// refusal's `error.reason` is a [crate::McpAppRequestErrorReason] value.
            /// With `machine` the request goes to the thread's own machine over Pen 2
            /// (`ui_thread_control.mcp_apps/1`); an older machine is refused with `remote_outdated`.
            #[serde(deserialize_with = "closed_mcp_app_request")]
            #[schemars(extend("additionalProperties" = false))]
            McpAppRequest {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                item_id: ItemId,
                request: crate::mcp_app::McpAppRequestBody,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            #[serde(deserialize_with = "closed_refresh_providers")]
            #[schemars(extend("additionalProperties" = false))]
            RefreshProviders {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                instance_id: Option<ProviderInstanceId>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "provider_cwd"
                )]
                #[ts(optional)]
                #[schemars(with = "String", length(min = 1, max = 4096), regex(pattern = r"\S"))]
                cwd: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                refresh_models: Option<bool>,
                /// Target another Pen-linked machine (only sent when `host_status.remoteSettings` is true).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            ProviderInstallStart {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                instance_id: ProviderInstanceId,
                /// Target another Pen-linked machine (only sent when `host_status.remoteSettings` is true).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            ProviderInstallCancel {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                instance_id: ProviderInstanceId,
                operation_id: String,
                /// Target another Pen-linked machine (only sent when `host_status.remoteSettings` is true).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// v1 `provider.install.remove`: remove the driver's CLI this host can remove (an npm global
            /// install of its recipe package, `install.canRemove`). Answered with `installState`.
            ProviderInstallRemove {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                instance_id: ProviderInstanceId,
                /// Run this step on another Pen-linked machine (only sent when
                /// `host_status.remoteProviderFlows` is true): that machine runs the flow with its own CLI,
                /// credential store and install folder; this host only relays the frame.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// v1 `server.updateProvider`: update the instance's installed CLI to the latest release with
            /// its vendor's installer. Answered with `installState`; progress on the providers feed.
            UpdateProvider {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                instance_id: ProviderInstanceId,
                /// Run this step on another Pen-linked machine (only sent when
                /// `host_status.remoteProviderFlows` is true): that machine runs the flow with its own CLI,
                /// credential store and install folder; this host only relays the frame.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            ProviderAuthStart {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                instance_id: ProviderInstanceId,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                method_id: Option<String>,
                /// Run this step on another Pen-linked machine (only sent when
                /// `host_status.remoteProviderFlows` is true): that machine runs the flow with its own CLI,
                /// credential store and install folder; this host only relays the frame.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Contains secrets: never log or persist this frame, including goat.jsonl and tracing.
            ProviderAuthRespond {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                instance_id: ProviderInstanceId,
                #[serde(with = "crate::serde_util::auth_operation_id")]
                #[ts(as = "String")]
                #[schemars(with = "String", length(min = 1, max = 128), regex(pattern = r"\S"))]
                flow_id: String,
                #[serde(with = "crate::serde_util::auth_operation_id")]
                #[ts(as = "String")]
                #[schemars(with = "String", length(min = 1, max = 128), regex(pattern = r"\S"))]
                interaction_id: String,
                response: ProviderAuthResponse,
                /// Run this step on another Pen-linked machine (only sent when
                /// `host_status.remoteProviderFlows` is true): that machine runs the flow with its own CLI,
                /// credential store and install folder; this host only relays the frame.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// v1 `provider.auth.complete`: finish a browser sign-in whose interaction `acceptsCallback`
            /// with the address the browser was sent back to. Contains secrets (the sign-in code): never
            /// log or persist this frame, including goat.jsonl and tracing. Answered with `authState`.
            ProviderAuthComplete {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                instance_id: ProviderInstanceId,
                #[serde(with = "crate::serde_util::auth_operation_id")]
                #[ts(as = "String")]
                #[schemars(with = "String", length(min = 1, max = 128), regex(pattern = r"\S"))]
                flow_id: String,
                #[ts(as = "String")]
                #[schemars(with = "String", length(min = 1, max = 16384), regex(pattern = r"\S"))]
                callback_url: crate::SignInCallbackUrl,
                /// Run this step on another Pen-linked machine (only sent when
                /// `host_status.remoteProviderFlows` is true): that machine runs the flow with its own CLI,
                /// credential store and install folder; this host only relays the frame.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            ProviderAuthCancel {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                instance_id: ProviderInstanceId,
                flow_id: String,
                /// Run this step on another Pen-linked machine (only sent when
                /// `host_status.remoteProviderFlows` is true): that machine runs the flow with its own CLI,
                /// credential store and install folder; this host only relays the frame.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            ProviderAuthLogout {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                instance_id: ProviderInstanceId,
                /// Target another Pen-linked machine (only sent when `host_status.remoteSettings` is true).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            AcceptAcpRegistryUrlAuth {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                instance_id: ProviderInstanceId,
                elicitation_id: String,
                /// Run this step on another Pen-linked machine (only sent when
                /// `host_status.remoteProviderFlows` is true): that machine runs the flow with its own CLI,
                /// credential store and install folder; this host only relays the frame.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            SearchAcpRegistry {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                query: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                limit: Option<u32>,
                /// Run this step on another Pen-linked machine (only sent when
                /// `host_status.remoteProviderFlows` is true): that machine runs the flow with its own CLI,
                /// credential store and install folder; this host only relays the frame.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            PrepareAcpRegistryAgent {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                agent_id: String,
                /// Run this step on another Pen-linked machine (only sent when
                /// `host_status.remoteProviderFlows` is true): that machine runs the flow with its own CLI,
                /// credential store and install folder; this host only relays the frame.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// v1 `server.uninstallAcpRegistryManagedBinary`: remove a registry agent's downloaded binary
            /// unless an instance still uses it or it was prepared in the last 30 seconds. Answered with
            /// `registryUninstall`.
            UninstallAcpRegistryManagedBinary {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                agent_id: String,
                /// Run this step on another Pen-linked machine (only sent when
                /// `host_status.remoteProviderFlows` is true): that machine runs the flow with its own CLI,
                /// credential store and install folder; this host only relays the frame.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// v1 `server.listAcpRegistrySessions`: one page (at most 256) of the sessions the agent of
            /// `acpRegistry` instance `instanceId` keeps for project `projectId`'s folder. Answered by
            /// command_result with `acpSessions`; ask again with its `nextCursor` for the next page. An
            /// agent that does not advertise `sessionCapabilities.list` is never asked: `not_available`.
            ListAcpRegistrySessions {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                instance_id: ProviderInstanceId,
                project_id: crate::ProjectId,
                /// A `nextCursor` an earlier page of the same instance and project returned (v1's 2,048 bound).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(length(max = 2048))]
                cursor: Option<String>,
                /// List on another Pen-linked machine (only sent when `host_status.remoteProviderFlows` is
                /// true): that machine resolves its own project and asks its own agent.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            SetProviderInstance {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                instance_id: ProviderInstanceId,
                driver: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                acp_agent_id: Option<String>,
                enabled: bool,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                display_name: Option<String>,
                /// v1 `ProviderUpdateInput.config`: driver settings merged key by key, `null` removes one.
                #[serde(default, skip_serializing_if = "ProviderConfigPatch::is_empty")]
                #[ts(optional, as = "Option<ProviderConfigPatch>")]
                config: ProviderConfigPatch,
                /// v1 `EnvironmentPatch`: variables set or removed by name. Values are secrets: never
                /// log or persist this frame (goat.jsonl, tracing), never echo the values.
                #[serde(
                    default,
                    skip_serializing_if = "Vec::is_empty",
                    with = "crate::serde_util::provider_env_patch"
                )]
                #[ts(optional, as = "Option<Vec<ProviderEnvironmentPatch>>")]
                #[schemars(with = "Vec<ProviderEnvironmentPatch>", length(max = 32))]
                environment: Vec<ProviderEnvironmentPatch>,
                /// Only add a new instance: refused with `conflict` / `instance_exists` when the id is taken in any letter
                /// case, where the frame would otherwise change that instance. A host without this field changes it.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(optional, as = "Option<bool>")]
                create_only: bool,
                /// Target another Pen-linked machine (only sent when `host_status.remoteSettings` is true).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Remove a user-added provider instance (extra account or ACP agent), its stored settings
            /// and its per-instance credentials. Refused for built-in default instances.
            DeleteProviderInstance {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                instance_id: ProviderInstanceId,
                /// Target another Pen-linked machine (only sent when `host_status.remoteSettings` is true).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// List or update Codex lifecycle hook trust and enablement (`hooks/list` + `config/batchWrite`).
            CodexHooks {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                request: crate::CodexHooksRequest,
                /// Target another Pen-linked machine (settings-scoped via `UiSettings`, thread-scoped via `UiThreadPanel`).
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
