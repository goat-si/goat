// hostMetrics.ts: exact values at the rounding and clamping edges, missing and invalid samples, and a parity sweep
// against GOAT 1's packages/client-runtime/src/state/host-metrics.ts.
import * as v1 from "@goat2/client-runtime/state/host-metrics";
import { describe, expect, it } from "vitest";
import { cpuPercent, loadPerCore, memoryPercent } from "./hostMetrics";

const same = (actual: number | null, expected: number | null) => expect(Object.is(actual, expected)).toBe(true);

describe("cpuPercent", () => {
  it.each([
    [null, null],
    [0, 0],
    [0.004, 0],
    [0.005, 1],
    [0.425, 43],
    [0.994, 99],
    [1, 100],
    [1.5, 100],
    [-0.2, 0],
  ] as const)("reads utilization %s as %s", (cpuUtilization, expected) => {
    same(cpuPercent({ cpuUtilization }), expected);
  });

  it("passes NaN through like GOAT 1", () => {
    same(cpuPercent({ cpuUtilization: Number.NaN }), Number.NaN);
  });
});

describe("memoryPercent", () => {
  it.each([
    [4, 16, 75],
    [16, 16, 0],
    [0, 16, 100],
    [20, 16, 0],
    [-4, 16, 100],
    [1, 3, 67],
    [5, 0, null],
    [5, -16, null],
    [5, Number.NaN, null],
  ] as const)("reads %s free of %s as %s", (availableMemoryBytes, totalMemoryBytes, expected) => {
    same(memoryPercent({ availableMemoryBytes, totalMemoryBytes }), expected);
  });

  it("keeps an unknown free amount as NaN like GOAT 1", () => {
    same(memoryPercent({ availableMemoryBytes: Number.NaN, totalMemoryBytes: 16 }), Number.NaN);
  });
});

describe("loadPerCore", () => {
  const load = (oneMinute: number) => ({ oneMinute, fiveMinute: 0, fifteenMinute: 0 } as unknown as NonNullable<Parameters<typeof loadPerCore>[0]["loadAvg"]>);

  it.each([
    [null, 8, null],
    [load(4), 8, 0.5],
    [load(12), 8, 1.5],
    [load(0), 8, 0],
    [load(4), 0, null],
    [load(4), -2, null],
    [load(4), Number.NaN, null],
  ] as const)("reads load %j over %s cores as %s", (loadAvg, cpuCount, expected) => {
    same(loadPerCore({ loadAvg, cpuCount }), expected);
  });
});

describe("parity with GOAT 1", () => {
  const values = [Number.NaN, Number.NEGATIVE_INFINITY, -1, -0.5, -0, 0, 1e-9, 0.0049, 0.005, 0.0051, 0.333, 0.5, 0.995, 1, 1.0001, 3, 1e12, Number.POSITIVE_INFINITY];

  it("matches over every value pair", () => {
    let compared = 0;
    for (const a of values) {
      same(cpuPercent({ cpuUtilization: a }), v1.cpuPercent({ cpuUtilization: a }));
      compared += 1;
      for (const b of values) {
        same(memoryPercent({ availableMemoryBytes: a, totalMemoryBytes: b }), v1.memoryPercent({ availableMemoryBytes: a, totalMemoryBytes: b }));
        const loadAvg = { oneMinute: a, fiveMinute: 0, fifteenMinute: 0 } as unknown as NonNullable<Parameters<typeof loadPerCore>[0]["loadAvg"]>;
        same(loadPerCore({ loadAvg, cpuCount: b }), v1.loadPerCore({ loadAvg, cpuCount: b }));
        compared += 2;
      }
      same(loadPerCore({ loadAvg: null, cpuCount: a }), v1.loadPerCore({ loadAvg: null, cpuCount: a }));
      compared += 1;
    }
    same(cpuPercent({ cpuUtilization: null }), v1.cpuPercent({ cpuUtilization: null }));
    expect(compared).toBe(values.length * (2 + 2 * values.length));
  });
});
