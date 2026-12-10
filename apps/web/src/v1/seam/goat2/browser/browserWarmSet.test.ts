import { describe, expect, it } from "vitest";
import { browserWarmLimits, DEFAULT_BROWSER_IDLE_TTL_MS, DEFAULT_BROWSER_WARM_SOFT_CAP, localMemoryTone, selectWarmBrowserTabIds } from "./browserWarmSet";

const idle = { requestVersion: 1, requestedAt: 0, readiness: "knownIdle" as const, protected: false };

describe("browser warm set", () => {
  it("keeps three warm guests and hibernates idle tabs after ninety seconds", () => {
    expect(DEFAULT_BROWSER_WARM_SOFT_CAP).toBe(3);
    expect(DEFAULT_BROWSER_IDLE_TTL_MS).toBe(90_000);
  });

  it("expires known idle tabs but retains protected, unknown and new tabs", () => {
    const now = 1_000_000;
    expect([...selectWarmBrowserTabIds({ now, softCap: 6, candidates: [
      { ...idle, lastActivityAt: 400_000, runtimeTabId: "expired" },
      { ...idle, lastActivityAt: 400_000, runtimeTabId: "protected", protected: true },
      { ...idle, lastActivityAt: 400_000, runtimeTabId: "unknown", readiness: "unknown" },
      { ...idle, lastActivityAt: 400_000, runtimeTabId: "new", requestedAt: now },
    ] })].sort()).toEqual(["new", "protected", "unknown"]);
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

  it("never hibernates visible, agent-driven, running, recording or busy tabs, however many or however old", () => {
    // The host folds the visible surface, background capture activity, recordings, downloads, media and an open
    // controller (an agent or the person driving it) into `protected`, and a running thread into an unknown readiness
    // (Goat2BrowserHost.tsx); the desktop refuses a tab an agent still holds (AutomationAgentTabSleep.ts).
    const now = 10_000_000;
    const kept = [
      ...["visible", "recording", "downloading", "audible", "controlled"].map((runtimeTabId) => ({ ...idle, runtimeTabId, lastActivityAt: 0, protected: true })),
      { ...idle, runtimeTabId: "running", lastActivityAt: 0, readiness: "unknown" as const },
    ];
    const fresh = [1, 2, 3].map((i) => ({ ...idle, runtimeTabId: `idle${i}`, lastActivityAt: now - i }));
    expect([...selectWarmBrowserTabIds({ now, candidates: [...kept, ...fresh] })].sort()).toEqual(
      ["audible", "controlled", "downloading", "recording", "running", "visible"],
    );
  });

  it("puts an idle agent's tab under the same cap and idle time as any tab", () => {
    // An agent may hold up to 24 tabs (MAX_AGENT_TABS); once idle they are ordinary candidates.
    const now = 1_000_000;
    const agentTabs = Array.from({ length: 24 }, (_, i) => ({ ...idle, runtimeTabId: `agent${String(i).padStart(2, "0")}`, lastActivityAt: now - 60_000 + i }));
    expect([...selectWarmBrowserTabIds({ now, candidates: agentTabs })].sort()).toEqual(["agent21", "agent22", "agent23"]);
    expect(selectWarmBrowserTabIds({ now: now + 31_000, candidates: agentTabs }).size).toBe(0);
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

  it("keeps fewer warm guests for a shorter time while this machine's memory is pressed", () => {
    expect(browserWarmLimits(null)).toEqual({ softCap: 3, idleTtlMs: 90_000 });
    expect(browserWarmLimits("elevated")).toEqual({ softCap: 1, idleTtlMs: 45_000 });
    expect(browserWarmLimits("critical")).toEqual({ softCap: 0, idleTtlMs: 20_000 });
  });

  it("under critical memory hibernates every idle background tab but never a visible, busy, unknown or new one", () => {
    const now = 1_000_000;
    const kept = [
      { ...idle, runtimeTabId: "visible", lastActivityAt: now - 1, protected: true },
      { ...idle, runtimeTabId: "driven", lastActivityAt: 0, protected: true },
      { ...idle, runtimeTabId: "unknown", lastActivityAt: 0, readiness: "unknown" as const },
      { ...idle, runtimeTabId: "new", lastActivityAt: now, requestedAt: now },
    ];
    const background = [1, 2].map((i) => ({ ...idle, runtimeTabId: `idle${i}`, lastActivityAt: now - i }));
    const limits = browserWarmLimits("critical");
    expect([...selectWarmBrowserTabIds({ now, candidates: [...kept, ...background], ...limits })].sort()).toEqual(
      ["driven", "new", "unknown", "visible"],
    );
    // Elevated keeps the one most recent idle tab, and only within its shorter idle time.
    const elevated = browserWarmLimits("elevated");
    expect([...selectWarmBrowserTabIds({ now, candidates: background, ...elevated })]).toEqual(["idle1"]);
    const stale = { ...idle, runtimeTabId: "stale", lastActivityAt: now - 50_000 };
    expect(selectWarmBrowserTabIds({ now, candidates: [stale], ...elevated }).size).toBe(0);
    expect(selectWarmBrowserTabIds({ now, candidates: [stale] }).size).toBe(1);
  });

  it("reads this machine's memory tone from its host status pressure reasons", () => {
    const reason = (signal: string, level: string) => ({ signal, level, message: "" });
    expect(localMemoryTone(null)).toBe(null);
    expect(localMemoryTone({ pressure: { reasons: [reason("cpu", "critical")] } })).toBe(null);
    expect(localMemoryTone({ pressure: { reasons: [reason("memory", "elevated")] } })).toBe("elevated");
    expect(localMemoryTone({ pressure: { reasons: [reason("memory", "elevated"), reason("memory", "critical")] } })).toBe("critical");
    expect(localMemoryTone({ pressure: { reasons: [reason("memory", "ok")] } })).toBe(null);
  });
});
