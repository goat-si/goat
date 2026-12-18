//! The peer protocol of goat2-host's peer router (`goat2_host::ws::peer`, which re-exports this
//! module): protocol version and capability constants, peer router paths and limits, the host
//! status / usage / mux wire types, the Pen-proved caller ([Peer]), its capabilities and roles, and
//! the delivered peer stream type ([PeerIo]). The router itself and the access gate stay in
//! goat2-host (moved here unchanged by PART_HOT Wave 0b).

use std::pin::Pin;

use goat2_fleet::RelayTrafficCounters;
use goat2_fleet::admission::DrainState;
use tokio::io::{AsyncRead, AsyncWrite};

/// The mesh protocol this host speaks on a peer stream, newest first (mesh_hello's protocolVersion,
/// minProtocolVersion).
pub const MESH_PROTOCOL: u32 = 1;
pub const MESH_MIN_PROTOCOL: u32 = 1;

/// What this host can serve a peer (an open set; a peer reads a missing flag as not supported).
pub const MESH_CAP_REMOTE_DISPATCH: &str = "remote_dispatch/1";
/// Peer accepts `callerThreadTitle` and `launchedBy` on `PeerRpcBody::LaunchThread`.
pub const MESH_CAP_REMOTE_DISPATCH_LINEAGE: &str = "remote_dispatch.lineage/1";
/// Peer creates remote-launched agent sessions with a no-personal capability surface.
pub const MESH_CAP_REMOTE_DISPATCH_SESSION_CAPS: &str = "remote_dispatch.session_caps/1";
/// Peer enforces an explicit interaction mode when starting remote work.
pub const MESH_CAP_REMOTE_DISPATCH_INTERACTION: &str = "remote_dispatch.interaction_mode/1";
/// Peer accepts the sender runtime mode on remote thread sends.
pub const MESH_CAP_REMOTE_SEND_MODE: &str = "remote_dispatch.send_mode/1";
/// Peer serves `PeerRpcBody::StopThread` and `PeerRpcBody::InterruptThread`: an agent stops a
/// thread it launched there without sending it another input.
pub const MESH_CAP_REMOTE_STOP: &str = "remote_dispatch.stop/1";
/// Peer serves `PeerRpcBody::CancelThread`: the launcher cancels a thread it launched there the
/// way `task.cancel` does locally (a running run ends with the given reason and `stoppedBy`, a
/// start under way does not happen, and the queue is held), so nothing queued runs after it.
/// A bot whose tools narrowed cancels its remote work this way (lane goat2_p7_host_events S1b).
pub const MESH_CAP_REMOTE_CANCEL: &str = "remote_dispatch.cancel/1";
/// Peer serves `PeerRpcBody::OrganizeThread`: an agent pins, snoozes, settles or archives a thread
/// there (its launch, or any thread for a full peer) under the caller's runtime mode. Older peers
/// decode `PeerRpcBody` with `deny_unknown_fields`, so the op is sent only to a peer that
/// advertises this.
pub const MESH_CAP_REMOTE_ORGANIZE: &str = "remote_dispatch.organize/1";
/// Peer serves `PeerRpcBody::ResendThread`: an agent answers the "The engine could not start.
/// Retry or drop?" of a thread there (its launch, or any thread for a full peer) under the
/// caller's runtime mode. Older peers decode `PeerRpcBody` with `deny_unknown_fields`, so the
/// op is sent only to a peer that advertises this.
pub const MESH_CAP_REMOTE_RESEND: &str = "remote_dispatch.resend/1";
/// Peer serves `PeerRpcBody::DecisionList`, `DecisionRead` and `DecisionAnswer`: an agent lists,
/// reads and answers the decisions and questions of the threads it launched there, with the
/// authority a local parent has over its workers' items.
pub const MESH_CAP_REMOTE_DECISIONS: &str = "remote_dispatch.decisions/1";
/// Peer serves `PeerRpcBody::HostDiagnostics`: an agent on another machine reads this machine's
/// read-only diagnostics snapshot (`host.diagnostics` with `host`), redacted here before it is
/// sent. Rescans are never run for another machine.
pub const MESH_CAP_REMOTE_DIAGNOSTICS: &str = "remote_dispatch.diagnostics/1";
/// Peer reads `callerRuntimeMode` on `PeerRpcBody::StopThread` and `InterruptThread` and then lets
/// the thread's launcher, or a full peer ([PeerCapability::RemoteThreads]) for any thread not above
/// that mode, stop or interrupt it, and takes an `InterruptThread` without `runId` (the active run).
/// Owner directive 2026-12-09: control is open between trusted peers; a narrower role closes it.
pub const MESH_CAP_REMOTE_STOP_ANY: &str = "remote_dispatch.stop_any/1";
/// Peer serves `PeerRpcBody::QueueRead` and `QueueWrite`: `queue.*` and `queued_run.start` with
/// `host`, for the thread's launcher or a full peer under the caller's runtime mode.
pub const MESH_CAP_REMOTE_QUEUE: &str = "remote_dispatch.queue/1";
/// Peer serves `PeerRpcBody::ProjectRead`: `project.list` and `project.read` with `host` for a full
/// peer, redacted with this machine's secrets before the answer leaves.
pub const MESH_CAP_REMOTE_PROJECTS: &str = "remote_dispatch.projects/1";
/// Peer serves `PeerRpcBody::SurfaceRead` for `thread.diff` and `thread.turn_diff` with `host`
/// ([crate::remote_surface]): the thread's launcher, or a full peer for any thread.
pub const MESH_CAP_REMOTE_DIFF: &str = "remote_dispatch.diff/1";
/// Peer serves `PeerRpcBody::SurfaceRead` for `workspace.list`, `workspace.read`,
/// `workspace.search` and `worktree.status` with `host` ([crate::remote_surface]).
pub const MESH_CAP_REMOTE_WORKSPACES: &str = "remote_dispatch.workspaces/1";
/// Peer serves `PeerRpcBody::SurfaceRead` for `pull_request.read`, `.checks`, `.activity` and
/// `.list` (named by `machine` there) of one of its threads ([crate::remote_surface]).
pub const MESH_CAP_REMOTE_PULL_REQUESTS: &str = "remote_dispatch.pull_requests/1";
/// Peer serves `PeerRpcBody::SurfaceRead` and `SurfaceWrite` for its scheduled tasks
/// (`schedule.*`, `scheduler.status`) to a full peer, writes under the caller's runtime mode
/// ([crate::remote_surface]).
pub const MESH_CAP_REMOTE_SCHEDULES: &str = "remote_dispatch.schedules/1";
/// Peer serves `PeerRpcBody::SurfaceWrite` for `thread.set_model` with `host`
/// ([crate::remote_surface]): the thread's launcher or a full peer, under `callerRuntimeMode`.
pub const MESH_CAP_REMOTE_SET_MODEL: &str = "remote_dispatch.set_model/1";
/// Peer serves `PeerRpcBody::SurfaceRead` for `repo.map` with `host` ([crate::remote_surface]):
/// the repository map of one of its threads' workspaces, for the thread's launcher or a full peer.
pub const MESH_CAP_REMOTE_REPO_MAP: &str = "remote_dispatch.repo_map/1";
pub const MESH_CAP_UI_START_THREAD: &str = "ui_start_thread/1";
/// Peer preserves interaction mode on person-origin remote starts.
pub const MESH_CAP_UI_START_INTERACTION: &str = "ui_start_thread.interaction_mode/1";
pub const MESH_CAP_UI_NEW_THREAD_OPTIONS: &str = "ui_new_thread_options/1";
pub const MESH_CAP_UI_LIST_REFS: &str = "ui_list_refs/1";
pub const MESH_CAP_UI_THREAD_CONTROL: &str = "ui_thread_control/1";
/// Thread board subscriptions and person actions on the owning machine over /mesh/panel_stream.
pub const MESH_CAP_UI_REMOTE_BOARD: &str = "ui_thread_board/1";
/// UI artifact commands and artifact change feed.
pub const MESH_CAP_UI_THREAD_ARTIFACTS: &str = "ui_thread_control.artifacts/1";
/// Peer accepts `mark_read` through [MESH_CAP_UI_THREAD_CONTROL] (a remote thread's read state lives on its machine).
pub const MESH_CAP_UI_MARK_READ: &str = "ui_thread_control.mark_read/1";
/// Peer accepts the other thread commands of [crate::thread_commands] through [MESH_CAP_UI_THREAD_CONTROL]
/// (model/mode changes, queue edits, retry, stop agents, rename/title, settle/snooze/pin, item details,
/// checkpoint revert), so a person can run them on a thread that lives on this machine.
pub const MESH_CAP_UI_THREAD_COMMANDS: &str = "ui_thread_control.commands/1";
/// Peer enforces Plan when a forwarded change_thread turns it on (interactionMode or a Plan option).
pub const MESH_CAP_UI_THREAD_INTERACTION: &str = "ui_thread_control.interaction_mode/1";
/// Peer accepts `delete_thread` and `archive_thread` through [MESH_CAP_UI_THREAD_CONTROL] from a full
/// (owner-trusted) peer ([PeerCapability::ManageThreads]).
pub const MESH_CAP_UI_DELETE_ARCHIVE: &str = "ui_thread_control.delete_archive/1";
/// Peer accepts a person's `answer_secret_request` for its own threads through
/// [MESH_CAP_UI_THREAD_CONTROL]: the value is handed to the asking thread and never cached or logged.
pub const MESH_CAP_UI_SECRET_ANSWERS: &str = "ui_thread_control.secret_answers/1";
/// Peer accepts a person's side chat start (`start_thread` with `sideChatOf`, nothing else) and
/// `fork_thread` (no `parent`) for its own threads through [MESH_CAP_UI_THREAD_CONTROL]: the side
/// chat or fork is created on this machine, next to the thread.
pub const MESH_CAP_UI_SIDE_CHAT_FORK: &str = "ui_thread_control.side_chat_fork/1";
/// Peer accepts a person's `reorder_pinned_thread` and `stop_held_turn` for its own threads through
/// [MESH_CAP_UI_THREAD_CONTROL].
pub const MESH_CAP_UI_MORE_THREAD_COMMANDS: &str = "ui_thread_control.more_commands/1";
/// Peer accepts workspace status, restore, change, and handoff over thread control.
pub const MESH_CAP_UI_THREAD_WORKSPACE: &str = "ui_thread_control.workspace/1";
pub const MESH_CAP_UI_REMOVE_WORKTREE: &str = "ui_thread_control.remove_worktree/1";
pub const MESH_CAP_UI_MERGE_RECEIPTS: &str = "ui_thread_control.merge_receipts/1";
/// Peer accepts a person's `approve_worktree_script` for its own threads through
/// [MESH_CAP_UI_THREAD_CONTROL] from a full (owner-trusted) peer ([PeerCapability::ManageThreads]):
/// only the thread, the refusal's run and the shown digest travel, and this machine records the
/// approval only while its setup script or Git hook still hashes to that digest.
pub const MESH_CAP_UI_WORKTREE_SCRIPTS: &str = "ui_thread_control.worktree_scripts/1";
/// Peer mints asset URLs for its own threads' files for a person on another machine
/// (`ui_asset_open`) and serves their bytes by chunks (`ui_asset_read`).
pub const MESH_CAP_UI_ASSETS: &str = "ui_assets/1";
/// Peer serves one version of a durable artifact it owns, by chunks with its SHA-256
/// (`ui_artifact_read`, GOAT Artifacts P1-C), on the same direct link as [MESH_CAP_UI_ASSETS].
pub const MESH_CAP_UI_ARTIFACTS: &str = "ui_assets.artifacts/1";
/// Peer answers a person's `rescan_global_skills` for one of its threads through
/// [MESH_CAP_UI_REMOTE_PANELS] (its own global and workspace skill roots).
pub const MESH_CAP_UI_REMOTE_SKILLS: &str = "ui_remote_panels.skills/1";
/// Peer serves a person's `subscribe_preview_frames` for one of its threads on
/// `/mesh/panel_stream` (latest-only, its own Pause/Private/Stop gate applied before each write).
pub const MESH_CAP_UI_REMOTE_PREVIEW: &str = "ui_remote_panels.preview/1";
/// Peer serves a person's `subscribe_preview_frames` with `surface: "browser"` for one of its
/// threads on `/mesh/panel_stream` (redacted browser frames, zero title/URL, fail-closed on
/// redaction refusal or local human takeover). Older peers advertising only
/// [MESH_CAP_UI_REMOTE_PREVIEW] ignore unknown `surface`/`tabId` fields and would stream
/// desktop CUA frames instead, so browser subscriptions require this capability.
pub const MESH_CAP_UI_REMOTE_BROWSER_PREVIEW: &str = "ui_remote_panels.browser_preview/1";
/// Peer serves paired-person `live_view_take_control`, `live_view_release_control`, and
/// `live_view_input` over an active `/mesh/panel_stream` live-view subscription, with RAII
/// disconnect/revocation release.
pub const MESH_CAP_UI_REMOTE_LIVE_VIEW_CONTROL: &str = "ui_remote_panels.live_view_control/1";
/// Peer serves paired-person `live_view_navigate` (open or navigate a remote browser tab) over
/// an active `/mesh/panel_stream` browser live-view subscription. Older peers advertising only
/// [MESH_CAP_UI_REMOTE_LIVE_VIEW_CONTROL] decode `ClientFrame` closed and would reject the new
/// variant, so a host sends `live_view_navigate` only to peers advertising this capability.
pub const MESH_CAP_UI_REMOTE_BROWSER_NAVIGATE: &str = "ui_remote_panels.browser_navigate/1";
/// Peer takes a person's Add project from another machine's UI (lane RP, owner P0 2026-12-07):
/// `browse_directory`, `open_project_folder` and `create_project` as `PeerRpcBody::UiProjects` on
/// `/mesh/rpc`, run on this machine's own folders and projects. Needs [PeerCapability::ControlThreads].
/// Older peers decode `PeerRpcBody` with `deny_unknown_fields`, so it is sent only to a peer that
/// advertises this; the sender answers `remote_outdated` otherwise.
pub const MESH_CAP_UI_REMOTE_ADD_PROJECT: &str = "ui_remote_panels.add_project/1";
/// Peer answers `subscribe_projects` (one snapshot of its live projects and their scripts, secrets redacted) as
/// `PeerRpcBody::UiProjects` on `/mesh/rpc`; the asking host turns the snapshots into a `projects` feed
/// (Remote 9-Surface P1, project scripts on a remote thread).
pub const MESH_CAP_UI_REMOTE_PROJECTS: &str = "ui_remote_panels.projects/1";
/// Peer accepts `mcp_app_request` for its own threads through [MESH_CAP_UI_THREAD_CONTROL] and answers it as
/// its own command (Remote 9-Surface P1, MCP app views of a remote thread).
pub const MESH_CAP_UI_MCP_APPS: &str = "ui_thread_control.mcp_apps/1";
pub const MESH_CAP_MEMORY_SYNC: &str = goat2_mesh::memory_sync::MESH_CAP_MEMORY_SYNC;
pub const MESH_CAP_MUX: &str = "mux/1";
/// Peer serves local-only thread search queries on [PEER_SEARCH_PATH].
pub const MESH_CAP_SEARCH_THREADS: &str = "search_threads/1";
/// Peer reads the scoped fields of a [PEER_SEARCH_PATH] request (W4-1): a `thread` / `subtree`
/// root it resolves against its own cards, message time and role filters, several hits per thread
/// and their neighbouring messages. An older peer ignores unknown fields and would answer a wider
/// search, so a scoped request goes only to a peer that advertises this.
pub const MESH_CAP_SEARCH_THREADS_SCOPED: &str = "search_threads.scoped/1";
/// Peer serves this host's thread views without forwarding to another machine.
pub const MESH_CAP_UI_THREAD_VIEW: &str = "ui_thread_view/1";
/// Peer answers `ui_thread_child_machines` on `/mesh/rpc`: the machines one of its threads launched
/// children on (its dispatch ledger), so a host showing that thread to a person keeps card links to
/// them. Older peers decode `PeerRpcBody` with `deny_unknown_fields`, so it is asked only of a peer
/// that advertises this.
pub const MESH_CAP_UI_THREAD_CHILD_MACHINES: &str = "ui_thread_view.child_machines/1";
/// Peer populates host-owned `ThreadCard.effectiveCwd` and refuses missing worktrees fail-closed.
pub const MESH_CAP_EFFECTIVE_CWD: &str = "effective_cwd/1";
/// Peer serves thread-scoped remote Files, terminal and Git/Version Control operations.
pub const MESH_CAP_UI_REMOTE_PANELS: &str = "ui_remote_panels/1";
/// Peer accepts GitHub issue reads over remote panels.
pub const MESH_CAP_UI_ISSUE_GET: &str = "ui_remote_panels.issue_get/1";
/// Peer accepts bounded issue comment pages over remote panels.
pub const MESH_CAP_UI_ISSUE_COMMENTS: &str = "ui_remote_panels.issue_comments/1";
/// Peer accepts repository-scoped issue search over remote panels.
pub const MESH_CAP_UI_ISSUE_SEARCH: &str = "ui_remote_panels.issue_search/1";
/// Peer accepts GitHub issue writes over remote panels.
pub const MESH_CAP_UI_ISSUE_WRITE: &str = "ui_remote_panels.issue_write/1";
/// Peer accepts review hunk metadata in a remote panel response.
pub const MESH_CAP_UI_REVIEW_HUNKS: &str = "ui_remote_panels.review_hunks/1";
/// Peer prepares a pull request checkout in a new GOAT-managed worktree in its own data folder for
/// a person on another machine (`git_prepare_pull_request_thread` with `mode: worktree` through
/// [MESH_CAP_UI_REMOTE_PANELS]). Older peers refuse that mode, so a host sends it only to a peer
/// that advertises this and tells the UI through `MachineNewThreadOptions.prWorktreeCheckout`.
pub const MESH_CAP_UI_REMOTE_PR_WORKTREE: &str = "ui_remote_panels.pr_worktree/1";
/// Peer accepts deployment reads and review actions for a thread's pull request.
pub const MESH_CAP_UI_REMOTE_PR_DEPLOYMENTS: &str = "ui_remote_panels.pr_deployments/1";
/// Peer accepts template-specific Git status reads and PR creation fields.
pub const MESH_CAP_UI_REMOTE_PR_TEMPLATES: &str = "ui_remote_panels.pr_templates/1";
/// Peer accepts the on-demand repository parent read field.
pub const MESH_CAP_UI_REMOTE_REPOSITORY_PARENT: &str = "ui_remote_panels.repository_parent/1";
/// Peer accepts creation of pull requests in a verified fork parent.
pub const MESH_CAP_UI_REMOTE_CREATE_PR_FORK: &str = "ui_remote_panels.create_pr_fork/1";
/// Peer streams live `HostFrame::GitActionProgress` frames for `ClientFrame::GitRunAction` over
/// [PEER_PANEL_STREAM_PATH].
pub const MESH_CAP_UI_REMOTE_GIT_ACTION_STREAM: &str = "ui_remote_git_action_stream/1";
/// Peer serves live `subscribe_vcs_status` / `subscribe_vcs_branch` streams over
/// [PEER_PANEL_STREAM_PATH] and `vcs_refresh_upstream` panel RPCs.
pub const MESH_CAP_UI_REMOTE_VCS_STATUS: &str = "ui_remote_vcs_status/1";
/// Peer serves remote settings and provider instance reads, subscriptions and mutations.
pub const MESH_CAP_UI_REMOTE_SETTINGS: &str = "ui_remote_settings/1";
/// Peer runs provider install, reinstall, install cancel and sign-out for a person on another
/// machine (`provider_install_start`, `provider_install_cancel`, `provider_auth_logout` in
/// `PeerRpcBody::UiSettings`, same `ManageSettings` gate). Progress rides the providers feed.
pub const MESH_CAP_UI_REMOTE_PROVIDER_SETUP: &str = "ui_remote_settings.provider_setup/1";
/// Peer runs a person's provider steps from another machine on itself (`PeerRpcBody::UiProviderFlow`:
/// install, update and repair, sign-in, change account, sign-out, the ACP registry) with its own
/// CLI, credential store and install folder, under the same trust as starting a thread there
/// ([PeerCapability::ControlThreads]). Older peers refuse the body (`deny_unknown_fields`), so a
/// host sends it only to a peer that advertises this and answers `remote_outdated` otherwise.
pub const MESH_CAP_UI_REMOTE_PROVIDER_FLOWS: &str = "ui_remote_panels.provider_flows/1";
/// Peer serves Settings > Storage for another machine in `PeerRpcBody::UiSettings`: a filtered
/// snapshot of its cleanup feed (`subscribe_storage_cleanup`) and `run_storage_cleanup` (same
/// `ManageSettings` gate as [MESH_CAP_UI_REMOTE_SETTINGS]). Older peers decode the settings
/// allowlist closed and refuse the whole request, so a host sends these only to a peer advertising this.
pub const MESH_CAP_UI_REMOTE_STORAGE: &str = "ui_remote_settings.storage/1";
/// Peer serves Settings > Source Control for a person on another machine (`forge_providers`
/// without thread or cwd, `forge_github_app` in `PeerRpcBody::UiSettings`, `ManageSettings`): its own git
/// and forge CLIs and its GitHub App device sign-in, whose token stays on it. A host sends them
/// only to a peer that advertises this.
pub const MESH_CAP_UI_REMOTE_SOURCE_CONTROL: &str = "ui_remote_settings.source_control/1";
/// Peer serves Settings > Computer use for a person on another machine: a read of its own
/// computer-use permissions, helper and readiness (`computer_use_permissions` in
/// `PeerRpcBody::UiSettings`, `ManageSettings`). A host sends it only to a peer that advertises this.
pub const MESH_CAP_UI_REMOTE_COMPUTER_USE: &str = "ui_remote_settings.computer_use/1";
/// Peer serves Settings > Devices for a person on another machine: one step of its own device
/// service (`device_settings` in `PeerRpcBody::UiSettings`, `ManageSettings`, and thread-control trust
/// for setup changes). A host sends it only to a peer that advertises this.
pub const MESH_CAP_UI_REMOTE_DEVICES: &str = "ui_remote_settings.devices/1";
/// Peer relays one of its devices to a person's remote Device tab on another machine: one latest
/// picture (`device_settings` `phoneFrame`, withheld while the device is locked or shows a secure
/// screen) and one complete input (`phoneInput`: tap, swipe, key with Escape, button, releaseHid),
/// both with thread-control trust. Older peers that serve [MESH_CAP_UI_REMOTE_DEVICES] decode these
/// kinds as a bad frame, so a host sends them only to a peer that advertises this.
pub const MESH_CAP_UI_REMOTE_PHONE_RELAY: &str = "ui_remote_settings.devices.phone_relay/1";
/// Peer serves Fleet > Routing's Remote MCP Connect for a person on another machine: its status, settings,
/// client tokens and revocation (`fleet_routing` in `PeerRpcBody::UiSettings`, `ManageSettings` and
/// thread-control trust). A new client token goes back once, never kept in the request-key store. A host
/// sends it only to a peer that advertises this.
pub const MESH_CAP_UI_REMOTE_FLEET_ROUTING: &str = "ui_remote_settings.fleet_routing/1";
/// Peer serves Settings > Memory for a person on another machine: its memory store's status
/// (filtered snapshots), files, history, search, dreams and maintenance (memory frames in
/// `PeerRpcBody::UiSettings`, `ManageSettings` and thread-control trust). A host sends them only to a
/// peer that advertises this.
pub const MESH_CAP_UI_REMOTE_MEMORY: &str = "ui_remote_settings.memory/1";
/// Peer serves Settings > Bots & Channels for a person on another machine: its bots (list, create,
/// edit, archive, restore, delete) and its Slack channel (`slack_channel`), as `PeerRpcBody::UiSettings`
/// with `ManageSettings` and thread-control trust. A host sends them only to a peer that advertises this.
pub const MESH_CAP_UI_REMOTE_BOTS: &str = "ui_remote_settings.bots_channels/1";
/// The peer checks the applied Pool owner and device binding before editing Hub chats.
pub const MESH_CAP_UI_BOT_CHAT_TABS: &str = "ui_remote_settings.bot_chat_tabs/1";
/// Peer checks the applied Hub owner and bound caller before resetting one bot's memory.
pub const MESH_CAP_UI_BOT_MEMORY_RESET: &str = "ui_remote_settings.reset_bot_memory/1";
/// Channel writes recheck both grants on resumption and before returning the reply.
pub const MESH_CAP_UI_BOT_CHANNEL_WRITES: &str = "ui_remote_settings.bot_channel_writes/1";
/// Peer applies a paired phone's model-only `update_bot` for one of its Pool-mapped bots when a
/// secondary relays it (request id [PHONE_BOT_MODEL_REQUEST_PREFIX] plus a digest bound to the
/// relaying device's grant, the Pool owner, the bot and the model): it checks the bound device, its own
/// applied owner, the roster mapping and that nothing but the model changes, then answers with a
/// receipt. An older peer would apply the frame as a plain Bots & Channels write and answer without the
/// receipt, so a host relays a phone's change only to a peer that advertises this.
pub const MESH_CAP_UI_PHONE_BOT_MODEL: &str = "ui_remote_settings.phone_bot_model/1";
/// Request id prefix of a relayed phone Hub bot model change ([MESH_CAP_UI_PHONE_BOT_MODEL]).
pub const PHONE_BOT_MODEL_REQUEST_PREFIX: &str = "phone-hub-bot-model-v1:";
/// Peer serves Settings > Security & System > Secrets for a person on another machine: its vault's
/// metadata, and create, rotate and revoke there (`list_secrets`, `create_secret`, `rotate_secret`,
/// `revoke_secret` in `PeerRpcBody::UiSettings`, `ManageSettings` and thread-control trust). A typed value
/// is stored there only and never echoed. A host sends them only to a peer that advertises this.
pub const MESH_CAP_UI_REMOTE_SECRETS: &str = "ui_remote_settings.secrets/1";
/// Peer runs Settings > Skills & MCP for a person on another machine: its own global skill
/// inventory (`rescan_global_skills` without a thread or folder), `remove_global_skill`,
/// `patch_mcp_server` (on/off, dropped keys) and `remove_mcp_server` in `PeerRpcBody::UiSettings`, same
/// `ManageSettings` gate. No MCP command, argument, URL or secret text crosses.
pub const MESH_CAP_UI_REMOTE_SKILLS_MCP: &str = "ui_remote_settings.skills_mcp/1";
/// Peer adds and changes its own MCP servers for a person on another machine
/// (`upsert_mcp_server` in `PeerRpcBody::UiSettings`, `ManageSettings`): command, arguments, URL
/// and secret values go into its own store; replies show secrets only as set or not set. A host
/// sends it only to a peer that advertises this.
pub const MESH_CAP_UI_REMOTE_MCP_EDIT: &str = "ui_remote_settings.mcp_edit/1";
/// Peer lists and updates its own Codex lifecycle hooks (`codex_hooks` in `PeerRpcBody::UiSettings`
/// for global provider settings under `ManageSettings`, and in `PeerRpcBody::UiThreadPanel` for
/// thread-scoped workspace hooks under `ControlThreads`).
pub const MESH_CAP_UI_REMOTE_CODEX_HOOKS: &str = "ui_remote_settings.codex_hooks/1";
/// Peer accepts pull request watch policy updates without dropping the field.
pub const MESH_CAP_UI_WATCH_POLICY: &str = "ui_remote_settings.watch_policy/1";
/// Peer takes a person's attachments for its own threads (`ui_attachment_offer` and
/// `ui_attachment_chunk` on `/mesh/rpc`), then a `send_input` naming them through
/// [MESH_CAP_UI_THREAD_CONTROL].
pub const MESH_CAP_UI_ATTACHMENTS: &str = "ui_thread_control.attachments/1";
/// Peer runs a fenced, link-bound OpenCodex Child sync for its Home (`opencodex_child_sync` on `/mesh/rpc`, P1-03.1):
/// it closes admission of new work, checks that none runs, and runs `ocx sync --expect-link` under that hold.
pub const MESH_CAP_OPENCODEX_CHILD_SYNC: &str = "opencodex.child_sync/1";
/// Peer supervises an OpenCodex Child link for its Home (`opencodex_child_link` on `/mesh/rpc`): a `goat2-pen forward`
/// bound to the asking machine's own Pen identity and `ocx-child attach --key-stdin`, plus detach and status. An older
/// peer decodes `PeerRpcBody` closed and would refuse the op, so a Home sends it only to a peer advertising this.
pub const MESH_CAP_OPENCODEX_CHILD_LINK: &str = "opencodex.child_link/1";
/// Peer answers `fleet_update_report` on `/mesh/rpc` (#4264): its own update check of itself (server, desktop app
/// and runtimes), answered within a few seconds with what it already knows while a slow runtime probe keeps running.
/// A machine asks this instead of probing the peer over SSH, which a Windows peer cannot answer.
pub const MESH_CAP_FLEET_UPDATE_REPORT: &str = "fleet.update_report/1";
/// The Pen Hub can report and apply the fleet on a Child's behalf.
pub const MESH_CAP_FLEET_UPDATE_HUB: &str = "fleet.update_hub/1";
/// Peer takes the Pool main bot's replica (`pool_replica_push` on `/mesh/rpc`, W2-Pool Step 4): the
/// conversation, notes and profile the machine holding the Pool's brain sends, checked against the
/// receiver's own Pool record (`GOAT2_POOL=1`) before it is kept. Older peers decode `PeerRpcBody`
/// with `deny_unknown_fields`, so a replica is sent only to a peer that advertises this.
pub const MESH_CAP_POOL_REPLICA: &str = "pool.replica/1";
/// The peer accepts defaultWorkMachineId in the otherwise closed replica profile.
pub const MESH_CAP_POOL_REPLICA_WORK_MACHINE: &str = "pool.replica.work-machine/1";

