import { migrationManifest } from "../persistence/Migrations.ts";
import {
  EnvironmentId,
  MESSAGE_NAMED_BUILTIN_SKILLS,
  ORCHESTRATION_PROTOCOL_VERSION,
  PROVIDER_SEND_TURN_MAX_FILE_BYTES,
  type ExecutionEnvironmentDescriptor,
} from "@goat/contracts";
import { supportsKeepAwake } from "../background/KeepAwake.ts";
import * as HostProcess from "@goat/shared/HostProcess";
import { REMOTE_RUNTIME_STATE_KEY } from "@goat/ssh/command";
import { sshHostsRefusal } from "@goat/ssh/hostAccess";
import {
  SSH_RUNTIME_PROTOCOL_VERSION,
  servedRuntimeProtocolRanges,
} from "@goat/shared/sshRuntimeProtocol";
import * as Context from "effect/Context";
import * as SecureRandom from "effect/crypto/SecureRandom";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Path from "effect/Path";
import * as Schema from "effect/Schema";
import { ProviderMemoryImportRuntime } from "../memory/imports/MemoryImportTypes.ts";

import * as RuntimeIdentity from "../runtimeIdentity.ts";

import packageJson from "../../package.json" with { type: "json" };
import * as ServerSecretStore from "../auth/ServerSecretStore.ts";
import { resolveServerInstallation } from "../cli/invocation.ts";
import { readAgentActivityPublishingActive } from "../cloud/config.ts";
import { resolveServerSelfUpdateCapability } from "../cloud/selfUpdate.ts";
import { resolveServiceLauncherMode } from "../cloud/serviceLauncherClient.ts";
import * as SshRuntimeAutoUpdate from "../cloud/sshRuntimeAutoUpdate.ts";
import { defaultWindowsGitBash } from "../cloud/sshRuntimeGitBash.ts";
import * as ServerConfig from "../config.ts";
import * as MemoryHubHttp from "../memory/MemoryHubHttp.ts";
import * as ProcessRunner from "../processRunner.ts";
import {
  codexAppServerIsolationAvailable,
  codexSocketTransportMode,
} from "../provider/CodexDetachedAppServerLive.ts";
import * as Settings from "../serverSettings.ts";
import { resolveServerEnvironmentLabel } from "./ServerEnvironmentLabel.ts";
import { makeAppServerLive } from "./hostAppServer.ts";
import {
  detectServerEnvironmentMachineKind,
  detectServerMachineIdentity,
  serverMachineNonceDirectory,
} from "./ServerEnvironmentMachine.ts";

export class ServerEnvironmentIdPersistenceError extends Schema.TaggedError<ServerEnvironmentIdPersistenceError>()(
  "ServerEnvironmentIdPersistenceError",
  {
    operation: Schema.Literals(["check", "read", "write", "initialize"]),
    environmentIdPath: Schema.String,
    cause: Schema.optional(Schema.Defect()),
  },
) {
  override get message(): string {
    if (this.operation === "initialize") {
      return `Server environment ID file is missing or empty after initialization at '${this.environmentIdPath}'.`;
    }
    return `Server environment ID ${this.operation} failed at '${this.environmentIdPath}'.`;
  }
}

export class ServerEnvironment extends Context.Service<
  ServerEnvironment,
  {
    readonly getEnvironmentId: Effect.Effect<EnvironmentId>;
    readonly getDescriptor: Effect.Effect<ExecutionEnvironmentDescriptor>;
  }
>()("goat/environment/ServerEnvironment") {}

export class ServerEnvironmentIdentity extends Context.Service<
  ServerEnvironmentIdentity,
  {
    readonly getEnvironmentId: Effect.Effect<EnvironmentId>;
  }
>()("goat/environment/ServerEnvironment/ServerEnvironmentIdentity") {}

function platformOs(platform: NodeJS.Platform): ExecutionEnvironmentDescriptor["platform"]["os"] {
  switch (platform) {
    case "darwin":
      return "darwin";
    case "linux":
      return "linux";
    case "win32":
      return "windows";
    default:
      return "unknown";
  }
}

function platformArch(
  architecture: NodeJS.Architecture,
): ExecutionEnvironmentDescriptor["platform"]["arch"] {
  switch (architecture) {
    case "arm64":
      return "arm64";
    case "x64":
      return "x64";
    default:
      return "other";
  }
}

