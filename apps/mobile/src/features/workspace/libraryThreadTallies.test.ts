import type { EnvironmentThreadShell } from "@goat2/client-runtime/state/shell";
import { describe, expect, it } from "vite-plus/test";

import { libraryThreadTallies } from "./libraryThreadTallies";

const shell = (id: string, fields: Partial<Record<"environmentId" | "projectId" | "updatedAt" | "archivedAt" | "deletedAt", string | null>>) =>
  ({ id, environmentId: "home", projectId: "p", updatedAt: "2026-12-18T00:00:00.000Z", archivedAt: null, deletedAt: null, ...fields }) as unknown as EnvironmentThreadShell;

describe("libraryThreadTallies", () => {
  it("counts live threads per project and the newest update per machine in one pass, cached per list", () => {
    const threads = [
      shell("a", {}),
      shell("b", { updatedAt: "2026-12-18T01:00:00.000Z" }),
      shell("c", { archivedAt: "2026-12-18T02:00:00.000Z" }),
      shell("d", { deletedAt: "2026-12-18T02:00:00.000Z" }),
      shell("e", { environmentId: "peer", projectId: "q", updatedAt: "not a date" }),
    ];
    const result = libraryThreadTallies(threads);
    expect(result.activeByProject.get("home:p")).toBe(2);
    expect(result.activeByProject.get("peer:q")).toBe(1);
    expect(result.latestActivity.get("home")).toBe(Date.parse("2026-12-18T01:00:00.000Z"));
    expect(result.latestActivity.has("peer")).toBe(false);
    expect(libraryThreadTallies(threads)).toBe(result);
  });
});