/// Only advertised on a Hub-negotiated RPC stream after checking the local Pen binding.
pub const MESH_CAP_FLEET_HUB: &str = "fleet.hub/1";
pub const FLEET_HUB_HEADER: &str = "x-goat-fleet-hub";
/// Peer applies its own updates for another machine's Update dialog (`fleet_update_apply` on `/mesh/rpc`): the rows
/// it reported (`local:server`, `local:<runtime>`), on itself only, after the asking machine has ordered them (Hub
/// and OpenCodex Home first). A machine that advertises this keeps its rows selectable in the asker's dialog, Windows
/// included, and is never probed over SSH once known; an older peer's updates say to update on that machine.
pub const MESH_CAP_FLEET_UPDATE_APPLY: &str = "fleet.update_apply/1";
/// Peer's own `fleet_update_apply` waits for its threads unless the asker sends `force` (#4750): it holds
/// admission of new runs while its rows update and answers rows on a busy machine as waiting. Older peers decode
/// `PeerRpcBody` with `deny_unknown_fields`, so `force` is sent only to a peer that advertises this, and an
/// unforced apply is not sent to one that does not (it could not hold its threads).
pub const MESH_CAP_FLEET_UPDATE_IDLE_GATE: &str = "fleet.update_idle_gate/1";
/// Peer reads `botWorkKind` on a `launch_thread` RPC and records it on the new thread's card
/// (`ThreadCard.botWorkKind`, S1b). Older `remote_dispatch/1` peers decode `PeerRpcBody` with
/// `deny_unknown_fields`, so the field is sent only to a peer that advertises this.
pub const MESH_CAP_REMOTE_DISPATCH_BOT_WORK_KIND: &str = "remote_dispatch.bot_work_kind/1";
/// Peer reads `personalOrigin` on a `launch_thread` RPC and records it with the launch's origin
/// binding: the sender vouches that the launch came from one of its person's own unrestricted
/// threads, so the person's own composer `@mention`s may later reach the launched thread. Older
/// `remote_dispatch/1` peers decode `PeerRpcBody` with `deny_unknown_fields`, so the field is
/// sent only to a peer that advertises this; a launch without it is never a personal origin.
pub const MESH_CAP_REMOTE_DISPATCH_PERSONAL_ORIGIN: &str = "remote_dispatch.personal_origin/1";
/// Peer serves `PeerRpcBody::WaitThread`: a reply wait (`thread.wait` with `afterSeq`, `inputId` or
/// `returnReply`) on one of its threads, under the authorization of a remote `thread.read`
/// (docs/lanes/goat2_mcp_reply_delivery.md S1). Older peers decode `PeerRpcBody` with
/// `deny_unknown_fields`, so it is asked only of a peer that advertises this.
pub const MESH_CAP_REMOTE_WAIT_REPLY: &str = "remote_dispatch.wait_reply/1";
/// Peer serves `PeerRpcBody::WaitThread` without reply arguments too: a wait for a run of one of its
/// threads to end (`thread.wait` with nothing, `runId` or `untilDelegatedWorkSettled`), under the
/// same authorization as a remote `thread.read`. An older peer answers such a frame
/// `invalid_params`, so it is asked only of a peer that advertises this.
pub const MESH_CAP_REMOTE_WAIT_RUN: &str = "remote_dispatch.wait_run/1";
/// Peer reads `brainFence` on a `/mesh/rpc` request ([crate::rpc::PeerRpcRequest]) and, before it
/// runs an agent-origin write ([crate::rpc::PeerRpcBody::is_agent_write]) that carries one, checks
/// it again against its own Pool control record (`GOAT2_POOL=1`): the fence must still be the live
/// brain lease of the sending machine. Older peers decode the request with `deny_unknown_fields`,
/// so the Pool's main bot dispatches a write only to a peer that advertises this.
pub const MESH_CAP_REMOTE_DISPATCH_BRAIN_FENCE: &str = "remote_dispatch.brain_fence/1";
/// Peer answers [crate::rpc::PeerRpcBody::BrainFenceConfirm] for its own brain fence (#6312): a
/// machine outside the Pool's control record (a non-voter of the fleet: no copy of the lease) that
/// received a fenced write from this machine asks it, and this machine checks the fence with its
/// record's quorum. The asker times the answer from before it asked. Older peers decode
/// `PeerRpcBody` with `deny_unknown_fields`, so the asker refuses the write unconfirmed instead.
pub const MESH_CAP_REMOTE_DISPATCH_BRAIN_FENCE_CONFIRM: &str =
    "remote_dispatch.brain_fence_confirm/1";
