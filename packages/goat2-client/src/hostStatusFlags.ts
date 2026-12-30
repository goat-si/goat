import { hostStatusBotModelPolicy } from "@goat2/contracts-rs";
import { extractRemoteHostCapabilities, type RemoteHostCapabilities } from "./remoteCaps.ts";

export type HostStatusFlagEvent = "status" | "error" | "reset";

export interface HostStatusFlags {
  readonly push: boolean;
  readonly launchPages: boolean;
  readonly crossMachineLaunchPages: boolean;
  readonly descendantPages: boolean;
  readonly fleetThreadPages: boolean;
  readonly externalJobs: boolean;
  readonly archivedPages: boolean;
  readonly workspaceFilesThreadScope: boolean;
  readonly remoteCaps: RemoteHostCapabilities | null;
  readonly remotePanels: boolean;
  readonly remotePanelsSupported: boolean | null;
  readonly vcsLiveStatusSupported: boolean | null;
  readonly remoteSettings: boolean;
  readonly remoteSettingsSupported: boolean | null;
  readonly remoteProviderSetup: boolean;
  readonly remoteProviderFlowsSupported: boolean | null;
  readonly remoteStorageSupported: boolean | null;
  readonly remoteSkillsMcp: boolean;
  readonly remoteMcpEdit: boolean;
  readonly remoteSourceControl: boolean;
  readonly remoteComputerUse: boolean;
  readonly remoteDevices: boolean;
  readonly remoteBoard: boolean;
  readonly remoteMemory: boolean;
  readonly remoteSecrets: boolean;
  readonly remoteArtifacts: boolean;
  readonly remoteBots: boolean;
  readonly remoteRoutines: boolean;
  readonly remoteFleetRouting: boolean;
  readonly cloudAgents: boolean;
  readonly projectServers: boolean;
  readonly markReadMany: boolean;
  readonly readAttended: boolean;
  readonly remoteThreadContextSupported: boolean | null;
  readonly botModelPolicySupported: boolean | null;
  readonly quotedReplySupported: boolean | null;
  readonly remoteMarkReadSupported: boolean | null;
  readonly remoteThreadCommandsSupported: boolean | null;
  readonly remoteDeleteArchiveSupported: boolean | null;
  readonly softDeleteReceipts: boolean | null;
  readonly botChatTabs: boolean;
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
  readonly storageCleanupBackgroundSupported: boolean;
  readonly checkpointRevertMarkersSupported: boolean | null;
  readonly checkpointRestorePlanSupported: boolean | null;
  readonly remotePreviewSupported: boolean | null;
  readonly decisionFreeTextSupported: boolean | null;
  readonly threadPrTrackingSupported: boolean | null;
  readonly slackChannelSupported: boolean | null;
  readonly fleetUsageSupported: boolean | null;
  readonly threadFindSupported: boolean | null;
  readonly conversationBranchingSupported: boolean | null;
  readonly remoteConversationBranchingSupported: boolean | null;
  readonly multiAccountSettingsSupported: boolean | null;
  readonly pullRequestMethods: ReadonlySet<string>;
}

type StatusFields = Readonly<Record<string, unknown>>;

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

export const UNKNOWN_HOST_STATUS_FLAGS: HostStatusFlags = readHostStatusFlags(null, "reset");

/** Staged flag rollout order so synchronous status effects see expected flags (panels -> storage -> settings -> rest -> outbox). */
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

export function applyHostStatusFlagStage(current: HostStatusFlags, next: HostStatusFlags, stage: number): HostStatusFlags {
  const keys = HOST_STATUS_FLAG_STAGES[stage] ?? [];
  return { ...current, ...Object.fromEntries(keys.map((key) => [key, next[key]])) } as HostStatusFlags;
}
