// The host_status flags a host client acts on (Part 3 Wave 7, from the web host client's host status watcher and the
// phone wire's host_status block): one reading both share. The web feed hands over its event with the status: remote*
// capabilities and the status-only flags come from a "status" event only; a refused feed ("error") reads the flags the
// web client then treats as unsupported as false, the rest as unknown (null); "reset" (no status yet) is UNKNOWN.
import { hostStatusBotModelPolicy } from "@goat2/contracts-rs";
import { extractRemoteHostCapabilities, type RemoteHostCapabilities } from "./remoteCaps.ts";

export type HostStatusFlagEvent = "status" | "error" | "reset";

export interface HostStatusFlags {
  readonly push: boolean;
  readonly launchPages: boolean;
  readonly crossMachineLaunchPages: boolean;
  readonly descendantPages: boolean;
  readonly fleetThreadPages: boolean;
  /** host_status.externalJobs: jobs that outside agents started, and project pages without their threads. */
  readonly externalJobs: boolean;
  /** host_status.archivedPages: the host serves archived threads in pages (archived_pages/1). */
  readonly archivedPages: boolean;
  /** host_status.workspaceFilesThreadScope: workspace file frames may name a thread. */
  readonly workspaceFilesThreadScope: boolean;
  /** Every remote* flag of the latest status (extractRemoteHostCapabilities); null without one. */
  readonly remoteCaps: RemoteHostCapabilities | null;
  readonly remotePanels: boolean;
  readonly remotePanelsSupported: boolean | null;
  readonly vcsLiveStatusSupported: boolean | null;
  readonly remoteSettings: boolean;
  readonly remoteSettingsSupported: boolean | null;
  /** host_status.remoteProviderSetup: provider install and sign-out run on another machine. */
  readonly remoteProviderSetup: boolean;
  /** host_status.remoteProviderFlows: this host runs provider steps on another machine; null until a status. */
  readonly remoteProviderFlowsSupported: boolean | null;
  /** host_status.remoteStorage: Settings > Storage frames for another machine are forwarded; null before a status. */
  readonly remoteStorageSupported: boolean | null;
  readonly remoteSkillsMcp: boolean;
  /** host_status.remoteMcpEdit: this host adds and changes MCP servers on another machine (upsert_mcp_server). */
  readonly remoteMcpEdit: boolean;
  /** host_status.remoteSourceControl: Settings > Source Control on another machine. */
  readonly remoteSourceControl: boolean;
  /** host_status.remoteComputerUse: another machine's computer-use permissions and always-allowed apps. */
  readonly remoteComputerUse: boolean;
  /** host_status.remoteDevices: Settings > Devices on another machine. */
  readonly remoteDevices: boolean;
  readonly remoteBoard: boolean;
  /** host_status.remoteMemory: Settings > Memory on another machine. */
  readonly remoteMemory: boolean;
  /** host_status.remoteSecrets: Settings > Security & System > Secrets on another machine. */
  readonly remoteSecrets: boolean;
  readonly remoteArtifacts: boolean;
  /** host_status.remoteBots: Settings > Bots & Channels on another machine. */
  readonly remoteBots: boolean;
  /** host_status.remoteRoutines: Routines on another computer. */
  readonly remoteRoutines: boolean;
  /** host_status.remoteFleetRouting: Fleet > Routing's Remote MCP Connect on another machine. */
  readonly remoteFleetRouting: boolean;
  /** host_status.cloudAgents: this host sends cloud_agent for its own accounts and another machine's. */
  readonly cloudAgents: boolean;
  /** host_status.projectServers: this host keeps local servers for projects and takes the project_server_* commands. */
  readonly projectServers: boolean;
  /** host_status.markReadMany: this host takes mark_read_many, for another machine's threads too. */
  readonly markReadMany: boolean;
  /** host_status.readAttended: this host takes attended on both. */
  readonly readAttended: boolean;
  readonly remoteThreadContextSupported: boolean | null;
  /** host_status.botModelPolicy: one-reply overrides, approved fallbacks, actualExecution; null before a status. */
  readonly botModelPolicySupported: boolean | null;
  /** host_status.quotedReply: send_input.quotedMessage and rewind_branch.editedInputId; null before a status. */
  readonly quotedReplySupported: boolean | null;
  /** The host forwards mark_read for another machine's thread; null until a status. */
  readonly remoteMarkReadSupported: boolean | null;
  /** The host forwards the other thread commands naming another machine. */
  readonly remoteThreadCommandsSupported: boolean | null;
  /** The host forwards delete_thread / archive_thread for another machine's thread. */
  readonly remoteDeleteArchiveSupported: boolean | null;
  /** host_status.softDeleteReceipts: false = delete is permanent; null until a status or from an older host. */
  readonly softDeleteReceipts: boolean | null;
  /** host_status.botChatTabs (#4246): the host opens, closes and reopens bot chat tabs. */
  readonly botChatTabs: boolean;
  /** This host stores the execution setting and bot work machine. */
  readonly executionMachineDefaults: boolean;
  readonly remoteSecretAnswersSupported: boolean | null;
  readonly remoteAssetsSupported: boolean | null;
  readonly remoteSkillsSupported: boolean | null;
  readonly remoteSideChatForkSupported: boolean | null;
  readonly remoteMoreThreadCommandsSupported: boolean | null;
  readonly remoteThreadWorkspaceSupported: boolean | null;
  readonly remoteMergeAndReceiptsSupported: boolean | null;
  readonly remoteRemoveWorktreeSupported: boolean | null;
  readonly remoteWorktreeScriptsSupported: boolean | null;
  /** host_status.storageCleanupBackground: cleanup commands may ask for an answer at once. */
  readonly storageCleanupBackgroundSupported: boolean;
  /** The host marks checkpoint-reverted turns itself (host_status checkpointRevertMarkers). */
  readonly checkpointRevertMarkersSupported: boolean | null;
  /** host_status.checkpointRestorePlan: checkpoint_restore (dry-run plan, apply) and checkpoint_redo (part 2-02). */
  readonly checkpointRestorePlanSupported: boolean | null;
  readonly remotePreviewSupported: boolean | null;
  /** The host takes a typed answer to a durable decision (host_status decisionFreeText). */
  readonly decisionFreeTextSupported: boolean | null;
  /** host_status.threadPrTracking: the host serves subscribe_pull_request_refreshes; null before a status. */
  readonly threadPrTrackingSupported: boolean | null;
  /** host_status.slackChannel: the host runs Slack. */
  readonly slackChannelSupported: boolean | null;
  /** host_status.fleetUsage: the host serves subscribe_fleet_usage. */
  readonly fleetUsageSupported: boolean | null;
  /** host_status.threadFind: the host serves find_in_thread (host-side Cmd+F scan). */
  readonly threadFindSupported: boolean | null;
  /** host_status.conversationBranching: the host serves rewind_branch and switch_branch (< 1/2 >). */
  readonly conversationBranchingSupported: boolean | null;
  /** host_status.remoteConversationBranching: the host forwards rewind_branch, switch_branch, checkpoint_restore and
   * checkpoint_redo of a thread on another machine. */
  readonly remoteConversationBranchingSupported: boolean | null;
  /** host_status.multiAccountSettings: the host answers patch_provider_accounts, for its own accounts and for those of
   * another machine; null before a status, false from an older host. */
  readonly multiAccountSettingsSupported: boolean | null;
  /** host_status.pullRequestMethods: the pull request methods the host serves; empty without a status. */
  readonly pullRequestMethods: ReadonlySet<string>;
}

