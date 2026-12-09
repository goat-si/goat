// readHostStatusFlags (Part 3 Wave 7): the one reading of a host_status the web host client and the phone wire share.
// Every rule is pinned per event; the reset value equals the field defaults the web client declared before the move.
import { describe, expect, it } from "vitest";
import { UNKNOWN_HOST_STATUS_FLAGS, readHostStatusFlags, type HostStatusFlags } from "./hostStatusFlags.ts";
import { REMOTE_HOST_CAPABILITY_FLAGS, extractRemoteHostCapabilities } from "./remoteCaps.ts";

const TRI_ERROR_FALSE = ["remotePanels", "remoteSettings", "remoteStorage", "remoteProviderFlows", "remoteThreadContext"] as const;
const TRI_NULL = [
  "remoteMarkRead", "remoteThreadCommands", "remoteDeleteArchive", "remoteSecretAnswers", "remoteAssets", "remoteSkills",
  "remoteSideChatFork", "remoteMoreThreadCommands", "remoteThreadWorkspace", "remoteMergeAndReceipts", "remoteRemoveWorktree",
  "remoteWorktreeScripts", "remotePreview",
] as const;
const BOOL = [
  "remoteProviderSetup", "remoteSkillsMcp", "remoteMcpEdit", "remoteSourceControl", "remoteComputerUse", "remoteDevices",
  "remoteMemory", "remoteSecrets", "remoteArtifacts", "remoteBots", "remoteFleetRouting",
] as const;
const supported = (flag: string) => `${flag}Supported` as keyof HostStatusFlags;

/** Every flag a host_status can carry, set to one value. */
const statusWith = (value: unknown): Record<string, unknown> => ({
  type: "host_status",
  ...Object.fromEntries(REMOTE_HOST_CAPABILITY_FLAGS.map((flag) => [flag, value])),
  workspaceFilesThreadScope: value, vcsLiveStatus: value, botModelPolicy: value, softDeleteReceipts: value, botChatTabs: value,
  storageCleanupBackground: value, checkpointRevertMarkers: value, decisionFreeText: value, threadPrTracking: value,
  slackChannel: value, fleetUsage: value,
});

describe("readHostStatusFlags", () => {
  it("reads as the web client's former field defaults with no status", () => {
    expect(readHostStatusFlags(null, "reset")).toEqual(UNKNOWN_HOST_STATUS_FLAGS);
    expect(UNKNOWN_HOST_STATUS_FLAGS).toEqual({
      workspaceFilesThreadScope: false, remoteCaps: null, remotePanels: false, remotePanelsSupported: null,
      vcsLiveStatusSupported: null, remoteSettings: false, remoteSettingsSupported: null, remoteProviderSetup: false,
      remoteProviderFlowsSupported: null, remoteStorageSupported: null, remoteSkillsMcp: false, remoteMcpEdit: false,
      remoteSourceControl: false, remoteComputerUse: false, remoteDevices: false, remoteMemory: false, remoteSecrets: false,
      remoteArtifacts: false, remoteBots: false, remoteFleetRouting: false, remoteThreadContextSupported: null,
      botModelPolicySupported: null, remoteMarkReadSupported: null, remoteThreadCommandsSupported: null,
      remoteDeleteArchiveSupported: null, softDeleteReceipts: null, botChatTabs: false, remoteSecretAnswersSupported: null,
      remoteAssetsSupported: null, remoteSkillsSupported: null, remoteSideChatForkSupported: null,
      remoteMoreThreadCommandsSupported: null, remoteThreadWorkspaceSupported: null, remoteMergeAndReceiptsSupported: null,
      remoteRemoveWorktreeSupported: null, remoteWorktreeScriptsSupported: null, storageCleanupBackgroundSupported: false,
      checkpointRevertMarkersSupported: null, remotePreviewSupported: null, decisionFreeTextSupported: null,
      threadPrTrackingSupported: null, slackChannelSupported: null, fleetUsageSupported: null, pullRequestMethods: new Set(),
    });
  });

  it("reads every flag true from a status that sets them", () => {
    const flags = readHostStatusFlags(statusWith(true), "status");
    expect(flags.remoteCaps).toEqual(extractRemoteHostCapabilities(statusWith(true)));
    for (const flag of [...TRI_ERROR_FALSE, ...TRI_NULL]) expect(flags[supported(flag)], flag).toBe(true);
    for (const flag of BOOL) expect(flags[flag], flag).toBe(true);
    expect(flags.remotePanels).toBe(true);
    expect(flags.remoteSettings).toBe(true);
    for (const key of ["workspaceFilesThreadScope", "vcsLiveStatusSupported", "botModelPolicySupported", "softDeleteReceipts", "botChatTabs",
      "storageCleanupBackgroundSupported", "checkpointRevertMarkersSupported", "decisionFreeTextSupported", "threadPrTrackingSupported",
      "slackChannelSupported", "fleetUsageSupported"] as const) expect(flags[key], key).toBe(true);
  });

  it("reads a status without the fields as an older host: false, except softDeleteReceipts stays unknown", () => {
    const flags = readHostStatusFlags({ type: "host_status" }, "status");
    for (const flag of [...TRI_ERROR_FALSE, ...TRI_NULL]) expect(flags[supported(flag)], flag).toBe(false);
    for (const flag of BOOL) expect(flags[flag], flag).toBe(false);
    expect(flags.softDeleteReceipts).toBeNull();
    expect(flags.vcsLiveStatusSupported).toBe(false);
    expect(flags.botModelPolicySupported).toBe(false);
    expect(flags.checkpointRevertMarkersSupported).toBe(false);
    expect(flags.decisionFreeTextSupported).toBe(false);
    expect(flags.threadPrTrackingSupported).toBe(false);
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

