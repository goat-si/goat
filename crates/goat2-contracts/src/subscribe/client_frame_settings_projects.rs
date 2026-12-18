//! `ClientFrame` variants, part 2 of 10: usage, client settings, keybindings, projects and host settings. Each part appends its variants and passes
//! them on; the last part calls `client_frame_enum!` in `subscribe.rs`, which declares the enum.

macro_rules! client_frame_settings_projects {
    ($($variants:tt)*) => {
        client_frame_providers_bots! {
            $($variants)*
            /// One-shot read of the multi-window usage ledger snapshot. Answered by `command_result` with
            /// `value.usageLedger` (never deduped or stored).
            QueryUsage {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                refresh: Option<bool>,
                /// Read this Pen-linked machine's ledger instead of the connected host's (over Pen 2). Sent only
                /// when `host_status.remoteUsageLedger` is true. Not combined with `fleet`.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "closed_optional_machine_ref"
                )]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
                /// Read every reachable machine's ledger, merged (this host and its enabled Pen peers, bounded
                /// fan-out). Sent only when `host_status.remoteUsageLedger` is true. Absent-only; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                fleet: Option<bool>,
            },
            #[serde(deserialize_with = "closed_keybindings_get")]
            #[schemars(extend("additionalProperties" = false))]
            ClientSettingsGet {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
            },
            #[serde(deserialize_with = "closed_client_settings_update")]
            #[schemars(extend("additionalProperties" = false))]
            ClientSettingsUpdate {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                patch: crate::ClientPreferencesPatch,
            },
            /// Read this machine's custom keyboard shortcuts (Settings > Shortcuts; `<dataDir>/keybindings.json`).
            /// Answered by `command_result` with `value.keybindings` (the custom rules in file order; `[]` when
            /// there are none) and `value.keybindingsConfigPath`. Local UI connections only; clients send it only
            /// when `host_status.keybindings` is true.
            #[serde(deserialize_with = "closed_keybindings_get")]
            #[schemars(extend("additionalProperties" = false))]
            KeybindingsGet {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
            },
            /// Measure logical storage usage on this host when `storageMeasure` is advertised.
            #[serde(deserialize_with = "closed_measure_storage")]
            #[schemars(extend("additionalProperties" = false))]
            MeasureStorage {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
            },
            /// Replace this machine's custom keyboard shortcuts with `rules`, in order (GOAT 1
            /// `server.upsertKeybinding` / `removeKeybinding` both end in one whole-file write). The host
            /// writes the file atomically, answers `command_result` with the saved `value.keybindings` and
            /// `value.keybindingsConfigPath`, and sends `keybindings_updated` to every local UI connection.
            /// Rules outside [crate::keybindings_bounds_error]'s bounds are refused `invalid_params`, and a
            /// file the host cannot safely overwrite (newer schema, unreadable) `not_available`; nothing is
            /// written then. With `ifAbsent: true` the host writes only when the file does not exist yet (a
            /// browser profile moving the shortcuts it kept before the host did) and otherwise answers the rules
            /// already in the file, unchanged. Local UI connections only, sent only when
            /// `host_status.keybindings` is true.
            #[serde(deserialize_with = "closed_keybindings_save")]
            #[schemars(extend("additionalProperties" = false))]
            KeybindingsSave {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[schemars(length(max = 256))]
                rules: Vec<crate::KeybindingEntry>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                if_absent: Option<bool>,
            },
            /// Read this machine's appearance settings (Settings > Appearance;
            /// `<dataDir>/settings/client.json`): theme mode, active palette, imported themes and the
            /// agent-owned environment theme and machine color. Answered by `command_result` with
            /// `value.appearance`. Local UI connections only; clients send it only when
            /// `host_status.appearanceSync` is true.
            #[serde(deserialize_with = "closed_read_appearance")]
            #[schemars(extend("additionalProperties" = false))]
            ReadAppearance {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
            },
            /// Save the person's appearance change from Settings > Appearance: `themeMode`
            /// (`system`, `light` or `dark`), `themeId` (the active palette; null or a blank id
            /// clears it, an id is trimmed) and `customThemes` (the whole list of imported themes,
            /// replaced). Absent fields stay as saved; the agent-owned `environmentTheme` and
            /// `machineColor` (`appearance.theme_set`, `machine.color_set`) are never changed here.
            /// The host checks every field first ([crate::MAX_CUSTOM_THEMES] themes with unique ids,
            /// safe colors, sanitized CSS) and refuses invalid input `invalid_params`, and a settings
            /// file it cannot safely overwrite `not_available`; nothing is written then. Otherwise it
            /// writes the file atomically, answers `command_result` with the saved
            /// `value.appearance`, and sends `appearance_updated` to every local UI connection. Local
            /// UI connections only, sent only when `host_status.appearanceSync` is true.
            #[serde(deserialize_with = "closed_update_appearance")]
            #[schemars(extend("additionalProperties" = false))]
            UpdateAppearance {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "String")]
                theme_mode: Option<String>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::serde_util::Nullable<String>")]
                theme_id: Option<Option<String>>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "Vec<crate::EnvironmentThemeRecord>", length(max = 256))]
                custom_themes: Option<Vec<crate::EnvironmentThemeRecord>>,
                /// Keep, undo, restore or reset ([crate::AppearanceThemeAction]); sent only when
                /// `host_status.appearanceReview` is true. A phone may send this field and nothing else.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::AppearanceThemeAction")]
                theme_action: Option<crate::AppearanceThemeAction>,
            },
            /// Subscribe to the whole list of live projects in stored order. Sent on subscribe and change.
            /// With `machine` (another Pen-linked machine, `ui_remote_panels.projects/1`) the list is that
            /// machine's own, read by the connected host; an older machine is refused with `remote_outdated`.
            #[serde(deserialize_with = "closed_subscribe_projects")]
            #[schemars(extend("additionalProperties" = false))]
            SubscribeProjects {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                sub_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "ClosedMachineRef")]
                machine: Option<crate::MachineRef>,
            },
            #[serde(deserialize_with = "closed_subscribe_project_clones")]
            #[schemars(extend("additionalProperties" = false))]
            SubscribeProjectClones {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                sub_id: String,
            },
            #[serde(deserialize_with = "closed_clone_project")]
            #[schemars(extend("additionalProperties" = false))]
            CloneProject {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                remote_url: crate::ProjectText,
                destination_path: crate::ProjectText,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::ProjectText")]
                title: Option<crate::ProjectText>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::SourceControlCloneProtocol")]
                protocol: Option<crate::SourceControlCloneProtocol>,
            },
            #[serde(deserialize_with = "closed_cancel_project_clone")]
            #[schemars(extend("additionalProperties" = false))]
            CancelProjectClone {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                clone_id: String,
            },
            /// Create a project (the UI's add project; C5-15). The fields and rules of
            /// [crate::ProjectCreateInput] (v1 `project.create`, `apps/server/src/mcp/toolkits/project/tools.ts:96-101`,
            /// `ProjectCreatePayload` `packages/contracts/src/project.ts:194-200` @ 916b5ccc1b2) laid flat in the
            /// frame, decoded by the same decoder: the same field types and bounds, `defaultModelSelection`
            /// absent or null for none, the other optional fields absent-only (the real host refuses a
            /// non-null `defaultModelSelection` here with `invalid_request` / `project_invalid`, as v1
            /// records none at create: set it with `update_project`). The input's own retry key is
            /// this frame's `clientRequestId`. Without `workspaceRoot` GOAT creates a Git repository from the
            /// title in its own projects folder; a folder that another live project has is refused.
            ///
            /// Answered by `command_result` with `value.projectCreated`; the new project then arrives on
            /// `subscribe_projects`. The four project frames refuse with v1's `ProjectServiceError` tags
            /// (`ProjectService.ts:64-103`) in snake case: `not_found` / `project_not_found`, `conflict` /
            /// `project_conflict` (another live project has the folder), `failed_precondition` /
            /// `project_not_empty` (`delete_project` of a project with threads, without `force`),
            /// `invalid_request` / `project_invalid`, and `unavailable` / `project_operation` (v1
            /// `ProjectOperationError`, mapped to unavailable: a missing or non-directory folder, or the
            /// projects store could not be read or written). The codes are GOAT 2's choice; v1's MCP layer
            /// maps `ProjectOperationError` to `unavailable` and the other four to `invalid_request` (`apps/server/src/mcp/toolkits/project/handlers.ts:23-34`).
            /// The real host serves all four (P5-P, goat2 0b589a78fec). Two cases still answer
            /// `unavailable` / `not_available` through normal deduplication until P5-P's next slices: a
            /// `create_project` without `workspaceRoot` (v1 starts a title-only project in its managed
            /// projects folder) and a forced `delete_project` of a project that still has threads (the
            /// cascade through thread delete).
            /// A host whose `projects.json` could not be opened at start answers every project frame
            /// `unavailable` / `not_available` until it restarts; `project_operation` is a store failure
            /// after the store opened.
            #[serde(deserialize_with = "closed_create_project")]
            #[schemars(extend("additionalProperties" = false))]
            CreateProject {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                title: crate::ProjectText,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::ProjectText")]
                workspace_root: Option<crate::ProjectText>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                create_workspace_root_if_missing: Option<bool>,
                /// Absent or null: no default model.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional = nullable, as = "Option<crate::project_ops::ClosedModelSelection>")]
                #[schemars(with = "Option<crate::project_ops::ClosedModelSelection>")]
                default_model_selection: Option<ModelSelection>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "Vec<crate::project_ops::ClosedProjectScript>")]
                scripts: Option<Vec<crate::ProjectScript>>,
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
            /// Change a project (project settings; C5-15). The fields of [crate::ProjectUpdateInput] (v1
            /// `project.update`, tools.ts:108, `ProjectUpdatePayload` project.ts:203-222) laid flat and decoded by
            /// its decoder, with its nullability: an absent field stays as it is; `defaultModelSelection`,
            /// `projectIcon`, `faviconPath` and `defaultThreadEnvMode` take null to clear; the others are
            /// absent-only. `archived: false` brings an archived project back. Answered by `value.project`, the
            /// updated project, which then arrives on `subscribe_projects`. Refusals as `create_project`.
            #[serde(deserialize_with = "closed_update_project")]
            #[schemars(extend("additionalProperties" = false))]
            UpdateProject {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                project_id: crate::ProjectId,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::ProjectText")]
                title: Option<crate::ProjectText>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::ProjectText")]
                workspace_root: Option<crate::ProjectText>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(
                    optional,
                    as = "Option<Option<crate::project_ops::ClosedModelSelection>>"
                )]
                #[schemars(with = "Option<crate::project_ops::ClosedModelSelection>")]
                default_model_selection: Option<Option<ModelSelection>>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                auto_pull: Option<bool>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                repository_actions_enabled: Option<bool>,
                /// Only the known icon kinds (v1 `ProjectIconOverride`).
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "Option<crate::project_ops::ClosedProjectIcon>")]
                project_icon: Option<Option<crate::KnownProjectIcon>>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "Option<crate::ProjectText>")]
                favicon_path: Option<Option<crate::ProjectText>>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "Option<crate::card::ThreadEnvModeKnown>")]
                default_thread_env_mode: Option<Option<crate::card::ThreadEnvModeKnown>>,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "Vec<crate::project_ops::ClosedProjectScript>")]
                scripts: Option<Vec<crate::ProjectScript>>,
                /// The task folder's members ([crate::ProjectUpdateInput::member_roots]).
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "Vec<crate::TaskFolderMemberInput>")]
                member_roots: Option<Vec<crate::TaskFolderMemberInput>>,
                /// The project's secrets, references only ([crate::ProjectUpdateInput::secrets]); null removes them.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "Option<crate::ProjectSecrets>")]
                secrets: Option<Option<crate::ProjectSecrets>>,
                /// Pinned projects lead project pickers.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                pinned: Option<bool>,
                /// Archived projects leave pickers; threads and files are kept.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                archived: Option<bool>,
            },
            /// Delete a project (C5-15) with the rules of [crate::ProjectDeleteInput] (v1 `project.delete`,
            /// tools.ts:113-117): a project with threads needs `force: true`, which deletes its threads first
            /// (card subscribers receive `card_removed` for each); the repository directory stays. Answered by
            /// `value.project`, the deleted project (`deletedAt` set); `subscribe_projects` then no longer lists
            /// it. Refusals as `create_project`.
            #[serde(deserialize_with = "closed_delete_project")]
            #[schemars(extend("additionalProperties" = false))]
            DeleteProject {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                project_id: crate::ProjectId,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "bool")]
                force: Option<bool>,
            },
            /// Open a folder as a project (a folder dropped on the sidebar, `goat <dir>`; C5-15): GOAT 2's host
            /// step for v1's `open-workspace` activation (v1 `apps/web/src/components/sidebar/SidebarFolderDrop.tsx:60-86`
            /// -> `apps/web/src/hooks/useOpenLocalWorkspace.ts:25` -> `apps/web/src/desktopAppActivation.ts:57-91`;
            /// `goat <dir>` builds the same request in `apps/server/src/cli/app.ts:253-258` @ 916b5ccc1b2).
            ///
            /// v1's client looks the folder up among its projects (`findProjectByPath`,
            /// `packages/client-runtime/src/state/projects.ts:124-136`: whitespace and trailing separators
            /// trimmed, Windows drive and UNC paths compared without case) and creates a project when none has
            /// it. GOAT 2's host does it in one step, as v1's server `ProjectService.bootstrap` does
            /// (`ProjectService.ts:531-537`): the folder is normalized as `create_project` normalizes a root
            /// (`getByWorkspaceRoot`, `ProjectService.ts:392-410`: trimmed, a leading `~` expanded, made absolute,
            /// it must exist, symlinks resolved) and a project that is not deleted and names the same folder is
            /// answered with `created: false`. An archived one is unarchived first, as v1's open does
            /// (`useOpenLocalWorkspace.ts:80-86`). Otherwise a project is created with v1's values
            /// (`useOpenLocalWorkspace.ts:55-64`): the title is the folder's last path segment after trimming
            /// whitespace and trailing separators (`inferProjectTitleFromPath`, `projects.ts:149-157`; the
            /// whole path when it has none, as `/`), `createWorkspaceRootIfMissing` false, no default model,
            /// no scripts; it is answered with `created: true`. A missing folder is refused as `create_project`
            /// refuses it. Opening a thread in the project is the client's next step (v1
            /// `desktopAppActivation.ts:93-111`).
            ///
            /// Answered by `value.projectOpened`; a created or unarchived project then arrives on
            /// `subscribe_projects`. Refusals as `create_project`.
            #[serde(deserialize_with = "closed_open_project_folder")]
            #[schemars(extend("additionalProperties" = false))]
            OpenProjectFolder {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                workspace_root: crate::ProjectText,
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
            /// Subscribe to whole live host pressure, disk and admission snapshots on subscribe and change.
            /// This feed is never stored; unsubscribe ends it. A queued thread in waitingThreadIds shows
            /// "This Mac is busy" and the pressure reasons.
            #[serde(deserialize_with = "closed_subscribe_host_status")]
            #[schemars(extend("additionalProperties" = false))]
            SubscribeHostStatus {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                sub_id: String,
            },
            /// Change host settings; absent fields stay as they are. Answered by `command_result`.
            UpdateSettings {
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                req_id: String,
                #[serde(deserialize_with = "client_frame_id")]
                #[schemars(length(min = 1, max = 256))]
                client_request_id: String,
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                goat_bot_alerts: Option<crate::attention::GoatBotAlertsKnown>,
                /// Absent leaves cleanup settings unchanged.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "cleanup_patch_present"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::storage_cleanup::StorageCleanupSettingsPatch")]
                storage_cleanup: Option<crate::storage_cleanup::StorageCleanupSettingsPatch>,
                /// Null clears the override; absent leaves it unchanged.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "cleanup_patch_nullable"
                )]
                #[ts(optional)]
                #[schemars(with = "Option<crate::storage_cleanup::WorktreeCleanupPatch>")]
                worktree_cleanup: Option<Option<crate::storage_cleanup::WorktreeCleanupPatch>>,
                /// Replaces [crate::HostSettings::snooze_presets] (C5-32; at most
                /// [crate::limits::MAX_SNOOZE_PRESETS], known days only; `[]` empties the menu as in v1).
                /// Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::snooze::list::deserialize_input"
                )]
                #[ts(optional)]
                #[schemars(with = "Vec<crate::SnoozePresetInput>", length(max = 8))]
                snooze_presets: Option<Vec<crate::SnoozePresetInput>>,
                /// Sets [crate::HostSettings::snooze_limited_threads]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                snooze_limited_threads: Option<bool>,
                /// Sets [crate::HostSettings::auto_resume_limited_threads]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                auto_resume_limited_threads: Option<bool>,
                /// Sets [crate::HostSettings::keep_awake_while_agents_work] (C5-35). Absent leaves it; null is
                /// invalid. A person's setting: this frame is the only way to change it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                keep_awake_while_agents_work: Option<bool>,
                /// Sets [crate::HostSettings::lan_connections] (docs/design/pen-lan-off.md). Absent leaves it; null is
                /// invalid. A person's setting: this frame is the only way to change it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                lan_connections: Option<bool>,
                /// Sets [crate::HostSettings::direct_mode] (and `lanConnections` with it: true only for lan). Absent leaves
                /// it; null is invalid. Wins over `lanConnections` in the same frame. A person's setting: this frame is the
                /// only way to change it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::DirectMode")]
                direct_mode: Option<crate::DirectMode>,
                /// Sets [crate::HostSettings::pen_impl] (Labs: the Pen implementation; Phase 4a-1). Absent leaves it;
                /// null is invalid. A person's setting: this frame from the local UI is the only way to change it, and
                /// it takes effect at the host's next start.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::PenImplChoice")]
                pen_impl: Option<crate::PenImplChoice>,
                /// Sets [crate::HostSettings::automatic_runtime_updates]. Absent leaves it; null is invalid.
                /// A person's setting: this frame is the only way to change it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                automatic_runtime_updates: Option<bool>,
                /// Sets [crate::HostSettings::automatic_server_updates]. Absent leaves it; null is invalid.
                /// A person's setting: this frame is the only way to change it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                automatic_server_updates: Option<bool>,
                /// Sets [crate::HostSettings::computer_use_enabled]. Absent leaves it; null is invalid.
                /// A person's setting: when false, computer use fails closed on the host.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                computer_use_enabled: Option<bool>,
                /// Sets [crate::HostSettings::enable_computer_screen_capture]. Absent leaves it; null
                /// is invalid. A person's setting: when false, computer use never captures pixels.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                enable_computer_screen_capture: Option<bool>,
                /// Sets [crate::HostSettings::cua_strict_input_guards]. Absent leaves it; null is invalid.
                /// A person's setting (`DF-411`): controls whether strict input guards restrict agents.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                cua_strict_input_guards: Option<bool>,
                /// Sets [crate::HostSettings::final_confirm]. Absent leaves it; null is invalid.
                /// A person's setting: controls whether normal threads ask before external actions.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                final_confirm: Option<bool>,
                /// Sets [crate::HostSettings::prompt_suggestions]. Absent leaves it; null is invalid.
                /// A person's setting: whether the composer offers a predicted next prompt.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                prompt_suggestions: Option<bool>,
                /// Sets [crate::HostSettings::default_execution_machine]: `"last"`, `"hub"` or a
                /// machine node id. Absent leaves it; null or any other value refuses the update.
                /// A person's setting (#6216).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::execution_machine::setting::deserialize_present"
                )]
                #[ts(optional)]
                #[schemars(with = "String", length(min = 1, max = 256))]
                default_execution_machine: Option<String>,
                /// Sets [crate::HostSettings::enable_agent_browser_access]. Absent leaves it; null is
                /// invalid. A person's setting: when false, agents cannot use browser tabs.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                enable_agent_browser_access: Option<bool>,
                /// Replaces [crate::HostSettings::blocked_browser_hosts] (whole list). Absent leaves it; null or an
                /// entry that is not a host name refuses the update. A person's setting.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::blocked_browser_hosts::deserialize_present"
                )]
                #[ts(optional)]
                #[schemars(with = "Vec<String>")]
                blocked_browser_hosts: Option<Vec<String>>,
                /// Sets [crate::HostSettings::show_agent_cursor]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                show_agent_cursor: Option<bool>,
                /// Sets [crate::HostSettings::cursor_name_label]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::settings::CursorNameLabel")]
                cursor_name_label: Option<crate::settings::CursorNameLabel>,
                /// Sets [crate::HostSettings::cursor_window_border]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                cursor_window_border: Option<bool>,
                /// Sets [crate::HostSettings::memory_enabled]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                memory_enabled: Option<bool>,
                /// Sets [crate::HostSettings::memory_sync_enabled]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                memory_sync_enabled: Option<bool>,
                /// Sets [crate::HostSettings::memory_episodic_retention]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::memory::MemoryEpisodicRetention")]
                memory_episodic_retention: Option<crate::memory::MemoryEpisodicRetention>,
                /// Sets [crate::HostSettings::memory_dream_enabled]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                memory_dream_enabled: Option<bool>,
                /// Sets [crate::HostSettings::memory_dream_require_l1_approval]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                memory_dream_require_l1_approval: Option<bool>,
                /// Sets [crate::HostSettings::memory_dream_model]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional, as = "Option<crate::memory::MemoryDreamModelConfig>")]
                #[schemars(with = "crate::memory::MemoryDreamModelConfig")]
                memory_dream_model: Option<Box<crate::memory::MemoryDreamModelConfig>>,
                /// Sets [crate::HostSettings::memory_dream_authorized_providers]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::settings::dream_authorized_providers::deserialize_present_boxed"
                )]
                #[ts(as = "Option<Vec<String>>", optional)]
                #[schemars(with = "Vec<String>")]
                memory_dream_authorized_providers: Option<Box<Vec<String>>>,
                /// Sets [crate::HostSettings::memory_semantic_enabled]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                memory_semantic_enabled: Option<bool>,
                /// Sets [crate::HostSettings::automatic_git_fetch_interval] (milliseconds; 0 = off).
                /// Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::settings::automatic_git_fetch_interval::deserialize_present"
                )]
                #[ts(optional)]
                #[schemars(with = "u32", range(max = 86_400_000))]
                automatic_git_fetch_interval: Option<u32>,
                /// Sets [crate::HostSettings::sidebar_auto_settle_on_merge]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                sidebar_auto_settle_on_merge: Option<bool>,
                /// Sets [crate::HostSettings::sidebar_auto_settle_keep_pull_requests]. Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                sidebar_auto_settle_keep_pull_requests: Option<bool>,
                /// Sets [crate::HostSettings::new_worktrees_start_from_origin]. Absent leaves it as it is;
                /// null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                new_worktrees_start_from_origin: Option<bool>,
                /// Sets [crate::HostSettings::text_generation_model_selection]. Absent leaves it; null is
                /// invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::ModelSelection")]
                text_generation_model_selection: Option<crate::ModelSelection>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::SourceControlWritingStyle")]
                source_control_writing_style: Option<crate::SourceControlWritingStyle>,
                /// Replaces the host-to-login GitHub account choices; an empty map clears them.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "std::collections::BTreeMap<String, String>")]
                github_account_choices: Option<std::collections::BTreeMap<String, String>>,
                /// Atomically set or clear one host's GitHub account choice.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "std::collections::BTreeMap<String, Option<String>>")]
                github_account_choice_patch: Option<std::collections::BTreeMap<String, Option<String>>>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::settings::source_control_instructions::deserialize_present"
                )]
                #[ts(optional)]
                #[schemars(with = "String")]
                source_control_custom_instructions: Option<String>,
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                follow_change_request_templates: Option<bool>,
                /// Sets [crate::HostSettings::thread_title_instructions] (trimmed, bounded the same way; ""
                /// clears it). Absent leaves it; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::settings::title_instructions::deserialize_present"
                )]
                #[ts(optional)]
                #[schemars(with = "String", length(max = 4096))]
                thread_title_instructions: Option<String>,
                /// Sets [crate::HostSettings::disabled_global_skills]. Absent leaves it as it is; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "Vec<String>")]
                disabled_global_skills: Option<Vec<String>>,
                /// Sets [crate::HostSettings::agent_tool_listing]. Absent leaves it as it is; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::skills_mcp::AgentToolListing")]
                agent_tool_listing: Option<crate::skills_mcp::AgentToolListing>,
                /// Sets [crate::HostSettings::enable_agent_theme_writes]. Absent leaves it as it is; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                enable_agent_theme_writes: Option<bool>,
                /// Sets [crate::HostSettings::mcp_lazy_start_servers]. Absent leaves it as it is; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "Vec<String>")]
                mcp_lazy_start_servers: Option<Vec<String>>,
                /// Sets [crate::HostSettings::mcp_eager_servers]. Absent leaves it as it is; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "Vec<String>")]
                mcp_eager_servers: Option<Vec<String>>,
                /// Sets [crate::HostSettings::disabled_built_in_skills]. Absent leaves it as it is; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "Vec<String>")]
                disabled_built_in_skills: Option<Vec<String>>,
                /// Sets [crate::HostSettings::provider_order] (goat-si/goat#4257): at most
                /// [crate::MAX_PROVIDER_ORDER] provider instance ids, each listed once; `[]` returns to the
                /// built-in order. Absent leaves it; null is invalid. A person's setting: this frame is the
                /// only way to change it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::settings::provider_order::deserialize_present"
                )]
                #[ts(optional)]
                #[schemars(with = "Vec<String>", length(max = 128))]
                provider_order: Option<Vec<String>>,
                /// Stars and unstars models in [crate::HostSettings::model_favorites] (goat-si/goat#6330;
                /// v1 `setModelFavorites`), applied in order: at most [crate::MAX_MODEL_FAVORITES] changes,
                /// each naming a valid provider instance id and model id. Absent leaves the list; null is
                /// invalid. A person's setting; a paired phone may send it alone with `settings:write`.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::settings::model_favorites::deserialize_present"
                )]
                #[ts(optional)]
                #[schemars(with = "Vec<crate::ModelFavoriteChange>", length(max = 256))]
                set_model_favorites: Option<Vec<crate::ModelFavoriteChange>>,
                /// Changes [crate::HostSettings::remote_live_access] for the surfaces it names; absent
                /// leaves it, null and an empty object are invalid. A person's setting: never built by
                /// the agent surface.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::RemoteLiveAccessPatch")]
                remote_live_access: Option<crate::RemoteLiveAccessPatch>,
                /// Replace the pull request watch policy; absent leaves it unchanged.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::PullRequestWatchPolicy")]
                pull_request_watch_policy: Option<crate::PullRequestWatchPolicy>,
                /// Sets [crate::HostSettings::notifications]. Absent leaves it unchanged; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::HostNotificationSettings")]
                notifications: Option<crate::HostNotificationSettings>,
                /// Sets [crate::HostSettings::proactive_bot]. Absent leaves it unchanged; null is invalid.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::ProactiveBotSettings")]
                proactive_bot: Option<Box<crate::ProactiveBotSettings>>,
                /// Replaces [crate::HostSettings::allowed_model_providers] (whole list; empty clears).
                /// Absent leaves it unchanged; null or invalid entries are refused.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::allowed_model_providers::deserialize_present_boxed"
                )]
                #[ts(optional)]
                #[schemars(with = "Vec<String>", length(max = 128))]
                allowed_model_providers: Option<Box<Vec<String>>>,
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
            /// Fire-and-forget client surface presence heartbeat used by the host presence registry
            /// and held-event escalation policy. Paired phone sockets are forced to `Mobile` on the host.
            SetClientPresence {
                /// Monotonic sequence number per connection (`seq < last` dropped, `seq == last` refreshes TTL).
                #[ts(type = "number")]
                seq: u64,
                /// Surface kind reported by the client (host overrides to `Mobile` on phone sockets).
                device_kind: crate::ClientSurfaceKind,
                /// Whether the window/app currently holds focus.
                focused: bool,
                /// Whether the window/app is currently visible (not minimized/backgrounded).
                visible: bool,
                /// Current top-level UI mode (for example `"threads"`, `"inbox"`, `"bots"`, `"settings"`).
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                mode: Option<String>,
                /// Thread ids currently displayed on screen on this connection (capped on the host).
                #[serde(default, skip_serializing_if = "Vec::is_empty")]
                #[ts(as = "Option<Vec<String>>", optional)]
                active_thread_ids: Vec<String>,
                /// Currently selected inbox request id on this connection, if any.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                selected_inbox_request_id: Option<String>,
                /// Whether voice capture is active on this connection.
                #[serde(default)]
                voice_active: bool,
                /// Whether OS banners are deliverable on this connection (permission granted and enabled).
                #[serde(default)]
                banners_deliverable: bool,
            },
            /// Create or update an external MCP server (W4-3). Secret `env`/`headers` values are write-only,
            /// persisted in `FileSecretStore` only, digested in the command dedupe cache, and never stored in
            /// `settings.json` or echoed on `HostFrame::Settings`. This host only: its command, arguments,
        }
    };
}