/// The peer takes an agent's attachments for its threads (lane AT, docs/design/agent-attachments.md):
/// [crate::rpc::PeerRpcBody::AgentAttachmentPrepare], `AgentAttachmentOffer`, `AgentAttachmentChunk`,
/// and `grant` + `attachments` on `SendThread` / `LaunchThread`.
pub const MESH_CAP_REMOTE_ATTACHMENTS: &str = "remote_dispatch.attachments/1";
/// The peer takes files with an agent's origin report (lane AT PR 3): `AgentAttachmentPrepare` for
/// a `Report` operation, and `grant` + `attachments` on `DeliverOriginReport`. Separate from
/// [MESH_CAP_REMOTE_ATTACHMENTS]: `DeliverOriginReport` is `deny_unknown_fields`, so a peer that
/// takes files only for sends and launches is never sent the fields.
pub const MESH_CAP_REMOTE_REPORT_ATTACHMENTS: &str = "remote_dispatch.report_attachments/1";
/// The peer serves and takes an agent's artifacts (lane AT PR 4, docs/design/agent-attachments.md
/// section 2): [crate::rpc::PeerRpcBody::ArtifactOpen] / `ArtifactRead` (a file of a thread the
/// caller may read, from a pinned handle) and `ArtifactPutBegin` / `ArtifactPutChunk` (a file into
/// a thread's `artifacts/` folder).
pub const MESH_CAP_REMOTE_ARTIFACTS: &str = "remote_dispatch.artifacts/1";
/// The peer announces its live heads ([goat2_mesh::live_heads::LiveHeadPoke], Plane ①) on `/mesh/host_status` as
/// `liveHeads` and serves its whole [goat2_mesh::live_heads::LiveHeadDigest] on [PEER_LIVE_HEADS_PATH] and as the
/// [PeerMuxOp::LiveHeads] mux op. A hub pulls only when the announced `contentHash` differs from what it holds.
pub const MESH_CAP_LIVE_HEADS: &str = "live_heads/1";
/// The peer sets its own cordon/drain state for a person or an agent on another machine of the fleet
/// ([crate::rpc::PeerRpcBody::MachineDrain], #4438): cordon, uncordon, drain and complete drain run on the
/// target's own drain registry, which it then reports to every hub as `drainState` on `/mesh/host_status`, so
/// every hub stops (or resumes) placing work there. Needs [PeerCapability::ManageSettings] (owner-trusted full
/// peers only). Older peers decode `PeerRpcBody` with `deny_unknown_fields`, so a hub sends it only to a peer
/// that advertises this and otherwise keeps its own outbound-only exclusion.
pub const MESH_CAP_MACHINE_DRAIN: &str = "fleet.machine_drain/1";
/// The peer runs its own decommission teardown for the hub that retires it
/// ([crate::rpc::PeerRpcBody::MachineDecommission], #4437): plan, or stop/uninstall, wipe and leave the mesh.
/// Needs [PeerCapability::ManageSettings].
pub const MESH_CAP_MACHINE_DECOMMISSION: &str = "fleet.machine_decommission/1";
/// The peer forgets a decommissioned machine when another hub asks ([crate::rpc::PeerRpcBody::MachineForget],
/// #4437). Needs [PeerCapability::ManageSettings].
pub const MESH_CAP_MACHINE_FORGET: &str = "fleet.machine_forget/1";
// A slice, not a fixed-length array: two PRs that each add a capability no longer break the build
// by both bumping the same length.
pub const MESH_CAPABILITIES: &[&str] = &[
    "cards",
    "host_status",
    "usage",
    MESH_CAP_REMOTE_DISPATCH,
    MESH_CAP_REMOTE_DISPATCH_LINEAGE,
    MESH_CAP_REMOTE_DISPATCH_SESSION_CAPS,
    MESH_CAP_REMOTE_DISPATCH_BOT_WORK_KIND,
    MESH_CAP_REMOTE_DISPATCH_PERSONAL_ORIGIN,
    MESH_CAP_REMOTE_WAIT_REPLY,
    MESH_CAP_REMOTE_WAIT_RUN,
    MESH_CAP_REMOTE_DISPATCH_BRAIN_FENCE,
    MESH_CAP_REMOTE_DISPATCH_BRAIN_FENCE_CONFIRM,
    MESH_CAP_REMOTE_DISPATCH_INTERACTION,
    MESH_CAP_REMOTE_SEND_MODE,
    MESH_CAP_REMOTE_STOP,
    MESH_CAP_REMOTE_CANCEL,
    MESH_CAP_REMOTE_ORGANIZE,
    MESH_CAP_REMOTE_RESEND,
    MESH_CAP_REMOTE_DECISIONS,
    MESH_CAP_REMOTE_DIAGNOSTICS,
    MESH_CAP_REMOTE_STOP_ANY,
    MESH_CAP_REMOTE_QUEUE,
    MESH_CAP_REMOTE_PROJECTS,
    MESH_CAP_REMOTE_DIFF,
    MESH_CAP_REMOTE_WORKSPACES,
    MESH_CAP_REMOTE_PULL_REQUESTS,
    MESH_CAP_REMOTE_SCHEDULES,
    MESH_CAP_REMOTE_SET_MODEL,
    MESH_CAP_REMOTE_REPO_MAP,
    MESH_CAP_UI_START_THREAD,
    MESH_CAP_UI_START_INTERACTION,
    MESH_CAP_UI_NEW_THREAD_OPTIONS,
    MESH_CAP_UI_LIST_REFS,
    MESH_CAP_UI_THREAD_CONTROL,
    MESH_CAP_UI_REMOTE_BOARD,
    MESH_CAP_UI_THREAD_ARTIFACTS,
    MESH_CAP_UI_MARK_READ,
    MESH_CAP_UI_THREAD_COMMANDS,
    MESH_CAP_UI_THREAD_INTERACTION,
    MESH_CAP_UI_DELETE_ARCHIVE,
    MESH_CAP_UI_SECRET_ANSWERS,
    MESH_CAP_UI_SIDE_CHAT_FORK,
    MESH_CAP_UI_MORE_THREAD_COMMANDS,
    MESH_CAP_UI_THREAD_WORKSPACE,
    MESH_CAP_UI_MERGE_RECEIPTS,
    MESH_CAP_UI_WORKTREE_SCRIPTS,
    // The owner removes only a checkout whose managed-record folder identity it can verify:
    // device and inode on Unix, volume serial and file index on Windows (managed_record.rs).
    #[cfg(any(unix, windows))]
    MESH_CAP_UI_REMOVE_WORKTREE,
    MESH_CAP_UI_ASSETS,
    MESH_CAP_UI_ARTIFACTS,
    MESH_CAP_UI_REMOTE_SKILLS,
    MESH_CAP_UI_REMOTE_PREVIEW,
    MESH_CAP_UI_REMOTE_BROWSER_PREVIEW,
    MESH_CAP_UI_REMOTE_LIVE_VIEW_CONTROL,
    MESH_CAP_UI_REMOTE_BROWSER_NAVIGATE,
    MESH_CAP_UI_REMOTE_ADD_PROJECT,
    MESH_CAP_UI_REMOTE_PROJECTS,
    MESH_CAP_UI_MCP_APPS,
    MESH_CAP_MEMORY_SYNC,
    MESH_CAP_MUX,
    MESH_CAP_SEARCH_THREADS,
    MESH_CAP_SEARCH_THREADS_SCOPED,
    MESH_CAP_UI_THREAD_VIEW,
    MESH_CAP_UI_THREAD_CHILD_MACHINES,
    MESH_CAP_EFFECTIVE_CWD,
    MESH_CAP_UI_REMOTE_PANELS,
    MESH_CAP_UI_ISSUE_GET,
    MESH_CAP_UI_ISSUE_WRITE,
    MESH_CAP_UI_REVIEW_HUNKS,
    MESH_CAP_UI_REMOTE_PR_WORKTREE,
    MESH_CAP_UI_REMOTE_PR_DEPLOYMENTS,
    MESH_CAP_UI_REMOTE_PR_TEMPLATES,
    MESH_CAP_UI_REMOTE_REPOSITORY_PARENT,
    MESH_CAP_UI_REMOTE_CREATE_PR_FORK,
    MESH_CAP_UI_REMOTE_GIT_ACTION_STREAM,
    MESH_CAP_UI_REMOTE_VCS_STATUS,
    MESH_CAP_UI_REMOTE_SETTINGS,
    MESH_CAP_UI_REMOTE_PROVIDER_SETUP,
    MESH_CAP_UI_REMOTE_PROVIDER_FLOWS,
    MESH_CAP_UI_REMOTE_STORAGE,
    MESH_CAP_UI_REMOTE_SOURCE_CONTROL,
    MESH_CAP_UI_REMOTE_COMPUTER_USE,
    MESH_CAP_UI_REMOTE_DEVICES,
    MESH_CAP_UI_REMOTE_PHONE_RELAY,
    MESH_CAP_UI_REMOTE_FLEET_ROUTING,
    MESH_CAP_UI_REMOTE_MEMORY,
    MESH_CAP_UI_REMOTE_BOTS,
    MESH_CAP_UI_PHONE_BOT_MODEL,
    MESH_CAP_UI_BOT_CHAT_TABS,
    MESH_CAP_UI_BOT_MEMORY_RESET,
    MESH_CAP_UI_BOT_CHANNEL_WRITES,
    MESH_CAP_UI_REMOTE_SECRETS,
    MESH_CAP_UI_REMOTE_SKILLS_MCP,
    MESH_CAP_UI_REMOTE_MCP_EDIT,
    MESH_CAP_UI_REMOTE_CODEX_HOOKS,
    MESH_CAP_UI_ATTACHMENTS,
    MESH_CAP_OPENCODEX_CHILD_SYNC,
    MESH_CAP_OPENCODEX_CHILD_LINK,
    MESH_CAP_FLEET_UPDATE_REPORT,
    MESH_CAP_FLEET_UPDATE_HUB,
    MESH_CAP_POOL_REPLICA,
    MESH_CAP_POOL_REPLICA_WORK_MACHINE,
    MESH_CAP_FLEET_UPDATE_APPLY,
    MESH_CAP_FLEET_UPDATE_IDLE_GATE,
    MESH_CAP_REMOTE_ATTACHMENTS,
    MESH_CAP_REMOTE_REPORT_ATTACHMENTS,
    MESH_CAP_REMOTE_ARTIFACTS,
    MESH_CAP_UI_WATCH_POLICY,
    MESH_CAP_UI_ISSUE_COMMENTS,
    MESH_CAP_UI_ISSUE_SEARCH,
    MESH_CAP_LIVE_HEADS,
    MESH_CAP_MACHINE_DRAIN,
    MESH_CAP_MACHINE_DECOMMISSION,
    MESH_CAP_MACHINE_FORGET,
    MESH_CAP_BOARD,
    MESH_CAP_BOARD_V2,
    MESH_CAP_BOARD_RESOLVE,
];

