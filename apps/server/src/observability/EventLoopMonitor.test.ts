import { it } from "@effect/vitest";
import { assert, describe, vi } from "vite-plus/test";
import * as NodePerfHooks from "node:perf_hooks";
import * as SqlClient from "effect/sql/SqlClient";
import * as SqliteClient from "@goat/shared/nodeSqliteClient";
import { RotatingFileSinkError } from "@goat/shared/logging";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as Deferred from "effect/Deferred";
import * as Clock from "effect/Clock";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Queue from "effect/Queue";
import * as TestClock from "effect/testing/TestClock";
import * as Tracer from "effect/Tracer";
import * as Option from "effect/Option";
import * as Context from "effect/Context";

import * as EventLoopMonitor from "./EventLoopMonitor.ts";
import * as SlowSpanRing from "./slowSpanRing.ts";
import * as StartupTimingRecord from "./StartupTimingRecord.ts";
import * as Layer from "effect/Layer";

const ms = (value: number) => value * 1e6;

// Node reports a stall of S as a gap of up to S + 1 s, the histogram resolution.
const stalled: EventLoopMonitor.EventLoopReadings = {
  delayMaxNs: ms(5_950),
  activeMs: 6_200,
  utilization: 0.176,
  usage: {
    userCPUTime: 310_400,
    systemCPUTime: 95_600,
    majorPageFault: 8_412,
    minorPageFault: 20_031,
    involuntaryContextSwitches: 57,
  },
  rssBytes: 1536 * 1024 * 1024,
  heapUsedBytes: 512 * 1024 * 1024,
  elapsedMs: 30_000,
  mainThreadCpuMs: 700,
  loadAverage: 219.43,
  cpuCount: 18,
};

describe("EventLoopMonitor", () => {
  it("ignores delay the loop spent idle, such as a system sleep", () => {
    const asleep: EventLoopMonitor.EventLoopReadings = {
      ...stalled,
      delayMaxNs: ms(600_000),
      activeMs: 900,
    };
    assert.isUndefined(EventLoopMonitor.stallMs(asleep));
    assert.strictEqual(EventLoopMonitor.stallMs({ ...asleep, activeMs: 600_000 }), 599_000);
  });
});

const testTiming = Layer.succeed(StartupTimingRecord.StartupTimingRecord, {
  listen: Effect.void,
  commandReady: Effect.void,
  ready: Effect.void,
  isReady: Clock.currentTimeMillis.pipe(Effect.map((now) => now > 30_000)),
  activationStart: Effect.void,
  firstRpc: Effect.void,
  firstMcp: Effect.void,
  phase: () => Effect.void,
  stall: () => Effect.void,
});

const stallLog = { filePath: "/unused/stalls.ndjson", maxBytes: 262144 };
const runtimeStall = { ...stalled, delayMaxNs: ms(7_000), activeMs: 7_000 };

it.effect("profiles a runtime stall observed in the first sampling window after readiness", () =>
  Effect.gen(function* () {
    const profiles = yield* Queue.unbounded<number>();
    const monitor = EventLoopMonitor.layerWith(
      Effect.succeed(Effect.succeed(runtimeStall)),
      stallLog,
      () => Effect.void,
      (at) => Queue.offer(profiles, at).pipe(Effect.asVoid),
    ).pipe(Layer.provideMerge(StartupTimingRecord.layerWith(() => Effect.void, 0)));
    yield* Effect.gen(function* () {
      yield* EventLoopMonitor.EventLoopMonitor;
      const timing = yield* StartupTimingRecord.StartupTimingRecord;
      yield* timing.ready;
      yield* TestClock.adjust("30 seconds");
      assert.equal(yield* Queue.size(profiles), 1);
    }).pipe(Effect.provide(monitor));
  }).pipe(Effect.scoped, Effect.provide(Layer.merge(NodeServices.layer, testTiming))),
);

