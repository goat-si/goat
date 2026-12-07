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