type StatusFields = Readonly<Record<string, unknown>>;

/** The flags of one host status (null: none) delivered with its feed event. */
export function readHostStatusFlags(status: object | null | undefined, event: HostStatusFlagEvent): HostStatusFlags {
  const s = (status ?? null) as StatusFields | null;
  const caps = event === "status" ? extractRemoteHostCapabilities(s) : null;
  const errorFalse = (flag: keyof RemoteHostCapabilities) => (caps ? caps[flag] : event === "error" ? false : null);
  const nullable = (flag: keyof RemoteHostCapabilities) => caps?.[flag] ?? null;
  const known = (field: string) => (event === "status" ? s?.[field] === true : null);
  const on = (field: string) => known(field) === true;
  const has = (flag: keyof RemoteHostCapabilities) => caps?.[flag] === true;
  const remotePanelsSupported = errorFalse("remotePanels");
  const remoteSettingsSupported = errorFalse("remoteSettings");
  const methods = s?.pullRequestMethods;
  return {
    push: on("push"),
    launchPages: on("launchPages"),
    crossMachineLaunchPages: on("crossMachineLaunchPages"),
    descendantPages: on("descendantPages"),
    fleetThreadPages: on("fleetThreadPages"),
    externalJobs: on("externalJobs"),
    archivedPages: on("archivedPages"),
    workspaceFilesThreadScope: s?.workspaceFilesThreadScope === true,
    remoteCaps: caps,
    remotePanels: remotePanelsSupported === true,
    remotePanelsSupported,
    vcsLiveStatusSupported: event === "status" ? s?.vcsLiveStatus === true : event === "error" ? false : null,
    remoteSettings: remoteSettingsSupported === true,
    remoteSettingsSupported,
    remoteProviderSetup: has("remoteProviderSetup"),
    remoteProviderFlowsSupported: errorFalse("remoteProviderFlows"),
    remoteStorageSupported: errorFalse("remoteStorage"),
    remoteSkillsMcp: has("remoteSkillsMcp"),
    remoteMcpEdit: has("remoteMcpEdit"),
    remoteSourceControl: has("remoteSourceControl"),
    remoteComputerUse: has("remoteComputerUse"),
    remoteDevices: has("remoteDevices"),
    remoteBoard: has("remoteBoard"),
    remoteMemory: has("remoteMemory"),
    remoteSecrets: has("remoteSecrets"),
    remoteArtifacts: has("remoteArtifacts"),
    remoteBots: has("remoteBots"),
    remoteRoutines: has("remoteRoutines"),
    remoteFleetRouting: has("remoteFleetRouting"),
    cloudAgents: on("cloudAgents"),
    projectServers: on("projectServers"),
    markReadMany: on("markReadMany"),
    readAttended: on("readAttended"),
    remoteThreadContextSupported: errorFalse("remoteThreadContext"),
    botModelPolicySupported: event === "status" ? hostStatusBotModelPolicy(s) : event === "error" ? false : null,
    quotedReplySupported: event === "status" ? s?.quotedReply === true : event === "error" ? false : null,
    remoteMarkReadSupported: nullable("remoteMarkRead"),
    remoteThreadCommandsSupported: nullable("remoteThreadCommands"),
    remoteDeleteArchiveSupported: nullable("remoteDeleteArchive"),
    softDeleteReceipts: event === "status" && typeof s?.softDeleteReceipts === "boolean" ? s.softDeleteReceipts : null,
    botChatTabs: on("botChatTabs"),
    executionMachineDefaults: on("executionMachineDefaults"),
    remoteSecretAnswersSupported: nullable("remoteSecretAnswers"),
    remoteAssetsSupported: nullable("remoteAssets"),
    remoteSkillsSupported: nullable("remoteSkills"),
    remoteSideChatForkSupported: nullable("remoteSideChatFork"),
    remoteMoreThreadCommandsSupported: nullable("remoteMoreThreadCommands"),
    remoteThreadWorkspaceSupported: nullable("remoteThreadWorkspace"),
    remoteMergeAndReceiptsSupported: nullable("remoteMergeAndReceipts"),
    remoteRemoveWorktreeSupported: nullable("remoteRemoveWorktree"),
    remoteWorktreeScriptsSupported: nullable("remoteWorktreeScripts"),
    storageCleanupBackgroundSupported: on("storageCleanupBackground"),
    checkpointRevertMarkersSupported: known("checkpointRevertMarkers"),
    checkpointRestorePlanSupported: known("checkpointRestorePlan"),
    remotePreviewSupported: nullable("remotePreview"),
    decisionFreeTextSupported: known("decisionFreeText"),
    threadPrTrackingSupported: known("threadPrTracking"),
    slackChannelSupported: known("slackChannel"),
    fleetUsageSupported: known("fleetUsage"),
    threadFindSupported: known("threadFind"),
    conversationBranchingSupported: known("conversationBranching"),
    remoteConversationBranchingSupported: nullable("remoteConversationBranching"),
    multiAccountSettingsSupported: known("multiAccountSettings"),
    pullRequestMethods: new Set(event === "status" && Array.isArray(methods) ? methods.filter((m): m is string => typeof m === "string") : []),
  };
}

