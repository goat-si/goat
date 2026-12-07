import { describe, expect, it } from "vitest";
import { selectWarmBrowserTabIds } from "./browserWarmSet";

describe("browser warm set", () => {
  it("expires known idle tabs but retains protected, unknown, new and agent tabs", () => {
    const now = 1_000_000;
    const idle = { requestVersion: 1, requestedAt: 0, lastActivityAt: 400_000, readiness: "knownIdle" as const, agentOwned: false, protected: false };
    expect([...selectWarmBrowserTabIds({ now, candidates: [
      { ...idle, runtimeTabId: "expired" },
      { ...idle, runtimeTabId: "protected", protected: true },
      { ...idle, runtimeTabId: "unknown", readiness: "unknown" },
      { ...idle, runtimeTabId: "agent", agentOwned: true },
      { ...idle, runtimeTabId: "new", requestedAt: now },
    ] })].sort()).toEqual(["agent", "new", "protected", "unknown"]);
  });

  it("keeps the six most recent eligible tabs with stable id tie breaking", () => {
    const candidates = Array.from({ length: 30 }, (_, i) => ({
      runtimeTabId: String(i).padStart(2, "0"), requestVersion: 1, requestedAt: 0,
      lastActivityAt: 900_000 + Math.floor(i / 2), readiness: "knownIdle" as const,
      agentOwned: false, protected: false,
    }));
    expect([...selectWarmBrowserTabIds({ now: 1_000_000, candidates })].sort()).toEqual([
      "24", "25", "26", "27", "28", "29",
    ]);
  });

  it("expires idle tabs at four minutes", () => {
    const candidate = { runtimeTabId: "tab", requestVersion: 1, requestedAt: 0, lastActivityAt: 760_000, readiness: "knownIdle" as const, agentOwned: false, protected: false };
    expect(selectWarmBrowserTabIds({ now: 1_000_000, candidates: [candidate] }).size).toBe(0);
    expect(selectWarmBrowserTabIds({ now: 999_999, candidates: [candidate] }).size).toBe(1);
  });

  it("lets always-kept tabs take warm slots first and fills the rest with the most recent idle tabs", () => {
    const idle = { requestVersion: 1, requestedAt: 0, readiness: "knownIdle" as const, agentOwned: false, protected: false };
    const candidates = [
      ...["p1", "p2", "p3"].map((runtimeTabId) => ({ ...idle, runtimeTabId, lastActivityAt: 0, protected: true })),
      { ...idle, runtimeTabId: "agent", lastActivityAt: 0, agentOwned: true },
      ...[1, 2, 3, 4].map((i) => ({ ...idle, runtimeTabId: `idle${i}`, lastActivityAt: 900_000 + i })),
    ];
    expect([...selectWarmBrowserTabIds({ now: 1_000_000, candidates })].sort()).toEqual(["agent", "idle3", "idle4", "p1", "p2", "p3"]);
  });
});
