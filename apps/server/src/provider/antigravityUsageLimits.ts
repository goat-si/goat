import type { ServerProviderUsageWindow } from "@goat/contracts";
import { collectUint8StreamText } from "@goat/shared/collectStreamText";
import * as HostProcess from "@goat/shared/HostProcess";
import * as Clock from "effect/Clock";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Path from "effect/Path";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import * as ChildProcess from "effect/process/ChildProcess";
import * as ChildProcessSpawner from "effect/process/ChildProcessSpawner";

import {
  makeUnavailableUsageLimits,
  makeUsageLimits,
} from "@goat/provider-core/server/usageLimits";
import {
  buildAntigravityUsageProbeEnvironment,
  type AntigravityAuthConfig,
} from "./antigravityAuthSupport.ts";

const USAGE_PROBE_TIMEOUT = "15 seconds";
const MAX_USAGE_STDOUT_BYTES = 1_048_576;

const SUMMARY_WINDOW_MINS = new Map([
  ["5h", 5 * 60],
  ["weekly", 7 * 24 * 60],
]);

const CliUsageBucket = Schema.Struct({
  id: Schema.NonEmptyString,
  name: Schema.optional(Schema.String),
  description: Schema.optional(Schema.String),
  window: Schema.optional(Schema.String),
  remaining_fraction: Schema.optional(Schema.Number),
  reset_time: Schema.optional(Schema.String),
  disabled: Schema.optional(Schema.Boolean),
});

const CliUsageGroup = Schema.Struct({
  name: Schema.optional(Schema.String),
  buckets: Schema.optional(Schema.Array(CliUsageBucket)),
});

const CliUsageData = Schema.Struct({
  groups: Schema.optional(Schema.Array(CliUsageGroup)),
  buckets: Schema.optional(Schema.Array(CliUsageBucket)),
});

const CliUsageOutput = Schema.Struct({
  status: Schema.String,
  command: Schema.optional(
    Schema.Struct({
      name: Schema.String,
      data: Schema.optional(CliUsageData),
    }),
  ),
});

const decodeCliUsageOutput = Schema.decodeEffect(Schema.fromJsonString(CliUsageOutput));

function iso(value: string | undefined): string | undefined {
  const parsed = value ? DateTime.make(value) : Option.none();
  return Option.isSome(parsed) ? DateTime.formatIso(parsed.value) : undefined;
}

function summaryResetTime(
  bucket: typeof CliUsageBucket.Type,
  windowDurationMins: number | undefined,
  requestedAt: number,
): string | undefined {
  // Untouched summary buckets report a rolling full-window reset.
  const untouched =
    bucket.remaining_fraction === 1 &&
    bucket.description === undefined &&
    windowDurationMins !== undefined &&
    Math.abs(Date.parse(bucket.reset_time ?? "") - requestedAt - windowDurationMins * 60_000) <=
      60_000;
  return untouched ? undefined : bucket.reset_time;
}

function bucketToWindow(
  bucket: typeof CliUsageBucket.Type,
  groupName: string | undefined,
  requestedAt: number,
): ServerProviderUsageWindow | undefined {
  if (
    bucket.disabled ||
    bucket.remaining_fraction === undefined ||
    !Number.isFinite(bucket.remaining_fraction)
  ) {
    return undefined;
  }
  // Argon and Carbon are metered separately from the default Gemini buckets.
  const family = bucket.id.startsWith("gemini-argon-")
    ? groupName?.trim() || "Gemini Argon"
    : bucket.id.startsWith("gemini-carbon-")
      ? groupName?.trim() || "Gemini Carbon"
      : bucket.id.startsWith("gemini-")
        ? "Gemini"
        : bucket.id.startsWith("3p-")
          ? "Claude & GPT (shared)"
          : groupName?.trim() || bucket.id;
  const weekly = bucket.window === "weekly";
  const session = bucket.window === "5h";
  const windowDurationMins = SUMMARY_WINDOW_MINS.get(bucket.window ?? "");
  const resetsAt = iso(summaryResetTime(bucket, windowDurationMins, requestedAt));
  return {
    id: bucket.id,
    label: `${family} · ${weekly ? "Weekly" : session ? "5-hour" : bucket.name?.trim() || "Quota"}`,
    kind: weekly ? "weekly" : session ? "session" : "other",
    usedPercent: (1 - Math.max(0, Math.min(1, bucket.remaining_fraction))) * 100,
    ...(resetsAt ? { resetsAt } : {}),
    ...(windowDurationMins === undefined ? {} : { windowDurationMins }),
  };
}

