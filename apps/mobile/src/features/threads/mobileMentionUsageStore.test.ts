import { beforeEach, describe, expect, it } from "vite-plus/test";
import {
  __reloadMobileMentionUsageStoreFromKvForTests,
  __resetMobileMentionUsageStoreForTests,
  computeMobileFrecency,
  computeMobileLatchBonus,
  getMobileMentionUsage,
  recordMobileMentionPick,
} from "./mobileMentionUsageStore";
import { parseMobileMentionQuery, rankMobileUnifiedMentions } from "./composerTriggerParity";

const DAY_MS = 86_400_000;
const BASE_NOW = Date.parse("2026-12-03T12:00:00Z");

describe("mobileMentionUsageStore", () => {
  beforeEach(() => {
    __resetMobileMentionUsageStoreForTests();
  });

  it("persists pick history and query latches across cold cache reloads and decays latches over time", () => {
    recordMobileMentionPick("skill:zeta", "chk", BASE_NOW);
    recordMobileMentionPick("skill:zeta", "chk", BASE_NOW + 1000);

    // Clear in-memory cache to prove persistence round-trips through defaultHotShellKvStore.
    __reloadMobileMentionUsageStoreFromKvForTests();

    const usage = getMobileMentionUsage("skill:zeta");
    expect(usage).toBeDefined();
    expect(usage?.pickTimestamps).toHaveLength(2);
    expect(usage?.latches.chk?.u).toBeCloseTo(1.9, 4);

    const freshLatch = computeMobileLatchBonus("chk", 0.85, usage, BASE_NOW + 1000);
    const prefixLatch = computeMobileLatchBonus("ch", 0.85, usage, BASE_NOW + 1000);
    const oldLatch = computeMobileLatchBonus("chk", 0.85, usage, BASE_NOW + 30 * DAY_MS);

    expect(freshLatch).toBeGreaterThan(prefixLatch);
    expect(prefixLatch).toBeGreaterThan(0);
    expect(freshLatch).toBeGreaterThan(oldLatch);
    // Low text match (< 0.5) must never receive a latch bonus.
    expect(computeMobileLatchBonus("chk", 0.4, usage, BASE_NOW + 1000)).toBe(0);
    expect(computeMobileFrecency("skill", usage, BASE_NOW + 1000)).toBeGreaterThan(0);
  });

  it("uses persisted frecency and query latches in rankMobileUnifiedMentions to promote learned choices", () => {
    const candidates = [
      {
        id: "path:src/alpha-widget.ts",
        kind: "file" as const,
        item: "alpha",
        fields: { primary: "alpha-widget.ts" },
        sortKey: "src/alpha-widget.ts",
      },
      {
        id: "path:src/zeta-widget.ts",
        kind: "file" as const,
        item: "zeta",
        fields: { primary: "zeta-widget.ts" },
        sortKey: "src/zeta-widget.ts",
      },
    ];

    const before = rankMobileUnifiedMentions({
      parsed: parseMobileMentionQuery("widget"),
      candidates,
      getUsage: getMobileMentionUsage,
      now: BASE_NOW,
    });
    expect(before.map((entry) => entry.item)).toEqual(["alpha", "zeta"]);

    recordMobileMentionPick("path:src/zeta-widget.ts", "widget", BASE_NOW);
    __reloadMobileMentionUsageStoreFromKvForTests();

    const after = rankMobileUnifiedMentions({
      parsed: parseMobileMentionQuery("widget"),
      candidates,
      getUsage: getMobileMentionUsage,
      now: BASE_NOW + 500,
    });
    expect(after.map((entry) => entry.item)).toEqual(["zeta", "alpha"]);
  });
});
