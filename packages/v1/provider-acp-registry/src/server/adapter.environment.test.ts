import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import { assert, it } from "@effect/vitest";
import { EnvironmentId, ProviderInstanceId, ProviderSessionId, ThreadId } from "@goat/contracts";
import * as IdAllocator from "@goat/provider-core/server/IdAllocator";
import * as McpProviderSessions from "@goat/provider-core/server/McpProviderSessions";
import * as ProviderAdapter from "@goat/provider-core/server/ProviderAdapter";
import * as TestProviderHost from "@goat/provider-testing/TestProviderHost";
import * as HostProcess from "@goat/shared/HostProcess";
import { resolveSelfInvocation } from "@goat/shared/nodeRuntime";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Redacted from "effect/Redacted";
import * as FileSystem from "effect/FileSystem";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import * as HttpClient from "effect/http/HttpClient";
import * as ChildProcessSpawner from "effect/process/ChildProcessSpawner";
import { makeTurnInput } from "../../../provider-acp/test-support/server/src/orchestration-v2/Adapters/AcpAdapterV2.testkit.ts";
import { AcpRegistrySettings } from "../settings.ts";
import * as AcpRegistrySupport from "./AcpRegistrySupport.ts";
import { makeAcpRegistryAdapterV2 } from "./adapter.ts";
import * as AcpRegistryRuntimeCoordinator from "./AcpRegistryRuntimeCoordinator.ts";
import { acpRegistryEnvironmentKey } from "./sessionEnvironmentKey.ts";
import {
  decodeAcpRegistrySettings,
  layerResolver,
  registryUrl,
  makeAgent,
  makeRegistry,
  settings,
  archiveUrl,
} from "./AcpRegistrySupport.testkit.ts";
import * as HttpClientResponse from "effect/http/HttpClientResponse";

const plainEnvValue = (value: string | Redacted.Redacted<string> | undefined) =>
  Redacted.isRedacted(value) ? Redacted.value(value) : value;

const decodeSettings = Schema.decodeEffect(AcpRegistrySettings);

// The executable fixture is an extensionless POSIX shell script.
it.live.skipIf(HostProcess.Platform.defaultValue() === "win32")(
  "opens a local registry session with relative PATH without changing the child's PATH",
  () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const cwd = yield* fs.makeTempDirectoryScoped({ prefix: "goat-acp-relative-path-" });
      yield* fs.makeDirectory(`${cwd}/bin`);
      const executable = `${cwd}/bin/fixture-agent`;
      const receipt = `${cwd}/receipt`;
      const mockAgent = new URL(
        "../../../provider-acp/test-support/server/scripts/acp-mock-agent.ts",
        import.meta.url,
      ).pathname;
      yield* fs.writeFileString(
        executable,
        `#!/bin/sh\nprintf '%s\\n%s\\n' "$0" "$PATH" > '${receipt}'\nexec '${process.execPath}' '${mockAgent}'\n`,
      );
      yield* fs.chmod(executable, 0o755);
      const catalog = yield* AcpRegistrySupport.makeAcpRegistryCatalog({
        cacheDir: cwd,
        toolsDir: `${cwd}/tools`,
      });
      const instanceId = ProviderInstanceId.make("registry-relative-path");
      const adapter = yield* makeAcpRegistryAdapterV2({
        instanceId,
        settings: yield* decodeSettings({ source: "local", commandPath: "fixture-agent" }),
        environment: { PATH: "bin" },
        currentEnvironment: Effect.succeed({ PATH: "bin" }),
        selfInvocation: yield* resolveSelfInvocation(),
      }).pipe(Effect.provideService(AcpRegistrySupport.AcpRegistryCatalog, catalog));
      const runtimePolicy = ProviderAdapter.ProviderAdapterV2RuntimePolicy.make({
        runtimeMode: "full-access",
        interactionMode: "default",
        cwd,
      });
      const threadId = ThreadId.make("registry-relative-path");
      const modelSelection = { instanceId, model: "default" } as const;
      const runtime = yield* adapter.openSession({
        threadId,
        providerSessionId: ProviderSessionId.make("registry-relative-path"),
        modelSelection,
        runtimePolicy,
      });
      yield* runtime.ensureThread({ threadId, modelSelection, runtimePolicy });
      assert.strictEqual(yield* fs.readFileString(receipt), `${executable}\nbin\n`);
    }).pipe(
      Effect.provide(
        Layer.mergeAll(
          NodeServices.layer,
          NodeCrypto.layer,
          IdAllocator.layer,
          McpProviderSessions.layer,
          Layer.succeed(
            HttpClient.HttpClient,
            HttpClient.make(() => Effect.die("unexpected request")),
          ),
          TestProviderHost.layer().pipe(
            Layer.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
          ),
        ),
      ),
      Effect.scoped,
    ),
);

