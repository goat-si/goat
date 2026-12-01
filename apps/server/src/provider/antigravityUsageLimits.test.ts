import * as NodePath from "@effect/platform-node/NodePath";
import * as HostProcess from "@goat/shared/HostProcess";
import { describe, expect, it } from "@effect/vitest";
import * as DateTime from "effect/DateTime";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Redacted from "effect/Redacted";
import * as Sink from "effect/Sink";
import * as Stream from "effect/Stream";
import * as ChildProcessSpawner from "effect/process/ChildProcessSpawner";
import * as TestClock from "effect/testing/TestClock";

import type { AntigravityAuthConfig } from "./antigravityAuthSupport.ts";
import {
  makeAntigravityUsageProbe,
  type AntigravityUsageExecutable,
} from "./antigravityUsageLimits.ts";

const plainEnvValue = (value: string | Redacted.Redacted<string> | undefined) =>
  Redacted.isRedacted(value) ? Redacted.value(value) : value;

const liveCliOutput = {
  conversation_id: "",
  status: "SUCCESS",
  duration_seconds: 0,
  num_turns: 0,
  command: {
    name: "usage",
    data: {
      groups: [
        {
          name: "Gemini Models",
          buckets: [
            {
              id: "gemini-weekly",
              name: "Weekly Limit Remaining",
              description: "You have used some of your weekly limit.",
              window: "weekly",
              remaining_fraction: 0.883,
              reset_time: "2026-12-08T06:44:00Z",
            },
            {
              id: "gemini-5h",
              name: "Five Hour Limit Remaining",
              description: "You have used some of your 5-hour limit.",
              window: "5h",
              remaining_fraction: 0.535,
              reset_time: "2026-12-01T11:44:00Z",
            },
          ],
        },
      ],
    },
  },
};

interface SpawnRecord {
  readonly command: string;
  readonly args: ReadonlyArray<string>;
  readonly env: Record<string, string | undefined>;
  readonly extendEnv: boolean | undefined;
  readonly shell: boolean | string | undefined;
  readonly stdin: unknown;
}

const defaultAuth: AntigravityAuthConfig = {
  authMethod: "oauth-personal",
  apiKey: "",
  gcpProject: "",
  gcpLocation: "",
};

const makeFixture = Effect.fn("AntigravityUsageLimitsTest.makeFixture")(function* (
  options: {
    readonly auth?: AntigravityAuthConfig;
    readonly baseEnv?: NodeJS.ProcessEnv;
    readonly executable?: AntigravityUsageExecutable | undefined;
    readonly hasExecutableOverride?: boolean;
    readonly stdout?: string;
    readonly stderr?: string;
    readonly exitCode?: number;
    readonly exitDelay?: Effect.Effect<void>;
    readonly spawnError?: Effect.Effect<never, never>;
  } = {},
) {
  const spawns: SpawnRecord[] = [];
  let resolveCount = 0;
  const started = yield* Deferred.make<void>();
  const spawner = ChildProcessSpawner.make((command) =>
    Effect.gen(function* () {
      if (command._tag !== "StandardCommand") {
        return yield* Effect.die("Unexpected command pipeline");
      }
      const env: Record<string, string | undefined> = {};
      for (const [key, value] of Object.entries(command.options.env ?? {})) {
        env[key] = plainEnvValue(value);
      }
      spawns.push({
        command: command.command,
        args: command.args.map(String),
        env,
        extendEnv: command.options.extendEnv,
        shell: command.options.shell,
        stdin: command.options.stdin,
      });
      yield* Deferred.succeed(started, undefined);
      return ChildProcessSpawner.makeHandle({
        pid: ChildProcessSpawner.ProcessId(42),
        exitCode: (options.exitDelay ?? Effect.void).pipe(
          Effect.as(ChildProcessSpawner.ExitCode(options.exitCode ?? 0)),
        ),
        isRunning: Effect.succeed(false),
        kill: () => Effect.void,
        unref: Effect.succeed(Effect.void),
        stdin: Sink.drain,
        stdout: Stream.encodeText(Stream.make(options.stdout ?? JSON.stringify(liveCliOutput))),
        stderr: Stream.encodeText(Stream.make(options.stderr ?? "")),
        all: Stream.empty,
        getInputFd: () => Sink.drain,
        getOutputFd: () => Stream.empty,
      });
    }),
  );

  const executable = options.hasExecutableOverride
    ? options.executable
    : (options.executable ?? { executablePath: "/usr/local/bin/agy", harnessPath: null });
  const profileDirectory = "/state/providers/antigravity/profile";
  const tempDirectory = "/state/antigravity-tmp/profile";

  const usage = yield* makeAntigravityUsageProbe({
    profileDirectory,
    tempDirectory,
    auth: options.auth ?? defaultAuth,
    environment: Effect.succeed(options.baseEnv ?? { PATH: "/usr/bin" }),
    resolveExecutable: () =>
      Effect.sync(() => {
        resolveCount += 1;
        return executable;
      }),
  }).pipe(
    Effect.provideService(ChildProcessSpawner.ChildProcessSpawner, spawner),
    Effect.provideService(HostProcess.Platform, "linux"),
    Effect.provide(NodePath.layerPosix),
  );

  return {
    ...usage,
    spawns,
    started,
    profileDirectory,
    tempDirectory,
    getResolveCount: () => resolveCount,
  };
});

