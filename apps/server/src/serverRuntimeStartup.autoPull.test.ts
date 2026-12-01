import * as BackgroundPolicy from "./background/BackgroundPolicy.ts";
import * as FileSystem from "effect/FileSystem";
import * as ServerSecretStore from "./auth/ServerSecretStore.ts";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import { expect, it } from "@effect/vitest";
import {
  DEFAULT_SERVER_SETTINGS,
  EnvironmentId,
  ProjectId,
  ServerSettingsError,
} from "@goat/contracts";
import { DEFAULT_SIGNAL_EXPORT } from "@goat/shared/observability";
import * as OtelEnvironment from "@goat/shared/otelEnvironment";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as TestClock from "effect/testing/TestClock";
import { HttpServer } from "effect/http";
import * as Layer from "effect/Layer";
import * as NetAddress from "effect/net/NetAddress";
import * as Path from "effect/Path";
import * as Scope from "effect/Scope";
import * as EnvironmentAuth from "./auth/EnvironmentAuth.ts";
import * as ServiceLauncherClient from "./cloud/serviceLauncherClient.ts";
import * as ServerConfig from "./config.ts";
import * as ServerEnvironment from "./environment/ServerEnvironment.ts";
import * as Keybindings from "./keybindings.ts";
import * as MemorySync from "./memory/MemorySyncService.ts";
import * as EffectWorker from "./orchestration-v2/EffectWorker.ts";
import * as LegacyV1ThreadImporter from "./orchestration-v2/legacy/LegacyV1ThreadImporter.ts";
import * as Orchestrator from "./orchestration-v2/Orchestrator.ts";
import * as ProjectStore from "./orchestration-v2/ProjectStore.ts";
import * as ProjectionStore from "./orchestration-v2/ProjectionStore.ts";
import * as ProviderRuntimeRecovery from "./orchestration-v2/ProviderRuntimeRecoveryService.ts";
import * as ProviderSessionManager from "./orchestration-v2/ProviderSessionManager.ts";
import * as ThreadLaunch from "./orchestration-v2/ThreadLaunchService.ts";
import * as ThreadManagement from "./orchestration-v2/ThreadManagementService.ts";
import * as ExternalLauncher from "./process/externalLauncher.ts";
import * as ProjectService from "./project/ProjectService.ts";
import * as AgentAwarenessRelay from "./relay/AgentAwarenessRelay.ts";
import { layerMemoryDefaultStarted } from "./server.ts";
import { ServerActivation, SignalServerCommandReady } from "./serverActivation.ts";
import * as ServerLifecycleEvents from "./serverLifecycleEvents.ts";
import * as ServerRuntimeStartup from "./serverRuntimeStartup.ts";
import * as CodexDetachedAppServerLive from "./provider/CodexDetachedAppServerLive.ts";
import * as CodexSurvivors from "./provider/CodexSurvivors.ts";
import * as DesktopStopIntentReader from "./desktopStopIntent.ts";
import * as ServerSettings from "./serverSettings.ts";
import * as AnalyticsService from "./telemetry/AnalyticsService.ts";
import * as GitVcsDriver from "./vcs/GitVcsDriver.ts";