/// Peer serves thread boards across machines on `/mesh/rpc` (Board W2 C05): `board_call` (a thread this
/// machine launched on the asker calls a board of one of this machine's threads) and `board_push_wake` (the
/// board owner's machine wakes a parked waiter or a mention of one of this machine's threads; the receipt is
/// durable before the answer, so a resend never wakes twice). Older peers decode `PeerRpcBody` with
/// `deny_unknown_fields`, so a host sends neither to a peer that does not advertise this and answers
/// `unsupported_peer` instead.
pub const MESH_CAP_BOARD: &str = "board/1";
pub const MESH_CAP_BOARD_V2: &str = "board/2";
/// Peer's board store reads the person's resolutions (`person_resolved` journal records). A board is
/// replicated to a Hub only when it advertises this: an older store would open the copy read-only.
pub const MESH_CAP_BOARD_RESOLVE: &str = "board/resolve";

/// Card subscriptions one peer stream may hold (a linking host needs one; lane E P2 on 190566ffbf).
pub const MAX_PEER_SUBSCRIPTIONS: usize = 4;

/// Maximum concurrent in-flight peer RPC calls on one `/mesh/rpc` stream.
pub const MAX_PEER_RPC_IN_FLIGHT: usize = 32;

/// Maximum concurrent in-flight multiplexed requests on one `/mesh/mux` stream.
pub const MAX_PEER_MUX_IN_FLIGHT: usize = 32;

