// Settings › Archived threads grouping (P5-T menu review r2 P2): a group is a project or a full folder, labelled with
// the host project's title.
import { describe, expect, it } from "vitest";
import type { ThreadCard } from "../host/wire.ts";
import { archivedGroups } from "./ArchivedThreadsPage.tsx";

const card = (id: string, archivedAt: string | null, over: { projectId?: string | null; cwd?: string; kind?: string } = {}) =>
  ({ id, kind: over.kind ?? "user", title: id, projectId: over.projectId ?? null, archivedAt, engine: { cwd: over.cwd ?? "/w/app" } }) as unknown as ThreadCard;

describe("archivedGroups", () => {
  it("keeps same-named folders apart, names projects by their title, newest archive first, no bots or live threads", () => {
    const cards = Object.fromEntries([
      card("a", "2026-11-30T01:00:00Z", { cwd: "/one/app" }),
      card("b", "2026-11-30T03:00:00Z", { cwd: "/two/app" }),
      card("c", "2026-11-30T02:00:00Z", { projectId: "p1" }),
      card("d", "2026-11-30T04:00:00Z", { projectId: "p1" }),
      card("live", null),
      card("bot", "2026-11-30T05:00:00Z", { kind: "bot" }),
    ].map((c) => [c.id, c]));
    const groups = archivedGroups(cards, new Map([["p1", "Web dashboard"]]));
    expect(groups.map((g) => [g.key, g.label, g.threads.map((c) => c.id)])).toEqual([
      ["project:p1", "Web dashboard", ["d", "c"]],
      ["folder:/two/app", "app", ["b"]],
      ["folder:/one/app", "app", ["a"]],
    ]);
  });

  it("keeps the archive key while an unloaded project falls back to its repository", () => {
    const projectId = "38ad751d-d84f-a82d-eac1-d8c789da2d91";
    const cwd = "/home/dev/.t3/worktrees/goat2/" + projectId;
    expect(archivedGroups({ w: card("w", "2026-12-15", { projectId, cwd }) }))
      .toMatchObject([{ key: "project:" + projectId, label: "goat2" }]);
  });

  it("labels a Windows host's folder by its last segment", () => {
    const cwd = "C:\\Users\\super\\Developer\\app";
    const groups = archivedGroups({ w: card("w", "2026-11-30T01:00:00Z", { cwd }) }, new Map());
    expect(groups.map((g) => [g.key, g.label])).toEqual([["folder:" + cwd, "app"]]);
  });
});