describe("Antigravity headless CLI usage limits", () => {
  it.effect("parses grouped 5h and weekly buckets from agy JSON output with isolated env", () =>
    Effect.gen(function* () {
      yield* TestClock.setTime(DateTime.toEpochMillis(DateTime.makeUnsafe("2026-12-01T07:00:00Z")));
      const fixture = yield* makeFixture({
        baseEnv: {
          PATH: "/usr/bin",
          GEMINI_API_KEY: "ambient-key",
          GEMINI_HOME: "/ambient-gemini",
          BROWSER: "/usr/bin/open",
          DISPLAY: ":0",
          WAYLAND_DISPLAY: "wayland-0",
          KEEP_ME: "yes",
        },
      });

      const limits = yield* fixture.probe;
      expect(limits.unavailable).toBeUndefined();
      expect(limits.checkedAt).toBe("2026-12-01T07:00:00.000Z");
      expect(limits.windows).toHaveLength(2);
      const byId = new Map(limits.windows.map((window) => [window.id, window]));
      expect(byId.get("gemini-5h")).toMatchObject({
        id: "gemini-5h",
        label: "Gemini · 5-hour",
        kind: "session",
        windowDurationMins: 300,
        resetsAt: "2026-12-01T11:44:00.000Z",
      });
      expect(byId.get("gemini-5h")?.usedPercent).toBeCloseTo(46.5, 6);
      expect(byId.get("gemini-weekly")).toMatchObject({
        id: "gemini-weekly",
        label: "Gemini · Weekly",
        kind: "weekly",
        windowDurationMins: 10080,
        resetsAt: "2026-12-08T06:44:00.000Z",
      });
      expect(byId.get("gemini-weekly")?.usedPercent).toBeCloseTo(11.7, 6);

      expect(fixture.spawns).toHaveLength(1);
      const spawn = fixture.spawns[0]!;
      expect(spawn.command).toBe("/usr/local/bin/agy");
      expect(spawn.args).toEqual([
        "-p",
        "/usage",
        "--output-format",
        "json",
        "--gemini_dir",
        fixture.profileDirectory,
        "--app_data_dir",
        "antigravity-acp",
      ]);
      expect(spawn.shell).toBe(false);
      expect(spawn.extendEnv).toBe(false);
      expect(spawn.stdin).toBe("ignore");
      expect(spawn.env).toEqual({
        PATH: "/usr/bin",
        KEEP_ME: "yes",
        GEMINI_HOME: fixture.profileDirectory,
        SSH_CONNECTION: "127.0.0.1 0 127.0.0.1 0",
        AGY_ACP_FORCE_FILE_STORAGE: "1",
        AGY_CLI_DISABLE_AUTO_UPDATE: "true",
        PYTHONUNBUFFERED: "1",
        ELECTRON_RUN_AS_NODE: "1",
        TMPDIR: fixture.tempDirectory,
      });
    }),
  );

  it.effect(
    "supports flat buckets fallback, Argon/Carbon/3p labels, clamping, and untouched reset omission",
    () =>
      Effect.gen(function* () {
        yield* TestClock.setTime(
          DateTime.toEpochMillis(DateTime.makeUnsafe("2026-12-01T10:00:00Z")),
        );
        const flatFixture = yield* makeFixture({
          stdout: JSON.stringify({
            status: "SUCCESS",
            command: {
              name: "usage",
              data: {
                buckets: [
                  {
                    id: "3p-5h",
                    window: "5h",
                    remaining_fraction: 1,
                    reset_time: "2026-12-01T15:00:05Z",
                  },
                  {
                    id: "gemini-argon-wtu-weekly",
                    window: "weekly",
                    remaining_fraction: -0.2,
                    reset_time: "2026-12-08T10:00:00Z",
                  },
                  {
                    id: "gemini-carbon-5h",
                    window: "5h",
                    remaining_fraction: 1.5,
                    reset_time: "invalid-date",
                  },
                  {
                    id: "disabled-bucket",
                    window: "5h",
                    remaining_fraction: 0.5,
                    disabled: true,
                  },
                  {
                    id: "missing-fraction",
                    window: "5h",
                  },
                ],
              },
            },
          }),
        });

        const limits = yield* flatFixture.probe;
        expect(limits.unavailable).toBeUndefined();
        const byId = new Map(limits.windows.map((window) => [window.id, window]));
        expect(byId.size).toBe(3);
        expect(byId.get("3p-5h")).toEqual({
          id: "3p-5h",
          label: "Claude & GPT (shared) · 5-hour",
          kind: "session",
          usedPercent: 0,
          windowDurationMins: 300,
        });
        expect(byId.get("gemini-argon-wtu-weekly")).toEqual({
          id: "gemini-argon-wtu-weekly",
          label: "Gemini Argon · Weekly",
          kind: "weekly",
          usedPercent: 100,
          windowDurationMins: 10080,
          resetsAt: "2026-12-08T10:00:00.000Z",
        });
        expect(byId.get("gemini-carbon-5h")).toEqual({
          id: "gemini-carbon-5h",
          label: "Gemini Carbon · 5-hour",
          kind: "session",
          usedPercent: 0,
          windowDurationMins: 300,
        });
      }),
  );

  it.effect("runs oauth-business without injecting SSH_CONNECTION", () =>
    Effect.gen(function* () {
      const fixture = yield* makeFixture({
        auth: {
          authMethod: "oauth-business",
          apiKey: "",
          gcpProject: "proj",
          gcpLocation: "us-central1",
        },
      });
      const limits = yield* fixture.probe;
      expect(limits.unavailable).toBeUndefined();
      expect(fixture.spawns).toHaveLength(1);
      expect(fixture.spawns[0]?.env.SSH_CONNECTION).toBeUndefined();
    }),
  );

  it.effect.each([
    {
      name: "non-SUCCESS status",
      stdout: JSON.stringify({ status: "ERROR", command: { name: "usage", data: { groups: [] } } }),
      exitCode: 0,
    },
    {
      name: "unexpected command name",
      stdout: JSON.stringify({ status: "SUCCESS", command: { name: "other", data: {} } }),
      exitCode: 0,
    },
    {
      name: "empty buckets",
      stdout: JSON.stringify({
        status: "SUCCESS",
        command: { name: "usage", data: { groups: [] } },
      }),
      exitCode: 0,
    },
    {
      name: "malformed JSON",
      stdout: "not-json{",
      exitCode: 0,
    },
    {
      name: "non-zero exit code",
      stdout: JSON.stringify(liveCliOutput),
      exitCode: 1,
    },
  ])("returns probeFailed on $name", ({ stdout, exitCode }) =>
    Effect.gen(function* () {
      const fixture = yield* makeFixture({ stdout, exitCode });
      const limits = yield* fixture.probe;
      expect(limits.windows).toEqual([]);
      expect(limits.unavailable?.reason).toBe("probeFailed");
    }),
  );

  it.effect("returns probeFailed when the CLI exceeds the 15 second timeout", () =>
    Effect.gen(function* () {
      const fixture = yield* makeFixture({ exitDelay: Effect.never });
      const fiber = yield* Effect.forkChild(fixture.probe);
      yield* Deferred.await(fixture.started);
      yield* TestClock.adjust("14 seconds");
      expect(fiber.pollUnsafe()).toBeUndefined();
      yield* TestClock.adjust("1 second");
      const limits = yield* Fiber.join(fiber);
      expect(limits.windows).toEqual([]);
      expect(limits.unavailable?.reason).toBe("probeFailed");
    }),
  );

  it.effect(
    "returns unsupported without spawning when binary is missing or uses legacy harness",
    () =>
      Effect.gen(function* () {
        const missing = yield* makeFixture({ hasExecutableOverride: true, executable: undefined });
        expect((yield* missing.probe).unavailable?.reason).toBe("unsupported");
        expect(missing.spawns).toEqual([]);

        const legacy = yield* makeFixture({
          executable: {
            executablePath: "/release/agy_acp_server",
            harnessPath: "/release/localharness_external",
          },
        });
        expect((yield* legacy.probe).unavailable?.reason).toBe("unsupported");
        expect(legacy.spawns).toEqual([]);
      }),
  );

  it.effect.each(["gemini-api-key", "agent-platform"] as const)(
    "returns unsupported without resolving or spawning for non-OAuth method %s",
    (authMethod) =>
      Effect.gen(function* () {
        const fixture = yield* makeFixture({
          auth: { authMethod, apiKey: "secret", gcpProject: "", gcpLocation: "" },
        });
        const limits = yield* fixture.probe;
        expect(limits.windows).toEqual([]);
        expect(limits.unavailable?.reason).toBe("unsupported");
        expect(fixture.getResolveCount()).toBe(0);
        expect(fixture.spawns).toEqual([]);
      }),
  );
});