/// The peer router's card stream path; the UI listener has no such route (and the peer router has no `/ws`).
pub const PEER_CARDS_PATH: &str = "/mesh/cards";
/// The peer router's local-only thread stream path.
pub const PEER_THREAD_PATH: &str = "/mesh/thread";
/// The peer router's thread-scoped panel streaming path (terminals, workspace watches, PR leases).
pub const PEER_PANEL_STREAM_PATH: &str = "/mesh/panel_stream";

/// The peer router's live host status RPC path (Pen 2 authenticated members only; never on UI listener).
pub const PEER_HOST_STATUS_PATH: &str = "/mesh/host_status";

/// The peer router's live heads digest path ([MESH_CAP_LIVE_HEADS]; Pen 2 authenticated members with
/// [PeerCapability::ReadHostStatus] only; never on the UI listener): `mesh_hello`, then one
/// [goat2_mesh::live_heads::LiveHeadDigest], then close.
pub const PEER_LIVE_HEADS_PATH: &str = "/mesh/live_heads";

/// The peer router's usage ledger RPC path (Pen 2 authenticated members only; never on UI listener).
pub const PEER_USAGE_PATH: &str = "/mesh/usage";

/// Maximum time a `/mesh/usage` request waits for a scan: an explicit `refresh=true` rescan
/// (then it falls back to the cached snapshot) or a cold host's first scan (then it closes without
/// zeros). A cold first scan of the provider logs takes several seconds, so 4 s closed every cold
/// peer after a restart; 10 s plus the relay dial and hello stays under the 15 s per-peer read.
pub const PEER_USAGE_REFRESH_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// The whole `/mesh/usage` exchange on the serving side (hello, the bounded wait for a snapshot,
/// the send): longer than [PEER_USAGE_REFRESH_TIMEOUT] so the wait, and not the stream, decides.
pub const PEER_USAGE_SERVER_DEADLINE: std::time::Duration = std::time::Duration::from_secs(15);

