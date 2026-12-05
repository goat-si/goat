import { vi } from "vite-plus/test";
import { ProviderMemoryImportRuntime } from "../memory/imports/MemoryImportTypes.ts";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import {
  MemoryOperationId,
  MemorySpaceId,
  ORCHESTRATION_PROTOCOL_VERSION,
  supportsMemoryProtocol,
} from "@goat/contracts";
import { SSH_RUNTIME_PROTOCOL_VERSION } from "@goat/shared/sshRuntimeProtocol";
import { REMOTE_RUNTIME_STATE_KEY } from "@goat/ssh/command";
import { expect, it } from "@effect/vitest";
import * as SecureRandom from "effect/crypto/SecureRandom";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as TestClock from "effect/testing/TestClock";

import { DEFAULT_SIGNAL_EXPORT } from "@goat/shared/observability";
import * as HostProcess from "@goat/shared/HostProcess";
import * as OtelEnvironment from "@goat/shared/otelEnvironment";

import * as RuntimeIdentity from "../runtimeIdentity.ts";
import { makePersistedServerRuntimeState } from "../serverRuntimeState.ts";
import { ownRuntimeProtocolRanges } from "@goat/shared/sshRuntimeProtocol";
import * as ServerSecretStore from "../auth/ServerSecretStore.ts";
import {
  PUBLISH_AGENT_ACTIVITY_SECRET,
  RELAY_ENVIRONMENT_CREDENTIAL_SECRET,
  RELAY_URL_SECRET,
} from "../cloud/config.ts";
import * as ServerConfig from "../config.ts";
import * as SshRuntimeAutoUpdate from "../cloud/sshRuntimeAutoUpdate.ts";
import * as Settings from "../serverSettings.ts";
import * as Sqlite from "../persistence/Sqlite.ts";
import * as Hub from "../memory/MemoryHubHttp.ts";
import * as HubAuth from "../memory/MemoryHubAuth.ts";
import * as Store from "../memory/MemoryStore.ts";
import * as HttpRouter from "effect/http/HttpRouter";
import * as ServerEnvironment from "./ServerEnvironment.ts";
import { ensureServerMachineNonce } from "./ServerEnvironmentMachine.ts";

const layerServerEnvironment = (baseDir: string) =>
  ServerEnvironment.layer.pipe(
    Layer.provide(ServerSecretStore.layer),
    Layer.provide(ServerConfig.layerTest(process.cwd(), baseDir)),
  );

const layerEmptySecretStore = Layer.succeed(
  ServerSecretStore.ServerSecretStore,
  ServerSecretStore.ServerSecretStore.of({
    get: () => Effect.succeedNone,
    set: () => Effect.void,
    create: () => Effect.void,
    getOrCreateRandom: () => Effect.succeed(new Uint8Array()),
    remove: () => Effect.void,
  }),
);

const makeServerConfig = Effect.fn(function* (baseDir: string) {
  const derivedPaths = yield* ServerConfig.deriveServerPaths(baseDir, undefined);

  return {
    ...derivedPaths,
    logLevel: "Error",
    traceMinLevel: "Info",
    traceTimingEnabled: true,
    traceBatchWindowMs: 200,
    traceMaxBytes: 10 * 1024 * 1024,
    traceMaxFiles: 10,
    otlpTracesUrl: undefined,
    otlpMetricsUrl: undefined,
    otlpLogsUrl: undefined,
    otlpTracesExport: DEFAULT_SIGNAL_EXPORT,
    otlpMetricsExport: DEFAULT_SIGNAL_EXPORT,
    otlpLogsExport: DEFAULT_SIGNAL_EXPORT,
    otelEnvironment: OtelEnvironment.none,
    cwd: process.cwd(),
    baseDir,
    mode: "web",
    autoBootstrapProjectFromCwd: false,
    logWebSocketEvents: false,
    tailscaleServeEnabled: false,
    tailscaleServePort: 443,
    port: 0,
    host: undefined,
    desktopBootstrapToken: undefined,
    staticDir: undefined,
    devUrl: undefined,
    devAllowedOrigins: [],
    noBrowser: false,
    startupPresentation: "browser",
  } satisfies ServerConfig.ServerConfig["Service"];
});

