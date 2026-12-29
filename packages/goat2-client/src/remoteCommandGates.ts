// Parity-Pair: crates/goat2-client-core/src/rpc/remote_gates.rs
// Parity-Pair: crates/goat2-client-core/src/rpc/remote_gates_tables.rs
// Remote command gates (Part 3 Wave 6A, from the web host client): which commands naming another machine this host
// forwards, by the host_status remote* flags, and the refusal a client gives before sending one an older host would run
// on itself. The refusal texts that are translated are built by the caller (errors).
import type { CommandError, MachineRef } from "@goat2/contracts-rs";

/** Files, terminal, Git and pull request panels of another machine (host_status.remotePanels). */
export const REMOTE_PANEL_COMMAND_TYPES: ReadonlySet<string> = new Set<string>([
  "workspace_list_entries", "workspace_read_file", "workspace_write_file", "workspace_asset_url", "workspace_git_status",
  "workspace_search_entries", "workspace_search_contents",
  "terminal_open", "terminal_open_tui", "terminal_list", "terminal_close", "terminal_clear", "terminal_restart",
  "git_status", "git_run_action", "git_create_branch", "git_checkout_branch", "git_prepare_pull_request_thread",
  "git_delete_branch", "git_init", "git_apply_patch", "publish_repository", "forge_providers",
  "pull_request_list", "pull_request_get", "pull_request_run_action", "pull_request_update", "pull_request_comment",
  "pull_request_update_comment", "pull_request_submit_review", "pull_request_reply_thread",
  "pull_request_set_thread_resolution", "pull_request_set_reaction", "pull_request_set_file_viewed",
  "pull_request_request_reviewers", "pull_request_set_labels", "pull_request_set_assignees", "pull_request_set_milestone",
  "pull_request_capabilities", "pull_request_reviewer_candidates", "pull_request_label_candidates",
  "pull_request_base_candidates", "pull_request_assignee_candidates", "pull_request_milestone_candidates",
  "pull_request_check_log", "pull_request_workflow_runs", "pull_request_deployments",
  "issue_get", "issue_comments", "issue_search", "issue_write",
  "pull_request_timeline", "pull_request_viewed_files", "pull_request_diff", "pull_request_diff_file_contents",
  "pull_request_linked_threads", "thread_pull_request", "link_thread_pull_request", "unlink_thread_pull_request",
  "watch_thread_pull_request",
]);
/** Settings of another machine (host_status.remoteSettings). */
export const REMOTE_SETTINGS_COMMAND_TYPES: ReadonlySet<string> = new Set<string>([
  "update_settings", "refresh_providers", "set_provider_instance", "delete_provider_instance",
]);
/** Provider setup for another machine: sent only when the host says it forwards these (host_status
 * remoteProviderSetup). An older host drops the unknown machine and would install or sign out on itself. */
export const REMOTE_PROVIDER_SETUP_COMMAND_TYPES: ReadonlySet<string> = new Set<string>([
  "provider_install_start", "provider_install_cancel", "provider_auth_logout",
]);
/** Provider sign-in and ACP registry steps the host runs on another machine when its host_status
 * says remoteProviderFlows; the owning machine runs them with its own CLI and credential store. */
export const REMOTE_PROVIDER_FLOW_COMMAND_TYPES: ReadonlySet<string> = new Set<string>([
  "provider_auth_start", "provider_auth_respond", "provider_auth_cancel", "accept_acp_registry_url_auth",
  "search_acp_registry", "prepare_acp_registry_agent", "list_acp_registry_sessions",
  // CLI update and removal, a pasted sign-in address and a registry binary uninstall (crates/goat2-host-peer
  // remote_settings.rs ALLOWED_PROVIDER_FLOW_TYPES).
  "update_provider", "provider_install_remove", "provider_auth_complete", "uninstall_acp_registry_managed_binary",
]);
/** Settings > Bots & Channels frames a client sends with machine only when host_status.remoteBots. */
export const REMOTE_BOT_COMMAND_TYPES: ReadonlySet<string> = new Set<string>([
  "list_bots", "create_bot", "update_bot", "archive_bot", "restore_bot", "delete_bot", "slack_channel",
  "bot_channel", "reset_bot_memory",
]);
/** Routines on another computer, sent with machine only when host_status.remoteRoutines. The frames that answer with a new
 * webhook secret or URL token (rotate_scheduled_task_webhook_token, rotate_webhook_token) name no other computer. */
export const REMOTE_ROUTINE_COMMAND_TYPES: ReadonlySet<string> = new Set<string>([
  "list_scheduled_tasks", "create_scheduled_task", "update_scheduled_task", "delete_scheduled_task", "run_scheduled_task",
  "test_gate_script", "list_webhook_deliveries", "test_webhook_task", "replay_webhook_delivery",
]);
/** Settings > Skills & MCP for another machine (host_status.remoteSkillsMcp). A rescan with a thread is the composer's
 * thread skills path (remoteSkills), gated elsewhere. */
export const REMOTE_SKILLS_MCP_COMMAND_TYPES: ReadonlySet<string> = new Set<string>([
  "rescan_global_skills", "remove_global_skill", "patch_mcp_server", "remove_mcp_server",
]);

