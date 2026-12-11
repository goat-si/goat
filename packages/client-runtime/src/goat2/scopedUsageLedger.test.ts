import { it as effectIt } from "@effect/vitest";
import { describe, expect, it } from "vite-plus/test";
import * as Effect from "effect/Effect";
import * as Duration from "effect/Duration";
import * as Fiber from "effect/Fiber";
import * as TestClock from "effect/testing/TestClock";
import { queryGoat2ScopedUsageLedger, SCOPED_USAGE_LEDGER_STATUS_TIMEOUT_MS } from "./scopedUsageLedger.ts";
import { goat2Methods } from "./session.ts";
import type { Wire } from "./usageMethods.ts";
import { Goat2CommandError } from "./wire.ts";

const aggregate = {
  eventCount: 1, inputTokens: 10, cacheReadTokens: 0, cacheWriteTokens: 0, outputTokens: 5, reasoningTokens: 0,
  totalTokens: 15, cacheHitRate: 0, estimatedCostUsd: 0.1, effectiveCostUsd: 0.1, pricedEventCount: 1, unpricedEventCount: 0,
};
const bucket = (window: string) => ({ window, totals: aggregate, byProvider: [], byModel: [], byDay: [], bySession: [] });
const snapshot = {
  schemaVersion: 1, generatedAt: "2026-12-11T10:00:00Z", status: "ok", scanState: "ready",
  today: bucket("today"), week7d: bucket("week7d"), month30d: bucket("month30d"), all: bucket("all"),
};
const scope = {
  machines: [{ machine: { nodeId: "studio", name: "Studio" }, status: "reporting" }],
  omittedMachines: 0,
};

function fakeWire(options: {
  readonly remoteUsageLedger: boolean | null;
  readonly answer?: Effect.Effect<unknown, unknown>;
  readonly silent?: boolean;
}) {
  const sent: unknown[] = [];
  let probed = 0;
  let caps: { remoteUsageLedger: boolean } | null =
    options.remoteUsageLedger === null ? null : { remoteUsageLedger: options.remoteUsageLedger };
  const wire = {
    remoteCapabilities: () => caps,
    probe: options.silent
      ? Effect.sync(() => {
          probed += 1;
        }).pipe(Effect.andThen(Effect.never))
      : Effect.sync(() => {
          probed += 1;
          caps = { remoteUsageLedger: true };
        }),
    queryScopedUsage: (target: unknown, opts: unknown) => {
      sent.push({ target, opts });
      return options.answer ?? Effect.succeed({ usageLedger: snapshot, usageLedgerScope: scope });
    },
  } as unknown as Wire;
  return { wire, sent, probes: () => probed };
}

const run = (wire: Wire, input: unknown) => Effect.runPromise(queryGoat2ScopedUsageLedger(wire, input));

describe("goat2.scopedUsageLedger", () => {
  it("is a goat2 session method", () => {
    expect(typeof goat2Methods["goat2.scopedUsageLedger"]).toBe("function");
  });

  it("never sends machine or fleet to a host without remoteUsageLedger", async () => {
    const { wire, sent } = fakeWire({ remoteUsageLedger: false });
    expect(await run(wire, { target: { fleet: true } })).toEqual({ status: "unsupported" });
    expect(sent).toEqual([]);
  });

  it("asks for a host status first when none arrived yet, then reads the fleet", async () => {
    const { wire, sent, probes } = fakeWire({ remoteUsageLedger: null });
    const result = await run(wire, { target: { fleet: true }, refresh: true });
    expect(probes()).toBe(1);
    expect(sent).toEqual([{ target: { fleet: true }, opts: { refresh: true } }]);
    expect(result.status).toBe("ready");
    expect(result.status === "ready" ? result.ledger.scope.machines[0]?.machine.nodeId : null).toBe("studio");
  });

  effectIt.effect("fails, without sending, when a silent host never answers the status probe", () =>
    Effect.gen(function* () {
      const { wire, sent, probes } = fakeWire({ remoteUsageLedger: null, silent: true });
      const running = yield* Effect.forkChild(queryGoat2ScopedUsageLedger(wire, { target: { fleet: true } }));
      yield* TestClock.adjust(Duration.millis(SCOPED_USAGE_LEDGER_STATUS_TIMEOUT_MS - 1));
      expect(running.pollUnsafe()).toBeUndefined();
      yield* TestClock.adjust(Duration.millis(1));
      expect(yield* Fiber.join(running)).toEqual({ status: "failed" });
      expect(probes()).toBe(1);
      expect(sent).toEqual([]);
    }),
  );

  it("reads one machine by its node id", async () => {
    const { wire, sent } = fakeWire({ remoteUsageLedger: true });
    await run(wire, { target: { machine: { nodeId: "studio", name: "Studio" } } });
    expect(sent).toEqual([{ target: { machine: { nodeId: "studio", name: "Studio" } }, opts: { refresh: false } }]);
  });

  it("refuses an answer without the scope report, so a host's own ledger never reads as another machine's", async () => {
    const { wire } = fakeWire({ remoteUsageLedger: true, answer: Effect.succeed({ usageLedger: snapshot }) });
    expect(await run(wire, { target: { fleet: true } })).toEqual({ status: "failed" });
  });

  it("reads an unknown_frame refusal as an older build and other refusals as failed", async () => {
    const older = fakeWire({
      remoteUsageLedger: true,
      answer: Effect.fail(new Goat2CommandError({ code: "unknown_frame", reason: "unknown_frame", message: "no" })),
    });
    expect(await run(older.wire, { target: { fleet: true } })).toEqual({ status: "unsupported" });
    const refused = fakeWire({
      remoteUsageLedger: true,
      answer: Effect.fail(new Goat2CommandError({ code: "internal", reason: "internal", message: "boom" })),
    });
    expect(await run(refused.wire, { target: { fleet: true } })).toEqual({ status: "failed" });
  });

  it("rejects a target that names both a machine and the fleet without sending it", async () => {
    const { wire, sent } = fakeWire({ remoteUsageLedger: true });
    expect(await run(wire, { target: { fleet: true, machine: { nodeId: "a", name: "a" } } })).toEqual({ status: "failed" });
    expect(sent).toEqual([]);
  });
});
