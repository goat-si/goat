import type { ServerSettingsPatch } from "../settings.ts";
import type { AgentSurfacePath } from "./registry.ts";

/**
 * Who may change each server setting through the agent surface: agent (environment.settings_update),
 * path (a dedicated path whose write does more than store the value) or person (with the reason).
 * Classifying a new setting makes it reachable without a new tool (agent-surface.md#settings).
 * In GOAT 2 an agent also changes a person's setting in full access, or with the person's approval in control.run.
 * Settings GOAT 2 also has must agree with its control registry (goat2SettingsAccess.json, written by
 * crates/goat2-contracts/tests/control_registry.rs); settingsAccess.test.ts compares them.
 */
export type SettingsAccess =
  | { readonly access: "agent" }
  | { readonly access: "path"; readonly path: AgentSurfacePath }
  | { readonly access: "person"; readonly reason: string };

export type SettingsKey =
  | keyof typeof ServerSettingsPatch.fields
  | "memoryOwnerSourceReadPolicy"
  | "memoryExternalSources"
  | "protectedPhoneApps"
  | "defaultTheme"
  | "defaultThemeSetAt"
  | "defaultAppearance"
  | "defaultAppearanceSetAt";

const agent = { access: "agent" } as const;
const path = (owner: AgentSurfacePath) => ({ access: "path", path: owner }) as const;
const person = (reason: string) => ({ access: "person", reason }) as const;

const GRANTS_AGENTS = "It widens what agents may do; a person grants that.";
const HOLDS_SECRETS = "It holds credentials; a person enters them in Settings.";