/// Build the `/mesh/usage` RPC path with optional explicit `refresh=true`.
pub fn peer_usage_path(refresh: bool) -> &'static str {
    if refresh {
        "/mesh/usage?refresh=true"
    } else {
        PEER_USAGE_PATH
    }
}

/// Usage ledger payload returned by a peer on [PEER_USAGE_PATH] right after `mesh_hello`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerHostUsage {
    pub machine: goat2_contracts::MachineRef,
    pub collected_at: String,
    pub snapshot: goat2_contracts::UsageLedgerSnapshot,
}

/// The peer router's persistent multiplexed request/response path (Pen 2 authenticated members only; never on UI listener).
pub const PEER_MUX_PATH: &str = "/mesh/mux";

/// One multiplexed request sent over a persistent [PEER_MUX_PATH] stream.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerMuxRequest {
    pub req_id: String,
    pub op: PeerMuxOp,
}

/// Operation requested over a persistent [PEER_MUX_PATH] stream.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerMuxOp {
    HostStatus,
    Ping,
    /// This host's whole live heads digest ([MESH_CAP_LIVE_HEADS] peers only; an older peer answers an
    /// unreadable request with `ok: false`).
    LiveHeads,
}

/// Multiplexed response returned over a persistent [PEER_MUX_PATH] stream.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerMuxResponse {
    pub req_id: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<PeerHostStatus>,
    /// The answer to [PeerMuxOp::LiveHeads].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub live_heads: Option<goat2_mesh::live_heads::LiveHeadDigest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Active thread counts reported by a host over Pen 2 peer status RPC.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerThreadCounts {
    pub running: u32,
    pub waiting: u32,
    pub queued: u32,
    pub subagents_running: u32,
}

