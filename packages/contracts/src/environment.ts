import { GOAT_ORCHESTRATION_PROTOCOL_HEADER } from "@goat2/contracts/legacyT3Names";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";

import {
  EnvironmentId,
  ForwardCompatibleOptional,
  ProjectId,
  ThreadId,
  TrimmedNonEmptyString,
} from "./baseSchemas.ts";
import { SourceControlProviderKind } from "./sourceControl.ts";

/** Wire version for orchestration snapshots, streams, commands, and RPC payloads.
 * GOAT 1001 <-> upstream 2. GOAT protocol numbers only increase. */
export const ORCHESTRATION_PROTOCOL_VERSION = 1001;
export const ORCHESTRATION_PROTOCOL_VERSION_TEXT = `${ORCHESTRATION_PROTOCOL_VERSION}` as const;
/**
 * Oldest orchestration protocol this server still serves. Clients always speak
 * ORCHESTRATION_PROTOCOL_VERSION; lower this only together with the decoders and behavior that
 * keep the older protocol working, so a newer server keeps older clients connected.
 */
export const ORCHESTRATION_PROTOCOL_MIN_SERVED: number = 1001;

/** Whether this server accepts a client announcing `announced` as its orchestration protocol. */
export function servesOrchestrationProtocol(announced: string | null | undefined): boolean {
  if (announced == null || !/^[1-9][0-9]{0,15}$/u.test(announced)) return false;
  const version = Number(announced);
  return ORCHESTRATION_PROTOCOL_MIN_SERVED <= version && version <= ORCHESTRATION_PROTOCOL_VERSION;
}
export const ORCHESTRATION_PROTOCOL_QUERY_PARAM = "orchestrationProtocol";
export const ORCHESTRATION_PROTOCOL_HEADER = GOAT_ORCHESTRATION_PROTOCOL_HEADER;

export const ExecutionEnvironmentPlatformOs = Schema.Literals([
  "darwin",
  "linux",
  "windows",
  "unknown",
]);
export type ExecutionEnvironmentPlatformOs = typeof ExecutionEnvironmentPlatformOs.Type;

export const ExecutionEnvironmentPlatformArch = Schema.Literals(["arm64", "x64", "other"]);
export type ExecutionEnvironmentPlatformArch = typeof ExecutionEnvironmentPlatformArch.Type;

export const ENVIRONMENT_MACHINE_KINDS = [
  "server",
  "cloud",
  "linux",
  "desktop",
  "laptop",
  "mac-mini",
  "mac-studio",
] as const;
export const EnvironmentMachineKind = Schema.Literals(ENVIRONMENT_MACHINE_KINDS);
export type EnvironmentMachineKind = typeof EnvironmentMachineKind.Type;
export const isEnvironmentMachineKind = Schema.is(EnvironmentMachineKind);

export const ExecutionEnvironmentPlatform = Schema.Struct({
  os: ExecutionEnvironmentPlatformOs,
  arch: ExecutionEnvironmentPlatformArch,
  machine: ForwardCompatibleOptional(EnvironmentMachineKind),
});

// Kept outside settings.ts to avoid an orchestration import cycle.
export const ThreadEnvMode = Schema.Literals(["local", "worktree"]);
export type ThreadEnvMode = typeof ThreadEnvMode.Type;

export const WorktreeSubmodules = Schema.Literals(["recursive", "top-level", "none"]);
export type WorktreeSubmodules = typeof WorktreeSubmodules.Type;
export type ExecutionEnvironmentPlatform = typeof ExecutionEnvironmentPlatform.Type;

export const ServerSelfUpdateMethod = Schema.Literals(["boot-service", "respawn", "desktop-app"]);
export type ServerSelfUpdateMethod = typeof ServerSelfUpdateMethod.Type;

// Not trimmed: a path that differs from the installed one would update the wrong home.
const InstalledPath = Schema.String.check(Schema.isNonEmpty());

