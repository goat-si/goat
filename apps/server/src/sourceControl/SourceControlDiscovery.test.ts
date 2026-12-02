import {
  SourceControlProviderKind,
  type VcsError,
  VcsProcessExitError,
  VcsProcessSpawnError,
  VcsProcessTimeoutError,
} from "@goat/contracts";
import { assert, it } from "@effect/vitest";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as PlatformError from "effect/PlatformError";
import * as TestClock from "effect/testing/TestClock";
import {
  providerAuth,
  type SourceControlProviderDiscoverySpec,
} from "@goat/source-control-core/server/discovery";
import type * as SourceControlHost from "@goat/source-control-core/server/SourceControlHost";
import {
  fakeDiscovery,
  fakeSourceControlProvider,
} from "@goat/source-control-testing/fakeSourceControlDriver";
import * as HostProcess from "@goat/shared/HostProcess";
import { SpawnExecutableResolution } from "@goat/shared/shell";
import * as TestSourceControlHost from "@goat/source-control-testing/TestSourceControlHost";

import * as ServerConfig from "../config.ts";
import * as ServerSettings from "../serverSettings.ts";
import * as VcsDriverRegistry from "../vcs/VcsDriverRegistry.ts";
import * as VcsProcess from "../vcs/VcsProcess.ts";
import * as SourceControlDiscovery from "./SourceControlDiscovery.ts";
import * as SourceControlProviderRegistry from "./SourceControlProviderRegistry.ts";

const kind = SourceControlProviderKind.make;

// Serves both the host's runs and the server's own VCS probes, whose inputs share these fields.
const run = (
  input: Pick<
    SourceControlHost.SourceControlProcessInput,
    "operation" | "command" | "args" | "cwd"
  >,
): Effect.Effect<SourceControlHost.SourceControlProcessOutput, VcsError> => {
  const context = { operation: input.operation, command: input.command, cwd: input.cwd };
  if (input.command === "slow-cli") {
    return Effect.fail(new VcsProcessTimeoutError({ ...context, timeoutMs: 5_000 }));
  }
  if (input.command === "broken-cli") {
    return Effect.fail(
      new VcsProcessExitError({ ...context, exitCode: 1, detail: "broken-cli: bad install" }),
    );
  }
  if (input.command === "absent-cli") {
    return Effect.fail(
      new VcsProcessSpawnError({
        ...context,
        cause: PlatformError.systemError({
          _tag: "NotFound",
          module: "ChildProcess",
          method: "spawn",
          pathOrDescriptor: input.command,
        }),
      }),
    );
  }
  if (input.args[0] === "--version") {
    return input.command === "missing-cli"
      ? Effect.fail(
          new VcsProcessSpawnError({
            operation: input.operation,
            command: input.command,
            cwd: input.cwd,
            cause: new Error(`${input.command} not found`),
          }),
        )
      : Effect.succeed(TestSourceControlHost.processOutput(`${input.command} version test\n`));
  }
  return Effect.succeed(
    TestSourceControlHost.processOutput(`signed in as ${input.command}-user\n`),
  );
};

const cliDiscovery = (
  name: string,
  executable = name === "beta" ? "missing-cli" : `${name}-cli`,
) => ({
  type: "cli" as const,
  kind: kind(name),
  label: name,
  installHint: `Install ${name}.`,
  executable,
  versionArgs: ["--version"],
  authArgs: ["auth", "status"],
  parseAuth: ({ stdout }: { readonly stdout: string }) =>
    providerAuth({ status: "authenticated", account: /as (\S+)/.exec(stdout)?.[1] }),
});

const defaultDiscoveries = [
  cliDiscovery("alpha"),
  cliDiscovery("beta"),
  fakeDiscovery("gamma", {
    probeAuth: Effect.succeed(providerAuth({ status: "authenticated", account: "api-user" })),
  }),
];

const onPath = async (command: string) => `/usr/local/bin/${command}`;

