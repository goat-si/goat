// What a client may do with a thread that runs on ANOTHER machine (ThreadCard.machine set on the desktop; a
// 'goat2-remote:' id on the phone). The client talks to one host; that host forwards a thread-scoped frame to the
// thread's machine only when the frame names the machine and the host routes that frame type:
//  - control: send_input, stop_thread, resolve_request, mark_read, and archive_thread / delete_thread from a host that
//    sends host_status.remoteDeleteArchive (crates/goat2-host-core/src/core/commands.rs is_remote_control ->
//    remote_dispatch.rs ui_thread_control; the clients refuse them with an update message on an older host),
//  - thread view: subscribe_thread, read_page (ui_thread_view/1),
//  - panels: workspace, terminal, git/VCS, pull requests (goat2-host-peer remote_panel.rs panel_thread_id ->
//    remote_dispatch.rs ui_thread_panel).
// Every other thread-scoped frame reaches the client's own host, which does not have the thread: it refuses
// (thread_not_found) or, when a local thread has the same id, acts on the WRONG thread. So each thread-scoped frame type
// declares its remote behaviour here, and the clients (web HostClient.command)
// refuse an unsupported one with its reason before sending. A new thread-scoped ClientFrame without an entry fails the
// typecheck (the mapped type below), and an "owner" entry for a frame without a machine field fails it too.
import type { ClientFrame } from "./generated/ClientFrame.ts";

type FrameTypeWithKey<K extends string> = ClientFrame extends infer F
  ? F extends { readonly type: infer T } ? (K extends keyof F ? T : never) : never
  : never;
/** Every ClientFrame type that names a thread. */
export type ThreadScopedFrameType = FrameTypeWithKey<"threadId">;
/** Frame types that can carry the thread's machine (the host may forward them). */
export type MachineScopedFrameType = FrameTypeWithKey<"machine">;

/**
 * Forwarded to the thread's machine when the frame carries `machine`. `since` names the host status flag a host sets
 * once it forwards this frame (an older host ignores `machine` on it); without that flag the op is refused with
 * `what` like an unsupported one.
 */
export interface RemoteOwnerOp { readonly remote: "owner"; readonly since?: RemoteHostCapability; readonly what?: string }
/** Host status flags that turn on more forwarded frames. */
export type RemoteHostCapability = "remoteArtifacts" | "remoteArtifactLibrary" | "remoteThreadCommands" | "remoteSecretAnswers" | "remoteAssets" | "remoteSkills" | "remotePreview" | "remoteSideChatFork" | "remoteMoreThreadCommands" | "remoteThreadWorkspace" | "remoteRemoveWorktree" | "remoteMergeAndReceipts" | "remoteComputerUse" | "remoteWorktreeScripts" | "remoteConversationBranching" | "remoteMemory" | "remoteProjects" | "remoteVault";
/** Deliberately served by the connected host for any thread (say why). */
export interface RemoteLocalOp { readonly remote: "local"; readonly why: string }
/** Not available for a thread on another machine yet; `what` names the action for the person ("Renaming"). */
export interface RemoteUnsupportedOp { readonly remote: "unsupported"; readonly what: string; readonly missingCapability?: RemoteHostCapability }
export type RemoteThreadOp = RemoteOwnerOp | RemoteLocalOp | RemoteUnsupportedOp;

type OpFor<T> = T extends MachineScopedFrameType ? RemoteThreadOp : RemoteLocalOp | RemoteUnsupportedOp;

const OWNER: RemoteOwnerOp = { remote: "owner" };
const no = (what: string): RemoteUnsupportedOp => ({ remote: "unsupported", what });
/** Forwarded by hosts with host status remoteThreadCommands (goat2-host-peer thread_commands.rs). */
const cmd = (what: string): RemoteOwnerOp => ({ remote: "owner", since: "remoteThreadCommands", what });