export const ServerInstallation = Schema.Union([
  Schema.Struct({ kind: Schema.Literals(["npx", "pnpm-dlx", "bunx"]) }),
  Schema.Struct({ kind: Schema.Literal("npm-global"), prefix: TrimmedNonEmptyString }),
  // A launcher symlink into a downloaded runtime, as the install script and `goat update` leave.
  Schema.Struct({
    kind: Schema.Literal("goat-launcher"),
    launcher: InstalledPath,
    baseDir: InstalledPath,
  }),
]);
export type ServerInstallation = typeof ServerInstallation.Type;

export const ServerSelfUpdateCapability = Schema.Literals([
  "boot-service",
  "respawn",
  "desktop-managed",
]);
export type ServerSelfUpdateCapability = typeof ServerSelfUpdateCapability.Type;

export const ExecutionEnvironmentCapabilities = Schema.Struct({
  modelCatalogRefresh: Schema.optionalKey(Schema.Boolean),
  textGenerators: Schema.optionalKey(Schema.Boolean),
  freshContext: Schema.optionalKey(Schema.Boolean),
  /** Server saves and runs scheduled task threadMode; older servers ignore it. */
  scheduledTaskThreadModes: Schema.optionalKey(Schema.Boolean),
  memoryHubProtocolVersion: Schema.optionalKey(Schema.Int),
  memory: Schema.optionalKey(
    Schema.Struct({
      protocolVersion: Schema.Int,
      derivedCap: Schema.optionalKey(Schema.Literal(1000)),
      conversationMemoryControl: Schema.optionalKey(Schema.Boolean),
      turnMemory: Schema.optionalKey(Schema.Boolean),
      savedThreadPreference: Schema.optionalKey(Schema.Boolean),
      scopeMoves: Schema.optionalKey(Schema.Boolean),
      scopeMoveReceipts: Schema.optionalKey(Schema.Boolean),
      provenanceProjection: Schema.optionalKey(Schema.Boolean),
      mutationFailureDetails: Schema.optionalKey(Schema.Boolean),
      saveSuggestions: Schema.optionalKey(Schema.Boolean),
      originUpdates: Schema.optionalKey(Schema.Boolean),
      originCatchup: Schema.optionalKey(Schema.Boolean),
      originFilter: Schema.optionalKey(Schema.Boolean),
      hub: Schema.optionalKey(Schema.Boolean),
      importProvider: Schema.optionalKey(Schema.Boolean),
      /** Import preview can flag items too large for the turn-start frame; absent on older servers. */
      codexImportUpdates: Schema.optionalKey(Schema.Boolean),
      importTurnStartFit: Schema.optionalKey(Schema.Boolean),
      refusedReverts: Schema.optionalKey(Schema.Boolean),
      resolutionInputs: Schema.optionalKey(Schema.Boolean),
      retainedLocalSpace: Schema.optionalKey(Schema.Boolean),
      /** memory.syncStatus may report a paused memory model when the request opts in. */
      generationHold: Schema.optionalKey(Schema.Boolean),
      /** Site notes RPCs are absent on older servers. */
      siteNotes: Schema.optionalKey(Schema.Boolean),
      /** Separate diagnostics/read and Settings reconcile RPCs; absent on older servers. */
      hubDiagnostics: Schema.optionalKey(Schema.Boolean),
      /** Server accepts the opt-in `aside` import source format; absent on older servers. */
      asideImport: Schema.optionalKey(Schema.Boolean),
    }),
  ),
  shellThreadFamilies: Schema.optionalKey(Schema.Boolean),
  shellOlderSettled: Schema.optionalKey(Schema.Boolean),
  repositoryIdentity: Schema.Boolean.pipe(Schema.withDecodingDefault(Effect.succeed(false))),
  connectionProbe: Schema.optionalKey(Schema.Boolean),
  attachmentUploads: Schema.optionalKey(Schema.Boolean),
  questionAttachments: Schema.optionalKey(Schema.Boolean),
  /** GOAT Bot input takes uploaded attachments; absent on servers that refuse them. */
  goatBotAttachments: Schema.optionalKey(Schema.Boolean),
  fileAttachments: Schema.optionalKey(
    Schema.Struct({
      maxUploadBytes: Schema.Int.check(Schema.isGreaterThanOrEqualTo(1)),
    }),
  ),
  pullRequests: Schema.optionalKey(Schema.Boolean),
  pullRequestChecks: Schema.optionalKey(Schema.Boolean),
  vcsBranchStatus: Schema.optionalKey(Schema.Boolean),
  /** Absent on older servers; serialize context as legacy text for them. */
  inlineMessageContext: Schema.optionalKey(Schema.Boolean),
  requiredWorktreeBootstrap: Schema.optionalKey(Schema.Boolean),
  threadSettlement: Schema.optionalKey(Schema.Boolean),
  threadAutoSettlement: Schema.optionalKey(Schema.Boolean),
  storageCleanup: Schema.optionalKey(Schema.Boolean),
  storageCleanupRun: Schema.optionalKey(Schema.Boolean),
  /** Server snapshots worktrees before cleanup and answers `thread.getWorkspaceStatus` / `thread.restoreWorkspace`. */
  worktreeRestore: Schema.optionalKey(Schema.Boolean),
  databaseStorage: Schema.optionalKey(Schema.Boolean),
  otlpEndpointCheck: Schema.optionalKey(Schema.Boolean),
  /** Serves server.checkSecretSource; clients hide the secret check where it is absent. */
  secretSourceCheck: Schema.optionalKey(Schema.Boolean),
  projectWorktreeCleanup: Schema.optionalKey(Schema.Boolean),
  settledWorktreeCleanup: Schema.optionalKey(Schema.Boolean),
  worktreesDirectory: Schema.optionalKey(Schema.Boolean),
  /** Server answers `server.getWorktreesDirectoryStatus` and falls back when it is unavailable. */
  worktreesDirectoryStatus: Schema.optionalKey(Schema.Boolean),
  /**
   * Server answers `server.getStorageUsage`, `server.cleanUpStorageItems` and
   * `server.subscribeDiskPressure`. Clients show disk usage and cleanup only for servers that set it.
   */
  storageUsage: Schema.optionalKey(Schema.Boolean),
  /** Server can exclude PR-linked threads from inactivity settlement. */
  threadAutoSettlementScope: Schema.optionalKey(Schema.Boolean),
  threadRestartContinuation: Schema.optionalKey(Schema.Boolean),
  codexTurnSurvival: Schema.optionalKey(Schema.Boolean),
  /** Server stores `offeredSourceControlProviders`; older servers drop the patch, so clients disable the switches. */
  offeredSourceControlProviders: Schema.optionalKey(Schema.Boolean),
  /** Server honors `codexAppServerIsolation` for new Codex threads. */
  codexAppServerIsolation: Schema.optionalKey(Schema.Boolean),
  projectSettingsOverrides: Schema.optionalKey(Schema.Boolean),
  /** Hide the switch when absent; older servers silently drop per-project provider patches. */
  projectProviderInstanceOverrides: Schema.optionalKey(Schema.Boolean),
  /**
   * Server applies Codex Home authentication and refuses a provider instance upsert whose
   * expectedInstance is stale. Older servers drop both, so clients change Home only when set.
   */
  providerInstancePreconditions: Schema.optionalKey(Schema.Boolean),
  /**
   * Server delivers the goat-discipline built-in skill to a turn that names it and honors a
   * project's `builtInSkills` switch. Older servers would leave the mention as plain text and drop
   * the switch, so clients list the skill and show its settings only when this is true.
   */
  devDisciplineSkill: Schema.optionalKey(Schema.Boolean),
  /**
   * Message-named built-in skills this server delivers to a turn that names them, and whose
   * project switch it honors. Plain strings, so names from a newer server decode. Absent on older
   * servers: clients then fall back to `devDisciplineSkill` for goat-discipline and offer no other.
   */
  builtInSkills: Schema.optionalKey(Schema.Array(Schema.String)),
  threadSnooze: Schema.optionalKey(Schema.Boolean),
  /** Server understands thread.promote. Same version-skew contract as threadSettlement. */
  threadPromotion: Schema.optionalKey(Schema.Boolean),
  /** Serves `orchestration.forceStopThread`; hide Force stop where it is absent. */
  threadForceStop: Schema.optionalKey(Schema.Boolean),
  /** Clear published themes when absent; older servers never send updates. */
  environmentThemes: Schema.optionalKey(Schema.Boolean),
  usageLimitSources: Schema.optionalKey(Schema.Boolean),
  /** Honors `workspaceSnapshotsOnDemand`; older servers send every snapshot and drop them in the stream. */
  providerWorkspaceSnapshotsOnDemand: Schema.optionalKey(Schema.Boolean),
  usagePriceOverrides: Schema.optionalKey(Schema.Boolean),
  usageModelAliases: Schema.optionalKey(Schema.Boolean),
  threadPinning: Schema.optionalKey(Schema.Boolean),
  threadPinReorder: Schema.optionalKey(Schema.Boolean),
  threadActiveReorder: Schema.optionalKey(Schema.Boolean),
  threadAutoSettleOptOut: Schema.optionalKey(Schema.Boolean),
  threadProjectFromScratch: Schema.optionalKey(Schema.Boolean),
  threadTitleRegeneration: Schema.optionalKey(Schema.Boolean),
  threadVisitedTracking: Schema.optionalKey(Schema.Boolean),
  threadPullRequestLinking: Schema.optionalKey(Schema.Boolean),
  serverResolvedCommandContext: Schema.optionalKey(Schema.Boolean),
  /** Serves orchestration.forkThread, which can give a fork its own worktree. */
  threadForkWorkspace: Schema.optionalKey(Schema.Boolean),
  threadStop: Schema.optionalKey(Schema.Boolean),
  threadPullRequests: Schema.optionalKey(Schema.Boolean),
  /** Branch PR references include fork-origin PRs; older servers drop them. */
  forkBranchPullRequests: Schema.optionalKey(Schema.Boolean),
  threadPullRequestWatch: Schema.optionalKey(Schema.Boolean),
  pullRequestStackActions: Schema.optionalKey(Schema.Boolean),
  serverSelfUpdate: Schema.optionalKey(ServerSelfUpdateCapability),
  /**
   * Older servers strip the unknown settings key, so the preference would
   * snap back; clients disable the switch unless this is true.
   */
  automaticServerUpdates: Schema.optionalKey(Schema.Boolean),
  /** Manual commands must update this install, not the host's default global prefix. */
  serverInstallation: ForwardCompatibleOptional(ServerInstallation),
  serverSelfUpdateProgress: Schema.optionalKey(Schema.Boolean),
  serverUpdateStaging: Schema.optionalKey(Schema.Boolean),
  serverUpdateThreadContinuation: Schema.optionalKey(Schema.Boolean),
  /** Only explicit false skips Live Activity seeding; older servers may still publish. */
  agentActivityPublishing: Schema.optionalKey(Schema.Boolean),
  projectCloneTracking: Schema.optionalKey(Schema.Boolean),
  /** Server keeps `pinned` and `archived` from project.update. Older servers drop them. */
  projectOrganization: Schema.optionalKey(Schema.Boolean),
  /** Server answers projects.listIgnoredFiles. */
  ignoredFileListing: Schema.optionalKey(Schema.Boolean),
  /** projects.listIgnoredFiles honors `query`. Older servers ignore it. */
  ignoredFileSearch: Schema.optionalKey(Schema.Boolean),
  environmentIcon: Schema.optionalKey(Schema.Boolean),
  desktopAppUpdate: Schema.optionalKey(Schema.Boolean),
  keepAwakeWhileAgentsWork: Schema.optionalKey(Schema.Boolean),
  /** Only explicit false: the server does not enforce `blockedBrowserHosts`, so clients disable
      the blocked-sites editor instead of showing an empty list as protection. */
  blockedBrowserHosts: Schema.optionalKey(Schema.Boolean),
  /** Server stores `telemetryConsent` and sends no usage data before it. Older servers drop the key. */
  telemetryConsent: Schema.optionalKey(Schema.Boolean),
  /** Subscribe to command output only when advertised; older servers never send it. */
  commandOutputStreaming: Schema.optionalKey(Schema.Boolean),
  /** Hosts headless Chromium tabs streamed over /api/preview-stream for clients without a local runtime. */
  serverBrowser: Schema.optionalKey(Schema.Boolean),
  /** Server checks `response` context records before an agent reads one. Older servers drop
      them, so clients offer Reply to a response only when this is true. */
  replyToResponse: Schema.optionalKey(Schema.Boolean),
  /** Server browser viewers' stopLoading input cancels a loading page; older servers ignore it. */
  serverBrowserStopLoading: Schema.optionalKey(Schema.Boolean),
  nativeServerBrowserStopLoading: Schema.optionalKey(Schema.Boolean),
  /** Server exposes the bounded SSH runtime activity probe. */
  sshActivity: Schema.optionalKey(Schema.Boolean),
  /** Server proxies its nodes' APIs below `/hub/nodes` for clients holding `hub:proxy`. */
  hubProxy: Schema.optionalKey(Schema.Boolean),
  /** Server answers `POST /.well-known/goat/runtime/drain`: it can stop admitting turns, drain,
      and exit on its own for a replacement. Servers without it are attach-only. */
  drainRestart: Schema.optionalKey(Schema.Boolean),
  /** A drain request may ask the server to start its successor itself (`relaunch`). Older
      servers ignore that key and only stop, so callers check this first. */
  runtimeRelaunch: Schema.optionalKey(Schema.Boolean),
  /** Server answers `POST /.well-known/goat/runtime/session`, so an SSH client can attach to it
      without starting its own server. The GOAT app's server is attached this way. */
  runtimeSessions: Schema.optionalKey(Schema.Boolean),
  /** Server runs the channel ledger and the GOAT bot gateway (`channel.*` RPCs). Absent on
      older servers, so clients keep the bot inert instead of sending to a legacy agent. */
  channelLedger: Schema.optionalKey(Schema.Boolean),
  /** Server stores the cluster's GOAT Bot home claim (`goatBotHome` setting) and refuses the bot
      when the claim names another environment. Clients write claims only to servers with this. */
  goatBotHome: Schema.optionalKey(Schema.Boolean),
  /** Server answers `channel.getBotStatus`. Older servers leave clients paging `listTasks`. */
  goatBotStatus: Schema.optionalKey(Schema.Boolean),
  /** Server answers `channel.listOpenAsks`: each open question and approval across bots. */
  goatBotOpenAsks: Schema.optionalKey(Schema.Boolean),
  /** Server honours `limit` on `channel.listOpenAsks`; older ones return the newest 50. */
  goatBotOpenAsksLimit: Schema.optionalKey(Schema.Boolean),
  /** Server streams `channel.subscribeTaskChanges`; with older ones clients read on open and focus. */
  goatBotTaskChanges: Schema.optionalKey(Schema.Boolean),
  goatBotAttention: Schema.optionalKey(Schema.Boolean),
  /** Server answers `channel.listBots`. */
  goatBotProfiles: Schema.optionalKey(Schema.Boolean),
  /** Server answers `channel.updateBot`, and the main bot's sessions carry its name and purpose. */
  goatBotProfileEdit: Schema.optionalKey(Schema.Boolean),
  /** `channel.updateBot` takes `excludeSharedMemory` and bot profiles report it. */
  goatBotMemoryIsolation: Schema.optionalKey(Schema.Boolean),
  /** `channel.updateBot` takes a member's `defaultModelSelection`. Older servers drop the key. */
  goatBotMemberModelEdit: Schema.optionalKey(Schema.Boolean),
  /** `channel.createBot` and `channel.updateBot` store a member's `color`. Older servers drop it. */
  goatBotTemplates: Schema.optionalKey(Schema.Boolean),
  goatBotPackages: Schema.optionalKey(Schema.Boolean),
  goatBotProfileColor: Schema.optionalKey(Schema.Boolean),
  /**
   * Provider entries carry the host's effective enablement and the settings snapshot carries no
   * provider instances (a GOAT 2 host, set by its phone session): an instance the settings do not
   * configure follows its provider entry's enabled. Absent on GOAT 1 servers.
   */
  hostProviderEnablement: Schema.optionalKey(Schema.Boolean),
  goatBotProposals: Schema.optionalKey(Schema.Boolean),
  /** Server opens, closes and reopens a bot's chat tabs (`channel.botChatTab`, `BotProfile.chatTabs`, #4246). */
  goatBotChatTabs: Schema.optionalKey(Schema.Boolean),
  /** Server creates, hides, deletes and restores member bots, each with its own conversation. */
  goatBotMembers: Schema.optionalKey(Schema.Boolean),
  /** Server answers `channel.listChildWork`. */
  goatBotChildWork: Schema.optionalKey(Schema.Boolean),
  /** Server answers `channel.listBotThreads` and `channel.updateTaskView` for bot task threads. */
  goatBotThreadFollows: Schema.optionalKey(Schema.Boolean),
  goatBotTaskThreads: Schema.optionalKey(Schema.Boolean),
  /** `channel.listBotThreads` takes `history` and walks every task of a bot by cursor. Older
      servers drop the key and answer the current list. */
  goatBotTaskThreadsPaged: Schema.optionalKey(Schema.Boolean),
  goatBotTaskSnooze: Schema.optionalKey(Schema.Boolean),
  goatBotTaskLookupSearch: Schema.optionalKey(Schema.Boolean),
  /** `channel.getBotStatus` leaves out tasks that were waiting when the bot thread was last visited. */
  goatBotWaitingRead: Schema.optionalKey(Schema.Boolean),
  /** Server answers `channel.listBotNotes`. */
  goatBotNotes: Schema.optionalKey(Schema.Boolean),
  goatBotPrivateNotes: Schema.optionalKey(Schema.Boolean),
  goatBotTools: Schema.optionalKey(Schema.Boolean),
  goatBotInstructions: Schema.optionalKey(Schema.Boolean),
  /** Server answers `channel.listBotArtifacts` and `channel.readBotArtifact`. */
  goatBotLibrary: Schema.optionalKey(Schema.Boolean),
  /** Server answers `channel.retryTask`: a person runs a failed or stopped task again. */
  goatBotTaskRetry: Schema.optionalKey(Schema.Boolean),
  /** Server runs a live Slack channel connection. False while only the settings contract exists. */
  slackChannel: Schema.optionalKey(Schema.Boolean),
  /** Slack settings take channelScope, userAccess and unlinkedRuntimeModeCeiling. Older servers
      answer listed channels and linked accounts only and drop those fields. */
  slackChannelAccess: Schema.optionalKey(Schema.Boolean),
  slackBotBindings: Schema.optionalKey(Schema.Boolean),
  /** Publishes a pull request refresh when linked-thread answers change; older servers need polling. */
  linkedThreadRefreshes: Schema.optionalKey(Schema.Boolean),
  revisionBoundPullRequestReviews: Schema.optionalKey(Schema.Boolean),
});
export type ExecutionEnvironmentCapabilities = typeof ExecutionEnvironmentCapabilities.Type;