const makeIdentity = Effect.gen(function* () {
  const fileSystem = yield* FileSystem.FileSystem;
  const serverConfig = yield* ServerConfig.ServerConfig;
  const random = yield* SecureRandom.SecureRandom;

  const readPersistedEnvironmentId = Effect.gen(function* () {
    const exists = yield* fileSystem.exists(serverConfig.environmentIdPath).pipe(
      Effect.mapError(
        (cause) =>
          new ServerEnvironmentIdPersistenceError({
            operation: "check",
            environmentIdPath: serverConfig.environmentIdPath,
            cause,
          }),
      ),
    );
    if (!exists) {
      return null;
    }

    const raw = yield* fileSystem.readFileString(serverConfig.environmentIdPath).pipe(
      Effect.map((value) => value.trim()),
      Effect.mapError(
        (cause) =>
          new ServerEnvironmentIdPersistenceError({
            operation: "read",
            environmentIdPath: serverConfig.environmentIdPath,
            cause,
          }),
      ),
    );

    return raw.length > 0 ? raw : null;
  });

  const persistEnvironmentId = Effect.fn("ServerEnvironmentIdentity.persistEnvironmentId")(
    function* (value: string, mode: "create" | "recover") {
      const destinationPath =
        mode === "recover"
          ? `${serverConfig.environmentIdPath}.recovery`
          : serverConfig.environmentIdPath;
      const tempPath = yield* fileSystem.makeTempFileScoped({
        directory: serverConfig.stateDir,
        prefix: ".environment-id-",
      });
      yield* fileSystem.writeFileString(tempPath, `${value}\n`);
      // Publish the completed file without replacing an ID created by another process.
      yield* fileSystem.link(tempPath, destinationPath).pipe(
        Effect.catchIf(
          (cause) => cause.reason._tag === "AlreadyExists",
          () => Effect.void,
        ),
      );
      if (mode === "recover") {
        // Keep the recovery ID so delayed initializers also publish the same winner.
        yield* fileSystem.remove(tempPath);
        yield* fileSystem.copyFile(destinationPath, tempPath);
        yield* fileSystem.rename(tempPath, serverConfig.environmentIdPath);
      }
    },
    Effect.scoped,
    Effect.mapError(
      (cause) =>
        new ServerEnvironmentIdPersistenceError({
          operation: "write",
          environmentIdPath: serverConfig.environmentIdPath,
          cause,
        }),
    ),
  );

  const environmentIdRaw = yield* Effect.gen(function* () {
    const persisted = yield* readPersistedEnvironmentId;
    if (persisted) {
      return persisted;
    }

    const generated = yield* random.uuidV4();
    yield* persistEnvironmentId(generated, "create");
    let winner = yield* readPersistedEnvironmentId;
    if (winner === null) {
      yield* persistEnvironmentId(generated, "recover");
      winner = yield* readPersistedEnvironmentId;
    }
    if (winner === null) {
      return yield* new ServerEnvironmentIdPersistenceError({
        operation: "initialize",
        environmentIdPath: serverConfig.environmentIdPath,
      });
    }
    return winner;
  });

  const environmentId = EnvironmentId.make(environmentIdRaw);
  return ServerEnvironmentIdentity.of({
    getEnvironmentId: Effect.succeed(environmentId),
  });
});

