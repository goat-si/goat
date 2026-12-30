import type { ClientFrame, HostSettings, ModelSelection, RunningSessionSwitchPolicy } from "@goat2/contracts-rs";
import { DEFAULT_PROACTIVE_BOT_SETTINGS } from "./proactive.ts";

export const DEFAULT_TEXT_GENERATION_MODEL_SELECTION: ModelSelection = {
  instanceId: "codex",
  model: "gpt-6-luna",
  options: [{ id: "reasoningEffort", value: "low" }],
};

// Fields omitted from HostSettings::default() JSON; clients must not synthesize values for them.
export const HOST_SETTINGS_ABSENT_BY_DEFAULT = [
  "worktreeCleanup",
  "lanConnections",
  "directMode",
  "cliProxyEndpoint",
  "publicWebhookBaseUrl",
  "pullRequestWatchPolicySupported",
  "memoryDreamAuthorizedProviders",
  "allowedModelProviders",
  "enableComputerScreenCapture",
  "keepAwakeDisplay",
  "artifactStorageLimitGiB",
  "projectServerIdleMinutes",
  "projectServerMaxPerProject",
  "projectServerMaxGlobal",
  "projectServerMemoryCapMiB",
  "hubStandbyReplication",
  "hubStandbyMachines",
  "driverDefaultAccounts",
  "providerAccountOrder",
  "pausedAccounts",
  "automaticAccountSwitching",
  "excludeApiKeysFromAutoSwitch",
  "codexAllowExtraCredits",
  "runningSessionSwitchPolicy",
  "claudeOAuthUsageChecks",
  "vaultFenceEnabled",
  "enforceWorkspaceTransferInFullAccess",
  "modelFavorites",
  "automaticUpdateWindow",
] as const;

type HostSettingsAbsentByDefault = (typeof HOST_SETTINGS_ABSENT_BY_DEFAULT)[number];

type HostSettingsDefaults = Required<Omit<HostSettings, HostSettingsAbsentByDefault>>;

const defaults = {
  goatBotAlerts: "needs_you",
  newWorktreesStartFromOrigin: true,
  textGenerationModelSelection: DEFAULT_TEXT_GENERATION_MODEL_SELECTION,
  sourceControlWritingStyle: "repo_conventions",
  githubAccountChoices: {},
  sourceControlCustomInstructions: "",
  followChangeRequestTemplates: true,
  threadTitleInstructions: "",
  disabledGlobalSkills: [],
  agentToolListing: "core",
  enableAgentThemeWrites: false,
  mcpLazyStartServers: [],
  mcpEagerServers: [],
  disabledBuiltInSkills: [],
  mcpServers: {},
  storageCleanup: {
    worktreeKeepWhen: "uncommitted-changes",
    worktreeAfterDays: 7,
    worktreeSettledAfterDays: null,
    worktreeOnMerge: true,
    worktreeOnDelete: true,
    worktreeUnchanged: false,
    worktreeOnArchive: true,
    worktreeSnapshotChanges: true,
    worktreeKeepRecent: 15,
    worktreeCleanupPreview: true,
    worktreeSnapshotDays: 30,
  },
  snoozePresets: [
    { kind: "after", minutes: 60 },
    { kind: "after", minutes: 180 },
    { kind: "at", day: "today", time: "18:00" },
    { kind: "at", day: "tomorrow", time: "09:00" },
    { kind: "at", day: "monday", time: "09:00" },
  ],
  snoozeLimitedThreads: false,
  autoResumeLimitedThreads: false,
  keepAwakeWhileAgentsWork: true,
  automaticRuntimeUpdates: true,
  automaticServerUpdates: true,
  computerUseEnabled: true,
  cuaStrictInputGuards: false,
  finalConfirm: false,
  promptSuggestions: true,
  defaultExecutionMachine: "last",
  enableAgentBrowserAccess: true,
  blockedBrowserHosts: [],
  browserCaptureRedaction: "skip-localhost",
  showAgentCursor: true,
  cursorNameLabel: "minimal",
  cursorWindowBorder: true,
  memoryEnabled: true,
  memorySyncEnabled: true,
  memoryEpisodicRetention: "90d",
  memoryDreamEnabled: true,
  memoryDreamRequireL1Approval: false,
  memoryDreamModel: { mode: "auto" },
  memorySemanticEnabled: true,
  automaticGitFetchInterval: 30_000,
  sidebarAutoSettleOnMerge: true,
  sidebarAutoSettleKeepPullRequests: false,
  tailscaleProxyRouting: false,
  cliProxyEnabled: false,
  providerOrder: [],
  remoteLiveAccess: { devices: "control", desktop: "control", browser: "control" },
  pullRequestWatchPolicy: {
    checksFailed: "react",
    checksPassed: "react",
    conflicts: "react",
    humanRemarks: "react",
    botRemarks: "ignore",
    allowedBotLogins: [],
    conflictMaxIdleDays: 3,
  },
  notifications: {
    turnCompleteMode: "unfocused",
    phoneDelivery: "always",
    phoneOnlyWhenAway: false,
    awayAfterSecs: 60,
    heldEscalationSecs: 30,
    muteExemptNeedsYou: true,
  },
  proactiveBot: DEFAULT_PROACTIVE_BOT_SETTINGS,
} satisfies HostSettingsDefaults;

// Tested against HostSettingsFile schema; new HostSettings fields must join `defaults` or HOST_SETTINGS_ABSENT_BY_DEFAULT.
export const DEFAULT_HOST_SETTINGS: Readonly<HostSettings> = defaults;

export function effectiveComputerUseEnabled(
  settings: Pick<HostSettings, "computerUseEnabled">,
): boolean {
  return settings.computerUseEnabled ?? true;
}

export function effectiveAutomaticAccountSwitching(
  settings: Pick<HostSettings, "automaticAccountSwitching">,
): boolean {
  return settings.automaticAccountSwitching ?? true;
}

export function effectiveRunningSessionSwitchPolicy(
  settings: Pick<HostSettings, "runningSessionSwitchPolicy">,
): RunningSessionSwitchPolicy {
  return settings.runningSessionSwitchPolicy ?? "restart";
}

export function isBuiltInSkillDisabled(
  settings: Pick<HostSettings, "disabledBuiltInSkills">,
  name: string,
): boolean {
  return settings.disabledBuiltInSkills.indexOf(name) !== -1;
}

// Preserves order and unknown newer-host skill names while deduping.
export function nextDisabledBuiltInSkills(
  current: ReadonlyArray<string>,
  name: string,
  enabled: boolean,
): string[] {
  const next: string[] = [];
  for (const entry of current) {
    if (enabled && entry === name) continue;
    if (next.indexOf(entry) === -1) next.push(entry);
  }
  if (!enabled && next.indexOf(name) === -1) next.push(name);
  return next;
}

export type UpdateSettingsBody = Omit<
  Extract<ClientFrame, { type: "update_settings" }>,
  "type" | "reqId" | "clientRequestId" | "machine"
>;