it.effect("keeps every sample in a long startup out of runtime profiles", () =>
  Effect.gen(function* () {
    const profiles = yield* Queue.unbounded<number>();
    const lines = yield* Queue.unbounded<string>();
    const monitor = EventLoopMonitor.layerWith(
      Effect.succeed(Effect.succeed(runtimeStall)),
      stallLog,
      (line) => Queue.offer(lines, line).pipe(Effect.asVoid),
      (at) => Queue.offer(profiles, at).pipe(Effect.asVoid),
    ).pipe(Layer.provideMerge(StartupTimingRecord.layerWith(() => Effect.void, 0)));
    yield* Effect.gen(function* () {
      const service = yield* EventLoopMonitor.EventLoopMonitor;
      const timing = yield* StartupTimingRecord.StartupTimingRecord;
      yield* TestClock.adjust("60 seconds");
      assert.include(yield* Queue.take(lines), '"phase":"startup"');
      assert.include(yield* Queue.take(lines), '"phase":"startup"');
      assert.equal(yield* Queue.size(profiles), 0);
      assert.isUndefined(yield* service.latestStall);
      yield* timing.ready;
      yield* TestClock.adjust("30 seconds");
      assert.equal(yield* Queue.take(profiles), 90_000);
    }).pipe(Effect.provide(monitor));
  }).pipe(Effect.scoped, Effect.provide(Layer.merge(NodeServices.layer, testTiming))),
);

it.effect("stall records contain only the slowest recent completed spans without attributes", () =>
  Effect.gen(function* () {
    const ring = SlowSpanRing.make(
      Tracer.make({ span: (options) => new Tracer.NativeSpan(options) }),
    );
    const span = (name: string, start: number, end: number) => {
      const value = ring.tracer.span({
        name,
        parent: Option.none(),
        annotations: Context.empty(),
        links: [],
        startTime: BigInt(start) * 1_000_000n,
        kind: "internal",
        root: false,
        sampled: true,
      });
      value.attribute("secret", "private");
      value.end(BigInt(end) * 1_000_000n, undefined as never);
    };
    span("old", -2_000, -1_000);
    span("fast", 59_900, 60_000);
    for (let i = 0; i < 20; i++) span(`work-${i}`, 60_000 - 200 - i, 60_000);
    const lines = yield* Queue.unbounded<string>();
    yield* Effect.gen(function* () {
      yield* EventLoopMonitor.EventLoopMonitor;
      yield* TestClock.adjust("60 seconds");
      yield* Queue.take(lines);
      const record = JSON.parse(yield* Queue.take(lines));
      assert.lengthOf(record.recentSpans, 16);
      assert.deepEqual(record.recentSpans[0], {
        name: "work-19",
        durationMs: 219,
        endTime: 60_000,
      });
      assert.notInclude(JSON.stringify(record.recentSpans), "private");
      assert.notInclude(JSON.stringify(record.recentSpans), "old");
    }).pipe(
      Effect.provide(
        EventLoopMonitor.layerWith(Effect.succeed(Effect.succeed(runtimeStall)), stallLog, (line) =>
          Queue.offer(lines, line).pipe(Effect.asVoid),
        ),
      ),
      Effect.provideService(SlowSpanRing.SlowSpanRing, ring),
    );
  }).pipe(Effect.scoped, Effect.provide(Layer.merge(NodeServices.layer, testTiming))),
);

it.effect("profiles runtime stalls at most once per thirty minutes", () =>
  Effect.gen(function* () {
    const profiles = yield* Queue.unbounded<number>();
    yield* Effect.gen(function* () {
      yield* EventLoopMonitor.EventLoopMonitor;
      yield* TestClock.adjust("30 seconds");
      assert.equal(yield* Queue.size(profiles), 0);
      yield* TestClock.adjust("30 seconds");
      assert.equal(yield* Queue.take(profiles), 60_000);
      yield* TestClock.adjust("1770 seconds");
      assert.equal(yield* Queue.size(profiles), 0);
      yield* TestClock.adjust("30 seconds");
      assert.equal(yield* Queue.take(profiles), 1_860_000);
    }).pipe(
      Effect.provide(
        EventLoopMonitor.layerWith(
          Effect.succeed(Effect.succeed(runtimeStall)),
          stallLog,
          () => Effect.void,
          (at) => Queue.offer(profiles, at).pipe(Effect.asVoid),
        ),
      ),
    );
  }).pipe(Effect.scoped, Effect.provide(Layer.merge(NodeServices.layer, testTiming))),
);

