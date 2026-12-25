//! `ClientFrame` variants: workspace files, directories, search, icons and orchestration. Each part appends its variants and passes
//! them on; the last part calls `client_frame_enum!` in `subscribe.rs`, which declares the enum.

macro_rules! client_frame_workspace_files {
    ($($variants:tt)*) => {
        client_frame_workspace_turns! {
            $($variants)*
            /// List one folder of a workspace (lane P3-F; v1 `projects.listEntries` with `directoryPath`).
            /// `cwd` is the workspace root (absolute, `~` allowed); `directoryPath` is relative to it, `""`
            /// for the root. Answer: `command_result` with `workspaceListing`. Reading is idempotent.
            #[serde(deserialize_with = "closed_workspace_list_entries")]
            #[schemars(extend("additionalProperties" = false))]
            WorkspaceListEntries {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                cwd: String,
                directory_path: String,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "ThreadId")]
                thread_id: Option<ThreadId>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Subscribe to this host's thread groups (host status `threadGroups`): `thread_groups` with every
            /// group now, then again after each change to a group. Member progress sends nothing: a member's
            /// status is on its card.
            #[serde(deserialize_with = "closed_subscribe_thread_groups")]
            #[schemars(extend("additionalProperties" = false))]
            SubscribeThreadGroups {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                sub_id: String,
            },
            /// Subscribe to this host's external jobs (host status `externalJobs`): `external_jobs` now, then again after
            /// each change.
            #[serde(deserialize_with = "closed_subscribe_external_jobs")]
            #[schemars(extend("additionalProperties" = false))]
            SubscribeExternalJobs {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                sub_id: String,
            },
            /// One page of this host's external jobs, latest launch first. Answer: `value.externalJobList`.
            #[serde(deserialize_with = "closed_external_job_list")]
            #[schemars(extend("additionalProperties" = false))]
            ExternalJobList {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                state: crate::ExternalJobListState,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "String")]
                cursor: Option<String>,
                /// 1..=[crate::EXTERNAL_JOB_PAGE_MAX]; absent means [crate::EXTERNAL_JOB_PAGE_DEFAULT].
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "u32")]
                limit: Option<u32>,
            },
            /// One external job with its threads, pull requests and artifacts. `completedCursor` asks for the next page of
            /// completed threads only. Answer: `value.externalJobDetail`, or `job_not_found`.
            #[serde(deserialize_with = "closed_external_job_detail")]
            #[schemars(extend("additionalProperties" = false))]
            ExternalJobDetail {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                job_id: crate::ExternalJobId,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "String")]
                completed_cursor: Option<String>,
            },
            /// Mark every thread of an external job read, on whichever machine each runs. Answer: `value.externalJobAction`.
            #[serde(deserialize_with = "closed_external_job_mark_read")]
            #[schemars(extend("additionalProperties" = false))]
            ExternalJobMarkRead {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                job_id: crate::ExternalJobId,
            },
            /// Stop the current run of every running thread of an external job, as `stop_thread` does for each. Answer:
            /// `value.externalJobAction`.
            #[serde(deserialize_with = "closed_external_job_stop_running")]
            #[schemars(extend("additionalProperties" = false))]
            ExternalJobStopRunning {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                job_id: crate::ExternalJobId,
            },
            /// Archive an external job or bring it back. Its threads are not archived. Answer: `value.externalJobAction`.
            #[serde(deserialize_with = "closed_external_job_archive")]
            #[schemars(extend("additionalProperties" = false))]
            ExternalJobArchive {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                job_id: crate::ExternalJobId,
                archived: bool,
            },
            /// The person's orchestration change on this host (host status `threadGroups`): create, change or
            /// delete a thread group (answered with `value.threadGroup` or `value.threadGroupDeleted`), or force
            /// stop a thread (`value.forceStop`: the run ends at once, the queue is held, the engine process is
            /// stopped, one force-stop audit line is written). A repeat with the same `clientRequestId` answers
            /// what the first did.
            #[serde(deserialize_with = "closed_orchestration_change")]
            #[schemars(extend("additionalProperties" = false))]
            OrchestrationChange {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                request: crate::OrchestrationRequest,
            },
            /// Browse the host's folders by a typed path (C5-23, P5-U's Add project; v1 `filesystem.browse`,
            /// `FilesystemBrowseInput` filesystem.ts:29-33 @ 916b5ccc1b2). Closed. `partialPath` and `cwd`
            /// are trimmed (ECMAScript whitespace, as v1 `TrimmedNonEmptyString`), non-empty and at most
            /// [crate::limits::BROWSE_PATH_MAX_UTF16] UTF-16 units (serde is authoritative; the schema's
            /// `maxLength` counts code points before trimming). Answer: `command_result` with
            /// `directoryBrowse`.
            ///
            /// The host follows v1 `WorkspaceEntries.ts` (`resolveBrowseTarget` :131-155, `browse`
            /// :245-310): `~`, `~/` and `~\` expand to the host's home, in `partialPath` and in `cwd`
            /// (not `~user`); `/` and `\` are both separators on every host. A relative `partialPath`
            /// (`.`, `..`, or starting with `./`, `../`, `.\`, `..\`) resolves against `cwd`; without
            /// `cwd` it is refused. GOAT 2: so is a bare name such as `foo` without `cwd` (v1 resolved it
            /// against the server process's folder); with `cwd` it resolves against `cwd`. A `partialPath`
            /// that ends in a separator, or is `~`, lists that folder; any other lists its parent, keeping
            /// names that start with the last segment of the resolved path, compared case-insensitively
            /// (no Unicode normalization: a client filters its own results too). Entries starting with `.`
            /// are listed only when a folder is listed (separator or `~`) or the prefix starts with `.`.
            /// Only folders and symlinks to folders are listed: a symlink's target is checked with a 1 s
            /// timeout, at most 2 checks at once on the whole host, and a link past that limit or that does
            /// not answer is left out. Entries are sorted by name in natural order (case-insensitive, runs
            /// of digits compared as numbers; GOAT 2's fixed stand-in for v1's `localeCompare` with
            /// `numeric: true`). A folder the host may not read (EACCES, EPERM) answers an empty list. At
            /// most [crate::limits::BROWSE_ENTRIES_MAX] entries are kept, the first in that order, with
            /// `truncated` set; a client that sees `truncated` while it filters a listed folder itself sends
            /// the typed name without the trailing separator, so the host does the filtering.
            ///
            /// Refusals (`code` / `reason`; v1 `FilesystemBrowseFailure`): `invalid_request` /
            /// `windows_path_unsupported` (a Windows `partialPath` on a host that is not Windows; `cwd` is
            /// not checked), `failed_precondition` / `current_project_required` (a relative or bare
            /// `partialPath` without `cwd`), `not_found` / `path_missing` (the folder does not exist; v1's
            /// `pathMissing` flag on `read_directory_failed`), `failed_precondition` /
            /// `read_directory_failed` (any other read failure, as the files module refuses an unreadable
            /// folder). A message never carries the path. It is a read: the `clientRequestId` is reserved
            /// with its arguments (another command or other arguments on it are an `idempotency_conflict`),
            /// but each identical frame reads afresh and is never replayed. A host build that does not
            /// serve it yet answers `unavailable` / `not_available` (passing: a resend runs again once it
            /// does).
            #[serde(deserialize_with = "closed_browse_directory")]
            #[schemars(extend("additionalProperties" = false))]
            BrowseDirectory {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(length(min = 1, max = 512), regex(pattern = r"\S"))]
                partial_path: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "String", length(min = 1, max = 512), regex(pattern = r"\S"))]
                cwd: Option<String>,
                /// Another machine of this fleet does the add (lane RP, mesh capability
                /// `ui_remote_panels.add_project/1`); absent or this machine: this host. Phones never send it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Read a file of a workspace (lane P3-F; v1 `projects.readFile`, `ProjectReadFileInput`
            /// project.ts:454-460 @ 916b5ccc1b2). `relativePath` is relative to `cwd`, or an absolute host
            /// path as v1 allows for reads (only workspace-relative paths are writable); non-empty, at most
            /// [crate::limits::WORKSPACE_FILE_PATH_MAX_UTF16] UTF-16 units (serde is authoritative: the JSON
            /// Schema's `maxLength` counts code points, an accepted residual). `range` (new) reads one page.
            /// Answer: `command_result` with `workspaceFile`; a refusal's `error.reason` is a v1
            /// `ProjectFileFailure` tag (see [CommandError]). Binary and undecodable content is refused
            /// with `error.details.non_text_reason`. Recognized EUC-KR/CP949 previews have read-only
            /// `textFormat.encoding` `unsupported` and original byte offsets. To fit one frame the host ends
            /// `contents` early (`truncated`, `nextOffset` = the next unread byte) rather than exceed it, and
            /// refuses with `payload_too_large` when the request id leaves no room for any text. The
            /// `clientRequestId` is reserved with these arguments (another command or other arguments on it
            /// are an `idempotency_conflict`), but each identical frame reads the file afresh: never replayed.
            #[serde(deserialize_with = "closed_workspace_read_file")]
            #[schemars(extend("additionalProperties" = false))]
            WorkspaceReadFile {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                cwd: crate::ProjectText,
                #[schemars(length(min = 1, max = 4096), regex(pattern = r"^[^\x00]*$"))]
                relative_path: String,
                /// An absent file answers `exists: false` with empty contents instead of a refusal.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                allow_missing: Option<bool>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::workspace_files::WorkspaceFileRange")]
                range: Option<crate::workspace_files::WorkspaceFileRange>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "ThreadId")]
                thread_id: Option<ThreadId>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Save a file of a workspace (lane P3-F; v1 `projects.writeFile`, `ProjectWriteFileInput`
            /// project.ts:542-549). The host resolves `threadId` to its workspace; `cwd` does not select
            /// the destination. `relativePath` must be inside that workspace (no absolute path). `contents` is at
            /// most [crate::limits::WORKSPACE_FILE_CONTENTS_MAX_BYTES] UTF-8 bytes. With `expectedVersion`
            /// the host saves only if the file still has that version, else refuses with
            /// `changed_on_disk` (or `deleted_on_disk`) and writes nothing. `textFormat` keeps the BOM and
            /// line endings the file was read with; a `textFormat` the host cannot write back (encoding
            /// `unsupported`, or `mixed` line endings) is refused with `unsupported_text_format`, as v1.
            /// `expectedVersion` is at most [crate::limits::WORKSPACE_FILE_VERSION_MAX_BYTES] UTF-8 bytes
            /// (serde is authoritative; the schema counts code points). Answer: `command_result` with
            /// `workspaceFileWritten`.
            /// On Unix the host walks from `/` to the parent folder without following links and makes
            /// folders, stages and publishes relative to it (`openat`/`linkat`/`renameat`), so a folder
            /// swapped for a link cannot redirect the save. The folder is checked to still be in place just
            /// before and after publishing: if it moved out, a save over a file is undone by an atomic
            /// exchange (the old bytes return; filesystems that cannot exchange keep the new bytes) and a
            /// new file is removed while it is still the host's. Residual on Windows, as v1
            /// (atomicWorkspaceWrite.ts:284-296 @ 916b5ccc1b2): the staged file is checked, then published
            /// by name, so a folder swapped for a link in between can move the person's own save elsewhere.
            #[serde(deserialize_with = "closed_workspace_write_file")]
            #[schemars(extend("additionalProperties" = false))]
            WorkspaceWriteFile {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                cwd: crate::ProjectText,
                /// Resolve this thread's workspace instead of trusting the supplied cwd.
                thread_id: ThreadId,
                /// The thread's machine; omitted for the current host.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                #[schemars(length(min = 1, max = 4096), regex(pattern = r"^[^\x00]*$"))]
                relative_path: String,
                contents: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "String", length(min = 1, max = 128))]
                expected_version: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::workspace_files::WorkspaceTextFormat")]
                text_format: Option<crate::workspace_files::WorkspaceTextFormat>,
            },
            /// Make a new folder in a thread's workspace (the Files tree's New folder). `relativePath` names
            /// the folder relative to the workspace (`a/b` makes `a` too when it is missing); every segment
            /// is a plain folder name: not empty, `.` or `..`, no control character, at most 255 bytes, not
            /// a Git metadata name, and on a Windows host none of `<>:"|?*`, no trailing dot or space and
            /// no device name. As `workspace_write_file` the host resolves the thread's own folder on the
            /// machine that runs it (`cwd` is never trusted to pick another checkout), refuses a path
            /// outside it, through a link out of it, in a Git folder or in the host's data folder outside
            /// its managed worktrees, and never replaces anything: the last folder must be new.
            /// On Unix every folder is made relative to its parent held from `/` without following links;
            /// on Windows each parent is held open as itself (no reparse point followed, not renameable
            /// while held) and checked to be the folder that was resolved before the next one is made.
            /// Answer: `command_result` with `workspaceDirectoryCreated`. Refusals (`error.reason`):
            /// `invalid_name`, `already_exists` (`conflict`), `workspace_path_outside_root`,
            /// `resolved_path_outside_root`, `permission_denied`, `operation_failed`, `thread_not_found`,
            /// `not_available` (the workspace is not ready). A mutation: a repeat of the same
            /// `clientRequestId` replays the first answer (kept as a durable receipt), other arguments on it
            /// are an `idempotency_conflict`. Folders made on the way stay when the last step is refused.
            #[serde(deserialize_with = "closed_workspace_create_directory")]
            #[schemars(extend("additionalProperties" = false))]
            WorkspaceCreateDirectory {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                cwd: crate::ProjectText,
                /// Resolve this thread's workspace instead of trusting the supplied cwd.
                thread_id: ThreadId,
                /// The thread's machine; omitted for the current host.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                #[schemars(length(min = 1, max = 4096), regex(pattern = r"^[^\x00]*$"))]
                relative_path: String,
            },
            /// Make a new folder under a folder Add project is browsing (the folder browser's New folder).
            /// `parentPath` is resolved as `browse_directory` resolves a path (absolute, `~` expanded by the
            /// host, a Windows path only on a Windows host; trimmed, at most
            /// [crate::limits::BROWSE_PATH_MAX_UTF16] UTF-16 units); `name` is one plain folder name (the
            /// rules of `workspace_create_directory`). The parent must be an existing folder outside a Git
            /// folder and outside the host's data folder (its managed worktrees excepted); the folder is
            /// made with one non-recursive create that never replaces anything, under the parent held as
            /// `workspace_create_directory` holds it. Answer: `command_result` with `directoryCreated`
            /// (`fullPath` is the parent as resolved, not through its links, joined with `name`). Refusals
            /// (`code` / `reason`): `invalid_request` / `invalid_name`, `invalid_request` /
            /// `windows_path_unsupported`, `invalid_request` / `parent_not_absolute`, `not_found` /
            /// `parent_missing`, `failed_precondition` / `parent_not_directory`, `conflict` /
            /// `already_exists`, `permission_denied` / `permission_denied`, `permission_denied` /
            /// `protected_location`, `internal` / `create_directory_failed`. A message never carries the
            /// path. A mutation: a repeat of the same `clientRequestId` replays the first answer (a durable
            /// receipt), other arguments on it are an `idempotency_conflict`.
            #[serde(deserialize_with = "closed_create_directory")]
            #[schemars(extend("additionalProperties" = false))]
            CreateDirectory {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(length(min = 1, max = 512), regex(pattern = r"\S"))]
                parent_path: String,
                #[schemars(length(min = 1, max = 255))]
                name: String,
                /// Another machine of this fleet makes it (mesh capability
                /// `ui_remote_panels.add_project/1`); absent or this machine: this host. Phones never send it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Mint a capability URL for a native desktop application icon PNG (GOAT 1 `native-app-icon`
            /// parity). Resolves `.app` bundle icons without triggering OS permission prompts, caches
            /// bounded 64x64 PNGs under `<dataDir>/cache/native-app-icons/`, and serves them through the
            /// host's `/api/assets/{token}/native-app-icon.png` route. Answer: `command_result` with
            /// `assetUrl`, or `not_found` / `not_available` when unavailable. A read: answered afresh,
            /// never replayed.
            #[serde(deserialize_with = "closed_native_app_icon_url")]
            #[schemars(extend("additionalProperties" = false))]
            NativeAppIconUrl {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                app: crate::desktop_apps::NativeAppIconRef,
            },
            /// Mint a private capability URL (`/api/assets/{token}/surface-icon.png`) for a cached
            /// surface tool icon PNG identified by its 64-hex SHA-256 `iconHash` on a
            /// `ScreenTargetLabel`. Strictly read-only, bounded lookup inside
            /// `<dataDir>/cache/surface-icons/`, answered afresh (never replayed).
            #[serde(deserialize_with = "closed_surface_icon_url")]
            #[schemars(extend("additionalProperties" = false))]
            SurfaceIconUrl {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(length(min = 64, max = 64))]
                icon_hash: String,
            },
            /// Mint a URL for a workspace file (images, PDF, media; v1 FilePreviewPanel.tsx:1015 minted one
            /// with `assetEnvironment.createUrl`). Paths as `workspace_read_file`. Answer: `command_result`
            /// with `assetUrl`, the same shape and rules as `create_asset_url` (the host's one asset service,
            /// shared with P3-R). A read: answered afresh, never replayed. A refused file carries its v1
            /// `ProjectFileFailure` reason; a host without an asset service answers `not_available`.
            #[serde(deserialize_with = "closed_workspace_asset_url")]
            #[schemars(extend("additionalProperties" = false))]
            WorkspaceAssetUrl {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                cwd: crate::ProjectText,
                #[schemars(length(min = 1, max = 4096), regex(pattern = r"^[^\x00]*$"))]
                relative_path: String,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "ThreadId")]
                thread_id: Option<ThreadId>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// The workspace's git status for the Files tree's colours (lane P3-F, PRD part3/files.md "git
            /// status colours"; GOAT 1's tree dimmed only ignored files). `cwd` as `workspace_read_file`.
            /// Answer: `command_result` with `workspaceGitStatus`: the changed paths under `cwd` (git's
            /// `status --porcelain=v2`, read without taking git's index lock), no entries when `cwd` is not in
            /// a git work tree (not in a repository, inside `.git`, or a bare repository). A read: the
            /// `clientRequestId` is reserved with these arguments, but each identical frame asks git afresh,
            /// never replayed. Refused with the listing's root reasons, or `git_status_failed` when git cannot
            /// answer within its bounds.
            #[serde(deserialize_with = "closed_workspace_git_status")]
            #[schemars(extend("additionalProperties" = false))]
            WorkspaceGitStatus {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                cwd: crate::ProjectText,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "ThreadId")]
                thread_id: Option<ThreadId>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Search a workspace's file and folder names (lane P3-F; GOAT 1 `projects.searchEntries`,
            /// `WorkspaceEntries.search` @ 916b5ccc1b2): for the composer's `@` mentions and the Files tab's
            /// search. `input` is GOAT 1's `ProjectSearchEntriesInput` unchanged: `cwd` as
            /// `workspace_read_file`, `query` trimmed and at most 256 UTF-16 units (empty lists the first
            /// entries), `limit` 1..=200, optional `kind` and `imageOnly`. Answer: `command_result` with
            /// `workspaceSearchEntries`, best match first. The host walks the workspace as the Files tree
            /// lists it (git-ignored entries left out, links only to targets inside the workspace) up to
            /// 25,000 entries and keeps that index per workspace: reused for 2 s and after the host's own file
            /// writes walked again, dropped after 15 idle minutes, at most 16 workspaces. `truncated` when
            /// the walk stopped at its bound, more entries matched than `limit`, or the answer reached
            /// [crate::limits::WORKSPACE_SEARCH_RESULT_MAX_BYTES]. A read: the `clientRequestId` is reserved
            /// with these arguments, but each identical frame searches afresh, never replayed. Refused with
            /// GOAT 1's `ProjectEntriesFailure` reasons (`workspace_root_not_found`,
            /// `search_index_scan_timed_out`, ...).
            #[serde(deserialize_with = "closed_workspace_search_entries")]
            #[schemars(extend("additionalProperties" = false))]
            WorkspaceSearchEntries {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                input: crate::project_search::ProjectSearchEntriesInput,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "ThreadId")]
                thread_id: Option<ThreadId>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Search the text inside a workspace's files (lane P3-F; GOAT 1 `projects.searchContents`,
            /// `WorkspaceSearchIndex.searchContents` @ 916b5ccc1b2): for the find-in-files dialog. `input` is
            /// GOAT 1's `ProjectSearchContentsInput` unchanged: `query` 1..=256 UTF-16 units, `limit`
            /// 1..=500, `caseSensitive`, `wholeWord`, `useRegex` (an invalid pattern is searched as text and
            /// its error returned in `regexFallbackError`). Answer: `command_result` with
            /// `workspaceSearchContents`: matching lines, ranges in UTF-16 units of `lineContent`. Files are
            /// read from the walked workspace (not cached: every frame walks again), GOAT 1's bounds: 250 ms of
            /// searching, 100 matches per file, files up to 1 MiB. `truncated` when a bound or
            /// [crate::limits::WORKSPACE_SEARCH_RESULT_MAX_BYTES] stopped it, or a file could not be read. A
            /// read like `workspace_search_entries`, with the same refusals.
            #[serde(deserialize_with = "closed_workspace_search_contents")]
            #[schemars(extend("additionalProperties" = false))]
            WorkspaceSearchContents {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                input: crate::project_search::ProjectSearchContentsInput,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "ThreadId")]
                thread_id: Option<ThreadId>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Watch exactly these open folders of a workspace (lane P3-F). Sending it again with the same
            /// `subId` replaces the set; `unsubscribe` (or closing the connection) drops every watch. At most
            /// [crate::limits::WORKSPACE_WATCH_DIRS_MAX] folders. The host answers `workspace_watching` once
            /// the new folders are watched, then `workspace_changed` when a folder's listing may differ or a
            /// file directly in it was written (its contents and git status; metadata-only changes are not
            /// reported). A repeated `subscribe_workspace` with the same `subId` changes the set of the same
            /// subscription (`workspace_watching` confirms only the newly added folders), so frames already
            /// queued for the earlier set can still arrive after the change, for example a
            /// `workspace_changed` for a folder no longer in the set; the client ignores a
            /// `workspace_changed` for a folder it no longer watches (C5-33).
            SubscribeWorkspace {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                sub_id: String,
                cwd: String,
                directories: Vec<String>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "ThreadId")]
                thread_id: Option<ThreadId>,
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