it.effect.each([
  { mode: "desktop", fails: false },
  { mode: "desktop", fails: true },
  { mode: "web", fails: false },
  { mode: "web", fails: true },
] as const)(
  "memory startup acquires while settings.start is held and preserves command readiness ($mode, settings failure=$fails)",
  ({ mode, fails }) =>
    Effect.scoped(
      Effect.gen(function* () {
        const settingsHeld = yield* Deferred.make<void>();
        const releaseSettings = yield* Deferred.make<void>();
        const settingsReady = yield* Deferred.make<void, ServerSettingsError>();
        const initialized = yield* Deferred.make<void>();
        let initializationCount = 0;
        const activation = yield* Deferred.make<void>();
        const commandReadySignal = yield* Deferred.make<void>();
        const prepared = yield* Deferred.make<void>();
        const commitTrial = yield* Deferred.make<void>();
        const statusCalled = yield* Deferred.make<string>();
        const statusInterrupted = yield* Deferred.make<void>();
        const cwd = "/auto-pull-project";
        const updatedAt = "2026-01-01T00:00:00.000Z";
        const snapshot = {
          projects: [
            {
              id: ProjectId.make("auto-pull-project"),
              title: "Auto pull project",
              workspaceRoot: cwd,
              repositoryIdentity: null,
              defaultModelSelection: null,
              scripts: [],
              createdAt: updatedAt,
              updatedAt,
              deletedAt: null,
            },
          ],
          updatedAt,
        };
        const recovery = {
          terminalizedRuns: 0,
          stoppedSessions: 0,
          closedRequests: 0,
          retiredEffects: 0,
          requeuedEffects: 0,
        };
        const importSummary = { importedThreadCount: 0, importedMessageCount: 0 };
        const dependencies: Layer.Layer<
          Layer.Services<ReturnType<typeof ServerRuntimeStartup.layerWithOptions>>
        > = Layer.mergeAll(
          DesktopStopIntentReader.layerNone,
          Layer.mock(ServerConfig.ServerConfig)({
            ...(yield* ServerConfig.deriveServerPaths(cwd, undefined).pipe(
              Effect.provide(Path.layer),
            )),
            baseDir: cwd,
            logLevel: "Error",
            traceMinLevel: "Info",
            traceTimingEnabled: false,
            traceBatchWindowMs: 200,
            traceMaxBytes: 1024,
            traceMaxFiles: 1,
            otlpTracesUrl: undefined,
            otlpMetricsUrl: undefined,
            otlpLogsUrl: undefined,
            otlpTracesExport: DEFAULT_SIGNAL_EXPORT,
            otlpMetricsExport: DEFAULT_SIGNAL_EXPORT,
            otlpLogsExport: DEFAULT_SIGNAL_EXPORT,
            otelEnvironment: OtelEnvironment.none,
            staticDir: undefined,
            devAllowedOrigins: [],
            desktopBootstrapToken: undefined,
            logWebSocketEvents: false,
            tailscaleServeEnabled: false,
            tailscaleServePort: 443,
            mode,
            cwd,
            host: "localhost",
            port: 3773,
            devUrl: undefined,
            noBrowser: true,
            startupPresentation: "browser",
            autoBootstrapProjectFromCwd: false,
          }),
          Layer.mock(Keybindings.Keybindings)({ start: Effect.void }),
          Layer.mock(LegacyV1ThreadImporter.LegacyV1ThreadImporter)({
            pendingThreadCount: Effect.succeed(0),
            reconcileShells: Effect.succeed(importSummary),
            importPendingTranscripts: Effect.succeed(importSummary),
          }),
          Layer.mock(ProviderRuntimeRecovery.ProviderRuntimeRecoveryService)({
            drainDeferredResends: () => Effect.void,
            recover: Effect.succeed(recovery),
            prepareForShutdown: Effect.succeed({ candidates: 0, continued: 0 }),
            prepareForShutdownWithStopKind: () => Effect.succeed({ candidates: 0, continued: 0 }),
            reconcile: () => Effect.succeed(recovery),
          }),
          Layer.mock(Orchestrator.OrchestratorV2)({ recoverDelegatedTasks: Effect.void }),
          Layer.mock(CodexSurvivors.CodexSurvivors)({}),
          Layer.mock(CodexDetachedAppServerLive.CodexDetachedAppServers)({
            cleanup: Effect.succeed([]),
            loadRecords: Effect.succeed([]),
            beginServerShutdown: Effect.void,
            socketTransportEnabled: false,
          }),
          Layer.mock(ProjectionStore.ProjectionStoreV2)({}),
          Layer.mock(ProviderSessionManager.ProviderSessionManagerV2)({
            shutdown: Effect.void,
          }),
          Layer.mock(AgentAwarenessRelay.AgentAwarenessRelay)({ start: () => Effect.void }),
          Layer.mock(EffectWorker.OrchestrationEffectWorkerV2)({
            configureConcurrency: () => Effect.void,
            runGeneralOnce: Effect.never,
            runControlOnce: Effect.never,
            runCleanupOnce: Effect.never,
            runStartOnce: Effect.never,
          }),
          Layer.mock(ServerLifecycleEvents.ServerLifecycleEvents)({
            publish: (event) => Effect.succeed({ ...event, sequence: 1 }),
          }),
          Layer.mock(BackgroundPolicy.BackgroundPolicy)({
            shouldRunHostWork: Effect.succeed(true),
          }),
          Layer.mock(ServerSettings.ServerSettingsService)({
            start: Deferred.succeed(settingsHeld, undefined).pipe(
              Effect.andThen(Deferred.await(releaseSettings)),
              Effect.andThen(
                fails
                  ? Effect.gen(function* () {
                      const error = new ServerSettingsError({
                        settingsPath: "/fixture/settings.json",
                        operation: "read-file",
                        cause: new Error("fixture"),
                      });
                      yield* Deferred.fail(settingsReady, error);
                      return yield* error;
                    })
                  : Deferred.succeed(settingsReady, undefined),
              ),
              Effect.asVoid,
            ),
            ready: Deferred.await(settingsReady),
            getSettings: Effect.succeed({ ...DEFAULT_SERVER_SETTINGS, defaultAutoPull: true }),
          }),
          Layer.mock(ServerEnvironment.ServerEnvironment)({
            getDescriptor: Effect.succeed({
              environmentId: EnvironmentId.make("auto-pull-environment"),
              label: "Test environment",
              platform: { os: "darwin", arch: "arm64" },
              serverVersion: "0.0.0-test",
              capabilities: { repositoryIdentity: true },
            }),
          }),
          Layer.mock(ProjectStore.ProjectStoreV2)({
            listShells: () => Effect.succeed(snapshot.projects),
          }),
          Layer.mock(ProjectService.ProjectService)({ snapshot: Effect.succeed(snapshot) }),
          Layer.mock(ThreadManagement.ThreadManagementService)({
            countThreads: () => Effect.succeed(0),
            getShellSnapshot: () =>
              Effect.succeed({
                schemaVersion: 1,
                snapshotSequence: 0,
                threads: [],
                archivedThreads: [],
              }),
          }),
          Layer.mock(ThreadLaunch.ThreadLaunchService)({}),
          Layer.mock(ServiceLauncherClient.ServiceLauncherClient)({
            managed: true,
            prepareTrial: Deferred.succeed(prepared, undefined).pipe(
              Effect.andThen(Deferred.await(commitTrial)),
              Effect.as(undefined),
            ),
          }),
          Layer.mock(GitVcsDriver.GitVcsDriver)({
            statusDetailsRemote: (root) =>
              Deferred.succeed(statusCalled, root).pipe(
                Effect.andThen(Effect.never),
                Effect.onInterrupt(() => Deferred.succeed(statusInterrupted, undefined)),
              ),
          }),
          Layer.mock(AnalyticsService.AnalyticsService)({
            record: () => Effect.void,
            recordOwners: () => Effect.void,
          }),
          NodeCrypto.layer,
          Layer.mock(EnvironmentAuth.EnvironmentAuth)({}),
          Layer.mock(ExternalLauncher.ExternalLauncher)({}),
          Layer.mock(HttpServer.HttpServer)({
            address: NetAddress.inetAddressFromIpStringUnsafe("127.0.0.1", 3773),
          }),
          Layer.mock(ServerSecretStore.ServerSecretStore)({ get: () => Effect.succeedNone }),
          FileSystem.layerNoop({}),
          Path.layer,
        );

        yield* Effect.gen(function* () {
          const startup = yield* ServerRuntimeStartup.ServerRuntimeStartup;
          yield* startup.markHttpListening;
          yield* Deferred.await(settingsHeld);
          yield* Layer.buildWithScope(
            layerMemoryDefaultStarted.pipe(
              Layer.provide(dependencies),
              Layer.provide(
                Layer.mock(MemorySync.MemorySyncService)({
                  initializeDefaultHub: Effect.sync(() => {
                    initializationCount++;
                  }).pipe(Effect.andThen(Deferred.succeed(initialized, undefined)), Effect.asVoid),
                }),
              ),
            ),
            yield* Scope.Scope,
          );
          // Acquisition completes while settings.start is held; command readiness
          // follows settings.start in the real runtime and is checked after release.
          expect(initializationCount).toBe(0);
          expect(yield* Deferred.isDone(commandReadySignal)).toBe(false);
          yield* Deferred.succeed(releaseSettings, undefined);

          // A reverted, awaited pull reaches statusDetails instead of prepareTrial.
          // Race the two receipts so that regression fails without a timeout.
          yield* Effect.raceFirst(Deferred.await(prepared), Deferred.await(statusCalled));
          expect(yield* Deferred.isDone(activation)).toBe(false);
          expect(yield* Deferred.isDone(statusCalled)).toBe(false);
          expect(yield* Deferred.isDone(prepared)).toBe(true);

          yield* Deferred.succeed(commitTrial, undefined);
          yield* Deferred.await(activation);
          yield* TestClock.adjust("10 seconds");
          expect(yield* Deferred.await(statusCalled)).toBe(cwd);
          // statusDetails can never finish; readiness must not depend on it.
          yield* startup.awaitCommandReady;
          yield* Deferred.await(commandReadySignal);
          if (!fails) yield* Deferred.await(initialized);
          expect(initializationCount).toBe(fails ? 0 : 1);
        }).pipe(
          Effect.provide(
            ServerRuntimeStartup.layerWithOptions({
              activate: Deferred.succeed(activation, undefined).pipe(Effect.asVoid),
              awaitAuxiliaryParked: Effect.void,
            }).pipe(Layer.provide(dependencies)),
          ),
          Effect.provideService(ServerActivation, Deferred.await(activation)),
          Effect.provideService(
            SignalServerCommandReady,
            Deferred.succeed(commandReadySignal, undefined).pipe(Effect.asVoid),
          ),
        );
        expect(yield* Deferred.isDone(statusInterrupted)).toBe(true);
      }),
    ),
);
