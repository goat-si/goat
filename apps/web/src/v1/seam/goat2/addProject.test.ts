import { describe, expect, it } from "vitest";
import type { Project, ThreadCard } from "@goat2/contracts-rs";
import { addProject, latestOpenThreadOf, type AddProjectDeps } from "./addProject.ts";

const project = (id: string): Project => ({ id, title: id, workspaceRoot: "/w/" + id, defaultModelSelection: null, scripts: [], createdAt: "2026-11-28T00:00:00Z", updatedAt: "2026-11-28T00:00:00Z", deletedAt: null }) as unknown as Project;
const card = (id: string, projectId: string, updatedAt: string, more: Partial<ThreadCard> = {}): ThreadCard =>
  ({ id, kind: "user", projectId, parent: null, archivedAt: null, updatedAt, ...more }) as unknown as ThreadCard;

function run(over: Partial<AddProjectDeps>, cards: Record<string, ThreadCard> = {}) {
  const calls: unknown[][] = [];
  const deps: AddProjectDeps = {
    pickFolder: async () => "/w/app",
    openProjectFolder: async (root) => { calls.push(["open", root]); return { project: project("app"), created: true }; },
    cards: () => cards,
    openThread: (id) => calls.push(["thread", id]),
    newThreadIn: (p) => calls.push(["new", p.id]),
    toastError: (title, description) => calls.push(["toast", title, description]),
    ...over,
  };
  return addProject(deps).then(() => calls);
}

describe("addProject (v1 CommandPalette.tsx:1870-1975 over open_project_folder)", () => {
  it("a new folder becomes a project and a new thread opens in it", async () => {
    expect(await run({})).toEqual([["open", "/w/app"], ["new", "app"]]);
  });
  it("an existing project opens its newest thread that is neither settled nor snoozed (v1 topLevelThreadCandidates)", async () => {
    const existing = { openProjectFolder: async () => ({ project: project("app"), created: false }) };
    const cards = { a: card("a", "app", "2026-11-28T01:00:00Z"), b: card("b", "app", "2026-11-28T02:00:00Z"), c: card("c", "other", "2026-11-28T03:00:00Z") };
    expect(await run(existing, cards)).toEqual([["thread", "b"]]);
    // A newer settled or snoozed thread is skipped; the older open one opens (review P2).
    expect(await run(existing, { ...cards, b: card("b", "app", "2026-11-28T02:00:00Z", { settledOverride: "settled" }) })).toEqual([["thread", "a"]]);
    expect(await run(existing, { ...cards, b: card("b", "app", "2026-11-28T02:00:00Z", { snoozedUntil: "2999-01-01T00:00:00Z" }) })).toEqual([["thread", "a"]]);
    // Every thread settled: a new thread.
    const settled = { settledOverride: "settled" } as Partial<ThreadCard>;
    expect(await run(existing, { a: card("a", "app", "2026-11-28T01:00:00Z", settled), b: card("b", "app", "2026-11-28T02:00:00Z", settled) })).toEqual([["new", "app"]]);
  });
  it("side chats, children and archived threads are never the project's latest thread", () => {
    const cards = {
      side: card("side", "app", "2026-11-28T05:00:00Z", { sideChatOf: "main" } as Partial<ThreadCard>),
      child: card("child", "app", "2026-11-28T04:00:00Z", { parent: { threadId: "main", byItemId: "x" } } as Partial<ThreadCard>),
      old: card("old", "app", "2026-11-28T03:00:00Z", { archivedAt: "2026-11-28T03:30:00Z" }),
      main: card("main", "app", "2026-11-28T01:00:00Z"),
    };
    expect(latestOpenThreadOf(cards, "app")?.id).toBe("main");
  });
  it("a cancelled picker sends nothing; no desktop picker and a host refusal show v1's toast", async () => {
    expect(await run({ pickFolder: async () => null })).toEqual([]);
    const missingPickerCalls = await run({ pickFolder: undefined });
    expect(missingPickerCalls[0]?.[1]).toBe("Failed to add project");
    expect(missingPickerCalls[0]?.[2]).toBe(
      "Choosing a folder needs the GOAT app. Typing a folder path comes with a later update.",
    );
    expect(await run({ openProjectFolder: async () => ({ error: "Projects are not available yet." }) })).toEqual([["toast", "Failed to add project", "Projects are not available yet."]]);
    // The host refuses projects: the reason shows before any folder dialog (review P3-3).
    let picked = false;
    expect(await run({ projectsUnavailable: () => "the projects module is not on this host yet", pickFolder: async () => { picked = true; return "/w/app"; } })).toEqual([["toast", "Failed to add project", "Projects are not available yet: the projects module is not on this host yet"]]);
    expect(picked).toBe(false);
  });
});