export const REMOTE_THREAD_OPS = {
  artifact_list: { remote: "owner", since: "remoteArtifacts", what: "Reading artifacts from" },
  artifact_query: { remote: "owner", since: "remoteArtifactLibrary", what: "Browsing artifacts from" },
  artifact_facets: { remote: "owner", since: "remoteArtifactLibrary", what: "Browsing artifacts from" },
  artifact_create: { remote: "owner", since: "remoteArtifacts", what: "Saving artifacts from" },
  artifact_promote: { remote: "owner", since: "remoteArtifacts", what: "Saving artifacts from" },
  artifact_save_to_workspace: { remote: "owner", since: "remoteArtifacts", what: "Saving an artifact into the workspace of" },
  locate_thread: { remote: "local", why: "The connected host locates a thread across its linked peers." },
  work_stall_wait: {
    remote: "local",
    why: "The bot's own host answers Wait from its work ledger of the workers that bot started.",
  },
  work_stall_stop: no("Stopping"),
  // control and thread view
  send_input: OWNER, stop_thread: OWNER, resolve_request: OWNER, mark_read: OWNER, subscribe_thread: OWNER, read_page: OWNER, history_backfill: OWNER,
  // Lane W2-B12: a typed approval answers only a card on this machine (the owner-session gate is local); a thread on
  // another machine gets the normal message or a tap on its card.
  send_chat_approval: no("Answering an approval from chat on"),
  // panels: files
  // Image/binary previews: the thread's machine mints the URL and this host serves its bytes over the direct peer link
  // (H3, ui_assets/1; goat2-host-assets assets/remote.rs).
  workspace_list_entries: OWNER, workspace_read_file: OWNER, workspace_write_file: OWNER, workspace_create_directory: OWNER,
  workspace_asset_url: { remote: "owner", since: "remoteAssets", what: "Previewing images and binary files of" },
  workspace_git_status: OWNER, workspace_search_entries: OWNER, workspace_search_contents: OWNER, subscribe_workspace: OWNER,
  // panels: terminal
  terminal_open: OWNER, terminal_open_tui: OWNER, terminal_list: OWNER, terminal_close: OWNER, terminal_clear: OWNER,
  terminal_restart: OWNER, terminal_input: OWNER, terminal_resize: OWNER, subscribe_terminal: OWNER,
  // panels: git, VCS, pull requests
  vcs_commits: OWNER, vcs_diff: OWNER, vcs_patch: OWNER, vcs_diff_file_contents: OWNER, list_refs: OWNER, git_status: OWNER, git_run_action: OWNER, git_prepare_pull_request_thread: OWNER, git_pull: OWNER, git_create_branch: OWNER,
  git_checkout_branch: OWNER, git_delete_branch: OWNER, git_init: OWNER, git_apply_patch: OWNER, publish_repository: OWNER, forge_providers: OWNER, pull_request_list: OWNER, pull_request_search: OWNER, pull_request_get: OWNER,
  pull_request_run_action: OWNER,
  pull_request_update: OWNER,
  pull_request_comment: OWNER,
  pull_request_update_comment: OWNER,
  pull_request_submit_review: OWNER,
  pull_request_reply_thread: OWNER,
  pull_request_set_thread_resolution: OWNER,
  pull_request_set_reaction: OWNER,
  pull_request_set_file_viewed: OWNER,
  pull_request_request_reviewers: OWNER,
  pull_request_set_labels: OWNER,
  pull_request_capabilities: OWNER,
  pull_request_reviewer_candidates: OWNER,
  pull_request_label_candidates: OWNER,
  pull_request_base_candidates: OWNER,
  pull_request_assignee_candidates: OWNER,
  pull_request_milestone_candidates: OWNER,
  pull_request_set_milestone: OWNER,
  pull_request_set_assignees: OWNER,
  issue_get: OWNER, issue_write: OWNER, issue_comments: OWNER, issue_search: OWNER, pull_request_check_log: OWNER, pull_request_workflow_runs: OWNER, pull_request_deployments: OWNER, pull_request_timeline: OWNER, pull_request_viewed_files: OWNER, pull_request_diff: OWNER, pull_request_diff_file_contents: OWNER, pull_request_linked_threads: OWNER,
  thread_pull_request: OWNER, link_thread_pull_request: OWNER, unlink_thread_pull_request: OWNER,
  watch_thread_pull_request: OWNER, subscribe_pull_request: OWNER,
  subscribe_vcs_status: OWNER, subscribe_vcs_branch: OWNER, vcs_refresh_upstream: OWNER,
  // composer and run
  // A frame naming a remote thread stays unsupported (this host does not have the thread). The composer never sends one:
  // it mints a remote thread's files as drafts of this host (no threadId), and send_input (owner) carries their bytes to
  // the thread's machine first (crates/goat2-host-core/src/mcp/remote_attachments.rs, ui_thread_control.attachments/1).
  create_attachment_upload_url: no("Attaching files to"), change_thread: cmd("Changing the model or mode of"),
  edit_queued: cmd("Editing queued messages of"), cancel_queued: cmd("Deleting queued messages of"),
  reorder_queued: cmd("Reordering queued messages of"), promote_to_steer: cmd("Steering a queued message of"),
  resume_queue: cmd("Resuming the queue of"), hold_queue: cmd("Holding the queue of"),
  list_queued: cmd("Listing queued messages of"), retry_thread: cmd("Retrying"), stop_agents: cmd("Stopping agents of"),
  // Approve & Run for a thread on another machine: that machine takes it from an owner-trusted peer only and records
  // the approval only for the refusal's run and the digest it showed (ui_thread_control.worktree_scripts/1; a paired
  // phone never approves, goat2-host-ws phone.rs).
  approve_worktree_script: { remote: "owner", since: "remoteWorktreeScripts", what: "Approving a setup script or Git hook of" },
  stop_held_turn: { remote: "owner", since: "remoteMoreThreadCommands", what: "Stopping a held Codex turn of" },
  persistence_control: { remote: "owner", since: "remoteMoreThreadCommands", what: "Controlling persistence for" },
  goal_control: { remote: "owner", since: "remoteMoreThreadCommands", what: "Controlling the goal of" },
  // timeline
  create_asset_url: { remote: "owner", since: "remoteAssets", what: "Opening images and files of" }, get_turn_item: cmd("Loading item details of"),
  // Sent to the thread's machine only, over the direct peer link and before any cache (goat2-host-core commands.rs
  // remote_secret_answer, ui_thread_control.secret_answers/1).
  answer_secret_request: { remote: "owner", since: "remoteSecretAnswers", what: "Answering a secret request of" },
  // The machine that asked answers how a value would reach it, and only it can open a sealed one (goat2-host-core
  // secret_intake.rs). Clients send these only to a host with host status secretIntake.
  open_secret_intake: { remote: "owner", since: "remoteSecretAnswers", what: "Checking the connection for a secret request of" },
  answer_secret_envelope: { remote: "owner", since: "remoteSecretAnswers", what: "Answering a secret request of" },
  // A Vault item on a third machine: the machine that asked looks for it. The host whose Vault has it sends it itself
  // (goat2-host-core commands/remote_vault.rs), so that a tap counts only there.
  remote_vault: { remote: "owner", since: "remoteVault", what: "Using a saved item of another machine for" },
  // These carry a typed secret and name no machine, so it never leaves the connected host.
  hold_composer_secret: no("Keeping a secret for"), scrub_thread_secret: no("Removing a secret from"),
  mcp_app_request: { remote: "owner", since: "remoteProjects", what: "Using app views of" },
  revert_checkpoint: cmd("Reverting a checkpoint of"), memory_turn_receipt: { remote: "owner", since: "remoteMergeAndReceipts", what: "Reading memory receipts of" },
  // Rewind, branch switch and the file restore that can go with a rewind run on the machine that owns the thread
  // (goat2-host-peer thread_commands.rs Branch and remote_panel.rs, ui_thread_control.branch/1).
  checkpoint_restore: { remote: "owner", since: "remoteConversationBranching", what: "Previewing a checkpoint restore of" },
  checkpoint_redo: { remote: "owner", since: "remoteConversationBranching", what: "Bringing back the files of" },
  rewind_branch: { remote: "owner", since: "remoteConversationBranching", what: "Rewinding" },
  switch_branch: { remote: "owner", since: "remoteConversationBranching", what: "Switching branches of" },
  subscribe_preview_frames: { remote: "owner", since: "remotePreview", what: "Watching the live preview of" },
  live_view_take_control: { remote: "owner", since: "remotePreview", what: "Taking control of the live view of" },
  live_view_release_control: { remote: "owner", since: "remotePreview", what: "Releasing control of the live view of" },
  live_view_input: { remote: "owner", since: "remotePreview", what: "Controlling the live view of" },
  live_view_navigate: { remote: "owner", since: "remotePreview", what: "Navigating the live browser view of" },
  live_view_close_tab: { remote: "owner", since: "remotePreview", what: "Closing a browser tab of" },
  // This host's own routines, like every frame that edits or runs one: a linked machine keeps and runs its own.
  pause_thread_automations: no("Pausing the automations of"),
  // workspace and worktree
  get_thread_workspace_status: { remote: "owner", since: "remoteThreadWorkspace", what: "Reading the workspace status of" },
  restore_thread_workspace: { remote: "owner", since: "remoteThreadWorkspace", what: "Restoring the workspace of" },
  change_thread_workspace: { remote: "owner", since: "remoteThreadWorkspace", what: "Changing the workspace of" },
  handoff_worktree: { remote: "owner", since: "remoteThreadWorkspace", what: "Handing off the worktree of" },
  offload_thread: OWNER,
  delete_finished_threads: OWNER,
  remove_worktree: { remote: "owner", since: "remoteRemoveWorktree", what: "Removing the worktree of" }, handoff_take_over: cmd("Taking over"),
  // thread organization
  // Created on the thread's machine (goat2-host-peer thread_commands.rs SideChatFork, ui_thread_control.side_chat_fork/1);
  // a side chat start is start_thread {sideChatOf, machine}, which names no threadId.
  fork_thread: { remote: "owner", since: "remoteSideChatFork", what: "Forking" },
  create_side_chat: { remote: "owner", since: "remoteSideChatFork", what: "Starting a side chat for" },
  pre_compact_fork: { remote: "owner", since: "remoteSideChatFork", what: "Forking with a checkpoint summary for" },
  merge_back: { remote: "owner", since: "remoteMergeAndReceipts", what: "Merging back" }, rename_thread: cmd("Renaming"),
  regenerate_thread_title: cmd("Regenerating the title of"), archive_thread: OWNER, delete_thread: OWNER,
  clear_session: cmd("Clearing the session of"),
  settle_thread: cmd("Settling"), unsettle_thread: cmd("Unsettling"), set_auto_settle: cmd("Changing auto-settle of"),
  set_thread_parent: cmd("Moving a thread"),
  // Filed under a project of its own machine (goat2-host-peer thread_commands.rs SetProject); an older one asks for an update.
  set_thread_project: cmd("Changing the project of"),
  snooze_thread: cmd("Snoozing"), unsnooze_thread: cmd("Unsnoozing"), pin_thread: cmd("Pinning"), unpin_thread: cmd("Unpinning"),
  reorder_pinned_thread: { remote: "owner", since: "remoteMoreThreadCommands", what: "Reordering pinned" },
  // computer use, skills, memory
  // The thread's machine answers its allowed apps (MESH_CAP_UI_REMOTE_COMPUTER_USE; goat2-host-core ws/remote_settings.rs).
  list_computer_use_apps: { remote: "owner", since: "remoteComputerUse", what: "Listing computer use apps of" }, list_desktop_apps: no("Listing desktop apps for"),
  revoke_computer_use_app: { remote: "owner", since: "remoteComputerUse", what: "Revoking computer use apps of" }, rescan_global_skills: { remote: "owner", since: "remoteSkills", what: "Reading the skills of" },
  memory_search: { remote: "owner", since: "remoteMemory", what: "Searching memory of" },
  // W4-1: a thread or subtree scope reads this host's index and cards; /mesh/search carries no thread ids.
  search_threads: no("Searching the chat history of"),
  // Host-side single-thread Cmd+F scan, forwarded over the peer thread stream (ui_thread_find/1).
  find_in_thread: OWNER,
} as const satisfies { readonly [T in ThreadScopedFrameType]: OpFor<T> };

