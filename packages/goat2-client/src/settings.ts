// HostSettings defaults and built-in skill toggle helpers shared by web and phone (P3-1).
// Pure TypeScript over the generated contract types: no Node, DOM or newer-than-Hermes APIs.
import type { ClientFrame, HostSettings, ModelSelection, RunningSessionSwitchPolicy } from "@goat2/contracts-rs";
import { DEFAULT_PROACTIVE_BOT_SETTINGS } from "./proactive.ts";

/** crates/goat2-contracts/src/settings.rs default_text_generation_model_selection (v1 model.ts:134,137). */
export const DEFAULT_TEXT_GENERATION_MODEL_SELECTION: ModelSelection = {
  instanceId: "codex",
  model: "gpt-6-luna",
  options: [{ id: "reasoningEffort", value: "low" }],
};

/**
 * HostSettings fields that HostSettings::default() leaves out of its JSON (None or a skipped
 * false). A client must not invent a value for them: an absent lanConnections means "not decided
 * yet" on the host, and an absent directMode means lanConnections decides the mode.
 */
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
  // Account settings: left out while at their defaults (automaticAccountSwitching and
  // excludeApiKeysFromAutoSwitch: absent reads as true).
  "driverDefaultAccounts",
  "providerAccountOrder",
  "pausedAccounts",
  "automaticAccountSwitching",
  "excludeApiKeysFromAutoSwitch",
  "codexAllowExtraCredits",
  "runningSessionSwitchPolicy",
  "claudeOAuthUsageChecks",
  // Left out while off; absent reads as false.
  "vaultFenceEnabled",
  // Left out of the settings feed while empty (#6330; a host that keeps stars says so in phone_hello).
  "modelFavorites",
  // Left out while automatic updates always wait for running threads (#7237).
  "automaticUpdateWindow",
  // Labs: left out while rust, the host's default since Pen Rust Phase 4b; absent reads as rust.
  "penImpl",
] as const;

type HostSettingsAbsentByDefault = (typeof HOST_SETTINGS_ABSENT_BY_DEFAULT)[number];

/** Every HostSettings field the host serializes by default, as a required key. */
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

/**
 * crates/goat2-contracts/src/settings.rs HostSettings::default() as the host serializes it.
 * settings.test.ts compares it with the defaults in the generated HostSettingsFile schema, and a
 * new HostSettings field fails typecheck here until it gets a default or joins
 * HOST_SETTINGS_ABSENT_BY_DEFAULT.
 */
export const DEFAULT_HOST_SETTINGS: Readonly<HostSettings> = defaults;

/** The host reads an absent computerUseEnabled as true (older settings files). */
export function effectiveComputerUseEnabled(
  settings: Pick<HostSettings, "computerUseEnabled">,
): boolean {
  return settings.computerUseEnabled ?? true;
}

/** The host leaves automaticAccountSwitching out while it is on, its default: absent reads as true. */
export function effectiveAutomaticAccountSwitching(
  settings: Pick<HostSettings, "automaticAccountSwitching">,
): boolean {
  return settings.automaticAccountSwitching ?? true;
}

/** What running and limit-stopped threads do when their provider's default account changes: absent means they move. The host
 * reads it the same way (HostSettings::effective_running_session_switch_policy). */
export function effectiveRunningSessionSwitchPolicy(
  settings: Pick<HostSettings, "runningSessionSwitchPolicy">,
): RunningSessionSwitchPolicy {
  return settings.runningSessionSwitchPolicy ?? "restart";
}

/** Whether the host has this built-in skill switched off. Names are open strings on the wire. */
export function isBuiltInSkillDisabled(
  settings: Pick<HostSettings, "disabledBuiltInSkills">,
  name: string,
): boolean {
  return settings.disabledBuiltInSkills.indexOf(name) !== -1;
}

/**
 * The disabledBuiltInSkills list to send after switching one skill on or off. Keeps the existing
 * order and names this client does not know (a newer host's skills), drops duplicates, and never
 * mutates current.
 */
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

/** The update_settings fields a settings screen fills in; transport and machine routing are added per app. */
export type UpdateSettingsBody = Omit<
  Extract<ClientFrame, { type: "update_settings" }>,
  "type" | "reqId" | "clientRequestId" | "machine"
>;