/** No status yet (before the first host_status, after a reset or close). */
export const UNKNOWN_HOST_STATUS_FLAGS: HostStatusFlags = readHostStatusFlags(null, "reset");


/** The order the web host client has always taken a new status in: each stage writes some flags of the new status onto
 * the current ones, and the client runs one effect after it, so a callback an effect calls synchronously sees exactly the
 * flags it saw before the move (remote panel watches before Settings, remote storage before Settings feeds, remote
 * preview before the outbox). Stage 0 writes the panel flags, 1 the Settings and storage flags, 2 the Settings pages
 * flags, 3 everything but the flags the outbox waits for, 4 those. */
export const HOST_STATUS_FLAG_STAGES: ReadonlyArray<ReadonlyArray<keyof HostStatusFlags>> = (() => {
  const panels: Array<keyof HostStatusFlags> = ["workspaceFilesThreadScope", "remoteCaps", "vcsLiveStatusSupported", "remotePanelsSupported", "remotePanels"];
  const storage: Array<keyof HostStatusFlags> = ["remoteSettingsSupported", "remoteSettings", "remoteProviderSetup", "remoteStorageSupported"];
  const settings: Array<keyof HostStatusFlags> = ["remoteSkillsMcp", "remoteMcpEdit", "remoteSourceControl", "remoteComputerUse", "remoteDevices",
    "remoteBoard", "remoteMemory", "remoteSecrets", "remoteArtifacts", "remoteBots", "remoteRoutines", "remoteFleetRouting", "cloudAgents"];
  const outbox: Array<keyof HostStatusFlags> = ["decisionFreeTextSupported", "remoteThreadContextSupported", "botModelPolicySupported", "quotedReplySupported"];
  const staged = new Set([...panels, ...storage, ...settings, ...outbox]);
  const rest = (Object.keys(UNKNOWN_HOST_STATUS_FLAGS) as Array<keyof HostStatusFlags>).filter((key) => !staged.has(key));
  return [panels, storage, settings, rest, outbox];
})();

/** current with stage n (0-4, HOST_STATUS_FLAG_STAGES) of next written onto it. */
export function applyHostStatusFlagStage(current: HostStatusFlags, next: HostStatusFlags, stage: number): HostStatusFlags {
  const keys = HOST_STATUS_FLAG_STAGES[stage] ?? [];
  return { ...current, ...Object.fromEntries(keys.map((key) => [key, next[key]])) } as HostStatusFlags;
}
