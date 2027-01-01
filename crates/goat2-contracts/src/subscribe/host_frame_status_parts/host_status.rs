//! HostFrame::HostStatus variant, split from host_frame_status.rs.

macro_rules! host_frame_status_core {
    ($($variants:tt)*) => {
        host_frame_status_phones_alerts! {
            $($variants)*
            /// Whole, live, non-persisted host status snapshot.
            HostStatus {
                sub_id: String,
                /// The frame contract level this host serves ([crate::HOST_CONTRACTS_VERSION]); omitted by a host
                /// before it (and when 0), which clients read as 0.
                #[serde(default, skip_serializing_if = "crate::serde_util::is_zero_u32")]
                #[ts(optional, as = "Option<u32>")]
                contracts_version: u32,
                /// True when the selected source-control text generator is ready.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                git_text_generation: bool,
                pressure: crate::HostPressure,
                disk: crate::HostDiskPressure,
                admission: crate::HostAdmission,
                /// Folders whose disk checks do not answer in time (P0 2026-12-05), oldest first, at most 32;
                /// absent when none. Each carries the host's hint (on macOS: a privacy prompt to answer or
                /// Full Disk Access to grant).
                #[serde(default, skip_serializing_if = "Vec::is_empty")]
                #[ts(optional, as = "Option<Vec<crate::HostFolderNotResponding>>")]
                #[schemars(length(max = 32))]
                folders_not_responding: Vec<crate::HostFolderNotResponding>,
                /// Present when this host serves phones (R-D): R-E's pairing controls stay Planned without it. Absent-only.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::PhoneCapacity")]
                phones: Option<crate::PhoneCapacity>,
                /// This host accepts thread and machine scope on workspace file frames.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                workspace_files_thread_scope: bool,
                /// This host routes remote-thread Files, terminal and Git/Version Control frames to the
                /// thread's owning machine over authenticated peer links.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_panels: bool,
                /// This host forwards `mark_read` naming another machine to that machine (a host before this
                /// field ignores `machine` and would mark a same-id local thread). Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_mark_read: bool,
                /// This host takes mark_read_many, for its own threads and for another machine's. A client sends
                /// single mark_read to a host without this field. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                mark_read_many: bool,
                /// This host takes `attended` on mark_read and mark_read_many. A client leaves the member out for a host
                /// without this field. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                read_attended: bool,
                /// This host forwards the thread commands that name another machine (change_thread, queue edits,
                /// retry_thread, stop_agents, rename/title, settle/snooze/pin, get_turn_item, revert_checkpoint)
                /// to that machine. A host before this field ignores `machine` on the open frames and would act
                /// on a same-id local thread, so clients send `machine` only when this is true. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_thread_commands: bool,
                /// This host runs the bot model policy ([crate::BOT_MODEL_POLICY_CAPABILITY]): approved
                /// fallbacks, `send_input.modelOverride`, structured model refusals and
                /// `run.accepted.actualExecution`. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                bot_model_policy: bool,
                /// This host runs bot chat tabs (#4246): `bot_chat_tab` and [crate::BotProfile::chat_tabs].
                /// Clients show a bot's tab bar only when this is true. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                bot_chat_tabs: bool,
                /// This host takes `send_input.quotedMessage` and `rewind_branch.editedInputId`
                /// ([crate::QUOTED_REPLY_CAPABILITY]). Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                quoted_reply: bool,
                /// Changes when the remote Hub publishes bot profiles. Re-read its roster
                /// without changing the active Pool owner or merging remote bots into local ones.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                remote_bot_revision: Option<u32>,
                /// This host forwards `delete_thread` and `archive_thread` naming another machine to that
                /// machine (a host before this field refuses the `machine` field). Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_delete_archive: bool,
                /// Local chats can include additional workspace folders for Codex and Claude.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                multi_folder_threads: bool,
                /// This host forwards a side chat start (`start_thread` with `sideChatOf` and `machine`) and
                /// `fork_thread` with `machine` to the machine that owns the thread, which creates the side
                /// chat or fork there. A host before this field refuses both. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_side_chat_fork: bool,
                /// This host answers `checkpoint_restore` (dry-run plan and apply) and `checkpoint_redo`
                /// for its own threads (part 2-02 §3.1-3.2). Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                checkpoint_restore_plan: bool,
                /// This host forwards `reorder_pinned_thread` and `stop_held_turn` naming another machine to
                /// that machine (a host before this field refuses the `machine` field). Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_more_thread_commands: bool,
                /// This host forwards workspace status, restore, change and handoff to the thread's machine.
                /// Omitted when false; older hosts refuse the machine field.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_thread_workspace: bool,
                /// This host forwards thread-targeted worktree removal to its owning machine.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_remove_worktree: bool,
                /// This host forwards `approve_worktree_script` naming another machine to that machine
                /// (`ui_thread_control.worktree_scripts/1`), which approves the shown setup script or Git
                /// hook for an owner-trusted peer. Omitted when false; older hosts refuse the machine field.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_worktree_scripts: bool,
                /// This host forwards `rewind_branch`, `switch_branch`, `checkpoint_restore` and `checkpoint_redo` naming
                /// another machine to that machine (`ui_thread_control.branch/1`). Omitted when false; an older
                /// host refuses the machine, so a client never sends these frames for a remote thread.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_conversation_branching: bool,
                /// This host accepts `background` on `run_storage_cleanup` and `respond_worktree_cleanup_preview` and
                /// sends `storage_cleanup_run` frames (lane WC). Omitted when false; older hosts refuse the field.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                storage_cleanup_background: bool,
                /// This host forwards merge back and memory receipt requests to the thread owner.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_merge_and_receipts: bool,
                /// True when this host's `delete_thread` keeps a 7-day recovery receipt (Recently deleted),
                /// false when it deletes permanently (`GOAT2_SOFT_DELETE_RECEIPTS=0`), so delete dialogs say
                /// which before they ask. Absent from a host before this field (it soft-deletes by default).
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "bool")]
                soft_delete_receipts: Option<bool>,
                /// Routes `subscribe_settings`, `subscribe_providers`, `update_settings`, `set_provider_instance`,
                /// `delete_provider_instance` and `refresh_providers` with a `machine` to that Pen peer. Omitted when
                /// false (older hosts drop unknown `machine` fields and would apply writes locally).
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_settings: bool,
                /// This host also routes machine-targeted `provider_install_start`,
                /// `provider_install_cancel` and `provider_auth_logout` to the named Pen peer. Clients send
                /// those frames with `machine` only when this is true: an older host drops the unknown
                /// `machine` and would install or sign out on itself. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_provider_setup: bool,
                /// This host runs a machine-targeted sign-in or ACP registry step (`provider_auth_start`,
                /// `provider_auth_respond`, `provider_auth_cancel`, `accept_acp_registry_url_auth`,
                /// `search_acp_registry`, `prepare_acp_registry_agent` with `machine`) on the named Pen peer,
                /// which runs it with its own CLI and credential store. Clients send `machine` on those
                /// frames only when this is true. Omitted when false (older hosts drop unknown `machine`
                /// fields and would run them locally).
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_provider_flows: bool,
                /// This host takes `open_secret_intake` and `answer_secret_envelope`.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                secret_intake: bool,
                /// This host takes `remote_vault`.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_vault: bool,
                /// This host takes `machine_check` from its paired phones and shows the digits in its window.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                machine_check: bool,
                /// This host takes `secret_providers`, also with `machine`.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                secret_providers: bool,
                /// This host keeps local servers for projects and takes the `project_server_*` commands.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                project_servers: bool,
                /// This host also routes machine-targeted `subscribe_storage_cleanup` and
                /// `run_storage_cleanup` to the named Pen peer (Settings > Storage for another machine).
                /// Clients send those frames with `machine` only when this is true: an older host drops
                /// the unknown `machine` and would clean itself. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_storage: bool,
                /// This host also routes machine-targeted Source Control frames (`forge_providers` without
                /// `threadId` or `cwd`, `forge_github_app`) to the named Pen peer (Settings > Source Control for
                /// another machine: its git and forge CLIs and its GitHub App sign-in). Clients send
                /// `machine` on them only when this is true. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_source_control: bool,
                /// This host also routes machine-targeted `computer_use_permissions` to the named Pen peer
                /// (Settings > Computer use for another machine: its permissions, helper and readiness).
                /// Clients send `machine` on it only when this is true. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_computer_use: bool,
                /// This host also routes `device_settings` with `machine` to the named Pen peer (Settings >
                /// Devices for another machine). Clients send it only when this is true. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_devices: bool,
                /// This host also routes the memory frames (`subscribe_memory` and the memory commands) with
                /// `machine` to the named Pen peer (Settings > Memory for another machine: its files, history,
                /// search, dreams and maintenance). Clients send `machine` on them only when this is true.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_memory: bool,
                /// This host also routes the bot frames (`list_bots`, `create_bot`, `update_bot`, `archive_bot`,
                /// `restore_bot`, `delete_bot`) and `slack_channel` with `machine` to the named Pen peer
                /// (Settings > Bots & Channels for another machine). Clients send `machine` only when this is true.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_bots: bool,
                /// This host also routes the routine frames (list, create, update, delete, run, the pre-check test and
                /// a webhook routine's requests, test and replay) with `machine` to the named Pen peer (Routines on
                /// another computer). Clients send `machine` on them only when this is true.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_routines: bool,
                /// This host stores `settings.defaultExecutionMachine` and `BotProfile.defaultWorkMachineId`
                /// (#6216): `update_settings` and `update_bot` apply those fields. Clients show those
                /// controls only for a host that says so; an older host ignores the fields.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                execution_machine_defaults: bool,
                /// This host also routes `list_secrets`, `create_secret`, `rotate_secret` and `revoke_secret` with
                /// `machine` to the named Pen peer (Settings > Security & System > Secrets for another machine).
                /// Clients send `machine` only when this is true.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_secrets: bool,
                /// This connection may send create_vault_item and change_vault_password: the window of this computer, or a
                /// paired phone of the owner with settings:write. Only the window may send save_vault_login and
                /// check_vault_login too.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                vault_items: bool,
                /// This host also routes `fleet_routing` with `machine` to the named Pen peer (Fleet > Routing's
                /// Remote MCP Connect for another machine). Clients send it only when this is true.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_fleet_routing: bool,
                /// This host answers `query_usage` with `machine` (another Pen-linked machine's CLI token and
                /// cost ledger, read over Pen 2) or `fleet: true` (every reachable machine's ledger merged),
                /// with `value.usageLedgerScope` naming the machines the answer covers. Clients send
                /// `machine` or `fleet` only when this is true: an older host drops both and would answer
                /// with its own ledger. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_usage_ledger: bool,
                /// This host also routes machine-targeted Skills & MCP frames (`rescan_global_skills` without
                /// `threadId`, `remove_global_skill`, `patch_mcp_server`, `remove_mcp_server`) to the named Pen peer.
                /// Clients send those frames with `machine` only when this is true: an older host drops the unknown
                /// `machine` and would act on itself. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_skills_mcp: bool,
                /// This host adds and changes MCP servers on another Pen-linked machine:
                /// `upsert_mcp_server` with `machine` (command, arguments, URL and secret values) goes to
                /// the named peer, which stores it; replies and feeds show secrets only as set or not set.
                /// Clients send `machine` on it only when this is true. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_mcp_edit: bool,
                /// This host keeps this machine's custom keyboard shortcuts (`keybindings_get`, `keybindings_save`,
                /// `keybindings_updated`; Settings > Shortcuts saves to `<dataDir>/keybindings.json`). Clients send
                /// those frames only when this is true. Omitted when false, as a host before this field sends.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                keybindings: bool,
                /// This host keeps this machine's appearance settings (`read_appearance`, `update_appearance`,
                /// `appearance_updated`). Sent to local UI connections only; omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                appearance_sync: bool,
                /// This host knows layout slots, theme history and the agent theme review. On a phone connection the
                /// phone may also read the appearance (`orchestration:read`), receive `appearance_updated` and answer a
                /// review (`settings:write`, `themeAction` only). Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                appearance_review: bool,
                /// This host takes `update_appearance.layout` and serves `/api/appearance/themes/*`. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                theme_studio: bool,
                /// This host accepts `measure_storage`. Omitted on older hosts.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                storage_measure: bool,
                /// This host accepts `compact_storage` (Settings > Storage > Compact storage).
                /// Omitted on older hosts.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                storage_compact: bool,
                /// This host sends a person's answer to a secret request of a thread on another machine
                /// (`answer_secret_request` with `machine`) to that machine, over the direct peer link and never into
                /// a cache or log. Clients send `machine` on it only when this is true. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_secret_answers: bool,
                /// This host takes a typed answer to a durable decision: `resolve_request` with outcome
                /// `answered`, `text` and no `optionId` on a `decision` request, and `decision.answer`
                /// with `text`. Clients offer the answer box on a decision only when this is true (a host
                /// before it refuses that outcome). Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                decision_free_text: bool,
                /// The push budget ([crate::PUSH_CAPABILITY]: `set_push`, `subscribe_cards.options`). Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                push: bool,
                /// [crate::LAUNCH_PAGES_CAPABILITY]: `projectPage.initial.launchChildren`. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                launch_pages: bool,
                /// [crate::CROSS_MACHINE_LAUNCH_PAGES_CAPABILITY]: `crossMachineLaunchChildren`. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                cross_machine_launch_pages: bool,
                /// [crate::DESCENDANT_PAGES_CAPABILITY]: `projectPage.initial.foldDescendants`. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                descendant_pages: bool,
                /// [crate::ZERO_IDLE_BOOTSTRAP_CAPABILITY]: `projectPage.initial.zeroIdleChildren`. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                zero_idle_bootstrap: bool,
                /// [crate::FLEET_THREAD_PAGES_CAPABILITY]: `projectPage.list`. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                fleet_thread_pages: bool,
                /// [crate::ARCHIVED_PAGES_CAPABILITY]: `projectPage.archived`. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                archived_pages: bool,
                /// This host serves images, files and pages of a thread on another machine
                /// (`create_asset_url` / `workspace_asset_url` with `machine`): that machine mints the URL and
                /// this host streams its bytes over the direct peer link. Clients send `machine` on them only
                /// when this is true. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_assets: bool,
                /// This host reads the skills of a thread on another machine from that machine
                /// (`rescan_global_skills` with `threadId` and `machine`) for the composer's `$` menu.
                /// Clients send `machine` on it only when this is true. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_skills: bool,
                /// This host reads another machine's project list, scripts included (`subscribe_projects` with
                /// `machine`, peer capability `ui_remote_panels.projects/1`), for the project scripts of a thread on
                /// that machine. Clients send `machine` on it only when this is true: an older host refuses the
                /// unknown field as `bad_frame`, so the client says to update it instead. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_projects: bool,
                /// This host marks the turns a checkpoint file restore undid (`TurnCheckpoint.reverted` in
                /// `vcs_diff` turns), so the UI reads them from the host instead of browser storage. Omitted
                /// when false, as a host before this field sends.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                checkpoint_revert_markers: bool,
                /// This host relays the live preview frames of a thread on another machine
                /// (`subscribe_preview_frames` with `machine`). Clients send `machine` on it only when
                /// this is true. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_preview: bool,
                /// This host serves `subscribe_fleet_usage` (lane goat2_p6_fleet_usage): every machine's
                /// provider limits, with account keys on them. Clients show the fleet view only then.
                /// Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                fleet_usage: bool,
                /// True when this host can keep the machine awake while agents work (C5-35; v1 environment
                /// capability `keepAwakeWhileAgentsWork`, environment.ts:255, true on macOS, Linux and
                /// Windows, KeepAwake.ts:27 @916b5ccc1b2). The UI shows the setting only then. Omitted when
                /// false, which is also what a host before this field sends.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                keep_awake_while_agents_work: bool,
                /// This host's durable artifact store is open (capability [crate::ARTIFACTS_CAPABILITY],
                /// GOAT Artifacts P1-B): it serves `subscribe_artifacts` and the `artifact.*` agent tools.
                /// Omitted when false, which is also what a host before this field sends.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                artifacts: bool,
                /// Whether artifact commands can be forwarded to another machine.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_artifacts: bool,
                /// This host serves the artifact library: `artifact_query`, `artifact_facets`,
                /// `artifact_previews`, `artifact_set_archived`, `artifact_set_purpose` and
                /// `artifact_mark_opened`. Omitted when false, which is also what a host before it sends.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                artifact_library: bool,
                /// This host forwards those frames to the machine they name. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_artifact_library: bool,
                /// This window may share artifacts of this machine by link (`artifact_share`). Omitted when
                /// false: a phone, the hosted web and a host before it.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                artifact_shares: bool,
                /// This host takes `ai` in the capabilities of `artifact_render_open`. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                artifact_ai: bool,
                /// This host keeps thread groups and serves `subscribe_thread_groups`, `orchestration_change` and the
                /// `thread_group.*` and `thread.force_stop` agent tools (capability
                /// [crate::THREAD_GROUPS_CAPABILITY]). Omitted when false, which is also what a host before it sends.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                thread_groups: bool,
                /// This host keeps external jobs and serves `subscribe_external_jobs` and the `external_job_*` frames
                /// (capability [crate::EXTERNAL_JOBS_CAPABILITY]). Omitted when false, which is also what a host
                /// before it sends.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                external_jobs: bool,
                /// This host serves `codex_hooks` (`list` and `update`) for Codex hook approval and management.
                /// Omitted when false, which is also what a host before this field sends.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                codex_hooks: bool,
                /// This host serves the thread board frames (capability [crate::BOARD_WS_CAPABILITY]:
                /// `subscribe_board`, `unsubscribe_board`, `board_action`, `board_update`). Omitted when
                /// false, which is also what a host before this field sends.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                board_ws: bool,
                /// This host lets a paired owner phone create, edit and delete scheduled tasks and
                /// rotate a webhook routine's token (`create_scheduled_task`, `update_scheduled_task`
                /// beyond `enabled`, `delete_scheduled_task`, `rotate_scheduled_task_webhook_token`
                /// with `orchestration:operate` and `settings:write`). Phones offer those controls only
                /// when this is true. Omitted when false, which is also what a host before it sends.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                mobile_routine_crud: bool,
                /// This host accepts v2 board subscriptions with channel updates.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                board_ws_v2: bool,
                /// The person may resolve a board's Needs-you item with `board_action` `ack`
                /// (capability [crate::BOARD_RESOLVE_CAPABILITY]); a board read by the person carries
                /// `resolvedReceipts`. Omitted when false, which is also what a host before this field sends.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                board_resolve: bool,
                /// This host also routes the board frames (`subscribe_board`, `unsubscribe_board`, `board_action`)
                /// with `machine` to the named Pen peer, so a thread on another machine shows its board here, and
                /// relays that peer's `board_update` frames with the same `machine`. Clients send `machine` on them
                /// only when this is true. Omitted when false, which is also what a host before this field sends.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_board: bool,
                /// Connections on this network (docs/design/pen-lan-off.md). Omitted by a host that does not drive Pen's
                /// switch, as a host before this field sends; the UI shows the switch only when present.
                #[serde(default, skip_serializing_if = "Option::is_none")]
                #[ts(optional)]
                lan_connections: Option<crate::LanConnectionsStatus>,
                /// True when this host runs the real computer-use engine.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                computer_use_apps: bool,
                /// True when this host answers zero-prompt `list_desktop_apps` for the `@` picker. Omitted
                /// when false, as a host before this field sends.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                desktop_apps: bool,
                /// True when this host answers `computer_use_permissions` (C5-38; P3-U sets it where the
                /// computer-use driver can report its grants, macOS first). The UI shows Settings >
                /// Permissions' live grants only then. Omitted when false, as a host before this field sends.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                computer_use_permissions: bool,
                /// True when this host implements the permission guide relay. Absent when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                computer_use_permission_guide: bool,
                /// True when this host serves the screen relay to the desktop (P3-S; GOAT2_SCREEN_RELAY on
                /// and relay protocol 2). The desktop attaches only when this is true. Omitted when false,
                /// as a host before this field sends.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                screen_relay: bool,
                /// True when this host updates capabilities in place on a repeated `desktop_screen_attach`
                /// from the same connection and epoch (including `tabs_unavailable`) without detaching live
                /// tabs, pending calls or permission guides (#7090). Omitted when false; desktop sends
                /// capability updates only when this is true so older hosts never detach destructively.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                screen_relay_cap_update: bool,
                /// The relay accepts redacted browser-owner metadata on tab events.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                screen_relay_owner_metadata: bool,
                /// The relay accepts a diagnostic on a refused tab request. Omitted when false; a desktop
                /// sends one only when this is true, since an older host refuses the whole reply.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                screen_relay_refusal_diagnostic: bool,
                /// True while a desktop adapter is attached to this host's screen relay, so screen cells
                /// can drive its tabs (P3-S). Meaningful only together with `screenRelay`: the host sends
                /// it only when both hold, and a client ignores it without `screenRelay`. Omitted when
                /// false (no desktop attached, or the relay off), as a host before this field sends; tab
                /// calls then answer browser_unavailable with a next step.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                screen_relay_ready: bool,
                /// True when this host serves forge / PR and Git commit/push actions (P3-G; PART1.md
                /// split-feature switch). Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                forge: bool,
                /// True when this host serves live VCS status/branch subscriptions (`subscribe_vcs_status`,
                /// `subscribe_vcs_branch`) and explicit isolated upstream refresh (`vcs_refresh_upstream`).
                /// Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                vcs_live_status: bool,
                /// True when this host supports host-side unlink tombstones, `watch_thread_pull_request`,
                /// `subscribe_pull_request_refreshes`, and card PR/watch state projection. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                thread_pr_tracking: bool,
                /// This host supports fast-forward Git pulls.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                git_pull: bool,
                /// True when this host serves metadata-only managed secrets WS commands (`list_secrets`,
                /// `create_secret`, `rotate_secret`, `revoke_secret`). Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                secrets: bool,
                /// True when this host serves the `slack_channel` command (Slack settings and the Socket
                /// Mode bridge). Omitted when false; Settings > Channels then says Slack is unavailable.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                slack_channel: bool,
                /// True when this host serves the unified `bot_channel` command (Slack, Discord, and
                /// Telegram onboarding, bindings, and routing). Omitted when false (Cycle 2 default-off gate).
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                bot_channels: bool,
                /// True when this host serves the loopback sidecar slot ops of `bot_channel`
                /// (`list_sidecar_slots`, `upsert_sidecar_slot`, `reconnect_sidecar_slot`,
                /// `stop_and_restart_sidecar_slot`, `remove_sidecar_slot`). Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                sidecars: bool,
                /// True when this host resolves remote `@thread` composer context records
                /// (`ComposerContextRecord::Thread.machine`) through cross-host peer reads. Omitted when
                /// false, as a host before this field sends.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                remote_thread_context: bool,
                /// True when this host's bot work watchdog runs (`GOAT2_BOT_WATCHDOG`): a bot's worker quiet
                /// for 20 minutes is told on the bot's thread (`user.notified` `stall`) and `work_stall_wait`
                /// is answered. The Stop/Wait line shows only then. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                bot_stall_alerts: bool,
                /// True when run-fenced Stop on a watchdog notice is available.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                bot_stall_stop: bool,
                /// True when this host keeps the bot work ledger (`GOAT2_BOT_WATCHDOG`) and serves its rows
                /// (`list_bot_work`, `bot_work_changed`). Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                bot_work_ledger: bool,
                /// True when this host answers `ssh_hosts_list`, `ssh_connect` and `ssh_forget` (Add a machine over SSH).
                /// The UI draws Add a machine only then. Omitted when false, as a host before this field sends.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                ssh_connect: bool,
                /// This host supports listing and resolving bot proposals.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                bot_proposals: bool,
                /// True when this host answers `tailnet_peers_list` (this tailnet's machines not in this fleet yet). Omitted
                /// when false, as a host before this field sends.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                tailnet_peers: bool,
                /// True when this host answers `code_join_start`, `code_join_finish` and `code_join_answer` (Pen v1.10
                /// code join). Omitted when false, as a host before this field sends.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                code_join: bool,
                /// True when this host answers `machine_invite_create` and `machine_join_invite` (Pen 2 desktop-to-desktop
                /// invite token pairing). Omitted when false, as a host before this field sends.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                machine_invite: bool,
                /// Machines waiting to join this fleet through this machine with a code (the Home's dock, J4), soonest to
                /// expire first; at most 4. Omitted when none.
                #[serde(
                    default,
                    skip_serializing_if = "Vec::is_empty",
                    deserialize_with = "crate::code_join::code_joins"
                )]
                #[ts(optional, as = "Option<Vec<crate::CodeJoinRequest>>")]
                #[schemars(length(max = 4))]
                code_joins: Vec<crate::CodeJoinRequest>,
                /// Machines signed into the same GOAT account waiting for approval on this locked Pen 2 mesh.
                /// Local desktop UI only (stripped for non-local/phone subscribers). Omitted when none.
                #[serde(
                    default,
                    skip_serializing_if = "Vec::is_empty",
                    deserialize_with = "crate::account_join::account_join_approvals"
                )]
                #[ts(optional, as = "Option<Vec<crate::AccountJoinApprovalRequest>>")]
                #[schemars(length(max = 32))]
                account_join_approvals: Vec<crate::AccountJoinApprovalRequest>,
                /// True when this host pushes pending phone account-admit requests over `host_status`
                /// (local desktop UI only; stripped for phones). Lets the UI eliminate 3s blind HTTP polling.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                phone_account_admits_push: bool,
                /// Pending phone account-admit requests (local desktop UI only; omitted when empty).
                #[serde(
                    default,
                    skip_serializing_if = "Vec::is_empty",
                    deserialize_with = "crate::account_join::phone_account_admits"
                )]
                #[ts(optional, as = "Option<Vec<crate::PhoneAccountAdmitRequest>>")]
                #[schemars(length(max = 16))]
                phone_account_admits: Vec<crate::PhoneAccountAdmitRequest>,
                /// True when this host pushes pending phone sign-key bind confirmations over `host_status`
                /// (local desktop UI only; stripped for phones). Lets the UI eliminate 3s blind HTTP polling.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                phone_sign_key_binds_push: bool,
                /// Pending phone approval signing-key confirmations (local desktop UI only; omitted when empty).
                #[serde(
                    default,
                    skip_serializing_if = "Vec::is_empty",
                    deserialize_with = "crate::account_join::phone_sign_key_binds"
                )]
                #[ts(optional, as = "Option<Vec<crate::PendingPhoneSignKeyBind>>")]
                #[schemars(length(max = 16))]
                phone_sign_key_binds: Vec<crate::PendingPhoneSignKeyBind>,
                /// True when this host keeps `BotProfile.tools` from `update_bot.tools` (and stops a bot's
                /// work when they narrow). The bot Tools editor shows only then: an older host drops the
                /// field and answers ok (GOAT 1 gated it on `capabilities.goatBotTools`,
                /// `GoatBotEditBotDialog.tsx:33` @ 916b5ccc1b2). Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                bot_tools: bool,
                /// True when this host keeps a bot's `tools.skills` as `{"except": [...]}` (every skill
                /// but the named ones, B-14). An older host refuses that shape, so the bot Tools
                /// editor offers it only then. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                bot_skills_denylist: bool,
                /// True when this host keeps `BotProfile.fastRouting` and `BotProfile.cachePolicy` from
                /// `update_bot` (B-13) and serves `ThreadCard.cacheKeepWarm`. The Fast Replies & Cache
                /// settings show only then: an older host drops the fields. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                bot_turn_economy: bool,
                /// True when an engine of this host can send a cache-only keepwarm request and an
                /// expiry compaction (B-13 `EngineFactory::supports_cache_keepwarm`): the bot cache
                /// settings show only then. Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                bot_cache_keepwarm: bool,
                /// Applied auto Hub and its roster on the owner and secondaries. Clients must
                /// check phase and bind actions to this generation and roster revision.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::PoolOwner")]
                pool_owner: Option<crate::PoolOwner>,
                /// Remote main, resolved from the applied roster for an auto Hub. Omitted on the owner.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::PoolMainBot")]
                pool_main: Option<crate::PoolMainBot>,
                /// The Pool's brain as this machine's replica shows it ([crate::PoolBrainStatus]): who answers
                /// for the main bot now, the primary computer and the failover notice. Sent while the Pool switch
                /// is on and this machine is in a Pool with a running control record; in manual Pool mode
                /// (`poolOwner` absent) the host also answers `pool_primary_set`, whereas Automatic Hub mode
                /// transfers the Hub instead. Omitted otherwise, as a host before this field sends.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::PoolBrainStatus")]
                pool_brain: Option<crate::PoolBrainStatus>,
                /// True when this host answers `identity_read` and `identity_set` (owner and machine name, first run).
                /// Omitted when false, as a host before this field sends.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                machine_identity: bool,
                /// True when this host answers `find_in_thread` (host-side single-thread Cmd+F scan).
                /// Omitted when false, as a host before this field sends.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                thread_find: bool,
                /// True when this host answers `rewind_branch` and `switch_branch` (`< 1/2 >`
                /// in-thread conversation rewind & turn branching). Omitted when false.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                conversation_branching: bool,
                /// True when this host answers patch_provider_accounts, for its own accounts and for those of another
                /// machine. Omitted when false, as a host before this field sends.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                multi_account_settings: bool,
                /// This host answers `cloud_agent` for its own accounts and for those of another machine, and this
                /// build can start at least one provider's cloud agents. It says nothing about accounts. Omitted
                /// when false, as a host before this field sends.
                #[serde(default, skip_serializing_if = "std::ops::Not::not")]
                #[ts(as = "Option<bool>", optional)]
                cloud_agents: bool,
                /// Present on a Nightly or Release host when a local GOAT 2 (Dev) data dir exists with
                /// importable state. Absent on Dev hosts or when no Dev data dir exists.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::DevImportStatus")]
                dev_import: Option<crate::DevImportStatus>,
                /// The Vault fence of this host, for its own windows. Absent from a host that cannot turn it on.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::VaultFenceHostStatus")]
                vault_fence: Option<crate::VaultFenceHostStatus>,
                /// Sent when lock_vault works here: the Vault has a passphrase and something in it. Sent again when a person
                /// locks or unlocks it.
                #[serde(
                    default,
                    skip_serializing_if = "Option::is_none",
                    deserialize_with = "crate::serde_util::present_nonnull"
                )]
                #[ts(optional)]
                #[schemars(with = "crate::VaultLockStatus")]
                vault_lock: Option<crate::VaultLockStatus>,
                /// PR wire commands served by this host; omitted when forge is disabled.
                #[serde(default, skip_serializing_if = "Vec::is_empty")]
                #[ts(optional, as = "Option<Vec<String>>")]
                pull_request_methods: Vec<String>,
                /// Route health of this host's provider instances: whether each reaches the model endpoint it routes
                /// through (P1 backlog 2026-12-03). At most 64, one per instance, never empty: omitted when the host has
                /// nothing to say, which is also what a host before this field sends.
                #[serde(
                    default,
                    skip_serializing_if = "Vec::is_empty",
                    deserialize_with = "crate::host_status::provider_routes",
                    serialize_with = "crate::host_status::serialize_provider_routes"
                )]
                #[ts(as = "Option<Vec<crate::ProviderRouteHealth>>", optional)]
                #[schemars(length(min = 1, max = 64))]
                provider_routes: Vec<crate::ProviderRouteHealth>,
            },
        }
    };
}