const layerDiscovery = (
  runProcess = run,
  discoveries: ReadonlyArray<SourceControlProviderDiscoverySpec> = defaultDiscoveries,
) =>
  Layer.effect(
    SourceControlProviderRegistry.SourceControlProviderRegistry,
    SourceControlProviderRegistry.makeWithProviders(
      discoveries.map((discovery) => ({
        kind: discovery.kind,
        provider: fakeSourceControlProvider(discovery.kind),
        discovery,
      })),
    ),
  ).pipe(
    Layer.provideMerge(TestSourceControlHost.layer({ process: { run: runProcess } })),
    Layer.provideMerge(ServerSettings.ServerSettingsService.layerTest()),
    Layer.provideMerge(Layer.mock(VcsDriverRegistry.VcsDriverRegistry)({})),
    Layer.provideMerge(Layer.mock(VcsProcess.VcsProcess)({ run: runProcess })),
    Layer.provideMerge(
      ServerConfig.layerTest(process.cwd(), { prefix: "goat-source-control-discovery-" }),
    ),
    Layer.provideMerge(NodeServices.layer),
  );

it.effect("reports every hosting integration in registry order with its sign-in", () =>
  Effect.gen(function* () {
    const discovery = yield* SourceControlDiscovery.SourceControlDiscovery;
    const result = yield* discovery.discover;

    assert.deepStrictEqual(
      result.sourceControlProviders.map((item) => ({
        kind: item.kind,
        status: item.status,
        version: item.version,
        auth: item.auth.status,
        account: item.auth.account,
      })),
      [
        {
          kind: kind("alpha"),
          status: "available",
          version: Option.some("alpha-cli version test"),
          auth: "authenticated",
          account: Option.some("alpha-cli-user"),
        },
        {
          kind: kind("beta"),
          status: "missing",
          version: Option.none(),
          auth: "unknown",
          account: Option.none(),
        },
        {
          kind: kind("gamma"),
          status: "available",
          version: Option.none(),
          auth: "authenticated",
          account: Option.some("api-user"),
        },
      ],
    );
    assert.deepStrictEqual(
      result.versionControlSystems.map((item) => [item.kind, item.status]),
      [
        ["git", "available"],
        ["jj", "available"],
      ],
    );
  }).pipe(
    Effect.provide(SourceControlDiscovery.layer.pipe(Layer.provide(layerDiscovery()))),
    Effect.provideService(SpawnExecutableResolution, onPath),
  ),
);

it.effect("explains a CLI whose version probe failed instead of advising an install", () =>
  Effect.gen(function* () {
    const discovery = yield* SourceControlDiscovery.SourceControlDiscovery;
    const result = yield* discovery.discover;
    const item = (name: string) => {
      const found = result.sourceControlProviders.find((entry) => entry.kind === kind(name));
      assert.isDefined(found);
      return found;
    };
    const authDetail = (name: string) => Option.getOrElse(item(name).auth.detail, () => "");

    assert.notInclude(item("slow").installHint, "Install slow.");
    assert.include(item("slow").installHint, "timed out after 5000ms");
    assert.strictEqual(authDetail("slow"), item("slow").installHint);

    assert.notInclude(item("broken").installHint, "Install broken.");
    assert.include(item("broken").installHint, "exited with status 1");
    assert.strictEqual(authDetail("broken"), item("broken").installHint);

    assert.strictEqual(item("absent").installHint, "Install absent.");

    const git = result.versionControlSystems.find((entry) => entry.kind === "git");
    assert.isDefined(git);
    assert.notInclude(git.installHint, "Install Git from");
    assert.include(git.installHint, "`git --version` exited with status 1");
  }).pipe(
    Effect.provideService(SpawnExecutableResolution, onPath),
    Effect.provide(
      SourceControlDiscovery.layer.pipe(
        Layer.provide(
          layerDiscovery(
            (input) => run(input.command === "git" ? { ...input, command: "broken-cli" } : input),
            [
              cliDiscovery("slow", "slow-cli"),
              cliDiscovery("broken", "broken-cli"),
              cliDiscovery("absent", "absent-cli"),
            ],
          ),
        ),
      ),
    ),
  ),
);

