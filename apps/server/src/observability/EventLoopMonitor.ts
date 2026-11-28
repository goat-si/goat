// @effect-diagnostics nodeBuiltinImport:off - only node:perf_hooks exposes the event loop delay histogram, and node:os the load average.
import * as NodeOS from "node:os";
import * as NodePerfHooks from "node:perf_hooks";

import type { ServerEventLoopStall } from "@goat/contracts";
import { makeAsyncRotatingFileSink, type RotatingFileSinkError } from "@goat/shared/logging";
import { recentSlowSql } from "@goat/shared/nodeSqliteClient";
import * as Queue from "effect/Queue";
import * as Context from "effect/Context";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Metric from "effect/Metric";
import * as Path from "effect/Path";
import * as Ref from "effect/Ref";
import * as Schema from "effect/Schema";
import type * as Scope from "effect/Scope";
import * as Semaphore from "effect/Semaphore";

import * as ServerConfig from "../config.ts";
import * as Metrics from "./Metrics.ts";
import * as StartupTimingRecord from "./StartupTimingRecord.ts";
import * as SlowSpanRing from "./slowSpanRing.ts";
import * as StallProfile from "./stallProfile.ts";

// Subtract the histogram's timer resolution; this can undercount stalls by up to RESOLUTION_MS.
const RESOLUTION_MS = 1000;
const STALL_THRESHOLD_MS = 2000;
const SAMPLE_INTERVAL = "30 seconds";
const STALL_LOG_MAX_BYTES = 256 * 1024;
// Long enough that users felt it. Shorter stalls stay in the log only.
const NOTICEABLE_STALL_MS = 5000;
// Clients show what they get, so an old stall must not explain a new drop.
const NOTICEABLE_STALL_MAX_AGE_MS = 5 * 60_000;

export class EventLoopMonitor extends Context.Reference<{
  /**
   * The latest stall of 5 s or more, if seen in the last 5 minutes. It samples
   * first, so a stall that ended just before a client reconnected is included.
   */
  readonly latestNoticeableStall: Effect.Effect<ServerEventLoopStall | undefined>;
  /** The latest stall over the 2 s threshold, from the 30-second timer; reading it does not sample. */
  readonly latestStall: Effect.Effect<
    { readonly delayMs: number; readonly atMs: number } | undefined
  >;
}>("goat/observability/EventLoopMonitor", {
  defaultValue: () => ({
    latestNoticeableStall: Effect.succeed(undefined),
    latestStall: Effect.succeed(undefined),
  }),
}) {}

/** Delay in ns, active and main-thread CPU time in ms, process `usage` CPU in µs. */
export interface EventLoopReadings {
  readonly delayMaxNs: number;
  readonly activeMs: number;
  readonly utilization: number;
  readonly usage: Pick<
    NodeJS.ResourceUsage,
    | "userCPUTime"
    | "systemCPUTime"
    | "majorPageFault"
    | "minorPageFault"
    | "involuntaryContextSwitches"
  >;
  readonly rssBytes: number;
  readonly heapUsedBytes: number;
  /** Wall time the readings cover. */
  readonly elapsedMs: number;
  readonly mainThreadCpuMs: number;
  /** One-minute load average, undefined on Windows. */
  readonly loadAverage: number | undefined;
  readonly cpuCount: number;
}

// Node skips the first gap after a reset, so a stall right at a sample boundary can be missed.
/** @internal Exported for tests. */
export const makeSampler = Effect.fn("EventLoopMonitor.makeSampler")(function* (
  read: () => RawSample,
) {
  const histogram = yield* Effect.acquireRelease(
    Effect.sync(() => {
      const histogram = NodePerfHooks.monitorEventLoopDelay({ resolution: RESOLUTION_MS });
      histogram.enable();
      return histogram;
    }),
    (histogram) => Effect.sync(() => histogram.disable()),
  );
  let previous = read();

  return Effect.sync(() => {
    const next = read();
    const usage = previous.resourceUsage;
    const nextUsage = next.resourceUsage;
    const loop = NodePerfHooks.performance.eventLoopUtilization(next.elu, previous.elu);
    const readings: EventLoopReadings = {
      delayMaxNs: histogram.max,
      activeMs: loop.active,
      utilization: loop.utilization,
      usage: {
        userCPUTime: nextUsage.userCPUTime - usage.userCPUTime,
        systemCPUTime: nextUsage.systemCPUTime - usage.systemCPUTime,
        majorPageFault: nextUsage.majorPageFault - usage.majorPageFault,
        minorPageFault: nextUsage.minorPageFault - usage.minorPageFault,
        involuntaryContextSwitches:
          nextUsage.involuntaryContextSwitches - usage.involuntaryContextSwitches,
      },
      rssBytes: next.memory.rss,
      heapUsedBytes: next.memory.heapUsed,
      elapsedMs: next.now - previous.now,
      mainThreadCpuMs: Math.round(
        (next.threadCpuUsage.user -
          previous.threadCpuUsage.user +
          next.threadCpuUsage.system -
          previous.threadCpuUsage.system) /
          1000,
      ),
      loadAverage: next.loadAverage,
      cpuCount: next.cpuCount,
    };
    histogram.reset();
    previous = next;
    return readings;
  });
});