/// Configured provider summary reported over Pen 2 peer status RPC.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerProviderSummary {
    pub instance_id: String,
    pub driver: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    pub enabled: bool,
    pub status: goat2_contracts::ServerProviderState,
    pub installed: bool,
    /// What a switched-on provider needs from the person before it can run (#4258): reported
    /// apart from `status`, which a driver sets to `error` for both. Absent when it needs
    /// nothing (or from an older host).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs: Option<PeerProviderNeed>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<goat2_contracts::ProviderWireUsage>,
}

/// [PeerProviderSummary::needs]: a setup step, not a failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerProviderNeed {
    /// The provider is not installed on this machine.
    Install,
    /// Installed, signed out.
    SignIn,
}

impl PeerProviderNeed {
    /// The need of a provider list row: only a switched-on provider needs anything.
    pub fn of(enabled: bool, probe: &goat2_contracts::ProviderProbeResult) -> Option<Self> {
        use goat2_contracts::{ServerProviderAuthStatus, ServerProviderCli};
        if !enabled {
            None
        } else if !probe.installed || probe.cli == Some(ServerProviderCli::Missing) {
            Some(Self::Install)
        } else if probe.auth.status == ServerProviderAuthStatus::Unauthenticated {
            Some(Self::SignIn)
        } else {
            None
        }
    }
}

/// Serde adapter for `Option<DrainState>` (snake_case string on the wire).
pub(crate) mod option_drain_state_serde {
    use goat2_fleet::admission::DrainState;
    use serde::{Deserialize, Deserializer, Serializer};

    pub fn serialize<S>(value: &Option<DrainState>, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match value {
            Some(state) => serializer.serialize_str(state.as_str()),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<Option<DrainState>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let raw = Option::<String>::deserialize(deserializer)?;
        match raw {
            None => Ok(None),
            Some(s) => DrainState::parse(&s)
                .map(Some)
                .ok_or_else(|| serde::de::Error::custom(format!("unknown drain state: {s}"))),
        }
    }
}

/// Serde adapter for `Option<Box<RelayTrafficCounters>>` (camelCase JSON object on the wire).
pub(crate) mod option_relay_telemetry_serde {
    use goat2_fleet::RelayTrafficCounters;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct WireRelayTrafficCounters {
        bytes_in: u64,
        bytes_out: u64,
        relayed_connections: u32,
        direct_connections: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        active_relay_url: Option<String>,
    }

    pub fn serialize<S>(
        value: &Option<Box<RelayTrafficCounters>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        match value {
            Some(counters) => WireRelayTrafficCounters {
                bytes_in: counters.bytes_in,
                bytes_out: counters.bytes_out,
                relayed_connections: counters.relayed_connections,
                direct_connections: counters.direct_connections,
                active_relay_url: counters.active_relay_url.clone(),
            }
            .serialize(serializer),
            None => serializer.serialize_none(),
        }
    }

    pub fn deserialize<'de, D>(
        deserializer: D,
    ) -> Result<Option<Box<RelayTrafficCounters>>, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire = Option::<WireRelayTrafficCounters>::deserialize(deserializer)?;
        Ok(wire.map(|counters| {
            Box::new(RelayTrafficCounters {
                bytes_in: counters.bytes_in,
                bytes_out: counters.bytes_out,
                relayed_connections: counters.relayed_connections,
                direct_connections: counters.direct_connections,
                active_relay_url: counters.active_relay_url,
            })
        }))
    }
}

