import { expect, it } from "vitest";
import { noteIdleReclaimCandidate } from "../lib/idleMemoryReclaim.ts";
import type { Goat2SidebarCard } from "./cardShell.ts";
import { projectOf, pruneProjectCache } from "./sidebarProjectCache.ts";

it("drops projects after their cards disappear", () => {
  const card = { id: "cache-test", engine: { cwd: "/cache-test" }, updatedAt: "2026-12-18T00:00:00Z", projectId: null } as unknown as Goat2SidebarCard;
  const before = projectOf(card, "cache-test", "/cache-test");
  expect(projectOf(card, "cache-test", "/cache-test")).toBe(before);
  pruneProjectCache({}, "No project", () => "/cache-test");
  expect(projectOf(card, "cache-test", "/cache-test")).not.toBe(before);
});

it("drops every project when the window hides or memory runs low", () => {
  const card = { id: "reclaim", engine: { cwd: "/reclaim" }, updatedAt: "2026-12-18T00:00:00Z", projectId: null } as unknown as Goat2SidebarCard;
  for (const reason of ["window-hidden", "memory-watchdog"] as const) {
    const before = projectOf(card, "reclaim", "/reclaim");
    noteIdleReclaimCandidate("thread-switch");
    expect(projectOf(card, "reclaim", "/reclaim")).toBe(before);
    noteIdleReclaimCandidate(reason);
    expect(projectOf(card, "reclaim", "/reclaim")).not.toBe(before);
    expect(projectOf(card, "reclaim", "/reclaim")).toEqual(before);
  }
});

it("skips enumerating cards when projectCache is already empty", () => {
  noteIdleReclaimCandidate("memory-watchdog");
  let enumerations = 0;
  const watched = new Proxy({} as Record<string, Goat2SidebarCard>, {
    ownKeys(target) { enumerations += 1; return Reflect.ownKeys(target); },
  });
  pruneProjectCache(watched, "No project", (c) => c.engine.cwd);
  expect(enumerations).toBe(0);
});