const readNodeSample = () => ({
  elu: NodePerfHooks.performance.eventLoopUtilization(),
  resourceUsage: process.resourceUsage(),
  threadCpuUsage: process.threadCpuUsage(),
  now: NodePerfHooks.performance.now(),
  memory: process.memoryUsage(),
  // Windows has no load average and reports 0, which a running process never sees elsewhere.
  loadAverage: NodeOS.loadavg()[0] || undefined,
  cpuCount: NodeOS.availableParallelism(),
});
type RawSample = ReturnType<typeof readNodeSample>;
const makeNodeSampler = makeSampler(readNodeSample);

export const stallMs = ({ delayMaxNs, activeMs }: EventLoopReadings) => {
  const delayMs = Math.round(delayMaxNs / 1e6) - RESOLUTION_MS;
  // libuv clocks run during macOS/Windows sleep; idle poll time distinguishes it from stalls.
  if (delayMs <= STALL_THRESHOLD_MS || activeMs < delayMs) return undefined;
  return delayMs;
};

// Untraced: it runs inside every 30-second tick, which already has the monitor's own span.
const recordGauges = Effect.fnUntraced(function* (readings: EventLoopReadings) {
  const cpuMs = (readings.usage.userCPUTime + readings.usage.systemCPUTime) / 1000;
  yield* Metric.update(Metrics.serverResidentBytes, readings.rssBytes);
  yield* Metric.update(Metrics.serverHeapUsedBytes, readings.heapUsedBytes);
  yield* Metric.update(Metrics.serverEventLoopUtilization, readings.utilization);
  yield* Metric.update(
    Metrics.serverEventLoopDelayMax,
    Math.max(0, Math.round(readings.delayMaxNs / 1e6) - RESOLUTION_MS),
  );
  if (readings.elapsedMs > 0) {
    yield* Metric.update(Metrics.serverCpuUtilization, cpuMs / readings.elapsedMs);
  }
});

const encodeStallLine = Schema.encodeUnknownEffect(Schema.fromJsonString(Schema.Unknown));

export interface StallLogOptions {
  readonly filePath: string;
  readonly maxBytes: number;
}

