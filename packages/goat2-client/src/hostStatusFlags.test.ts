// readHostStatusFlags (Part 3 Wave 7): the one reading of a host_status the web host client and the phone wire share.
// Every rule is pinned per event; the reset value equals the field defaults the web client declared before the move.
import { describe, expect, it } from "vitest";
import { HOST_STATUS_FLAG_STAGES, UNKNOWN_HOST_STATUS_FLAGS, applyHostStatusFlagStage, readHostStatusFlags, type HostStatusFlags } from "./hostStatusFlags.ts";
import { REMOTE_HOST_CAPABILITY_FLAGS, extractRemoteHostCapabilities } from "./remoteCaps.ts";

const TRI_ERROR_FALSE = ["remotePanels", "remoteSettings", "remoteStorage", "remoteProviderFlows", "remoteThreadContext"] as const;
const TRI_NULL = [
  "remoteMarkRead", "remoteThreadCommands", "remoteDeleteArchive", "remoteSecretAnswers", "remoteAssets", "remoteSkills",
  "remoteSideChatFork", "remoteMoreThreadCommands", "remoteThreadWorkspace", "remoteMergeAndReceipts", "remoteRemoveWorktree",
  "remoteWorktreeScripts", "remotePreview", "remoteConversationBranching",
] as const;
const BOOL = [
  "executionMachineDefaults",
  "remoteProviderSetup", "remoteSkillsMcp", "remoteMcpEdit", "remoteSourceControl", "remoteComputerUse", "remoteDevices",
  "remoteBoard", "remoteMemory", "remoteSecrets", "remoteArtifacts", "remoteBots", "remoteFleetRouting", "cloudAgents", "projectServers",
] as const;
const supported = (flag: string) => `${flag}Supported` as keyof HostStatusFlags;

/** Every flag a host_status can carry, set to one value. */
const statusWith = (value: unknown): Record<string, unknown> => ({
  type: "host_status",
  markReadMany: value,
  readAttended: value,
  launchPages: value,
  crossMachineLaunchPages: value,
  descendantPages: value,
  fleetThreadPages: value,
  archivedPages: value,
  executionMachineDefaults: value,
  ...Object.fromEntries(REMOTE_HOST_CAPABILITY_FLAGS.map((flag) => [flag, value])),
  workspaceFilesThreadScope: value, vcsLiveStatus: value, botModelPolicy: value, softDeleteReceipts: value, botChatTabs: value,
  storageCleanupBackground: value, checkpointRevertMarkers: value, checkpointRestorePlan: value, decisionFreeText: value, threadPrTracking: value,
  threadFind: value, slackChannel: value, fleetUsage: value, conversationBranching: value, multiAccountSettings: value, cloudAgents: value, projectServers: value, quotedReply: value,
});