export const SETTINGS_ACCESS = {
  disabledGlobalSkills: agent,
  defaultTheme: path("theme.set"),
  defaultThemeSetAt: path("theme.set"),
  defaultAppearance: path("theme.set"),
  defaultAppearanceSetAt: path("theme.set"),
  mcpServers: person("It runs commands and holds credentials; a person configures it."),
  speech: person("A person controls local speech model configuration."),
  setModelFavorites: agent,
  setModelsHidden: agent,
  setProviderModelOrder: agent,
  favorites: agent,
  providerModelPreferences: agent,
  migrateModelPreferences: agent,
  worktreeCleanup: agent,
  storageCleanup: agent,
  worktreesDirectory: agent,
  conversationMemoryEnabled: person(GRANTS_AGENTS),
  enableAgentMemoryAccess: person(GRANTS_AGENTS),
  agentMemoryLimitGiB: person(
    "It is this machine's memory safety limit for agents; a person sets it.",
  ),
  agentWorkspaceAccess: person(GRANTS_AGENTS),
  agentTerminalAccess: person(GRANTS_AGENTS),
  memoryOwnerSourceReadPolicy: person(
    "It widens what memory reaches and grants standing consent; a person decides in Settings.",
  ),
  // Memory v3: local markdown folders indexed read-only into memory search. Kept out of every
  // settings patch; only the memory_external_source_* commands change it (a person in Settings).
  memoryExternalSources: person(
    "It lets memory read local folders on this machine; a person chooses them in Settings > Memory.",
  ),
  // Phone Use: the apps a person adds to or takes out of the protected ones. Kept out of every settings
  // patch; only a person's device configure request changes it.
  protectedPhoneApps: person("It bounds which phone apps agents may see and use; a person decides."),
  memoryEnabled: path("memory.settings_update"),
  memoryModelSelection: path("memory.settings_update"),
  goatBotModelSelection: agent,
  goatBotSessionRouting: agent,
  goatBotAlerts: person("A person chooses which bot events appear in device notifications."),
  notifications: person(
    "A person controls cross-surface notification delivery, quiet hours, and preview redaction.",
  ),
  // One dedicated writer besides Settings: `bot.proactive_update`, in the main bot's own chat and only
  // in a run the person's own messages started. It also adds, removes and mutes the Slack and Discord
  // channels the bot reads (goat2-host-bot proactive/chat_tool.rs). The host itself picks a few public ones
  // once, when a platform is connected (proactive/discovery.rs). Neither grants posting.
  proactiveBot: person(
    "A person controls proactive bot harvesting, channel opt-ins, and briefing schedules in Settings. The main bot changes them only in its own chat with the person, where it also picks the channels it reads. Reading never lets it post.",
  ),
  channelAutoPlacement: agent,
  responseStreamingMode: agent,
  enableProviderUpdateChecks: agent,
  keepAwakeWhileAgentsWork: person("A person controls whether this machine is allowed to sleep."),
  artifactStorageLimitGiB: person("It is this machine's storage limit for artifacts; a person sets it."),
  projectServerIdleMinutes: person("A person decides how much of this machine project servers may use."),
  projectServerMaxPerProject: person("A person decides how much of this machine project servers may use."),
  projectServerMaxGlobal: person("A person decides how much of this machine project servers may use."),
  projectServerMemoryCapMiB: person("A person decides how much of this machine project servers may use."),
  keepAwakeDisplay: person("A person controls whether this machine keeps its display awake."),
  hubStandbyReplication: person("A person decides whether bot data leaves its home machine."),
  hubStandbyMachines: person("A person decides which machines may hold a copy of bot data."),
  continueThreadsAfterServerUpdate: agent,
  codexTurnsSurviveServerStop: agent,
  codexAppServerIsolation: agent,
  automaticServerUpdates: person("A person decides whether this machine updates GOAT on its own."),
  penHubNodes: person("It decides which machines this server reaches; a person decides."),
  enableAgentBrowserAccess: person(GRANTS_AGENTS),
  blockedBrowserHosts: person("It controls which browser hosts agents may use; a person decides."),
  browserCaptureRedaction: person(
    "It decides where browser capture redaction runs; a person chooses in Settings.",
  ),
  allowedModelProviders: person(
    "It restricts which model providers agents and threads may run on; a person sets the allowlist.",
  ),
  driverDefaultAccounts: person("A person chooses which account a provider uses. An agent changes one with provider.use, which has its own approval."),
  providerAccountOrder: person("A person chooses the order of their accounts. An agent changes it with provider.update, which has its own approval."),
  pausedAccounts: person("A person decides which of their accounts are paused. An agent pauses one with provider.update, which has its own approval."),
  automaticAccountSwitching: person("A person decides whether work may move between their accounts."),
  excludeApiKeysFromAutoSwitch: person("It decides whether work may bill an API key. A person chooses it."),
  codexAllowExtraCredits: person("It spends paid credits. A person chooses it."),
  runningSessionSwitchPolicy: person("A person decides what happens to running sessions."),
  claudeOAuthUsageChecks: person("It uses the person's Claude sign-in. A person allows it."),
  projectAgentBrowserAccessOverrides: person(GRANTS_AGENTS),
  defaultAutoPull: agent,
  defaultProjectScripts: person(
    "Saved project scripts run shell commands on this machine and require task operation authority; a person configures them.",
  ),
  projectScriptOverrides: person(
    "Saved project scripts run shell commands on this machine and require task operation authority; a person configures them.",
  ),
  projectAutoPullOverrides: agent,
  defaultModelSelection: path("provider.update"),
  defaultRuntimeMode: person(
    "It sets the runtime mode new threads start in; a person chooses how much agents may do.",
  ),
  finalConfirm: person(
    "A person chooses whether agents pause for final confirmation before external actions.",
  ),
  vaultFenceEnabled: person("A person chooses whether agents run behind the Vault fence."),
  enforceWorkspaceTransferInFullAccess: person(
    "A person decides whether Google Workspace data is checked before it reaches an AI account in full access.",
  ),
  promptSuggestions: agent,
  defaultExecutionMachine: person("It decides where the person's new work runs; a person chooses it."),
  projectSettingsOverrides: person(
    "Each entry replaces a project's whole override set, including runtime mode, agent access and provider overrides. Project defaults go through project.update and project standing instructions through environment.preferences_update.",
  ),
  enableAgentDeviceAccess: person(GRANTS_AGENTS),
  enableAgentThemeWrites: person(
    "An agent must not grant itself permission to publish environment themes.",
  ),
  agentToolListing: agent,
  enableDeviceSupport: person("It turns on control of phones and simulators on this machine."),
  enableCua: path("computer_use.update"),
  disabledBuiltInSkills: agent,
  cuaFullAccessAutoAdmit: person(GRANTS_AGENTS),
  cuaMovePointer: person(GRANTS_AGENTS),
  cuaStrictInputGuards: person("A person chooses whether input guards restrict agents."),
  cuaAllowedApps: person(GRANTS_AGENTS),
  cuaDeniedApps: person("An organization or person sets the computer use safety boundary."),
  deviceOnboardingCompleted: agent,
  deviceHosts: person("It adds machines this server connects to over SSH."),
  easDeviceHosts: person(HOLDS_SECRETS),
  sidebarAutoSettleAfterDays: agent,
  compactIdleThreads: agent,
  idleCompaction: agent,
  sidebarAutoSettleKeepPullRequests: agent,
  sidebarAutoSettleOnMerge: agent,
  autoResumeLimitedThreads: agent,
  snoozeLimitedThreads: agent,
  snoozePresets: agent,
  fleet: path("fallback_chain.set"),
  goatclaw: person("It is the permission policy that bounds agents."),
  hub: person("It links this machine with other machines."),
  hubRelayWarningDeviceGbPerDay: agent,
  hubRelayWarningHubGbPerDay: agent,
  pen: person(
    "It pins the Pen this machine trusts and delegates the owner's authority to mesh members; a person confirms it.",
  ),
  guestSharingEnabled: person("It lets guests reach this environment."),
  backgroundActivity: agent,
  automaticGitFetchInterval: agent,
  providerHealthRefreshInterval: agent,
  backgroundActivityProfile: agent,
  environmentIcon: agent,
  defaultThreadEnvMode: agent,
  newWorktreesStartFromOrigin: agent,
  worktreeSubmodules: agent,
  addProjectBaseDirectory: agent,
  ghqCloneLayout: agent,
  textGenerationModelSelection: agent,
  threadTitleInstructions: agent,
  branchNamingMode: agent,
  branchNamePrefix: agent,
  branchNameInstructions: agent,
  standingInstructions: agent,
  removeAgentCreditsOnMerge: agent,
  sourceControlWritingStyle: agent,
  offeredSourceControlProviders: agent,
  pullRequestWatchPolicy: person("A person decides how agents react to pull request events."),
  sourceControlWriterModelSelection: agent,
  reviewGuidesEnabled: agent,
  reviewGuideModelSelection: agent,
  reviewGuideInstructions: agent,
  pullRequestMergeMethod: agent,
  observability: person("It sends telemetry from this machine to an outside address."),
  telemetryConsent: person(
    "It decides whether usage data leaves this machine; only the person it describes may answer.",
  ),
  sourceControlHosts: person(HOLDS_SECRETS),
  completionWebhook: person("It sends reports to an outside address and holds a signing secret."),
  providerInstances: path("provider.update"),
  usageLimitSources: person(HOLDS_SECRETS),
  textGenerators: person(HOLDS_SECRETS),
  secretProviders: person(HOLDS_SECRETS),
  cursorKeychainUsageEnabled: person("It reads the system keychain."),
  usageHistoryRetentionDays: person(
    "Shorter retention can permanently remove saved usage history.",
  ),
  usagePriceOverrides: agent,
  usageModelAliases: agent,
  usageModelFilter: agent,
  goatBotHome: path("channel.bot_home_claim"),
} as const satisfies { readonly [K in SettingsKey]-?: SettingsAccess };

/**
 * Paths besides environment.settings_update that declare the settings.write capability, and the
 * transition each performs beyond persisting a value. A new one belongs here only with a reason a
 * reviewer accepts; a setting that only needs a value stored is classified agent instead.
 */
export const SETTINGS_WRITE_EXCEPTIONS = {
  "theme.set":
    "Validates and publishes a theme, then selects it as the environment default atomically.",
  "environment.preferences_update":
    "The first settings tool, kept for callers that use it; it also edits project standing instructions inside project overrides.",
  "thread.replication_set": "Changes checkpoint capture policy for a host alias.",
  "fallback_chain.set": "Validates chain steps against provider instances and selects the default.",
  "provider.update": "Installs agents, routes approvals and audits provider changes.",
  "provider.add": "Creates a provider instance and starts its setup.",
  "provider.link": "Links a provider instance to credentials.",
  "provider.remove": "Removes a provider instance and its credentials.",
  "project.update": "Updates a project record through the project service.",
  "project.delete": "Deletes a project and its threads.",
} as const satisfies Partial<Record<AgentSurfacePath, string>>;
