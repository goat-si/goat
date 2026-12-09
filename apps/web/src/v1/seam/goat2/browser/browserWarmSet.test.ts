import { describe, expect, it } from "vitest";
import { DEFAULT_BROWSER_IDLE_TTL_MS, DEFAULT_BROWSER_WARM_SOFT_CAP, selectWarmBrowserTabIds } from "./browserWarmSet";

const idle = { requestVersion: 1, requestedAt: 0, readiness: "knownIdle" as const, agentOwned: false, protected: false };

describe("browser warm set", () => {
  it("keeps three warm guests and hibernates idle tabs after ninety seconds", () => {
    expect(DEFAULT_BROWSER_WARM_SOFT_CAP).toBe(3);
    expect(DEFAULT_BROWSER_IDLE_TTL_MS).toBe(90_000);
  });

  it("expires known idle tabs but retains protected, unknown, new and agent tabs", () => {
    const now = 1_000_000;
    expect([...selectWarmBrowserTabIds({ now, softCap: 6, candidates: [
      { ...idle, lastActivityAt: 400_000, runtimeTabId: "expired" },
      { ...idle, lastActivityAt: 400_000, runtimeTabId: "protected", protected: true },
      { ...idle, lastActivityAt: 400_000, runtimeTabId: "unknown", readiness: "unknown" },
      { ...idle, lastActivityAt: 400_000, runtimeTabId: "agent", agentOwned: true },
      { ...idle, lastActivityAt: 400_000, runtimeTabId: "new", requestedAt: now },
    ] })].sort()).toEqual(["agent", "new", "protected", "unknown"]);
  });

  it("keeps the three most recent eligible tabs with stable id tie breaking", () => {
    const candidates = Array.from({ length: 30 }, (_, i) => ({
      ...idle, runtimeTabId: String(i).padStart(2, "0"), lastActivityAt: 950_000 + Math.floor(i / 2),
    }));
    // 28 and 29 are the newest pair; of the tied 26/27 pair the smaller id wins the last slot.
    expect([...selectWarmBrowserTabIds({ now: 1_000_000, candidates })].sort()).toEqual(["26", "28", "29"]);
  });

  it("evicts the oldest unprotected warm tab when a fourth background tab goes idle", () => {
    const now = 1_000_000;
    const three = ["a", "b", "c"].map((runtimeTabId, i) => ({ ...idle, runtimeTabId, lastActivityAt: now - 30_000 + i }));
    expect([...selectWarmBrowserTabIds({ now, candidates: three })].sort()).toEqual(["a", "b", "c"]);
    const fourth = { ...idle, runtimeTabId: "d", lastActivityAt: now - 1_000 };
    expect([...selectWarmBrowserTabIds({ now, candidates: [...three, fourth] })].sort()).toEqual(["b", "c", "d"]);
  });

  it("hibernates an idle unprotected tab at ninety seconds", () => {
    const candidate = { ...idle, runtimeTabId: "tab", lastActivityAt: 910_000 };
    expect(selectWarmBrowserTabIds({ now: 1_000_000, candidates: [candidate] }).size).toBe(0);
    expect(selectWarmBrowserTabIds({ now: 999_999, candidates: [candidate] }).size).toBe(1);
  });

  it("never hibernates visible, agent-leased, recording or busy tabs, however many or however old", () => {
    // The host folds the visible surface, background capture activity, recordings, downloads, media and an open
    // controller into `protected` (Goat2BrowserHost.tsx), and an agent lease into `agentOwned`.
    const now = 10_000_000;
    const kept = [
      ...["visible", "recording", "downloading", "audible", "controlled"].map((runtimeTabId) => ({ ...idle, runtimeTabId, lastActivityAt: 0, protected: true })),
      { ...idle, runtimeTabId: "agent", lastActivityAt: 0, agentOwned: true },
    ];
    const fresh = [1, 2, 3].map((i) => ({ ...idle, runtimeTabId: `idle${i}`, lastActivityAt: now - i }));
    expect([...selectWarmBrowserTabIds({ now, candidates: [...kept, ...fresh] })].sort()).toEqual(
      ["agent", "audible", "controlled", "downloading", "recording", "visible"],
    );
  });

  it("keeps a hibernated tab warm again as soon as it is focused (a new show request)", () => {
    const now = 1_000_000;
    const others = ["a", "b", "c"].map((runtimeTabId, i) => ({ ...idle, runtimeTabId, lastActivityAt: now - 10 + i }));
    const asleep = { ...idle, runtimeTabId: "asleep", lastActivityAt: 0 };
    expect(selectWarmBrowserTabIds({ now, candidates: [...others, asleep] }).has("asleep")).toBe(false);
    const focused = { ...asleep, requestVersion: 2, requestedAt: now, lastActivityAt: now, protected: true };
    expect(selectWarmBrowserTabIds({ now, candidates: [...others, focused] }).has("asleep")).toBe(true);
  });

  it("lets always-kept tabs take warm slots first and fills the rest with the most recent idle tabs", () => {
    const candidates = [
      { ...idle, runtimeTabId: "p1", lastActivityAt: 0, protected: true },
      ...[1, 2, 3].map((i) => ({ ...idle, runtimeTabId: `idle${i}`, lastActivityAt: 990_000 + i })),
    ];
    expect([...selectWarmBrowserTabIds({ now: 1_000_000, candidates })].sort()).toEqual(["idle2", "idle3", "p1"]);
  });
});