describe("readHostStatusFlags", () => {
  it("reads as the web client's former field defaults with no status", () => {
    expect(readHostStatusFlags(null, "reset")).toEqual(UNKNOWN_HOST_STATUS_FLAGS);
    expect(UNKNOWN_HOST_STATUS_FLAGS).toEqual({
      push: false, markReadMany: false, readAttended: false, launchPages: false, crossMachineLaunchPages: false, descendantPages: false, fleetThreadPages: false, archivedPages: false, externalJobs: false,
      executionMachineDefaults: false,
      workspaceFilesThreadScope: false, remoteCaps: null, remotePanels: false, remotePanelsSupported: null,
      vcsLiveStatusSupported: null, remoteSettings: false, remoteSettingsSupported: null, remoteProviderSetup: false,
      remoteProviderFlowsSupported: null, remoteStorageSupported: null, remoteSkillsMcp: false, remoteMcpEdit: false,
      remoteSourceControl: false, remoteComputerUse: false, remoteDevices: false, remoteBoard: false, remoteMemory: false, remoteSecrets: false,
      remoteArtifacts: false, remoteBots: false, remoteFleetRouting: false, remoteRoutines: false, cloudAgents: false, projectServers: false, remoteThreadContextSupported: null,
      botModelPolicySupported: null, quotedReplySupported: null, remoteMarkReadSupported: null, remoteThreadCommandsSupported: null,
      remoteDeleteArchiveSupported: null, softDeleteReceipts: null, botChatTabs: false, remoteSecretAnswersSupported: null,
      remoteAssetsSupported: null, remoteSkillsSupported: null, remoteSideChatForkSupported: null,
      remoteMoreThreadCommandsSupported: null, remoteThreadWorkspaceSupported: null, remoteMergeAndReceiptsSupported: null,
      remoteRemoveWorktreeSupported: null, remoteWorktreeScriptsSupported: null, storageCleanupBackgroundSupported: false,
      checkpointRevertMarkersSupported: null, checkpointRestorePlanSupported: null, remotePreviewSupported: null, decisionFreeTextSupported: null,
      threadPrTrackingSupported: null, threadFindSupported: null, slackChannelSupported: null, fleetUsageSupported: null, conversationBranchingSupported: null, remoteConversationBranchingSupported: null, multiAccountSettingsSupported: null, pullRequestMethods: new Set(),
    });
  });

  it("reads every flag true from a status that sets them", () => {
    const flags = readHostStatusFlags(statusWith(true), "status");
    expect(flags.remoteCaps).toEqual(extractRemoteHostCapabilities(statusWith(true)));
    for (const flag of [...TRI_ERROR_FALSE, ...TRI_NULL]) expect(flags[supported(flag)], flag).toBe(true);
    for (const flag of BOOL) expect(flags[flag], flag).toBe(true);
    expect(flags.remotePanels).toBe(true);
    expect(flags.remoteSettings).toBe(true);
    for (const key of ["markReadMany", "readAttended", "launchPages", "crossMachineLaunchPages", "descendantPages", "fleetThreadPages", "archivedPages", "workspaceFilesThreadScope", "vcsLiveStatusSupported", "botModelPolicySupported", "quotedReplySupported", "softDeleteReceipts", "botChatTabs",
      "storageCleanupBackgroundSupported", "checkpointRevertMarkersSupported", "checkpointRestorePlanSupported", "decisionFreeTextSupported", "threadPrTrackingSupported",
      "threadFindSupported", "slackChannelSupported", "fleetUsageSupported", "conversationBranchingSupported", "multiAccountSettingsSupported"] as const) expect(flags[key], key).toBe(true);
  });

  it("reads a status without the fields as an older host: false, except softDeleteReceipts stays unknown", () => {
    const flags = readHostStatusFlags({ type: "host_status" }, "status");
    for (const flag of [...TRI_ERROR_FALSE, ...TRI_NULL]) expect(flags[supported(flag)], flag).toBe(false);
    for (const flag of BOOL) expect(flags[flag], flag).toBe(false);
    expect(flags.softDeleteReceipts).toBeNull();
    expect(flags.vcsLiveStatusSupported).toBe(false);
    expect(flags.botModelPolicySupported).toBe(false);
    expect(flags.quotedReplySupported).toBe(false);
    expect(flags.checkpointRevertMarkersSupported).toBe(false);
    expect(flags.checkpointRestorePlanSupported).toBe(false);
    expect(flags.decisionFreeTextSupported).toBe(false);
    expect(flags.threadPrTrackingSupported).toBe(false);
    expect(flags.threadFindSupported).toBe(false);
    expect(flags.conversationBranchingSupported).toBe(false);
    expect(flags.multiAccountSettingsSupported).toBe(false);
    expect(flags.slackChannelSupported).toBe(false);
    expect(flags.fleetUsageSupported).toBe(false);
    expect(readHostStatusFlags({ type: "host_status", softDeleteReceipts: false }, "status").softDeleteReceipts).toBe(false);
    expect(readHostStatusFlags({ type: "host_status", softDeleteReceipts: "yes" }, "status").softDeleteReceipts).toBeNull();
  });

  it("reads a refused feed as unsupported where the web client did, unknown elsewhere", () => {
    const flags = readHostStatusFlags(null, "error");
    expect(flags.remoteCaps).toBeNull();
    for (const flag of TRI_ERROR_FALSE) expect(flags[supported(flag)], flag).toBe(false);
    for (const flag of TRI_NULL) expect(flags[supported(flag)], flag).toBeNull();
    for (const flag of BOOL) expect(flags[flag], flag).toBe(false);
    expect(flags.vcsLiveStatusSupported).toBe(false);
    expect(flags.botModelPolicySupported).toBe(false);
    expect(flags.quotedReplySupported).toBe(false);
    expect(flags.checkpointRevertMarkersSupported).toBeNull();
    expect(flags.decisionFreeTextSupported).toBeNull();
    expect(flags.softDeleteReceipts).toBeNull();
  });

  it("takes remote caps and status-only flags from a status event only", () => {
    // The web feed replays the latest frame with its event; only "status" carries a status the client trusts.
    const flags = readHostStatusFlags(statusWith(true), "reset");
    expect(flags.remoteCaps).toBeNull();
    expect(flags.remotePanelsSupported).toBeNull();
    expect(flags.botChatTabs).toBe(false);
    expect(flags.executionMachineDefaults).toBe(false);
    expect(flags.storageCleanupBackgroundSupported).toBe(false);
    expect(flags.vcsLiveStatusSupported).toBeNull();
  });

  it("keeps only the string pull request methods", () => {
    const flags = readHostStatusFlags({ type: "host_status", pullRequestMethods: ["pull_request_get", 3, null, "issue_write"] }, "status");
    expect([...flags.pullRequestMethods]).toEqual(["pull_request_get", "issue_write"]);
    expect(readHostStatusFlags({ type: "host_status", pullRequestMethods: "pull_request_get" }, "status").pullRequestMethods.size).toBe(0);
  });

  it("reads non-boolean values as false", () => {
    const flags = readHostStatusFlags(statusWith("true"), "status");
    expect(flags.remotePanelsSupported).toBe(false);
    expect(flags.remoteMarkReadSupported).toBe(false);
    expect(flags.remoteBots).toBe(false);
    expect(flags.workspaceFilesThreadScope).toBe(false);
  });
});