it.effect("answers once the slowest probe does instead of after every probe in turn", () => {
  const delays: Record<string, Duration.Input> = {
    "git --version": "1 second",
    "slow-version-cli --version": "3 seconds",
    "slow-version-cli auth": "1 second",
  };
  const timedRun: typeof run = (input) =>
    run(input).pipe(Effect.delay(delays[`${input.command} ${input.args[0]}`] ?? Duration.zero));
  return Effect.gen(function* () {
    const discovery = yield* SourceControlDiscovery.SourceControlDiscovery;
    const fiber = yield* Effect.forkChild(discovery.discover);
    yield* TestClock.adjust("3 seconds");
    assert.isDefined(fiber.pollUnsafe(), "discovery waited on probes in series");
    const item = (yield* Fiber.join(fiber)).sourceControlProviders[0];
    assert.deepStrictEqual([item?.status, item?.auth.status], ["available", "authenticated"]);
  }).pipe(
    Effect.provide(
      SourceControlDiscovery.layer.pipe(
        Layer.provide(layerDiscovery(timedRun, [cliDiscovery("slow", "slow-version-cli")])),
      ),
    ),
    Effect.provideService(SpawnExecutableResolution, onPath),
    // Skips the login-shell PATH refresh, which spawns a real shell on wall-clock time.
    Effect.provideService(HostProcess.Platform, "win32"),
  );
});

it.effect.each(["darwin", "linux"] as const)(
  "names incompatible executables only on macOS (%s)",
  (platform) => {
    const runProcess: typeof run = (input) =>
      Effect.fail(
        new VcsProcessSpawnError({
          operation: input.operation,
          command: input.command,
          cwd: input.cwd,
          cause:
            input.command === "missing-cli"
              ? new Error("not found")
              : Object.assign(new Error("spawn Unknown system error -86"), { errno: -86 }),
        }),
      );
    return Effect.gen(function* () {
      const discovery = yield* SourceControlDiscovery.SourceControlDiscovery;
      const result = yield* discovery.discover;
      for (const item of [...result.versionControlSystems, ...result.sourceControlProviders]) {
        if (item.kind === kind("gamma")) continue;
        assert.strictEqual(item.status, "missing");
        if (platform === "darwin" && item.executable !== "missing-cli") {
          assert.include(
            item.installHint,
            `\`/usr/local/bin/${item.executable}\` is built for another CPU architecture, so this arm64 machine cannot run it. Remove or replace it.`,
          );
        } else {
          assert.notInclude(item.installHint, "CPU architecture");
        }
      }
    }).pipe(
      Effect.provide(SourceControlDiscovery.layer.pipe(Layer.provide(layerDiscovery(runProcess)))),
      Effect.provideService(
        SpawnExecutableResolution,
        async (command) => `/usr/local/bin/${command}`,
      ),
      Effect.provideService(HostProcess.Platform, platform),
      Effect.provideService(HostProcess.Architecture, "arm64"),
    );
  },
);

it.effect("rescans tools using PATH refreshed from the login shell", () => {
  const env: NodeJS.ProcessEnv = { SHELL: "/bin/sh", PATH: "/usr/bin" };
  const runProcess = (input: Parameters<typeof run>[0]) =>
    Effect.suspend(() => {
      if (input.operation === "source-control.discovery.refreshPath")
        return Effect.succeed(
          TestSourceControlHost.processOutput(
            "__GOAT_ENV_PATH_START__\n/new/bin\n__GOAT_ENV_PATH_END__\n",
          ),
        );
      if (input.command === "jj" && !env.PATH?.includes("/new/bin"))
        return Effect.fail(
          new VcsProcessSpawnError({
            operation: input.operation,
            command: input.command,
            cwd: input.cwd,
            cause: new Error("not found"),
          }),
        );
      return run(input);
    });
  return Effect.gen(function* () {
    const discovery = yield* SourceControlDiscovery.SourceControlDiscovery;
    const result = yield* discovery.discover;
    assert.strictEqual(
      result.versionControlSystems.find((item) => item.kind === "jj")?.status,
      "available",
    );
  }).pipe(
    Effect.provide(SourceControlDiscovery.layer.pipe(Layer.provide(layerDiscovery(runProcess)))),
    Effect.provideService(SpawnExecutableResolution, (command) =>
      command !== "jj" || env.PATH?.includes("/new/bin") ? `/new/bin/${command}` : undefined,
    ),
    Effect.provideService(HostProcess.Platform, "linux"),
    Effect.provideService(HostProcess.Environment, env),
  );
});