/** Frames that can carry the machine but that the host still refuses for another machine (see the entries' comments). */
export const MACHINE_SCOPED_BUT_REFUSED: ReadonlyArray<ThreadScopedFrameType> = [];

/**
 * The remote behaviour of a frame type on a host with these capabilities (host status flags), or null when the type
 * does not name a thread. An owner op the host does not forward yet (its `since` flag missing) reads as unsupported.
 */
export function remoteThreadOp(type: string, host?: Partial<Record<RemoteHostCapability, boolean | null>>): RemoteThreadOp | null {
  if (!Object.hasOwn(REMOTE_THREAD_OPS, type)) return null;
  const op: RemoteThreadOp = REMOTE_THREAD_OPS[type as ThreadScopedFrameType];
  if (op.remote === "owner" && op.since !== undefined && host?.[op.since] !== true) {
    return { remote: "unsupported", what: op.what ?? "This action on", missingCapability: op.since };
  }
  return op;
}

/** What the person reads when an unsupported action is refused for a thread on `machineName`. */
export function remoteThreadOpRefusal(op: RemoteUnsupportedOp, machineName: string): string {
  if (op.missingCapability === "remoteThreadWorkspace") {
    return `Update GOAT 2 on the connected host to use workspace actions on ${machineName}.`;
  }
  if (op.missingCapability === "remoteMergeAndReceipts") {
    return `Update GOAT 2 on the connected host to merge forks or read memory receipts on ${machineName}.`;
  }
  if (op.missingCapability === "remoteRemoveWorktree") {
    return `Update GOAT 2 on the connected host to remove the worktree on ${machineName}.`;
  }
  if (op.missingCapability === "remoteWorktreeScripts") {
    return `Update GOAT 2 on the connected host to approve setup scripts and Git hooks on ${machineName}.`;
  }
  if (op.missingCapability === "remoteConversationBranching") {
    return `Update GOAT 2 on the connected host to edit earlier messages and switch versions on ${machineName}.`;
  }
  return `${op.what} a thread on ${machineName} isn't available from here yet.`;
}