it.layer(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer))("ServerEnvironmentLive", (it) => {
  it.effect(
    "shares one start identity between descriptor and runtime state, and changes it on restart",
    () =>
      Effect.gen(function* () {
        const fs = yield* FileSystem.FileSystem;
        const baseDir = yield* fs.makeTempDirectoryScoped();
        const observe = Effect.gen(function* () {
          const environment = yield* ServerEnvironment.ServerEnvironment;
          const identity = yield* RuntimeIdentity.RuntimeIdentity;
          const descriptor = yield* environment.getDescriptor;
          const state = yield* makePersistedServerRuntimeState({
            config: { host: undefined, devUrl: undefined },
            port: 13773,
            instanceId: identity.instanceId,
          });
          expect(descriptor.instanceId).toBe(identity.instanceId);
          expect(state.instanceId).toBe(descriptor.instanceId);
          expect(descriptor.protocol).toEqual(
            ownRuntimeProtocolRanges(ORCHESTRATION_PROTOCOL_VERSION),
          );
          expect(descriptor.capabilities.drainRestart).toBe(true);
          expect(descriptor.capabilities.goatBotLibrary).toBe(true);
          expect(descriptor.capabilities.superRoom).toBe(true);
          expect(descriptor.capabilities.offeredSourceControlProviders).toBe(true);
          expect(descriptor.capabilities.serverBrowserStopLoading).toBe(true);
          expect(descriptor.capabilities.memoryHubProtocolVersion).toBeUndefined();
          return identity.instanceId;
        }).pipe(Effect.provide(Layer.fresh(layerServerEnvironment(baseDir))));
        expect(yield* observe).not.toBe(yield* observe);
      }),
  );
  it.effect("advertises that it checks a reply before an agent reads it", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const baseDir = yield* fs.makeTempDirectoryScoped();
      const descriptor = yield* Effect.flatMap(
        ServerEnvironment.ServerEnvironment,
        (environment) => environment.getDescriptor,
      ).pipe(Effect.provide(Layer.fresh(layerServerEnvironment(baseDir))));
      expect(descriptor.capabilities.replyToResponse).toBe(true);
    }),
  );
  it.effect.each([
    { desktopAppUpdate: false, advertised: undefined },
    { desktopAppUpdate: true, advertised: true },
  ])(
    "advertises desktop app updates only when the desktop can install them ($desktopAppUpdate)",
    ({ desktopAppUpdate, advertised }) =>
      Effect.gen(function* () {
        const fs = yield* FileSystem.FileSystem;
        const baseDir = yield* fs.makeTempDirectoryScoped();
        const config = yield* makeServerConfig(baseDir);
        yield* fs.makeDirectory(config.stateDir, { recursive: true });
        const descriptor = yield* ServerEnvironment.ServerEnvironment.use(
          (environment) => environment.getDescriptor,
        ).pipe(
          Effect.provide(
            ServerEnvironment.layer.pipe(
              Layer.provide(layerEmptySecretStore),
              Layer.provide(
                ServerConfig.layer({
                  ...config,
                  mode: "desktop",
                  desktopTelemetryControlFd: 5,
                  desktopAppUpdate,
                }),
              ),
            ),
          ),
          Effect.provideService(HostProcess.Environment, {}),
        );
        const capabilities = descriptor.capabilities;
        expect({
          serverSelfUpdate: capabilities.serverSelfUpdate,
          desktopAppUpdate: capabilities.desktopAppUpdate,
          serverSelfUpdateProgress: capabilities.serverSelfUpdateProgress,
        }).toEqual({
          serverSelfUpdate: "desktop-managed",
          desktopAppUpdate: advertised,
          serverSelfUpdateProgress: advertised,
        });
      }),
  );
  it.effect("advertises core memory without provider import in web and desktop modes", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const baseDir = yield* fs.makeTempDirectoryScoped();
      const config = yield* makeServerConfig(baseDir);
      yield* fs.makeDirectory(config.stateDir, { recursive: true });
      for (const mode of ["web", "desktop"] as const) {
        const descriptor = yield* ServerEnvironment.ServerEnvironment.use(
          (environment) => environment.getDescriptor,
        ).pipe(
          Effect.provide(
            ServerEnvironment.layer.pipe(
              Layer.provide(layerEmptySecretStore),
              Layer.provide(ServerConfig.layer({ ...config, mode })),
            ),
          ),
        );
        expect(descriptor.capabilities.memory?.protocolVersion).toBe(1);
        expect(descriptor.capabilities.memory?.refusedReverts).toBe(true);
        expect(descriptor.capabilities.memory?.hubDiagnostics).toBe(true);
        expect(descriptor.capabilities.memory?.siteNotes).toBe(true);
        expect(supportsMemoryProtocol(descriptor.capabilities)).toBe(true);
        expect(descriptor.capabilities.memory?.importProvider).toBeUndefined();
        expect(descriptor.capabilities.memory?.importTurnStartFit).toBeUndefined();
        expect(descriptor.capabilities.memory?.importProvider === true).toBe(false);
        expect(descriptor.capabilities.memory?.hub).toBeUndefined();
        expect(descriptor.capabilities.memoryHubProtocolVersion).toBeUndefined();
      }
    }),
  );
  it.effect("advertises provider import only when the acquired runtime is installed", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const baseDir = yield* fs.makeTempDirectoryScoped();
      const descriptor = yield* ServerEnvironment.ServerEnvironment.use(
        (s) => s.getDescriptor,
      ).pipe(
        Effect.provide(
          layerServerEnvironment(baseDir).pipe(
            Layer.provide(
              Layer.succeed(ProviderMemoryImportRuntime, {
                run: () => Effect.die("descriptor must not invoke provider import"),
              }),
            ),
          ),
        ),
      );
      expect(descriptor.capabilities.memory).toEqual({
        protocolVersion: 1,
        importProvider: true,
        importTurnStartFit: true,
        codexImportUpdates: true,
        asideImport: true,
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
      });
      expect(descriptor.capabilities.memoryHubProtocolVersion).toBeUndefined();
    }),
  );
  it.effect("advertises the Slack channel in the assembled server descriptor", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const baseDir = yield* fs.makeTempDirectoryScoped({ prefix: "goat-slack-channel-" });
      const descriptor = yield* ServerEnvironment.ServerEnvironment.use(
        (environment) => environment.getDescriptor,
      ).pipe(Effect.provide(layerServerEnvironment(baseDir)));
      expect(descriptor.capabilities.slackChannel).toBe(true);
      expect(descriptor.capabilities.goatBotHome).toBe(true);
      expect(descriptor.capabilities.goatBotStatus).toBe(true);
    }),
  );
  it.effect("publishes proven install ownership only for manually updated servers", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const platform = yield* HostProcess.Platform;
      const baseDir = yield* fs.realPath(yield* fs.makeTempDirectoryScoped());
      const prefix = `${baseDir}/node`;
      const entry = `${prefix}/lib/node_modules/t3/dist/bin.mjs`;
      yield* fs.makeDirectory(`${prefix}/lib/node_modules/t3/dist`, { recursive: true });
      yield* fs.makeDirectory(`${prefix}/bin`, { recursive: true });
      yield* fs.writeFileString(entry, "");
      yield* fs.writeFileString(
        `${prefix}/lib/node_modules/t3/package.json`,
        '{"name":"t3","version":"0.0.45","bin":{"t3":"./dist/bin.mjs"}}',
      );
      yield* fs.symlink(entry, `${prefix}/bin/t3`);
      const config = yield* makeServerConfig(baseDir);
      yield* fs.makeDirectory(config.stateDir, { recursive: true });
      for (const mode of ["web", "desktop"] as const) {
        const descriptor = yield* Effect.gen(function* () {
          const environment = yield* ServerEnvironment.ServerEnvironment;
          return yield* environment.getDescriptor;
        }).pipe(
          Effect.provide(
            ServerEnvironment.layer.pipe(
              Layer.provide(layerEmptySecretStore),
              Layer.provide(ServerConfig.layer({ ...config, mode })),
            ),
          ),
          Effect.provideService(HostProcess.Arguments, ["node", entry]),
          Effect.provideService(HostProcess.IsExecutable, false),
          Effect.provideService(HostProcess.Environment, {}),
        );
        expect(descriptor.capabilities.serverInstallation).toEqual(
          mode === "web" && platform !== "win32"
            ? { kind: "npm-global", prefix: yield* fs.realPath(prefix) }
            : undefined,
        );
        expect(descriptor.capabilities.serverSelfUpdate).toBe(
          mode === "web" ? undefined : "desktop-managed",
        );
        expect(descriptor.capabilities).toMatchObject({
          settledWorktreeCleanup: true,
          storageCleanupRun: true,
          projectWorktreeCleanup: true,
          worktreesDirectory: true,
          threadAutoSettlementScope: true,
        });
      }
    }),
  );
  it.effect.each([
    { platform: "darwin", environment: {}, survival: true },
    { platform: "linux", environment: {}, survival: true },
    { platform: "win32", environment: {}, survival: false },
    {
      platform: "linux",
      environment: { GOAT_CODEX_APP_SERVER_TRANSPORT: "stdio" },
      survival: false,
    },
  ] as const)(
    "advertises Codex turn survival and app-server isolation only where the socket transport runs ($platform)",
    ({ platform, environment, survival }) =>
      Effect.gen(function* () {
        const fs = yield* FileSystem.FileSystem;
        const baseDir = yield* fs.makeTempDirectoryScoped();
        const descriptor = yield* Effect.gen(function* () {
          const server = yield* ServerEnvironment.ServerEnvironment;
          return yield* server.getDescriptor;
        }).pipe(
          Effect.provide(layerServerEnvironment(baseDir)),
          Effect.provideService(HostProcess.Platform, platform),
          Effect.provideService(HostProcess.Environment, environment),
        );
        expect(descriptor.capabilities.threadRestartContinuation).toBe(true);
        expect(descriptor.capabilities.codexTurnSurvival === true).toBe(survival);
        expect(descriptor.capabilities.codexAppServerIsolation === true).toBe(survival);
      }),
  );
  it.effect.each([
    { name: "missing", content: undefined },
    { name: "empty", content: "" },
    { name: "whitespace-only", content: " \t\n" },
  ])("concurrent initializers recover a $name environment id file", ({ content }) =>
    Effect.gen(function* () {
      const fileSystem = yield* FileSystem.FileSystem;
      const random = yield* SecureRandom.SecureRandom;
      const baseDir = yield* fileSystem.makeTempDirectoryScoped({
        prefix: "goat-server-environment-concurrent-test-",
      });
      const serverConfig = yield* makeServerConfig(baseDir);
      yield* fileSystem.makeDirectory(serverConfig.stateDir, { recursive: true });
      if (content !== undefined) {
        yield* fileSystem.writeFileString(serverConfig.environmentIdPath, content);
      }
      const bothGenerated = yield* Deferred.make<void>();
      const bothReadEmpty = yield* Deferred.make<void>();
      const firstInitialized = yield* Deferred.make<void>();
      let remaining = 2;
      let emptyReads = 0;
      const readIdentity = Effect.gen(function* () {
        const identity = yield* ServerEnvironment.ServerEnvironmentIdentity;
        return yield* identity.getEnvironmentId;
      }).pipe(
        Effect.tap(() => Deferred.succeed(firstInitialized, undefined)),
        Effect.provide(Layer.fresh(ServerEnvironment.layerIdentity)),
        Effect.provideService(ServerConfig.ServerConfig, serverConfig),
        Effect.provideService(FileSystem.FileSystem, {
          ...fileSystem,
          readFileString: (path) =>
            fileSystem.readFileString(path).pipe(
              Effect.tap(
                Effect.fn(function* (value) {
                  if (path !== serverConfig.environmentIdPath || remaining > 0 || value.trim()) {
                    return;
                  }
                  if (++emptyReads === 2) {
                    yield* Deferred.succeed(bothReadEmpty, undefined);
                    yield* Deferred.await(firstInitialized);
                  } else {
                    yield* Deferred.await(bothReadEmpty);
                  }
                }),
              ),
            ),
        }),
        Effect.provideService(SecureRandom.SecureRandom, {
          ...random,
          uuidV4: (() =>
            Effect.gen(function* () {
              const id = yield* random.uuidV4();
              if (--remaining === 0) {
                yield* Deferred.succeed(bothGenerated, undefined);
              }
              yield* Deferred.await(bothGenerated);
              return id;
            })) as SecureRandom.SecureRandom["Service"]["uuidV4"],
        }),
      );

      const [first, second] = yield* Effect.all([readIdentity, readIdentity], {
        concurrency: "unbounded",
      });
      const persisted = yield* fileSystem.readFileString(serverConfig.environmentIdPath);

      expect(first).toBe(second);
      expect(persisted.trim()).toBe(first);
    }),
  );

  it.effect("persists the environment id across service restarts", () =>
    Effect.gen(function* () {
      const fileSystem = yield* FileSystem.FileSystem;
      const baseDir = yield* fileSystem.makeTempDirectoryScoped({
        prefix: "goat-server-environment-test-",
      });

      const first = yield* Effect.gen(function* () {
        const serverEnvironment = yield* ServerEnvironment.ServerEnvironment;
        return yield* serverEnvironment.getDescriptor;
      }).pipe(Effect.provide(layerServerEnvironment(baseDir)));
      const second = yield* Effect.gen(function* () {
        const serverEnvironment = yield* ServerEnvironment.ServerEnvironment;
        return yield* serverEnvironment.getDescriptor;
      }).pipe(Effect.provide(layerServerEnvironment(baseDir)));

      expect(first.environmentId).toBe(second.environmentId);
      expect(first.orchestrationProtocolVersion).toBe(ORCHESTRATION_PROTOCOL_VERSION);
      expect(first.sshRuntimeProtocolVersion).toBe(SSH_RUNTIME_PROTOCOL_VERSION);
      expect(second.capabilities.repositoryIdentity).toBe(true);
      expect(second.capabilities.connectionProbe).toBe(true);
      expect(second.capabilities.attachmentUploads).toBe(true);
      expect(second.capabilities.fileAttachments).toEqual({ maxUploadBytes: 50 * 1024 * 1024 });
      expect(second.capabilities.pullRequests).toBe(true);
      expect(second.capabilities.requiredWorktreeBootstrap).toBe(true);
      expect(second.capabilities.usagePriceOverrides).toBe(true);
      expect(second.capabilities.threadActiveReorder).toBe(true);
      expect(second.capabilities.threadTitleRegeneration).toBe(true);
      expect(second.capabilities.threadPullRequests).toBe(true);
      expect(second.capabilities.threadPullRequestLinking).toBe(true);
      expect(second.capabilities.forkBranchPullRequests).toBe(true);
      expect(second.capabilities.serverResolvedCommandContext).toBe(true);
      expect(second.capabilities.projectProviderInstanceOverrides).toBe(true);
      expect(second.capabilities.providerInstancePreconditions).toBe(true);
      expect(second.capabilities.devDisciplineSkill).toBe(true);
      expect(second.capabilities.automaticServerUpdates).toBe(true);
      expect(second.capabilities.agentActivityPublishing).toBe(false);
    }),
  );

  it.effect("servers of one account name the same machine under their own environment ids", () =>
    Effect.gen(function* () {
      const fileSystem = yield* FileSystem.FileSystem;
      // Each server's start command creates the machine nonce before the descriptor reads it.
      const describe = Effect.fn(function* (home: string) {
        const baseDir = yield* fileSystem.makeTempDirectoryScoped({
          prefix: "goat-server-environment-test-",
        });
        yield* ensureServerMachineNonce(home + "/.goat");
        return yield* Effect.gen(function* () {
          const serverEnvironment = yield* ServerEnvironment.ServerEnvironment;
          return yield* serverEnvironment.getDescriptor;
        }).pipe(
          Effect.provide(layerServerEnvironment(baseDir)),
          Effect.provideService(HostProcess.HomeDirectory, home),
        );
      });
      const home = yield* fileSystem.makeTempDirectoryScoped({ prefix: "goat-home-" });
      // The desktop app's server and the headless server SSH launches keep in ~/.goat.
      const desktop = yield* describe(home);
      const headless = yield* describe(home);
      const otherAccount = yield* describe(
        yield* fileSystem.makeTempDirectoryScoped({ prefix: "goat-home-" }),
      );

      expect(desktop.environmentId).not.toBe(headless.environmentId);
      expect(desktop.machineId).toBe(headless.machineId);
      expect(desktop.machineUserId).toBe(headless.machineUserId);
      expect(desktop.machineInstallId).toBe(headless.machineInstallId);
      expect(otherAccount.machineId).toBe(desktop.machineId);
      // Every host GOAT CI and its developers run on exposes an OS machine identifier.
      const platform = yield* HostProcess.Platform;
      if (platform === "darwin" || platform === "linux") {
        expect(desktop.machineId).toMatch(/^[0-9a-f]{32}$/);
        expect(desktop.machineInstallId).toMatch(/^[0-9a-f]{32}$/);
        expect(otherAccount.machineUserId).not.toBe(desktop.machineUserId);
        expect(otherAccount.machineInstallId).not.toBe(desktop.machineInstallId);
      }
    }),
  );

  it.effect("reports agent activity publishing from the current secret state", () =>
    Effect.gen(function* () {
      const fileSystem = yield* FileSystem.FileSystem;
      const baseDir = yield* fileSystem.makeTempDirectoryScoped({
        prefix: "goat-server-environment-publish-test-",
      });
      const layerTest = Layer.mergeAll(
        ServerEnvironment.layer.pipe(Layer.provide(ServerSecretStore.layer)),
        ServerSecretStore.layer,
      ).pipe(Layer.provide(ServerConfig.layerTest(process.cwd(), baseDir)));

      yield* Effect.gen(function* () {
        const secrets = yield* ServerSecretStore.ServerSecretStore;
        const serverEnvironment = yield* ServerEnvironment.ServerEnvironment;
        const encode = (value: string) => new TextEncoder().encode(value);

        const unlinked = yield* serverEnvironment.getDescriptor;
        expect(unlinked.capabilities.agentActivityPublishing).toBe(false);

        yield* secrets.set(PUBLISH_AGENT_ACTIVITY_SECRET, encode("true"));
        const withoutLink = yield* serverEnvironment.getDescriptor;
        expect(withoutLink.capabilities.agentActivityPublishing).toBe(false);

        yield* secrets.set(RELAY_URL_SECRET, encode(""));
        yield* secrets.set(RELAY_ENVIRONMENT_CREDENTIAL_SECRET, encode("credential"));
        const emptyUrl = yield* serverEnvironment.getDescriptor;
        expect(emptyUrl.capabilities.agentActivityPublishing).toBe(false);

        yield* secrets.set(RELAY_URL_SECRET, encode("https://relay.example"));
        const linked = yield* serverEnvironment.getDescriptor;
        expect(linked.capabilities.agentActivityPublishing).toBe(true);

        yield* secrets.set(PUBLISH_AGENT_ACTIVITY_SECRET, encode("false"));
        const disabled = yield* serverEnvironment.getDescriptor;
        expect(disabled.capabilities.agentActivityPublishing).toBe(false);
      }).pipe(Effect.provide(layerTest));
    }),
  );

  // The descriptor is the clients' liveness probe; a stalled secrets read must not hang it.
  it.effect("answers the descriptor while secret file reads are stalled", () =>
    Effect.gen(function* () {
      const fileSystem = yield* FileSystem.FileSystem;
      const baseDir = yield* fileSystem.makeTempDirectoryScoped({
        prefix: "t3-server-environment-stalled-secrets-test-",
      });
      let stalled = false;
      let stalledReads = 0;
      const layerStallableSecretStore = Layer.effect(
        ServerSecretStore.ServerSecretStore,
        Effect.map(ServerSecretStore.ServerSecretStore, (secrets) =>
          ServerSecretStore.ServerSecretStore.of({
            ...secrets,
            get: (name) =>
              stalled
                ? Effect.sync(() => {
                    stalledReads++;
                  }).pipe(Effect.andThen(Effect.never))
                : secrets.get(name),
          }),
        ),
      ).pipe(Layer.provide(ServerSecretStore.layer));

      const descriptor = yield* Effect.gen(function* () {
        const serverEnvironment = yield* ServerEnvironment.ServerEnvironment;
        yield* serverEnvironment.getDescriptor;
        stalled = true;
        const probe = Effect.gen(function* () {
          const pending = yield* serverEnvironment.getDescriptor.pipe(
            Effect.timeoutOption("10 seconds"),
            Effect.forkChild,
          );
          yield* TestClock.adjust("10 seconds");
          return yield* Fiber.join(pending);
        });
        yield* probe;
        return yield* probe;
      }).pipe(
        Effect.provide(
          ServerEnvironment.layer.pipe(
            Layer.provide(layerStallableSecretStore),
            Layer.provide(ServerConfig.layerTest(process.cwd(), baseDir)),
          ),
        ),
      );

      expect(Option.isSome(descriptor)).toBe(true);
      // Both probes wait on the one stalled read instead of each starting another.
      expect(stalledReads).toBe(1);
    }),
  );

  it.effect("advertises serverUpdateStaging when SshRuntimeAutoUpdate is supported and owned", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const baseDir = yield* fs.makeTempDirectoryScoped();
      let owned = true;
      const sshRuntime = SshRuntimeAutoUpdate.SshRuntimeAutoUpdate.of({
        supported: true,
        owned: Effect.sync(() => owned),
        replacedInto: Effect.undefined,
        isUpdating: Effect.succeed(false),
        failedTarget: Effect.undefined,
        prepare: () => Effect.die("unexpected prepare"),
        activate: () => Effect.die("unexpected activate"),
        clearPending: Effect.void,
        admitDrain: () => Effect.succeed(true),
      });
      yield* Effect.gen(function* () {
        const environment = yield* ServerEnvironment.ServerEnvironment;
        expect((yield* environment.getDescriptor).capabilities.serverUpdateStaging).toBe(true);
        owned = false;
        expect((yield* environment.getDescriptor).capabilities.serverUpdateStaging).toBeUndefined();
      }).pipe(
        Effect.provide(
          layerServerEnvironment(baseDir).pipe(
            Layer.provide(Layer.succeed(SshRuntimeAutoUpdate.SshRuntimeAutoUpdate, sshRuntime)),
          ),
        ),
      );
    }),
  );

  it.effect(
    "advertises serverUpdateStaging from ssh-launch ownership files when SshRuntimeAutoUpdate is absent",
    () =>
      Effect.gen(function* () {
        const fs = yield* FileSystem.FileSystem;
        const home = yield* fs.makeTempDirectoryScoped({ prefix: "goat-ssh-staging-home-" });
        const baseDir = `${home}/.goat`;
        const stateDir = `${baseDir}/ssh-launch/${REMOTE_RUNTIME_STATE_KEY}`;
        yield* fs.makeDirectory(stateDir, { recursive: true });
        yield* fs.writeFileString(`${stateDir}/pid`, `${process.pid}\n`);
        yield* fs.writeFileString(`${stateDir}/managed`, "managed\n");
        yield* Effect.gen(function* () {
          const environment = yield* ServerEnvironment.ServerEnvironment;
          expect((yield* environment.getDescriptor).capabilities.serverUpdateStaging).toBe(true);
          yield* fs.writeFileString(`${stateDir}/pid`, "99999999\n");
          expect(
            (yield* environment.getDescriptor).capabilities.serverUpdateStaging,
          ).toBeUndefined();
        }).pipe(
          Effect.provide(layerServerEnvironment(baseDir)),
          Effect.provideService(HostProcess.HomeDirectory, home),
          Effect.provideService(HostProcess.Platform, "linux"),
        );
      }),
  );
});