it.live("keeps the resolved executable across MCP replacement and resolves a new session", () =>
  Effect.gen(function* () {
    const host: NodeJS.ProcessEnv = { PATH: "/old", GOAT_ACP_SESSION_LIFECYCLE: "1" };
    const resolutions: string[] = [];
    const spawnedEnvironments: Array<string | undefined> = [];
    const spawner = yield* ChildProcessSpawner.ChildProcessSpawner;
    const capturingSpawner = ChildProcessSpawner.make((command) => {
      if (command._tag === "StandardCommand") {
        spawnedEnvironments.push(
          plainEnvValue(command.options.env?.GOAT_ISSUE_3079_LATE_HOST) ??
            (command.options.extendEnv ? process.env.GOAT_ISSUE_3079_LATE_HOST : undefined),
        );
      }
      return spawner.spawn(command);
    });
    const original = process.env.GOAT_ISSUE_3079_LATE_HOST;
    yield* Effect.acquireRelease(
      Effect.sync(() => delete process.env.GOAT_ISSUE_3079_LATE_HOST),
      () =>
        Effect.sync(() => {
          if (original === undefined) delete process.env.GOAT_ISSUE_3079_LATE_HOST;
          else process.env.GOAT_ISSUE_3079_LATE_HOST = original;
        }),
    );
    const catalog = yield* AcpRegistrySupport.makeAcpRegistryCatalog({
      cacheDir: process.cwd(),
      toolsDir: process.cwd(),
    });
    const instanceId = ProviderInstanceId.make("registry-session-environment");
    const adapter = yield* makeAcpRegistryAdapterV2({
      instanceId,
      settings: yield* decodeSettings({ source: "local", commandPath: "fake" }),
      environment: host,
      currentEnvironment: Effect.sync(() => host),
      selfInvocation: yield* resolveSelfInvocation(),
    }).pipe(
      Effect.provideService(ChildProcessSpawner.ChildProcessSpawner, capturingSpawner),
      Effect.provideService(AcpRegistrySupport.AcpRegistryCatalog, {
        ...catalog,
        resolve: (_settings, cwd, env) =>
          Effect.sync(() => {
            resolutions.push(env?.PATH ?? "missing");
            return {
              distribution: "local" as const,
              spawn: {
                command: process.execPath,
                args: [
                  new URL("../../../provider-acp/test-support/server/scripts/acp-mock-agent.ts", import.meta.url)
                    .pathname,
                ],
                cwd,
                env: { ...env },
                shell: false,
              },
            };
          }),
      }),
    );
    const runtimePolicy = ProviderAdapter.ProviderAdapterV2RuntimePolicy.make({
      runtimeMode: "full-access",
      interactionMode: "default",
      cwd: process.cwd(),
    });
    const modelSelection = { instanceId, model: "default" } as const;
    const threadId = ThreadId.make("registry-session-environment");
    const sessions = yield* McpProviderSessions.McpProviderSessions;
    const config = (token: string) => ({
      environmentId: EnvironmentId.make("environment"),
      threadId,
      providerSessionId: "mcp-session",
      providerInstanceId: instanceId,
      endpoint: "http://127.0.0.1:43123/mcp",
      authorizationHeader: `Bearer ${token}`,
      browserToolsAvailable: false,
    });
    yield* sessions.set(config("old"));
    const open = (id: string) =>
      adapter.openSession({
        threadId,
        providerSessionId: ProviderSessionId.make(id),
        modelSelection,
        runtimePolicy,
      });
    const first = yield* open("first");
    const providerThread = yield* first.ensureThread({ threadId, modelSelection, runtimePolicy });
    for (const ordinal of [1, 2]) {
      if (ordinal === 2) {
        host.PATH = "/new";
        host.GOAT_ISSUE_3079_LATE_HOST = "new";
        process.env.GOAT_ISSUE_3079_LATE_HOST = "new";
        yield* sessions.set(config("new"));
      }
      yield* first.startTurn(
        makeTurnInput({
          threadId,
          providerThread,
          instanceId,
          runtimePolicy,
          now: yield* DateTime.now,
          ordinal,
        }),
      );
      yield* first.events.pipe(
        Stream.takeUntil((event) => event.type === "turn.terminal"),
        Stream.runCollect,
      );
    }
    const second = yield* open("second");
    yield* second.ensureThread({ threadId, modelSelection, runtimePolicy });
    assert.deepEqual(resolutions, ["/old", "/new"]);
    assert.deepEqual(spawnedEnvironments, [undefined, undefined, "new"]);
  }).pipe(
    Effect.provide(
      Layer.mergeAll(
        NodeServices.layer,
        NodeCrypto.layer,
        IdAllocator.layer,
        McpProviderSessions.layer,
        Layer.succeed(
          HttpClient.HttpClient,
          HttpClient.make(() => Effect.die("unexpected request")),
        ),
        TestProviderHost.layer().pipe(
          Layer.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
        ),
      ),
    ),
    Effect.scoped,
  ),
);

