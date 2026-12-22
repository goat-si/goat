//! `ClientFrame` variants, part 6 of 10: workspace files, input, fork, merge back, start and stop. Each part appends its variants and passes
//! them on; the last part calls `client_frame_enum!` in `subscribe.rs`, which declares the enum.

macro_rules! client_frame_workspace_turns {
    ($($variants:tt)*) => {
        client_frame_thread_lifecycle! {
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
            Pong {
                at: String,
            },
            /// Is this connection alive, and how far away is the host? Only on a connection that was
            /// granted [crate::CLIENT_PING_CAP]; answered at once by `client_pong` with the same `id`,
            /// ahead of queued frames. `clientTsMs` is the client's wall clock (diagnostics only).
            ClientPing {
                id: u32,
                #[serde(with = "crate::serde_util::safe_u64")]
                #[ts(as = "u64")]
                #[schemars(with = "u64", range(max = 9007199254740991u64))]
                client_ts_ms: u64,
            },
            /// Put an input in a thread's mailbox. `mode` is the sender's request; `interrupt` only from
            /// the explicit "stop and send" button.
            SendInput {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                /// Mandatory for a pooled bot. Keep the original tuple across every retry.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional, as = "Option<crate::ExpectedPoolOwner>")]
                #[schemars(with = "crate::ExpectedPoolOwner")]
                expected_pool_owner: Option<Box<crate::ExpectedPoolOwner>>,
                text: String,
                #[serde(deserialize_with = "known_input_mode")]
                #[ts(as = "InputModeKnown")]
                #[schemars(with = "InputModeKnown")]
                mode: InputMode,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "known_attachments"
                )]
                /// Attachments to send with the text. One uploaded through `create_attachment_upload_url`
                /// (C5-36) is named by `{type, id: attachmentId, name, mimeType, sizeBytes}`; `blob` may be
                /// left out (the upload's answer carries it, and it must match if sent). The host resolves the bytes and metadata from its own
                /// record of that thread's upload by `id`, and refuses with `invalid_request` (fixed text): an
                /// attachment whose `type`, `name`, `mimeType`, `sizeBytes` or `blob` differ from what the
                /// upload answered; the same id twice in one input; more than
                /// [crate::limits::ATTACHMENTS_PER_INPUT_MAX] attachments; more than
                /// [crate::limits::ATTACHMENT_IMAGE_BYTES_PER_INPUT_MAX] image bytes (images and files whose MIME
                /// type is a supported image type, from the stored sizes). An id with no finished upload for that thread is
                /// `not_found` / `attachment_not_uploaded`. A client never picks a blob path, and checks the same
                /// limits before it sends.
                #[ts(optional, as = "Option<Vec<ChatAttachmentInput>>")]
                #[schemars(with = "Option<Vec<ChatAttachmentInput>>")]
                attachments: Option<Vec<ChatAttachment>>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "workspace_strategy_input"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::WorkspaceStrategy")]
                workspace_strategy: Option<crate::WorkspaceStrategy>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                context_records: Option<Vec<crate::ComposerContextRecord>>,
                /// This one reply runs on another model ([crate::ReplyModelOverride]); send it only to a
                /// host whose `host_status.botModelPolicy` (or hello capability
                /// [crate::BOT_MODEL_POLICY_CAPABILITY]) is on. A host with the policy off refuses it with
                /// `not_available`; one that cannot run it refuses with `CommandError.details` a
                /// [crate::ModelUnavailable]. The input never steers a running turn: it starts its own run.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[ts(as = "Option<crate::ReplyModelOverride>")]
                #[schemars(with = "Option<crate::ReplyModelOverride>")]
                model_override: Option<Box<crate::ReplyModelOverride>>,
            },
            /// Fork an existing thread. An absent runId selects the latest stable boundary. The
            /// command_result returns the target in CommandValue.threadId. clientRequestId makes retries
            /// idempotent; changed arguments with the same key yield idempotency_conflict. Refusals include
            /// not_available, not_allowed and unknown_outcome.
            /// When parent is set, the fork is created as that thread's child with the same admission as
            /// thread.start children. This can also refuse with thread_not_found, child_budget or
            /// not_allowed (including the worker/depth limit). Reusing clientRequestId with a different,
            /// added or removed parent yields idempotency_conflict. Absent parent creates a top-level fork.
            /// A missing source also yields thread_not_found, including for a top-level fork.
            /// After the 30-second native fork deadline, unknown_outcome means the engine may still create
            /// a native thread late. No GOAT thread exists in that case; a same-key retry forks natively
            /// again, leaving the earlier engine-side thread orphaned.
            #[serde(deserialize_with = "closed_fork_thread")]
            #[schemars(extend("additionalProperties" = false))]
            ForkThread {
                /// Optional ceiling captured on the new fork.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::bot::BotSessionCapabilities")]
                capabilities: Option<crate::bot::BotSessionCapabilities>,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "fork_parent"
                )]
                #[ts(optional)]
                #[schemars(with = "String", length(min = 1, max = 256))]
                parent: Option<ThreadId>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "RunId")]
                run_id: Option<RunId>,
                /// At most 200 Unicode scalars; whitespace-only uses the default, otherwise preserved.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "fork_title"
                )]
                #[ts(optional)]
                #[schemars(with = "String", length(max = 200))]
                title: Option<String>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "ForkWorktreeOptions")]
                worktree: Option<ForkWorktreeOptions>,
                /// The source thread's machine when it runs on another one: this host forwards the fork there
                /// and the fork is created on that machine (host status `remoteSideChatFork`; a host before it
                /// refuses the field).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Submit a fork's selected completed run to its direct origin as a system followup.
            /// An absent runId selects the latest stable run. Retries use clientRequestId;
            /// changing source, target or requested run with the same key conflicts.
            /// A clientRequestId is honoured for 7 days; after that it is a new request.
            /// Refusals include `not_allowed` for a source that is not a direct fork, a missing or
            /// mismatched origin epoch, different projects when both have one, or an archived target.
            /// Older forks without an epoch in `ForkedFrom` cannot merge back. A selected source run
            /// that is not completed yields `failed_precondition` / `run_not_completed`; a missing
            /// requested run yields `failed_precondition` / `run_not_found`, and a source that moved past
            /// the selection yields `conflict` / `stale_run`. Other reasons include `thread_not_found`,
            /// `idempotency_conflict`, `unknown_outcome` when durable keys or reservation fail, and
            /// `not_available` for a transient preparation failure after its reservation is released.
            /// MCP callers receive `failed_precondition` / `no_active_run` if their calling run is no
            /// longer active; this refusal is not stored and a retry may run again.
            /// Stored rejections (missing source or target, lineage, archived target, invalid run) replay
            /// for seven days with the same `clientRequestId`; after fixing the cause, such as unarchiving
            /// the target, use a fresh ID. Pass-through refusals (`run_not_completed`, `not_found`,
            /// `invalid_request`, `permission_denied`) are not stored and re-evaluate on retry.
            /// The summary can also yield `payload_too_large` or `invalid_request`.
            #[serde(deserialize_with = "closed_merge_back")]
            #[schemars(extend("additionalProperties" = false))]
            MergeBack {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(with = "String", length(min = 1, max = 256))]
                thread_id: ThreadId,
                #[schemars(with = "String", length(min = 1, max = 256))]
                target_thread_id: ThreadId,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "String", length(min = 1, max = 256))]
                run_id: Option<RunId>,
                /// Route to the thread owner when remoteMergeAndReceipts is advertised.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Create a thread, optionally with its first input.
            StartThread {
                /// Additional local folders for the same agent session; cwd stays primary.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                additional_workspace_roots: Option<Vec<String>>,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(deserialize_with = "known_thread_kind")]
                #[ts(as = "ThreadKindKnown")]
                #[schemars(with = "ThreadKindKnown")]
                kind: ThreadKind,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                title: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                bot_id: Option<BotId>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                parent: Option<ThreadId>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                side_chat_of: Option<ThreadId>,
                /// Destination machine; omitted for the local host. If offline, the UI keeps the send
                /// queued. It never automatically resends; `clientRequestId` makes execution at most once.
                /// With `sideChatOf`, the parent's machine: the side chat starts there (host status
                /// `remoteSideChatFork`).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                /// Required for ordinary threads. A side chat can inherit its parent's selection.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                model_selection: Option<ModelSelection>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "known_runtime_mode"
                )]
                #[ts(optional, as = "Option<RuntimeModeKnown>")]
                #[schemars(with = "Option<RuntimeModeKnown>")]
                runtime_mode: Option<RuntimeMode>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "known_interaction_mode"
                )]
                #[ts(optional, as = "Option<ProviderInteractionModeKnown>")]
                #[schemars(with = "ProviderInteractionModeKnown")]
                interaction_mode: Option<ProviderInteractionMode>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                cwd: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                text: Option<String>,
                /// Attachments for the first message, with `text` (C5-36): the same shape and rules as
                /// `send_input`'s `attachments`, including draft uploads minted without a thread, which
                /// this start binds to the new thread. `null` reads as absent, as for `send_input`.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "known_attachments"
                )]
                #[ts(optional, as = "Option<Vec<ChatAttachmentInput>>")]
                #[schemars(with = "Option<Vec<ChatAttachmentInput>>")]
                attachments: Option<Vec<ChatAttachment>>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                mode: Option<StartMode>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "workspace_strategy_input"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::WorkspaceStrategy")]
                workspace_strategy: Option<crate::WorkspaceStrategy>,
                /// The project the thread belongs to (C5-22, P5-W; v1 `thread.create` `projectId`).
                /// Absent-only (null is invalid), same id rule as the MCP inputs' `projectId`. The host
                /// refuses an unknown project with `not_found` / `project_not_found` (the reason the
                /// project frames use) and an archived one with `failed_precondition` /
                /// `project_archived` (a GOAT 2 reason, new with this field); when `cwd` is absent the
                /// thread starts in the project's `workspaceRoot`. The thread records it as
                /// `thread.created` `projectId`. A host
                /// build without that wiring answers a frame carrying it with `unavailable` /
                /// `not_available` (passing: a resend with the same `clientRequestId` runs again),
                /// never by starting a thread without its project.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "start_project_id"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::ProjectText")]
                project_id: Option<crate::ProjectId>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                context_records: Option<Vec<crate::ComposerContextRecord>>,
            },
            /// Stop the thread's current run (the explicit Stop button).
            StopThread {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Stop a specific unowned native Codex turn that holds this thread's next start (GOAT 1
            /// `orchestration.stopHeldTurn`, `CodexHeldTurnStop.ts`). Names the exact `nativeTurnId`
            /// shown in `ThreadCard.startHold`, so an owned turn or replacement turn is never stopped;
            /// the pending start waits for that foreign turn to end and then starts automatically.
            #[serde(deserialize_with = "closed_stop_held_turn")]
            #[schemars(extend("additionalProperties" = false))]
            StopHeldTurn {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                native_turn_id: String,
                /// The thread's machine when it runs on another one: this host forwards the command there
                /// (host status `remoteMoreThreadCommands`; a host before it refuses the field).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Pause the named live run or continue the named confirmed pause once.
            #[serde(deserialize_with = "closed_persistence_control")]
            #[schemars(extend("additionalProperties" = false))]
            PersistenceControl {
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(with = "String", length(min = 1, max = 256))]
                thread_id: ThreadId,
                action: crate::PersistenceControlAction,
                #[schemars(with = "String", length(min = 1, max = 256))]
                expected_run_id: RunId,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Direct non-chat 1-click control of a thread's native provider goal
            /// (`thread/goal/set { origin: "user", status: "active" | "paused" }` and
            /// `thread/goal/clear { origin: "user" }`). Never injects a user chat message, never sends
            /// an empty `turn/start`, and never writes a synthetic assistant turn.
            #[serde(deserialize_with = "closed_goal_control")]
            #[schemars(extend("additionalProperties" = false))]
            GoalControl {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                action: crate::GoalControlAction,
                /// The thread's machine when it runs on another one: this host forwards the command there
                /// (host status `remoteMoreThreadCommands`; a host before it refuses the field).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            /// Stop chosen agents of `threadId` (the parent): app-owned child threads and provider-native
            /// subagents, each fenced by the run the client saw (P3-A agents view). Closed like the other
            /// closed frames, with 1..=256 `targets`, each agent named once (a repeat refuses the frame).
            /// Answer: `command_result` with `value.stopAgents`, one [crate::StopAgentResult] per target
            /// in request order; a `threadId` that does not exist answers `thread_not_found` and stops
            /// nothing. The real host refuses with
            /// `not_available` (through normal deduplication) until lane E2 builds it; the host it builds
            /// must follow these rules:
            ///
            /// - Fence: stop only the run `expectedRunId` names: for a thread target, that child's active
            ///   run; for a native target, the subagent while the parent's active run is `expectedRunId`.
            ///   Any other active run, or none, answers `not_running` and stops nothing, so a run started
            ///   after the client's snapshot is never stopped.
            /// - A thread target interrupts that one run and then always holds that child's queue, the
            ///   same hold `stop_thread` sets and released the same way: queued follow-ups stay queued
            ///   (not cancelled) until `resume_queue` or the next send that releases a `stop_thread` hold
            ///   (a person's input to the child, or the parent's `thread.send` to it). A stop never
            ///   releases it. Cascades to active descendants: when `expectedRunId` matches the child's
            ///   active run, wait-mode children and active app-owned descendant threads under that child
            ///   also receive a stop (`hold: true`), while the response still reports only the requested
            ///   target thread; when `expectedRunId` does not match (`not_running`), neither the child nor
            ///   any descendant is touched. A thread target that is not a child of `threadId` answers
            ///   `failed` and stops nothing.
            /// - `stopped` only after the terminal outcome: for a thread target that run's `run.finished`,
            ///   for a native target the subagent item's terminal status. The host waits at most 10 s per
            ///   command, for all targets in parallel; a target not terminal by then answers `stopping`,
            ///   and the client follows the card / item stream (it never infers the outcome from coalesced
            ///   cards). `runId` names the run stopped or stopping.
            /// - `unsupported`: the driver has no single-subagent stop. The planned engine capability is
            ///   `EngineSession::stop_subagent(subagent_id) -> Stopped | NotRunning | Unsupported`
            ///   (default `Unsupported`) in lane E's engine-api crate; it does not exist yet.
            /// - `failed`: the stop could not be delivered (engine error) or the target is not this
            ///   thread's agent.
            /// - Idempotency: `clientRequestId` reserves its arguments (other arguments with the same key
            ///   answer `idempotency_conflict`), but the result is not replayed: a retry with the same key
            ///   and arguments runs again and reports the current state, and the run fence means it never
            ///   stops a later run.
            #[serde(deserialize_with = "closed_stop_agents")]
            #[schemars(extend("additionalProperties" = false))]
            StopAgents {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                /// The thread's machine when it runs on another one: this host forwards the command there
                /// (host status `remoteThreadCommands`; a host before it ignores or refuses the field).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                #[schemars(length(min = 1, max = 256))]
                targets: Vec<crate::StopAgentTarget>,
            },
            /// Release a queue held after a stop.
            ResumeQueue {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                thread_id: ThreadId,
                /// The thread's machine when it runs on another one: this host forwards the command there
                /// (host status `remoteThreadCommands`; a host before it ignores or refuses the field).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                /// Optional optimistic CAS revision (`queueRevision`).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    with = "crate::serde_util::safe_u64_nonnull"
                )]
                #[ts(optional, type = "number")]
                #[schemars(with = "u64")]
                expected_queue_revision: Option<u64>,
            },
        }
    };
}