export const ProtocolRange = Schema.Struct({
  min: Schema.Int.check(Schema.isGreaterThanOrEqualTo(1)),
  max: Schema.Int.check(Schema.isGreaterThanOrEqualTo(1)),
});
export type ProtocolRange = typeof ProtocolRange.Type;

/** Protocol versions a build speaks. Clients attach when both ranges overlap theirs. */
export const RuntimeProtocolRanges = Schema.Struct({
  ssh: ProtocolRange,
  orchestration: ProtocolRange,
});
export type RuntimeProtocolRanges = typeof RuntimeProtocolRanges.Type;

export const ExecutionEnvironmentDescriptor = Schema.Struct({
  connectAuthPolicyVersion: Schema.optionalKey(Schema.Literal(1)),
  environmentId: EnvironmentId,
  label: TrimmedNonEmptyString,
  platform: ExecutionEnvironmentPlatform,
  serverVersion: TrimmedNonEmptyString,
  /** Absent on servers predating SSH runner compatibility advertisement. */
  sshRuntimeProtocolVersion: Schema.optionalKey(Schema.Int),
  /** Absent on hosts from before explicit orchestration protocol negotiation. */
  orchestrationProtocolVersion: Schema.optionalKey(Schema.Int),
  /** Supported protocol ranges. Absent on servers that only advertise the integers above. */
  protocol: Schema.optionalKey(RuntimeProtocolRanges),
  /** New for every server start. A replacement request names it so it never hits a successor. */
  instanceId: Schema.optionalKey(TrimmedNonEmptyString),
  databaseMigration: Schema.optionalKey(Schema.Int),
  /**
   * The same for every GOAT server on one machine, whatever its base directory, so clients
   * draw them as one machine. A hash of the OS machine identifier, absent when the OS hides it
   * and on servers that predate it. Images and snapshots copy that identifier, so clones report
   * the same value; `machineInstallId` tells them apart.
   */
  machineId: Schema.optionalKey(TrimmedNonEmptyString),
  /**
   * Like `machineId`, but the same only for servers one OS account runs there. They read the
   * same SSH config, so an SSH alias names the same host on each of them.
   */
  machineUserId: Schema.optionalKey(TrimmedNonEmptyString),
  /**
   * The same for servers one OS account runs from its GOAT install (~/.goat), and different on
   * each machine cloned from one image. Servers with one `machineId` but different values are
   * different machines. Absent when the install cannot hold it and on servers that predate it.
   */
  machineInstallId: Schema.optionalKey(TrimmedNonEmptyString),
  /**
   * Set by the server GOAT runs for SSH clients (`~/.goat`) while the GOAT app's own server runs
   * on the same host. New SSH work belongs on the app's server, so a client attached here
   * reconnects once this server is idle. Absent otherwise and on older servers.
   */
  appServerLive: Schema.optionalKey(Schema.Boolean),
  /** "on" only on a development server started with GOAT_DEV_SSH=on, which may SSH elsewhere. */
  devSsh: Schema.optionalKey(Schema.Literal("on")),
  capabilities: ExecutionEnvironmentCapabilities,
});
export type ExecutionEnvironmentDescriptor = typeof ExecutionEnvironmentDescriptor.Type;

