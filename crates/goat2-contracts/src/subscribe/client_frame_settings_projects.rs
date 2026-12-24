//! `ClientFrame` variants, part 2 of 10: usage, client settings, keybindings, projects and host status. Each part appends its variants and passes
//! them on; the last part calls `client_frame_enum!` in `subscribe.rs`, which declares the enum.

macro_rules! client_frame_settings_projects {
    ($($variants:tt)*) => {
        client_frame_host_settings! {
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
                /// Layout slots the person set: the keys sent replace those slots, the others stay, and an
                /// empty `sidebarRowSlots` goes back to the default row. Opens no review. Local UI only, sent only
                /// when `host_status.themeStudio` is true.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                #[schemars(with = "crate::AppearanceLayoutSlots")]
                layout: Option<crate::AppearanceLayoutSlots>,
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
        }
    };
}