it.effect("finds a local executable using lookup PATH while preserving session PATH", () =>
  Effect.gen(function* () {
    const fileSystem = yield* FileSystem.FileSystem;
    const cacheDir = yield* fileSystem.makeTempDirectoryScoped({ prefix: "goat-acp-path-" });
    const commandPath = `${cacheDir}/dsh`;
    yield* fileSystem.writeFileString(commandPath, "#!/bin/sh\n");
    yield* fileSystem.chmod(commandPath, 0o755);
    const resolver = yield* AcpRegistrySupport.makeAcpRegistryCatalog({
      cacheDir,
      toolsDir: `${cacheDir}/tools`,
      registryUrl,
    });
    const resolved = yield* resolver.resolve(
      decodeAcpRegistrySettings({ source: "local", commandPath: "dsh" }),
      "/workspace",
      { PATH: cacheDir },
      { spawnEnvironment: { PATH: "bin" } },
    );
    assert.strictEqual(resolved.spawn.command, commandPath);
    assert.strictEqual(resolved.spawn.env?.PATH, "bin");
  }).pipe(
    Effect.scoped,
    Effect.provide(layerResolver(() => Effect.die("unexpected registry request"))),
  ),
);

it.effect("combines the session environment with registry distribution overrides", () => {
  const agent = makeAgent({
    binary: {
      "linux-x86_64": { archive: archiveUrl, cmd: "./agent", env: { OVERRIDE: "registry" } },
    },
  });
  return Effect.gen(function* () {
    const fileSystem = yield* FileSystem.FileSystem;
    const cacheDir = yield* fileSystem.makeTempDirectoryScoped({
      prefix: "goat-acp-registry-path-",
    });
    const commandPath = `${cacheDir}/example-agent`;
    yield* fileSystem.writeFileString(commandPath, "#!/bin/sh\n");
    yield* fileSystem.chmod(commandPath, 0o755);
    const catalog = yield* AcpRegistrySupport.makeAcpRegistryCatalog({
      cacheDir,
      toolsDir: `${cacheDir}/tools`,
      registryUrl,
    });
    const resolved = yield* catalog.resolve(
      settings({ commandPath: "example-agent" }),
      "/workspace",
      { PATH: cacheDir, LOOKUP_ONLY: "lookup" },
      { spawnEnvironment: { PATH: "bin", OVERRIDE: "session" } },
    );
    assert.strictEqual(resolved.spawn.command, commandPath);
    assert.deepEqual(resolved.spawn.env, { PATH: "bin", OVERRIDE: "registry" });
  }).pipe(
    Effect.scoped,
    Effect.provide(
      layerResolver((request) =>
        Effect.succeed(HttpClientResponse.fromWeb(request, new Response(makeRegistry(agent)))),
      ),
    ),
  );
});