/// [PeerHostStatus::provider_routes] from a peer: entries that do not read as
/// [goat2_contracts::ProviderRouteHealth] (a newer or broken peer) are dropped, at most
/// [goat2_contracts::MAX_PROVIDER_ROUTES] kept, so one bad route never hides the peer's status.
fn lenient_provider_routes<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Vec<goat2_contracts::ProviderRouteHealth>, D::Error> {
    let raw =
        <Option<Vec<serde_json::Value>> as serde::Deserialize>::deserialize(d)?.unwrap_or_default();
    Ok(raw
        .into_iter()
        .filter_map(|v| serde_json::from_value(v).ok())
        .take(goat2_contracts::MAX_PROVIDER_ROUTES)
        .collect())
}

/// Live host status payload returned by a peer on [PEER_HOST_STATUS_PATH] right after `mesh_hello`.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PeerHostStatus {
    pub machine: goat2_contracts::MachineRef,
    pub server_version: String,
    pub platform: String,
    pub arch: String,
    pub collected_at: String,
    pub protocol_version: u32,
    pub min_protocol_version: u32,
    #[serde(default)]
    pub capabilities: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pressure: Option<goat2_contracts::HostPressure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub disk: Option<goat2_contracts::HostDiskPressure>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admission: Option<goat2_contracts::HostAdmission>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample: Option<goat2_contracts::HostSample>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<goat2_contracts::FleetMachineWork>,
    #[serde(default)]
    pub threads: PeerThreadCounts,
    #[serde(default)]
    pub providers: Vec<PeerProviderSummary>,
    /// Route health of the peer's provider instances (host_status.providerRoutes; P1 backlog
    /// 2026-12-03). Read leniently: an entry this host cannot read is dropped, never the status.
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "lenient_provider_routes"
    )]
    pub provider_routes: Vec<goat2_contracts::ProviderRouteHealth>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "option_relay_telemetry_serde"
    )]
    pub relay_telemetry: Option<Box<RelayTrafficCounters>>,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        with = "option_drain_state_serde"
    )]
    pub drain_state: Option<DrainState>,
    /// The machine's automatic updates (S2/S3): an OpenCodex Child follows its Home's switches, and
    /// the Update dialog shows each machine's last result. Absent from hosts before them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_update: Option<goat2_contracts::FleetAutoUpdateState>,
    /// The peer's live heads announcement (Plane ①; [MESH_CAP_LIVE_HEADS]). Read leniently: an announcement this
    /// host cannot read is dropped, never the status.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "lenient_live_heads_poke"
    )]
    pub live_heads: Option<goat2_mesh::live_heads::LiveHeadPoke>,
    /// This machine's Tailscale IPv4 (`100.x.y.z`), when Tailscale is running locally. Used by peers
    /// to recognize already-connected fleet members in `tailnet_peers_list` even in `DirectMode::Off`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tailscale_ipv4: Option<String>,
    /// This machine's Tailscale MagicDNS name (lowercased, no trailing dot), when running locally.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tailscale_dns_name: Option<String>,
}

fn lenient_live_heads_poke<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<goat2_mesh::live_heads::LiveHeadPoke>, D::Error> {
    let raw = <Option<serde_json::Value> as serde::Deserialize>::deserialize(d)?;
    Ok(raw.and_then(|v| serde_json::from_value(v).ok()))
}

/// Peer serves `POST /peer/mcp/proxy/{connector_id}`: cross-machine execution of this machine's
/// external MCP connectors under [PeerCapability::ExecuteRemoteMcp] with zero raw token transit.
pub const MESH_CAP_REMOTE_MCP_PROXY: &str = "remote_mcp.proxy/1";

/// Peer HTTP route prefix for cross-machine external MCP proxy execution (never on UI listener).
pub const PEER_MCP_PROXY_PREFIX: &str = "/peer/mcp/proxy/";

/// The peer router's authenticated remote-dispatch RPC path (Pen 2 streams only).
pub const PEER_RPC_PATH: &str = "/mesh/rpc";

/// The peer router's authenticated Pen 2 multi-device memory sync path (never on UI listener).
pub const PEER_MEMORY_PATH: &str = "/mesh/memory";

/// The peer router's authenticated Pen 2 local-only thread search path (never on UI listener).
pub const PEER_SEARCH_PATH: &str = "/mesh/search";

/// A caller Pen proved: its node id and name (the host maps the node id to its device id, never replacing it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    pub node_id: String,
    pub name: String,
}

/// What a peer may ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerCapability {
    ReadCards,
    ReadHostStatus,
    ReadUsage,
    RemoteDispatch,
    RemoteThreads,
    MemorySync,
    SearchThreads,
    ControlRaft,
    RemoteUpdate,
    /// Full thread transcripts for another machine's UI (/mesh/thread).
    ReadThreads,
    /// Person-origin thread control (send/steer, stop, answer) relayed from another machine's UI.
    ControlThreads,
    /// Person-origin delete and archive of this machine's threads relayed from another machine's UI
    /// (D-2026-12-03-B: owner-trusted machines only, the full [PeerRole::Peer]).
    ManageThreads,
    /// Read and modify host settings and provider instances (including binary paths); full peers only.
    ManageSettings,
    /// Execute external MCP connectors hosted on this machine over `/peer/mcp/proxy/{id}`; full peers only.
    ExecuteRemoteMcp,
}

/// Role assigned to a mesh peer for fail-closed capability checks in [PeerAccess::peer_may].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PeerRole {
    /// Full mesh peer: cards, host status, usage, remote dispatch (when active), memory sync and control Raft.
    #[default]
    Peer,
    /// Observer / consensus voter: cards, host status and the control Raft transport.
    Voter,
    /// Compute worker: cards, host status, and remote dispatch (when active); no memory sync.
    Worker,
    /// Phone client: fail-closed on the peer router for every capability.
    Phone,
}

/// A delivered stream with the bytes the proof read past line 3 put back in front.
pub type PeerIo = Pin<Box<dyn PeerStream>>;

pub trait PeerStream: AsyncRead + AsyncWrite + Send + std::any::Any {}
impl<T: AsyncRead + AsyncWrite + Send + 'static> PeerStream for T {}

struct Prefixed<S> {
    delivery: Option<std::sync::Arc<goat2_mesh::pen::ServiceIdentity>>,
    rest: Vec<u8>,
    at: usize,
    inner: S,
}

impl<S: AsyncRead + Unpin> AsyncRead for Prefixed<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        if self.at < self.rest.len() {
            let n = (self.rest.len() - self.at).min(buf.remaining());
            let at = self.at;
            buf.put_slice(&self.rest[at..at + n]);
            self.at += n;
            return std::task::Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Prefixed<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        data: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, data)
    }
    fn poll_flush(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(
        mut self: Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

/// A peer stream with the caller's first bytes (read with the proof) in front of it.
pub fn peer_io<S: AsyncRead + AsyncWrite + Send + Unpin + 'static>(
    rest: Vec<u8>,
    stream: S,
) -> PeerIo {
    Box::pin(Prefixed {
        delivery: None,
        rest,
        at: 0,
        inner: stream,
    })
}

/// Keep Pen's proof on the exact stream that carried it, including while it waits
/// in the listener queue. A node-wide cache would let a reconnect relabel an old stream.
pub fn delivered_peer_io(delivery: goat2_mesh::pen::Delivery) -> PeerIo {
    Box::pin(Prefixed {
        delivery: Some(std::sync::Arc::new(delivery.identity)),
        rest: delivery.rest,
        at: 0,
        inner: delivery.stream,
    })
}

pub fn peer_delivery(io: &PeerIo) -> Option<std::sync::Arc<goat2_mesh::pen::ServiceIdentity>> {
    let stream: &dyn std::any::Any = io.as_ref().get_ref();
    stream
        .downcast_ref::<Prefixed<goat2_mesh::pen::LiveStream>>()?
        .delivery
        .clone()
}

#[cfg(test)]
#[path = "peer_tests.rs"]
mod tests;
