import { expect, it } from "vitest";
import type { Goat2SidebarCard } from "./cardShell.ts";
import { projectOf, pruneProjectCache } from "./sidebarProjectCache.ts";

it("drops projects after their cards disappear", () => {
  const card = { id: "cache-test", engine: { cwd: "/cache-test" }, updatedAt: "2026-12-18T00:00:00Z", projectId: null } as unknown as Goat2SidebarCard;
  const before = projectOf(card, "cache-test", "/cache-test");
  expect(projectOf(card, "cache-test", "/cache-test")).toBe(before);
  pruneProjectCache({}, "No project", () => "/cache-test");
  expect(projectOf(card, "cache-test", "/cache-test")).not.toBe(before);
});