function parseUsageDataWindows(data: typeof CliUsageData.Type, requestedAt: number) {
  const windows = new Map<string, ServerProviderUsageWindow>();
  const groups = data.groups?.some((group) => group.buckets?.length)
    ? data.groups
    : [{ buckets: data.buckets }];
  for (const group of groups ?? []) {
    for (const bucket of group.buckets ?? []) {
      const window = bucketToWindow(bucket, group.name, requestedAt);
      if (window) windows.set(window.id, window);
    }
  }
  return [...windows.values()];
}

export interface AntigravityUsageExecutable {
  readonly executablePath: string;
  readonly harnessPath: string | null;
}

export const makeAntigravityUsageProbe = Effect.fn("makeAntigravityUsageProbe")(function* (input: {
  readonly profileDirectory: string;
  readonly auth: AntigravityAuthConfig;
  readonly tempDirectory?: string;
  readonly environment: Effect.Effect<NodeJS.ProcessEnv>;
  readonly resolveExecutable: (
    environment: NodeJS.ProcessEnv,
  ) => Effect.Effect<AntigravityUsageExecutable | undefined>;
}) {
  const spawner = yield* ChildProcessSpawner.ChildProcessSpawner;
  const path = yield* Path.Path;
  const platform = yield* HostProcess.Platform;
  const tempDirectory =
    input.tempDirectory ?? path.join(input.profileDirectory, "antigravity-acp", "tmp");

  const read = Effect.gen(function* () {
    const checkedAt = DateTime.formatIso(yield* DateTime.now);
    if (input.auth.authMethod !== "oauth-personal" && input.auth.authMethod !== "oauth-business") {
      return makeUnavailableUsageLimits({ checkedAt, reason: "unsupported" });
    }
    const baseEnv = yield* input.environment;
    const executable = yield* input.resolveExecutable(baseEnv);
    if (executable === undefined || executable.harnessPath !== null) {
      return makeUnavailableUsageLimits({
        checkedAt,
        reason: "unsupported",
        message: "Antigravity CLI is not installed.",
      });
    }
    const env = buildAntigravityUsageProbeEnvironment({
      platform,
      geminiHome: input.profileDirectory,
      tempDirectory,
      baseEnv,
      auth: input.auth,
    });
    const requestedAt = yield* Clock.currentTimeMillis;
    // Top-level `agy` registers Go underscore flags (`--gemini_dir`, `--app_data_dir`),
    // unlike `agy acp` which also registers hyphenated aliases.
    const result = yield* Effect.gen(function* () {
      const child = yield* spawner.spawn(
        ChildProcess.make(
          executable.executablePath,
          [
            "-p",
            "/usage",
            "--output-format",
            "json",
            "--gemini_dir",
            input.profileDirectory,
            "--app_data_dir",
            "antigravity-acp",
          ],
          {
            env,
            extendEnv: false,
            shell: false,
            stdin: "ignore",
          },
        ),
      );
      const [stdout, , exitCode] = yield* Effect.all(
        [
          collectUint8StreamText({ stream: child.stdout, maxBytes: MAX_USAGE_STDOUT_BYTES }),
          Stream.runDrain(child.stderr),
          child.exitCode,
        ],
        { concurrency: "unbounded" },
      );
      return { stdout, exitCode: Number(exitCode) };
    }).pipe(Effect.scoped, Effect.timeout(USAGE_PROBE_TIMEOUT));

    if (result.exitCode !== 0 || result.stdout.truncated) {
      return makeUnavailableUsageLimits({
        checkedAt,
        reason: "probeFailed",
        message: "Could not read Antigravity limits. Refresh provider status to retry.",
      });
    }
    const parsed = yield* decodeCliUsageOutput(result.stdout.text.trim());
    if (
      parsed.status !== "SUCCESS" ||
      parsed.command?.name !== "usage" ||
      parsed.command.data === undefined
    ) {
      return makeUnavailableUsageLimits({
        checkedAt,
        reason: "probeFailed",
        message: "Antigravity did not return usable quota information.",
      });
    }
    const windows = parseUsageDataWindows(parsed.command.data, requestedAt);
    if (windows.length === 0) {
      return makeUnavailableUsageLimits({
        checkedAt,
        reason: "probeFailed",
        message: "Antigravity did not return usable quota information.",
      });
    }
    return makeUsageLimits({ checkedAt, windows });
  });

  const probe = read.pipe(
    Effect.catch(() =>
      Effect.gen(function* () {
        return makeUnavailableUsageLimits({
          checkedAt: DateTime.formatIso(yield* DateTime.now),
          reason: "probeFailed",
          message: "Could not read Antigravity limits. Refresh provider status to retry.",
        });
      }),
    ),
  );

  return {
    probe,
    clear: Effect.void,
  };
});
