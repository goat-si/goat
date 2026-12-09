import { describe, expect, it } from "vitest";
import { parseUsageLedgerCommandValue, parseUsageLedgerSnapshot } from "./usageLedger.ts";

const aggregate = (over: Record<string, unknown> = {}) => ({
  eventCount: 1, inputTokens: 10, cacheReadTokens: 2, cacheWriteTokens: 0, outputTokens: 5, reasoningTokens: 0, totalTokens: 15,
  cacheHitRate: 0.2, estimatedCostUsd: 0.01, effectiveCostUsd: 0.01, pricedEventCount: 1, unpricedEventCount: 0, ...over,
});
const bucket = (window: string, over: Record<string, unknown> = {}) => ({
  window,
  totals: aggregate(),
  byProvider: [{ provider: "codex", aggregate: aggregate() }],
  byModel: [{ provider: "codex", model: "gpt", aggregate: aggregate() }],
  byDay: [{ provider: "codex", day: "2026-12-01", aggregate: aggregate() }],
  bySession: [{ provider: "codex", sessionId: "s1", models: ["gpt"], firstSeen: "a", lastSeen: "b", aggregate: aggregate() }],
  ...over,
});
const ledger = (over: Record<string, unknown> = {}) => ({
  generatedAt: "2026-12-01T12:00:00.000Z",
  today: bucket("today"), week7d: bucket("week7d"), month30d: bucket("month30d"), all: bucket("all"),
  ...over,
});

describe("parseUsageLedgerSnapshot", () => {
  it("keeps a well-formed ledger as the same object, with or without the optional 90-day bucket", () => {
    const plain = ledger();
    expect(parseUsageLedgerSnapshot(plain)).toBe(plain);
    const quarter = ledger({ quarter90d: bucket("quarter90d") });
    expect(parseUsageLedgerSnapshot(quarter)).toBe(quarter);
  });

  it("refuses non-objects and missing top-level fields", () => {
    for (const value of [null, undefined, 3, "x", [], [ledger()]]) expect(parseUsageLedgerSnapshot(value)).toBeNull();
    expect(parseUsageLedgerSnapshot(ledger({ generatedAt: 1 }))).toBeNull();
    for (const key of ["today", "week7d", "month30d", "all"]) expect(parseUsageLedgerSnapshot(ledger({ [key]: undefined }))).toBeNull();
    expect(parseUsageLedgerSnapshot(ledger({ quarter90d: null }))).toBeNull();
  });

  it("refuses a non-finite or missing aggregate number and a bad reportedCostUsd", () => {
    expect(parseUsageLedgerSnapshot(ledger({ all: bucket("all", { totals: aggregate({ totalTokens: Number.NaN }) }) }))).toBeNull();
    expect(parseUsageLedgerSnapshot(ledger({ all: bucket("all", { totals: aggregate({ cacheHitRate: Infinity }) }) }))).toBeNull();
    expect(parseUsageLedgerSnapshot(ledger({ all: bucket("all", { totals: aggregate({ eventCount: undefined }) }) }))).toBeNull();
    expect(parseUsageLedgerSnapshot(ledger({ all: bucket("all", { totals: aggregate({ reportedCostUsd: "1" }) }) }))).toBeNull();
    const reported = ledger({ all: bucket("all", { totals: aggregate({ reportedCostUsd: 0.5 }) }) });
    expect(parseUsageLedgerSnapshot(reported)).toBe(reported);
  });

  it("checks every row the Usage page reads", () => {
    const bad = (over: Record<string, unknown>) => parseUsageLedgerSnapshot(ledger({ today: bucket("today", over) }));
    expect(bad({ window: 7 })).toBeNull();
    expect(bad({ byProvider: {} })).toBeNull();
    expect(bad({ byProvider: [{ provider: 1, aggregate: aggregate() }] })).toBeNull();
    expect(bad({ byProvider: [{ provider: "codex", aggregate: aggregate({ outputTokens: "5" }) }] })).toBeNull();
    expect(bad({ byModel: [{ provider: "codex", aggregate: aggregate() }] })).toBeNull();
    expect(bad({ byDay: [{ provider: "codex", day: 1, aggregate: aggregate() }] })).toBeNull();
    expect(bad({ bySession: [{ provider: "codex", sessionId: "s", models: [1], aggregate: aggregate() }] })).toBeNull();
    expect(bad({ bySession: [{ provider: "codex", sessionId: "s", models: "gpt", aggregate: aggregate() }] })).toBeNull();
    expect(bad({ bySession: [{ provider: "codex", sessionId: "s", models: [], firstSeen: 1, aggregate: aggregate() }] })).toBeNull();
    expect(bad({ bySession: [{ provider: "codex", models: [], aggregate: aggregate() }] })).toBeNull();
    expect(bad({ bySession: [null] })).toBeNull();
    expect(bad({ bySession: [{ provider: "codex", sessionId: "s", models: [], aggregate: aggregate() }] })).not.toBeNull();
  });
});

describe("parseUsageLedgerCommandValue", () => {
  it("reads the ledger from usageLedger, snapshot, usage or the value itself, in that order", () => {
    const a = ledger({ generatedAt: "a" });
    const b = ledger({ generatedAt: "b" });
    expect(parseUsageLedgerCommandValue({ usageLedger: a, snapshot: b })).toBe(a);
    expect(parseUsageLedgerCommandValue({ usageLedger: { junk: true }, snapshot: b })).toBe(b);
    expect(parseUsageLedgerCommandValue({ usage: a })).toBe(a);
    expect(parseUsageLedgerCommandValue(a)).toBe(a);
  });

  it("is null for a value without any well-formed ledger", () => {
    for (const value of [null, undefined, [], "x", {}, { usageLedger: null }, { usageLedger: ledger({ all: null }) }]) {
      expect(parseUsageLedgerCommandValue(value)).toBeNull();
    }
  });
});