it.effect("sampler advances CPU and elapsed baselines after each sample", () =>
  Effect.gen(function* () {
    const usage = process.resourceUsage();
    const memory = process.memoryUsage();
    const elu = { idle: 0, active: 0, utilization: 0 };
    const raw = [
      { now: 100, threadCpuUsage: { user: 1000, system: 2000 } },
      { now: 250.5, threadCpuUsage: { user: 2400, system: 3100 } },
      { now: 500, threadCpuUsage: { user: 5100, system: 4000 } },
    ];
    let index = 0;
    const sample = yield* EventLoopMonitor.makeSampler(() => ({
      ...raw[index++]!,
      elu,
      resourceUsage: usage,
      memory,
      loadAverage: 1,
      cpuCount: 4,
    }));
    const first = yield* sample;
    const second = yield* sample;
    assert.equal(first.mainThreadCpuMs, 3);
    assert.equal(first.elapsedMs, 150.5);
    assert.equal(second.mainThreadCpuMs, 4);
    assert.equal(second.elapsedMs, 249.5);
  }).pipe(Effect.scoped),
);

it.effect("stall records carry main-thread CPU, window length and load", () =>
  Effect.gen(function* () {
    const lines = yield* Queue.unbounded<string>();
    const readings = {
      ...runtimeStall,
      elapsedMs: 38_600,
      mainThreadCpuMs: 700,
      loadAverage: 14.24,
    };
    yield* Effect.gen(function* () {
      yield* EventLoopMonitor.EventLoopMonitor;
      yield* TestClock.adjust("60 seconds");
      yield* Queue.take(lines);
      const record = JSON.parse(yield* Queue.take(lines));
      assert.equal(record.phase, "runtime");
      assert.deepEqual(record.recentSpans, []);
      assert.equal(record.windowMs, 38_600);
      assert.equal(record.mainThreadCpuMs, 700);
      assert.equal(record.loadAverage, 14.2);
      assert.equal(record.cpuCount, 18);
    }).pipe(
      Effect.provide(
        EventLoopMonitor.layerWith(Effect.succeed(Effect.succeed(readings)), stallLog, (line) =>
          Queue.offer(lines, line).pipe(Effect.asVoid),
        ),
      ),
    );
  }).pipe(Effect.scoped, Effect.provide(Layer.merge(NodeServices.layer, testTiming))),
);

it.effect.each([
  { label: "stalled", readings: runtimeStall },
  { label: "healthy", readings: { ...stalled, delayMaxNs: ms(1_000), activeMs: 1 } },
] as const)(
  "persists the $label startup sample without a reconnect notice",
  ({ label, readings }) =>
    Effect.gen(function* () {
      const lines = yield* Queue.unbounded<string>();
      let first = true;
      yield* Effect.gen(function* () {
        const monitor = yield* EventLoopMonitor.EventLoopMonitor;
        yield* TestClock.adjust("30 seconds");
        assert.equal(yield* Queue.size(lines), 1, "startup evidence must be persisted");
        const line = yield* Queue.take(lines);
        assert.include(line, '"phase":"startup"');
        if (label === "healthy") assert.include(line, '"delayMaxMs":0');
        assert.isUndefined(yield* monitor.latestStall);
        assert.isUndefined(yield* monitor.latestNoticeableStall);
      }).pipe(
        Effect.provide(
          EventLoopMonitor.layerWith(
            Effect.succeed(
              Effect.sync(() => {
                const next = first ? readings : { ...readings, delayMaxNs: ms(1_000), activeMs: 0 };
                first = false;
                return next;
              }),
            ),
            stallLog,
            (line) => Queue.offer(lines, line).pipe(Effect.asVoid),
          ),
        ),
      );
    }).pipe(Effect.scoped, Effect.provide(Layer.merge(NodeServices.layer, testTiming))),
);