/** The host_status flags the gates read; a null capability means no status yet. */
export interface RemoteCommandGateFlags {
  readonly remotePanels: boolean;
  readonly remoteSettings: boolean;
  readonly remoteStorageSupported: boolean | null;
  readonly remoteProviderSetup: boolean;
  readonly remoteProviderFlowsSupported: boolean | null;
  readonly remoteMcpEdit: boolean;
  readonly remoteSourceControl: boolean;
  readonly remoteComputerUse: boolean;
  readonly remoteDevices: boolean;
  readonly remoteSecrets: boolean;
  readonly remoteMemory: boolean;
  readonly remoteFleetRouting: boolean;
  readonly cloudAgents: boolean;
  readonly remoteBots: boolean;
  readonly remoteRoutines: boolean;
  readonly remoteSkillsMcp: boolean;
  /** patch_provider_accounts (host_status.multiAccountSettings). */
  readonly multiAccountSettingsSupported: boolean | null;
}

/** The caller's refusal texts (translated or naming the product surface). */
export interface RemoteCommandGateErrors {
  readonly settingsOutdated: (machine: MachineRef) => CommandError;
  readonly providerFlowsOutdated: (machine: MachineRef) => CommandError;
  readonly storageOutdated: (machine: MachineRef) => CommandError;
}

type GatedBody = { readonly type: string };
const machineOf = (body: GatedBody) => (body as { machine?: MachineRef }).machine;
const threadOf = (body: GatedBody) => (body as { threadId?: string }).threadId;

/** This host cannot run Files, terminal and Git on another machine. */
export function remotePanelsOutdatedError(machine: MachineRef) {
  const label = machine.name.trim() || machine.nodeId;
  return {
    code: "unavailable" as const,
    reason: "remote_outdated",
    message: `This host runs an older GOAT 2; update it to use remote Files, terminal and Git on ${label}.`,
    retryable: false,
  };
}

/** A panel command (Files, terminal, Git, pull requests) for another machine a host without remotePanels would run on
 * itself. Another machine's own CLIs (Settings > Source Control, forge_providers without a thread) are a settings read. */
export function remotePanelCapabilityBlock(body: GatedBody, remotePanels: boolean) {
  if (remotePanels) return null;
  const machine = machineOf(body);
  if (!machine) return null;
  const isThreadScopedListRefs = body.type === "list_refs" && Boolean(threadOf(body));
  if (!REMOTE_PANEL_COMMAND_TYPES.has(body.type) && !isThreadScopedListRefs) return null;
  if (body.type === "forge_providers" && !threadOf(body)) return null;
  return remotePanelsOutdatedError(machine);
}

/** A Settings command for another machine the host does not forward (each Settings page has its own remote* flag). */
export function remoteSettingsCapabilityBlock(body: GatedBody, flags: RemoteCommandGateFlags, errors: RemoteCommandGateErrors): CommandError | null {
  const target = machineOf(body);
  const gate = (supported: boolean) => (target && !supported ? errors.settingsOutdated(target) : null);
  if (body.type === "run_storage_cleanup" || body.type === "subscribe_storage_cleanup") {
    return target && flags.remoteStorageSupported !== true ? errors.storageOutdated(target) : null;
  }
  if (body.type === "patch_provider_accounts") return gate(flags.multiAccountSettingsSupported === true);
  if (REMOTE_PROVIDER_SETUP_COMMAND_TYPES.has(body.type)) return gate(flags.remoteProviderSetup);
  if (body.type === "upsert_mcp_server") return gate(flags.remoteMcpEdit);
  if (body.type === "forge_github_app" || (body.type === "forge_providers" && !threadOf(body))) return gate(flags.remoteSourceControl);
  if (
    body.type === "computer_use_permissions" ||
    body.type === "computer_use_install_driver" ||
    body.type === "list_computer_use_apps" ||
    body.type === "revoke_computer_use_app"
  ) {
    return gate(flags.remoteComputerUse);
  }
  if (body.type === "device_settings") return gate(flags.remoteDevices);
  if (body.type === "list_secrets" || body.type === "create_secret" || body.type === "rotate_secret" || body.type === "revoke_secret") {
    return gate(flags.remoteSecrets);
  }
  if (body.type.startsWith("memory_") && body.type !== "memory_turn_receipt") return gate(flags.remoteMemory);
  if (body.type === "fleet_routing") return gate(flags.remoteFleetRouting);
  if (body.type === "cloud_agent") return gate(flags.cloudAgents);
  if (REMOTE_BOT_COMMAND_TYPES.has(body.type)) return gate(flags.remoteBots);
  if (REMOTE_ROUTINE_COMMAND_TYPES.has(body.type)) return gate(flags.remoteRoutines);
  if (REMOTE_SKILLS_MCP_COMMAND_TYPES.has(body.type) && !threadOf(body)) return gate(flags.remoteSkillsMcp);
  if (target && REMOTE_PROVIDER_FLOW_COMMAND_TYPES.has(body.type) && flags.remoteProviderFlowsSupported !== true) {
    return errors.providerFlowsOutdated(target);
  }
  if (flags.remoteSettings || !target || !REMOTE_SETTINGS_COMMAND_TYPES.has(body.type)) return null;
  return errors.settingsOutdated(target);
}

/** The first refusal of either gate, panels first (the order the client checks them before sending). */
export function remoteCommandCapabilityBlock(body: GatedBody, flags: RemoteCommandGateFlags, errors: RemoteCommandGateErrors): CommandError | null {
  return remotePanelCapabilityBlock(body, flags.remotePanels) ?? remoteSettingsCapabilityBlock(body, flags, errors);
}