it.live("a session's reported configuration names the environment it runs with", () =>
  Effect.gen(function* () {
    const host: NodeJS.ProcessEnv = { PATH: "/old", HOME: "/profile/a" };
    const catalog = yield* AcpRegistrySupport.makeAcpRegistryCatalog({
      cacheDir: process.cwd(),
      toolsDir: process.cwd(),
    });
    const instanceId = ProviderInstanceId.make("registry-configuration-origin");
    const adapter = yield* makeAcpRegistryAdapterV2({
      instanceId,
      settings: yield* decodeSettings({ source: "local", commandPath: "fake" }),
      environment: host,
      currentEnvironment: Effect.sync(() => host),
      selfInvocation: yield* resolveSelfInvocation(),
    }).pipe(
      Effect.provideService(AcpRegistrySupport.AcpRegistryCatalog, {
        ...catalog,
        resolve: (_settings, cwd, env) =>
          Effect.succeed({
            distribution: "local" as const,
            spawn: {
              command: process.execPath,
              args: [
                new URL("../../../provider-acp/test-support/server/scripts/acp-mock-agent.ts", import.meta.url)
                  .pathname,
              ],
              cwd,
              env: { ...env },
              shell: false,
            },
          }),
      }),
    );
    const coordinator = yield* AcpRegistryRuntimeCoordinator.AcpRegistryRuntimeCoordinator;
    const runtimePolicy = ProviderAdapter.ProviderAdapterV2RuntimePolicy.make({
      runtimeMode: "full-access",
      interactionMode: "default",
      cwd: process.cwd(),
    });
    const modelSelection = { instanceId, model: "default" } as const;
    const reportedUnder = (id: string) =>
      Effect.gen(function* () {
        const threadId = ThreadId.make(id);
        const environment = { ...host };
        const session = yield* adapter.openSession({
          threadId,
          providerSessionId: ProviderSessionId.make(id),
          modelSelection,
          runtimePolicy,
        });
        yield* session.ensureThread({ threadId, modelSelection, runtimePolicy });
        const reported = yield* coordinator.getLiveConfiguration(instanceId);
        assert.isTrue(Option.isSome(reported));
        return { reported: Option.getOrThrow(reported).environmentKey, environment };
      });
    const first = yield* reportedUnder("profile-a");
    assert.strictEqual(first.reported, acpRegistryEnvironmentKey(first.environment));
    host.HOME = "/profile/b";
    const second = yield* reportedUnder("profile-b");
    assert.strictEqual(second.reported, acpRegistryEnvironmentKey(second.environment));
    assert.notStrictEqual(second.reported, first.reported);
  }).pipe(
    Effect.provide(
      Layer.mergeAll(
        NodeServices.layer,
        NodeCrypto.layer,
        IdAllocator.layer,
        McpProviderSessions.layer,
        AcpRegistryRuntimeCoordinator.layer,
        Layer.succeed(
          HttpClient.HttpClient,
          HttpClient.make(() => Effect.die("unexpected request")),
        ),
        TestProviderHost.layer().pipe(
          Layer.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
        ),
      ),
    ),
    Effect.scoped,
  ),
);
