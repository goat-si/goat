import { describe, expect, it } from "vitest";
import { threadProjectLabel } from "./threadProject.ts";

// Gap G21: the header showed 'fa62fcf4-8c9b-07ac-9cdb-cb9711788d5e' for a thread in the project 'direction-board'.
describe("threadProjectLabel (header breadcrumb project)", () => {
  const id = "fa62fcf4-8c9b-07ac-9cdb-cb9711788d5e";
  const projects = [{ id, title: "direction-board", deletedAt: null }];
  const card = (projectId: string | null, cwd = "/Users/jun/Developer/direction") => ({ projectId, engine: { cwd } });

  it("shows the host project's title, never its id", () => {
    expect(threadProjectLabel(card(id), projects)).toBe("direction-board");
  });
  it("falls back to the folder name only when the host lists no such project", () => {
    expect(threadProjectLabel(card(null), projects)).toBe("direction");
    expect(threadProjectLabel(card(id), [])).toBe("direction");
    expect(threadProjectLabel(card(id), [{ id, title: "direction-board", deletedAt: "2026-11-30T00:00:00Z" }])).toBe("direction");
  });
  it("takes the folder name from a Windows host's path", () => {
    expect(threadProjectLabel(card(null, "C:\\Users\\super\\Developer\\direction"), projects)).toBe("direction");
    expect(threadProjectLabel(card(null, "C:\\Users\\super\\Developer\\direction\\"), projects)).toBe("direction");
  });
});

describe("worktree display", () => {
  const id = "38ad751d-d84f-a82d-eac1-d8c789da2d91";
  it.each([
    "/home/dev/.goat2/worktrees/goat2/" + id,
    "C:\\Users\\dev\\.goat2\\worktrees\\goat2\\" + id + "\\",
    "/home/dev/.goat/desktop-nightly/worktrees/goat2/branch-1234567890abcdef",
    "/home/dev/.t3/worktrees/goat2/lane-feature",
    "/home/dev/.goat2-dev/worktrees/goat2/branch-1234567890abcdef",
  ])("shows the repository for %s without an owning feed", (cwd) => {
    const card = { projectId: id, engine: { cwd } };
    expect(threadProjectLabel(card, [])).toBe("goat2");
    expect(threadProjectLabel(card, [{ id, title: "My project", deletedAt: null }])).toBe("My project");
    expect(card.engine.cwd).toBe(cwd);
  });

  it("rejects a generated title even when the main checkout differs", () => {
    const leaf = "branch-1234567890abcdef";
    const cwd = "/home/dev/.goat2/worktrees/slug/" + leaf;
    const card = { projectId: id, engine: { cwd }, checkout: { mainRoot: "/src/goat2" } };
    expect(threadProjectLabel(card, [{ id, title: leaf, deletedAt: null }])).toBe("goat2");
    expect(threadProjectLabel({ projectId: null, engine: { cwd: "/src/worktrees/repo/feature" } }, [])).toBe("feature");
  });

  it("uses the owning feed, checkout or workspace metadata for arbitrary linked paths", () => {
    const card = { projectId: id, machine: { nodeId: "linked", name: "peer" }, engine: { cwd: "/scratch/" + id } };
    expect(threadProjectLabel({ ...card, workspace: { root: "/src/goat2" } }, [])).toBe("goat2");
    expect(threadProjectLabel({ ...card, checkout: { mainRoot: "D:\\src\\goat2" } }, [])).toBe("goat2");
    expect(threadProjectLabel(card, [{ id, title: "Peer project", deletedAt: null }])).toBe("Peer project");
    expect(threadProjectLabel({ ...card, repositoryKey: "github.com/org/goat2" }, [])).toBe("goat2");
  });
});