it.effect("hub advertisement follows registered routes and live disable/re-enable settings", () =>
  Effect.gen(function* () {
    const fs = yield* FileSystem.FileSystem;
    const baseDir = yield* fs.makeTempDirectoryScoped();
    const dependencies = Settings.layer.pipe(
      Layer.provideMerge(ServerSecretStore.layer),
      Layer.provideMerge(Sqlite.layerMemory),
      Layer.provideMerge(ServerConfig.layerTest(process.cwd(), baseDir)),
    );
    const space = MemorySpaceId.make("00000000-0000-4000-8000-000000000001");
    const update = (mode: "disabled" | "hub", memorySpaceId: typeof space | null = space) =>
      Settings.MemoryHubSettingsTransitions.use((transitions) =>
        Settings.ServerSettingsService.use((settings) => settings.getSettings).pipe(
          Effect.flatMap((current) =>
            transitions.applyMemoryHubTransition(
              {
                requestId: MemoryOperationId.make(
                  `00000000-0000-4000-8000-${String(current.memoryHubVersion + 1).padStart(12, "0")}`,
                ),
                expectedVersion: current.memoryHubVersion,
                settings: mode === "disabled" ? { mode } : { mode, memorySpaceId },
              },
              Effect.void,
            ),
          ),
        ),
      );
    // Only L2 domain calls are replaced. Auth, SQLite, settings and route registration are real.
    const unused = () => Effect.die("descriptor fixture must not invoke a hub route");
    const boundary = Layer.succeed(
      Hub.MemoryHubService,
      Hub.MemoryHubService.of({
        join: unused,
        push: unused,
        pull: unused,
        claim: unused,
        renew: unused,
        applyResolution: unused,
        release: unused,
        requestSourceRead: unused,
        collectSourceReads: unused,
        respondSourceRead: unused,
        resultSourceRead: unused,
      }),
    );
    yield* Effect.gen(function* () {
      yield* update("hub");
      const environment = yield* ServerEnvironment.ServerEnvironment;
      const descriptor = yield* environment.getDescriptor;
      expect(supportsMemoryProtocol(descriptor.capabilities)).toBe(true);
      expect(descriptor.capabilities.memory?.importProvider === true).toBe(false);
      expect(descriptor.capabilities.memory?.hub).toBeUndefined();
      expect(descriptor.capabilities.memoryHubProtocolVersion).toBeUndefined();
    }).pipe(Effect.provide(ServerEnvironment.layer.pipe(Layer.provideMerge(dependencies))));
    const auth = HubAuth.layer.pipe(Layer.provide(Store.layer));
    const routes = Hub.layer.pipe(
      HttpRouter.provideRequest(
        Layer.mergeAll(boundary, auth).pipe(Layer.provideMerge(dependencies)),
      ),
      Layer.provideMerge(boundary),
      Layer.provideMerge(auth),
      Layer.provideMerge(dependencies),
      Layer.provide(HttpRouter.layer),
    );
    yield* Effect.gen(function* () {
      const environment = yield* ServerEnvironment.ServerEnvironment;
      const expectCapabilities = Effect.fn(function* (hubVersion: 1 | undefined) {
        const descriptor = yield* environment.getDescriptor;
        expect(supportsMemoryProtocol(descriptor.capabilities)).toBe(true);
        expect(descriptor.capabilities.memory?.importProvider === true).toBe(false);
        expect(descriptor.capabilities.memory?.hub).toBeUndefined();
        expect(descriptor.capabilities.memoryHubProtocolVersion).toBe(hubVersion);
      });
      yield* update("disabled");
      yield* expectCapabilities(undefined);
      yield* update("hub", null);
      yield* expectCapabilities(undefined);
      yield* update("hub");
      yield* expectCapabilities(1);
      yield* update("disabled");
      yield* expectCapabilities(undefined);
      yield* update("hub");
      yield* expectCapabilities(1);
    }).pipe(Effect.provide(ServerEnvironment.layer.pipe(Layer.provideMerge(routes))));
  }).pipe(Effect.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer))),
);

vi.mock("@goat/shared/goatConnect", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@goat/shared/goatConnect")>()),
  isGoatConnectEnabled: () => true,
}));