/** @public */
export const make = Effect.gen(function* () {
  const fileSystem = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;
  const serverConfig = yield* ServerConfig.ServerConfig;
  const secrets = yield* ServerSecretStore.ServerSecretStore;
  const importRuntime = yield* Effect.serviceOption(ProviderMemoryImportRuntime);
  const hubRoutes = yield* Effect.serviceOption(MemoryHubHttp.MemoryHubHttpReady);
  const settings = yield* Effect.serviceOption(Settings.ServerSettingsService);
  const sshRuntime = yield* Effect.serviceOption(SshRuntimeAutoUpdate.SshRuntimeAutoUpdate);
  const identity = yield* ServerEnvironmentIdentity;
  const hostPlatform = yield* HostProcess.Platform;
  const hostArchitecture = yield* HostProcess.Architecture;
  const homeDirectory = yield* HostProcess.HomeDirectory;
  const codexTransport = codexSocketTransportMode(hostPlatform, yield* HostProcess.Environment);
  const environmentId = yield* identity.getEnvironmentId;
  const { instanceId } = yield* RuntimeIdentity.RuntimeIdentity;
  const cwdBaseName = path.basename(serverConfig.cwd).trim();
  const label = yield* resolveServerEnvironmentLabel({ cwdBaseName });
  const machine = yield* detectServerEnvironmentMachineKind();
  const { machineId, machineUserId, machineInstallId } = yield* detectServerMachineIdentity(
    yield* serverMachineNonceDirectory(serverConfig),
  );
  const launcher = yield* resolveServiceLauncherMode();
  const serverSelfUpdate = resolveServerSelfUpdateCapability({
    desktopManaged: serverConfig.mode === "desktop",
    launcherManaged: launcher.managed,
  });
  const serverInstallation = serverSelfUpdate === null ? yield* resolveServerInstallation : null;
  const defaultHome = path.join(homeDirectory, ".goat");
  const sshLaunchStateDir = path.join(defaultHome, "ssh-launch", REMOTE_RUNTIME_STATE_KEY);
  const fallbackSshShell =
    serverSelfUpdate === null && Option.isNone(sshRuntime) && serverConfig.mode !== "desktop"
      ? hostPlatform === "win32"
        ? yield* defaultWindowsGitBash()
        : "/bin/sh"
      : undefined;
  const fallbackSshSupported =
    fallbackSshShell !== undefined &&
    path.resolve(serverConfig.baseDir) === path.resolve(defaultHome);
  const readSshRuntimeStaging =
    serverSelfUpdate !== null
      ? Effect.succeed(false)
      : (Option.isSome(sshRuntime)
          ? sshRuntime.value.supported
            ? sshRuntime.value.owned.pipe(Effect.orElseSucceed(() => false))
            : Effect.succeed(false)
          : fallbackSshSupported
            ? Effect.all([
                fileSystem
                  .readFileString(path.join(sshLaunchStateDir, "pid"))
                  .pipe(Effect.orElseSucceed(() => undefined)),
                fileSystem
                  .readFileString(path.join(sshLaunchStateDir, "managed"))
                  .pipe(Effect.orElseSucceed(() => undefined)),
              ]).pipe(
                Effect.map(
                  ([pidFile, managed]) =>
                    pidFile?.trim() === String(process.pid) && managed?.trim() === "managed",
                ),
              )
            : Effect.succeed(false)
        ).pipe(Effect.timeoutOption("500 millis"), Effect.map(Option.getOrElse(() => false)));
  // The desktop reports whether it can install updates; requests travel over its control fd.
  const desktopAppUpdate =
    serverSelfUpdate === "desktop-managed" &&
    serverConfig.desktopAppUpdate === true &&
    serverConfig.desktopTelemetryControlFd !== undefined;
  const appServerLive = yield* makeAppServerLive();
  // The effective state, read after startup applied the dev SSH policy.
  const devSshOn = serverConfig.devUrl !== undefined && (yield* sshHostsRefusal) === undefined;

  const latestMigration = migrationManifest.at(-1)?.[0];
  const descriptor: ExecutionEnvironmentDescriptor = {
    connectAuthPolicyVersion: 1,
    environmentId,
    label,
    platform: {
      os: platformOs(hostPlatform),
      arch: platformArch(hostArchitecture),
      ...(machine === null ? {} : { machine }),
    },
    serverVersion: packageJson.version,
    instanceId,
    ...(latestMigration === undefined ? {} : { databaseMigration: latestMigration }),
    ...(machineId === null ? {} : { machineId }),
    ...(machineUserId === null ? {} : { machineUserId }),
    ...(machineInstallId === null ? {} : { machineInstallId }),
    ...(devSshOn ? { devSsh: "on" as const } : {}),
    protocol: servedRuntimeProtocolRanges(),
    sshRuntimeProtocolVersion: SSH_RUNTIME_PROTOCOL_VERSION,
    orchestrationProtocolVersion: ORCHESTRATION_PROTOCOL_VERSION,
    capabilities: {
      freshContext: true,
      scheduledTaskThreadModes: true,
      modelCatalogRefresh: true,
      textGenerators: true,
      // The core and owner memory RPC groups are always installed by ws.ts.
      memory: {
        protocolVersion: 1,
        refusedReverts: true,
        resolutionInputs: true,
        retainedLocalSpace: true,
        provenanceProjection: true,
        derivedCap: 1000,
        conversationMemoryControl: true,
        turnMemory: true,
        savedThreadPreference: true,
        scopeMoves: true,
        scopeMoveReceipts: true,
        originFilter: true,
        originUpdates: true,
        originCatchup: true,
        saveSuggestions: true,
        mutationFailureDetails: true,
        generationHold: true,
        hubDiagnostics: true,
        siteNotes: true,
        ...(importRuntime._tag === "Some"
          ? {
              importProvider: true,
              importTurnStartFit: true,
              asideImport: true,
              codexImportUpdates: true,
            }
          : {}),
      },
      repositoryIdentity: true,
      shellThreadFamilies: true,
      shellOlderSettled: true,
      connectionProbe: true,
      attachmentUploads: true,
      questionAttachments: true,
      goatBotAttachments: true,
      fileAttachments: { maxUploadBytes: PROVIDER_SEND_TURN_MAX_FILE_BYTES },
      pullRequests: true,
      pullRequestChecks: true,
      linkedThreadRefreshes: true,
      revisionBoundPullRequestReviews: true,
      vcsBranchStatus: true,
      inlineMessageContext: true,
      requiredWorktreeBootstrap: true,
      threadSettlement: true,
      threadAutoSettlement: true,
      storageCleanup: true,
      storageCleanupRun: true,
      worktreeRestore: true,
      databaseStorage: true,
      otlpEndpointCheck: true,
      secretSourceCheck: true,
      projectWorktreeCleanup: true,
      settledWorktreeCleanup: true,
      worktreesDirectory: true,
      worktreesDirectoryStatus: true,
      storageUsage: true,
      threadAutoSettlementScope: true,
      threadRestartContinuation: true,
      offeredSourceControlProviders: true,
      ...(codexAppServerIsolationAvailable(codexTransport)
        ? { codexTurnSurvival: true, codexAppServerIsolation: true }
        : {}),
      superRoom: true,
      superRoomDirectory: true,
      superRoomSessions: true,
      superRoomMemberModels: true,
      projectSettingsOverrides: true,
      projectProviderInstanceOverrides: true,
      providerInstancePreconditions: true,
      devDisciplineSkill: true,
      builtInSkills: [...MESSAGE_NAMED_BUILTIN_SKILLS],
      threadSnooze: true,
      threadPromotion: true,
      threadForceStop: true,
      environmentThemes: true,
      usageLimitSources: true,
      providerWorkspaceSnapshotsOnDemand: true,
      usagePriceOverrides: true,
      usageModelAliases: true,
      threadPinning: true,
      threadPinReorder: true,
      threadActiveReorder: true,
      threadAutoSettleOptOut: true,
      threadProjectFromScratch: true,
      threadTitleRegeneration: true,
      commandOutputStreaming: true,
      threadVisitedTracking: true,
      threadPullRequests: true,
      forkBranchPullRequests: true,
      threadPullRequestWatch: true,
      pullRequestStackActions: true,
      threadPullRequestLinking: true,
      serverResolvedCommandContext: true,
      threadForkWorkspace: true,
      threadStop: true,
      environmentIcon: true,
      projectCloneTracking: true,
      automaticServerUpdates: true,
      projectOrganization: true,
      ignoredFileListing: true,
      ignoredFileSearch: true,
      ...(serverSelfUpdate === null ? {} : { serverSelfUpdate }),
      ...(serverInstallation === null ? {} : { serverInstallation }),
      ...(serverSelfUpdate === "boot-service" || desktopAppUpdate
        ? { serverSelfUpdateProgress: true }
        : {}),
      ...(serverSelfUpdate === "boot-service" ? { serverUpdateStaging: true } : {}),
      ...(desktopAppUpdate ? { desktopAppUpdate: true } : {}),
      serverBrowser: true,
      replyToResponse: true,
      serverBrowserStopLoading: true,
      nativeServerBrowserStopLoading: true,
      ...(supportsKeepAwake(hostPlatform) ? { keepAwakeWhileAgentsWork: true } : {}),
      telemetryConsent: true,
      sshActivity: true,
      hubProxy: true,
      drainRestart: true,
      runtimeRelaunch: true,
      runtimeSessions: true,
      channelLedger: true,
      goatBotHome: true,
      goatBotStatus: true,
      goatBotOpenAsks: true,
      goatBotOpenAsksLimit: true,
      goatBotTaskChanges: true,
      goatBotAttention: true,
      goatBotChildWork: true,
      goatBotProfiles: true,
      goatBotProfileEdit: true,
      goatBotMemberModelEdit: true,
      goatBotTemplates: true,
      goatBotPackages: true,
      goatBotProfileColor: true,
      goatBotProposals: true,
      goatBotMembers: true,
      goatBotThreadFollows: true,
      goatBotTaskThreads: true,
      goatBotTaskThreadsPaged: true,
      goatBotTaskSnooze: true,
      goatBotTaskLookupSearch: true,
      goatBotWaitingRead: true,
      goatBotNotes: true,
      goatBotPrivateNotes: true,
      goatBotInstructions: true,
      goatBotTools: true,
      goatBotLibrary: true,
      goatBotTaskRetry: true,
      // ChannelLayers assembles the live Slack runtime behind the slackChannel.* RPCs.
      slackChannel: true,
      slackChannelAccess: true,
      slackBotBindings: true,
    },
  };

  // Publishing opt-in and relay links change at runtime (also from the `goat connect` CLI), so the
  // capability is read per request. The descriptor is the clients' liveness probe: when file I/O
  // stalls, answer with the last value read and keep one shared read in flight instead of hanging.
  const scope = yield* Effect.scope;
  let lastAgentActivityPublishing = false;
  let pendingRead: Deferred.Deferred<boolean> | undefined;
  const startRead = Effect.suspend(() => {
    if (pendingRead !== undefined) return Effect.succeed(pendingRead);
    const read = Deferred.makeUnsafe<boolean>();
    pendingRead = read;
    return readAgentActivityPublishingActive(secrets).pipe(
      Effect.tap((active) =>
        Effect.sync(() => {
          lastAgentActivityPublishing = active;
        }),
      ),
      Effect.ensuring(
        Effect.sync(() => {
          pendingRead = undefined;
        }),
      ),
      Deferred.into(read),
      Effect.forkIn(scope),
      Effect.as(read),
    );
  }).pipe(Effect.uninterruptible);
  const readAgentActivityPublishing = startRead.pipe(
    Effect.flatMap((read) => Deferred.await(read).pipe(Effect.timeoutOption("1 second"))),
    Effect.map(Option.getOrElse(() => lastAgentActivityPublishing)),
  );

  return ServerEnvironment.of({
    getEnvironmentId: Effect.succeed(environmentId),
    getDescriptor: Effect.gen(function* () {
      const agentActivityPublishing = yield* readAgentActivityPublishing;
      const sshRuntimeStaging = yield* readSshRuntimeStaging;
      const hubSettings = Option.isSome(settings)
        ? yield* Effect.result(settings.value.getSettings)
        : null;
      const hubReady =
        Option.isSome(hubRoutes) &&
        hubSettings?._tag === "Success" &&
        hubSettings.success.memoryHub.mode === "hub" &&
        hubSettings.success.memoryHub.memorySpaceId !== null;
      return {
        ...descriptor,
        ...((yield* appServerLive) ? { appServerLive: true } : {}),
        capabilities: {
          ...descriptor.capabilities,
          ...(sshRuntimeStaging ? { serverUpdateStaging: true } : {}),
          ...(hubReady && Option.isSome(hubRoutes)
            ? { memoryHubProtocolVersion: hubRoutes.value.protocolVersion }
            : {}),
          agentActivityPublishing,
        },
      };
    }),
  });
});

export const layerIdentity = Layer.effect(ServerEnvironmentIdentity, makeIdentity);

export const layer = Layer.effect(ServerEnvironment, make).pipe(
  Layer.provideMerge(layerIdentity),
  Layer.provideMerge(RuntimeIdentity.layer),
  Layer.provide(ProcessRunner.layer),
);