export const RepositoryIdentityLocator = Schema.Struct({
  source: Schema.Literal("git-remote"),
  remoteName: TrimmedNonEmptyString,
  remoteUrl: TrimmedNonEmptyString,
});
export type RepositoryIdentityLocator = typeof RepositoryIdentityLocator.Type;

export const RepositoryOrigin = Schema.Struct({
  canonicalKey: TrimmedNonEmptyString,
  remoteUrl: Schema.optionalKey(TrimmedNonEmptyString),
  displayName: Schema.optionalKey(TrimmedNonEmptyString),
});
export type RepositoryOrigin = typeof RepositoryOrigin.Type;

export const RepositoryIdentity = Schema.Struct({
  canonicalKey: TrimmedNonEmptyString,
  locator: RepositoryIdentityLocator,
  webUrl: Schema.optionalKey(TrimmedNonEmptyString),
  /** Work tree root, or the git dir for a bare repository. */
  rootPath: Schema.optionalKey(TrimmedNonEmptyString),
  displayName: Schema.optionalKey(TrimmedNonEmptyString),
  provider: Schema.optionalKey(SourceControlProviderKind),
  owner: Schema.optionalKey(TrimmedNonEmptyString),
  name: Schema.optionalKey(TrimmedNonEmptyString),
  origin: Schema.optionalKey(RepositoryOrigin),
});
export type RepositoryIdentity = typeof RepositoryIdentity.Type;

export function repositoryGroupingKeyOf(identity: RepositoryIdentity): string {
  return identity.origin?.canonicalKey ?? identity.canonicalKey;
}

export function repositoryGroupingDisplayNameOf(identity: RepositoryIdentity): string | undefined {
  return identity.origin
    ? (identity.origin.displayName ?? identity.origin.canonicalKey)
    : identity.displayName;
}

export const ScopedProjectRef = Schema.Struct({
  environmentId: EnvironmentId,
  projectId: ProjectId,
});
export type ScopedProjectRef = typeof ScopedProjectRef.Type;

export const ScopedThreadRef = Schema.Struct({
  environmentId: EnvironmentId,
  threadId: ThreadId,
});
export type ScopedThreadRef = typeof ScopedThreadRef.Type;

export function supportsMemoryProtocol(capabilities: ExecutionEnvironmentCapabilities): boolean {
  return capabilities.memory?.protocolVersion === 1;
}