it.effect("publishes stall state and serves reconnects while its sink is blocked", () =>
  Effect.gen(function* () {
    const entered = yield* Deferred.make<void>();
    const release = yield* Deferred.make<void>();
    yield* Effect.gen(function* () {
      const monitor = yield* EventLoopMonitor.EventLoopMonitor;
      yield* TestClock.adjust("60 seconds");
      assert.isTrue(yield* Deferred.isDone(entered));
      assert.equal((yield* monitor.latestStall)?.delayMs, 6_000);
      const reconnect = yield* monitor.latestNoticeableStall.pipe(Effect.forkChild);
      yield* TestClock.adjust(0);
      assert.isDefined(reconnect.pollUnsafe(), "reconnect sampling must not await disk");
      assert.deepEqual(yield* Fiber.join(reconnect), {
        detectedAt: "1970-01-01T00:01:00.000Z",
        durationMs: 6_000,
        loadAverage: 219.4,
        cpuCount: 18,
      });
    }).pipe(
      Effect.ensuring(Deferred.succeed(release, undefined)),
      Effect.provide(
        EventLoopMonitor.layerWith(Effect.succeed(Effect.succeed(runtimeStall)), stallLog, () =>
          Deferred.succeed(entered, undefined).pipe(Effect.andThen(Deferred.await(release))),
        ),
      ),
    );
  }).pipe(Effect.scoped, Effect.provide(Layer.merge(NodeServices.layer, testTiming))),
);

it.effect("bounds pending stall records and reports rejected evidence", () =>
  Effect.gen(function* () {
    const release = yield* Deferred.make<void>();
    const written = yield* Queue.unbounded<string>();
    const flushed = yield* Deferred.make<void>();
    let completed = 0;
    let samples = 0;
    yield* Effect.gen(function* () {
      const monitor = yield* EventLoopMonitor.EventLoopMonitor;
      for (let index = 0; index < 19; index++) yield* TestClock.adjust("30 seconds");
      assert.equal(samples, 19, "sampling must continue under disk pressure");
      yield* Deferred.succeed(release, undefined);
      yield* Deferred.await(flushed);
      assert.equal(yield* Queue.size(written), 17, "one active write plus sixteen queued");
      yield* monitor.latestNoticeableStall;
      yield* TestClock.adjust(0);
      for (let index = 0; index < 17; index++) yield* Queue.take(written);
      assert.include(yield* Queue.take(written), '"droppedStallRecords":2');
    }).pipe(
      Effect.ensuring(Deferred.succeed(release, undefined)),
      Effect.provide(
        EventLoopMonitor.layerWith(
          Effect.succeed(
            Effect.sync(() => {
              samples++;
              return runtimeStall;
            }),
          ),
          stallLog,
          (line) =>
            Deferred.await(release).pipe(
              Effect.andThen(Queue.offer(written, line)),
              Effect.andThen(
                Effect.suspend(() =>
                  ++completed === 17
                    ? Deferred.succeed(flushed, undefined).pipe(Effect.asVoid)
                    : Effect.void,
                ),
              ),
              Effect.asVoid,
            ),
        ),
      ),
    );
  }).pipe(Effect.scoped, Effect.provide(Layer.merge(NodeServices.layer, testTiming))),
);