describe("applyHostStatusFlagStage", () => {
  const prev = UNKNOWN_HOST_STATUS_FLAGS;
  const next = readHostStatusFlags(statusWith(true), "status");
  const panels = applyHostStatusFlagStage(prev, next, 0);
  const storage = applyHostStatusFlagStage(panels, next, 1);
  const settings = applyHostStatusFlagStage(storage, next, 2);
  const preview = applyHostStatusFlagStage(settings, next, 3);
  const all = applyHostStatusFlagStage(preview, next, 4);

  it("publishes the panel flags before the Settings flags (a panel refusal callback reads the old Settings flags)", () => {
    expect(panels).toMatchObject({ remotePanels: true, remotePanelsSupported: true, vcsLiveStatusSupported: true, workspaceFilesThreadScope: true });
    expect(panels.remoteCaps).toEqual(next.remoteCaps);
    expect(panels).toMatchObject({ remoteSettings: false, remoteSettingsSupported: null, remoteStorageSupported: null, remoteBots: false });
  });

  it("publishes Settings and storage, then the Settings pages, then everything but the outbox flags", () => {
    expect(storage).toMatchObject({ remoteSettings: true, remoteStorageSupported: true, remoteProviderSetup: true, remoteBots: false, remoteSkillsMcp: false });
    expect(settings).toMatchObject({ remoteBots: true, remoteSkillsMcp: true, remoteFleetRouting: true, remoteProviderFlowsSupported: null, remotePreviewSupported: null });
    expect(preview).toMatchObject({ remoteProviderFlowsSupported: true, remotePreviewSupported: true, softDeleteReceipts: true });
    expect(preview).toMatchObject({ decisionFreeTextSupported: null, remoteThreadContextSupported: null, botModelPolicySupported: null });
    expect(all).toEqual(next);
  });

  it("covers every flag: the stages end at next and each stage only adds", () => {
    const keys = Object.keys(next) as Array<keyof HostStatusFlags>;
    for (const stage of [panels, storage, settings, preview]) expect(Object.keys(stage).sort()).toEqual([...keys].sort());
    expect([...HOST_STATUS_FLAG_STAGES.flat()].sort()).toEqual([...keys].sort());
    expect(new Set(HOST_STATUS_FLAG_STAGES.flat()).size).toBe(keys.length);
  });

  it("writes onto the current flags, so a flag a nested status set in between is not undone by an earlier stage", () => {
    const nested = { ...panels, remoteSettings: true, remoteSettingsSupported: true };
    const after = applyHostStatusFlagStage(nested, readHostStatusFlags({ type: "host_status" }, "status"), 0);
    expect(after.remoteSettings).toBe(true);
    expect(after.remotePanels).toBe(false);
  });
});