export const layerWith = (
  makeSampler: Effect.Effect<Effect.Effect<EventLoopReadings>, never, Scope.Scope>,
  stallLog: StallLogOptions,
  writeOverride?: (line: string) => Effect.Effect<void, RotatingFileSinkError>,
  profile?: (at: number) => Effect.Effect<void, StallProfile.StallProfileError>,
) =>
  Layer.effect(
    EventLoopMonitor,
    Effect.gen(function* () {
      const sample = yield* makeSampler;
      const startupTiming = yield* StartupTimingRecord.StartupTimingRecord;
      const slowSpans = yield* SlowSpanRing.SlowSpanRing;
      const profileRequests = yield* Queue.dropping<number>(1);
      let lastProfile = Number.NEGATIVE_INFINITY;
      if (profile !== undefined) {
        yield* Queue.take(profileRequests).pipe(
          Effect.flatMap((at) =>
            profile(at).pipe(
              Effect.catch((cause) => Effect.logWarning("stall CPU profile failed", { cause })),
            ),
          ),
          Effect.forever,
          Effect.forkScoped,
        );
      }
      // Clients sample on connect as well as the timer, and the sampler resets shared state.
      const sampling = yield* Semaphore.make(1);
      const warmedUp = yield* Ref.make(false);
      const latestNoticeableStall = yield* Ref.make<
        { readonly stall: ServerEventLoopStall; readonly detectedAtMs: number } | undefined
      >(undefined);
      const latestStall = yield* Ref.make<
        { readonly delayMs: number; readonly atMs: number } | undefined
      >(undefined);
      const stallSink =
        writeOverride === undefined
          ? yield* makeAsyncRotatingFileSink({ ...stallLog, maxFiles: 1 }).pipe(
              Effect.catch(() =>
                Effect.logWarning("event loop stall log unavailable", {
                  filePath: stallLog.filePath,
                }).pipe(Effect.as(undefined)),
              ),
            )
          : { write: writeOverride };
      const pending = yield* Queue.dropping<string>(16);
      let droppedStallRecords = 0;
      if (stallSink !== undefined)
        yield* Queue.take(pending).pipe(
          Effect.flatMap((line) => stallSink.write(line)),
          Effect.catch(() =>
            Effect.logWarning("event loop stall log write failed", {
              filePath: stallLog.filePath,
            }),
          ),
          Effect.forever,
          Effect.forkScoped,
        );
      const tick = Effect.fn("EventLoopMonitor.sample")(function* (firstSample: boolean) {
        const startup = firstSample && !(yield* startupTiming.isReady);
        const readings = yield* sample;
        yield* recordGauges(readings);
        const observedStall = stallMs(readings);
        if (observedStall === undefined && !startup) return;
        if (observedStall !== undefined) yield* startupTiming.stall(observedStall);
        const delayMaxMs =
          observedStall ?? Math.max(0, Math.round(readings.delayMaxNs / 1e6) - RESOLUTION_MS);
        const { utilization, usage, rssBytes, loadAverage, cpuCount } = readings;
        const now = yield* DateTime.now;
        const detectedAt = DateTime.formatIso(now);
        const nowMs = DateTime.toEpochMillis(now);
        if (
          !startup &&
          delayMaxMs >= NOTICEABLE_STALL_MS &&
          profile !== undefined &&
          nowMs - lastProfile >= 30 * 60_000
        ) {
          lastProfile = nowMs;
          yield* Queue.offer(profileRequests, nowMs);
        }
        if (!startup)
          yield* Ref.set(latestStall, { delayMs: delayMaxMs, atMs: DateTime.toEpochMillis(now) });
        if (!startup && delayMaxMs >= NOTICEABLE_STALL_MS) {
          yield* Ref.set(latestNoticeableStall, {
            detectedAtMs: DateTime.toEpochMillis(now),
            stall: {
              detectedAt,
              durationMs: delayMaxMs,
              ...(loadAverage === undefined
                ? {}
                : { loadAverage: Math.round(loadAverage * 10) / 10 }),
              cpuCount,
            },
          });
        }
        const attributes = {
          delayMaxMs,
          phase: startup ? "startup" : "runtime",
          recentSql: recentSlowSql(DateTime.toEpochMillis(now)),
          recentSpans: slowSpans.recent(nowMs),
          droppedStallRecords,
          utilization: Math.round(utilization * 100) / 100,
          windowMs: Math.round(readings.elapsedMs),
          mainThreadCpuMs: readings.mainThreadCpuMs,
          ...(loadAverage === undefined ? {} : { loadAverage: Math.round(loadAverage * 10) / 10 }),
          cpuCount,
          cpuUserMs: Math.round(usage.userCPUTime / 1000),
          cpuSystemMs: Math.round(usage.systemCPUTime / 1000),
          majorPageFaults: usage.majorPageFault,
          minorPageFaults: usage.minorPageFault,
          involuntaryContextSwitches: usage.involuntaryContextSwitches,
          rssMb: Math.round(rssBytes / 1024 / 1024),
        };
        const warning = observedStall !== undefined;
        yield* (
          warning
            ? Effect.logWarning(`event loop stalled for ${delayMaxMs} ms`)
            : Effect.logDebug("event loop startup sample")
        ).pipe(
          Effect.withSpan(warning ? "server.eventLoop.stall" : "server.eventLoop.startup", {
            root: true,
            level: warning ? "Warn" : "Debug",
            attributes,
          }),
        );
        if (stallSink !== undefined) {
          yield* encodeStallLine({ time: detectedAt, ...attributes }).pipe(
            Effect.flatMap((line) => Queue.offer(pending, `${line}\n`)),
            Effect.tap((accepted) =>
              Effect.sync(() => {
                if (!accepted) droppedStallRecords++;
              }),
            ),
            Effect.catch(() =>
              Effect.logWarning("event loop stall log write failed", {
                filePath: stallLog.filePath,
              }),
            ),
          );
        }
      }, sampling.withPermits(1));
      const wait = Effect.sleep(SAMPLE_INTERVAL);
      yield* wait.pipe(
        Effect.andThen(tick(true)),
        Effect.andThen(Ref.set(warmedUp, true)),
        Effect.andThen(wait.pipe(Effect.andThen(tick(false)), Effect.forever)),
        Effect.forkScoped,
      );

      return EventLoopMonitor.of({
        latestNoticeableStall: Effect.gen(function* () {
          if (yield* Ref.get(warmedUp)) yield* tick(false);
          const latest = yield* Ref.get(latestNoticeableStall);
          if (latest === undefined) return undefined;
          const ageMs = DateTime.toEpochMillis(yield* DateTime.now) - latest.detectedAtMs;
          return ageMs <= NOTICEABLE_STALL_MAX_AGE_MS ? latest.stall : undefined;
        }),
        latestStall: Ref.get(latestStall),
      });
    }),
  );

export const layer = Layer.unwrap(
  Effect.gen(function* () {
    const { serverTracePath } = yield* ServerConfig.ServerConfig;
    const path = yield* Path.Path;
    const directory = path.dirname(serverTracePath);
    return layerWith(
      makeNodeSampler,
      {
        filePath: path.join(path.dirname(serverTracePath), "event-loop-stalls.ndjson"),
        maxBytes: STALL_LOG_MAX_BYTES,
      },
      undefined,
      process.env.GOAT_STALL_PROFILE === "0"
        ? undefined
        : (at) => StallProfile.capture(path.join(directory, "stall-profiles"), at),
    );
  }),
);