it.effect("continues recording after sink failure and expires runtime notices", () =>
  Effect.gen(function* () {
    const lines = yield* Queue.unbounded<string>();
    let writes = 0;
    let readings = runtimeStall;
    yield* Effect.gen(function* () {
      const monitor = yield* EventLoopMonitor.EventLoopMonitor;
      yield* TestClock.adjust("60 seconds");
      assert.equal(yield* Queue.size(lines), 1);
      assert.include(yield* Queue.take(lines), '"phase":"runtime"');
      readings = { ...runtimeStall, delayMaxNs: ms(1_000), activeMs: 0 };
      assert.isDefined(yield* monitor.latestNoticeableStall);
      yield* TestClock.adjust("5 minutes");
      assert.isDefined(yield* monitor.latestNoticeableStall);
      yield* TestClock.adjust(1);
      assert.isUndefined(yield* monitor.latestNoticeableStall);
    }).pipe(
      Effect.provide(
        EventLoopMonitor.layerWith(Effect.succeed(Effect.sync(() => readings)), stallLog, (line) =>
          Effect.suspend(() =>
            ++writes === 1
              ? Effect.fail(
                  new RotatingFileSinkError({
                    operation: "write",
                    filePath: stallLog.filePath,
                    cause: new Error("injected sink failure"),
                  }),
                )
              : Queue.offer(lines, line).pipe(Effect.asVoid),
          ),
        ),
      ),
    );
  }).pipe(Effect.scoped, Effect.provide(Layer.merge(NodeServices.layer, testTiming))),
);

it.effect("correlates native writer successes and failures with local stall evidence", () =>
  Effect.gen(function* () {
    const lines = yield* Queue.unbounded<string>();
    const sql = yield* SqlClient.SqlClient;
    let clock = 0;
    yield* Effect.gen(function* () {
      using _now = vi.spyOn(Date, "now").mockReturnValue(30_000);
      using _nativeClock = vi
        .spyOn(NodePerfHooks.performance, "now")
        .mockImplementation(() => (clock += 75));
      yield* sql`SELECT 1 AS native_success`.pipe(Effect.withSpan("test.nativeWriter"));
      yield* sql`SELECT * FROM native_failure_missing_table`.pipe(
        Effect.withSpan("test.nativeWriterFailure"),
        Effect.exit,
      );
      yield* sql`SELECT abs(-9223372036854775808)`.pipe(
        Effect.withSpan("test.nativeWriterExecuteFailure"),
        Effect.exit,
      );
    });
    yield* Effect.gen(function* () {
      const monitor = yield* EventLoopMonitor.EventLoopMonitor;
      yield* TestClock.adjust("30 seconds");
      assert.equal(yield* Queue.size(lines), 1, "SQL evidence accompanies the startup record");
      const startup = yield* Queue.take(lines);
      assert.include(startup, '"phase":"startup"');
      assert.include(startup, '"owner":"test.nativeWriter"');
      assert.include(startup, '"owner":"test.nativeWriterFailure"');
      assert.include(startup, '"owner":"test.nativeWriterExecuteFailure"');
      assert.include(startup, '"nativeMs":75');
      assert.notInclude(startup, "native_failure_missing_table");
      yield* TestClock.adjust("30 seconds");
      const runtime = yield* Queue.take(lines);
      assert.include(runtime, '"phase":"runtime"');
      assert.include(runtime, '"connection":"writer"');
      assert.include(runtime, '"operation":"prepare"');
      assert.include(runtime, '"operation":"execute"');
      assert.deepEqual(Object.keys((yield* monitor.latestNoticeableStall) ?? {}).sort(), [
        "cpuCount",
        "detectedAt",
        "durationMs",
        "loadAverage",
      ]);
    }).pipe(
      Effect.provide(
        EventLoopMonitor.layerWith(Effect.succeed(Effect.succeed(runtimeStall)), stallLog, (line) =>
          Queue.offer(lines, line).pipe(Effect.asVoid),
        ),
      ),
    );
  }).pipe(
    Effect.scoped,
    Effect.provide([SqliteClient.layer({ filename: ":memory:" }), NodeServices.layer, testTiming]),
  ),
);
