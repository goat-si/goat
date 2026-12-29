import { describe, expect, it } from "vitest";

import { findProjectLogoPath, PROJECT_LOGO_MAX_APPS, type ProjectLogoEntry } from "./projectFavicon.ts";

/** A fake workspace: folder path -> its children (paths relative to the root, as workspace_list_entries answers). */
function workspace(tree: Record<string, ReadonlyArray<ProjectLogoEntry>>) {
  const listed: string[] = [];
  const list = async (dir: string) => {
    listed.push(dir);
    return tree[dir] ?? null;
  };
  return { list, listed };
}
const dir = (path: string): ProjectLogoEntry => ({ path, kind: "directory" });

describe("findProjectLogoPath", () => {
  it("is bounded: at most PROJECT_LOGO_MAX_APPS app folders, never a nested search", async () => {
    const apps = Array.from({ length: 20 }, (_, index) => dir(`apps/a${String(index).padStart(2, "0")}`));
    const ws = workspace({ "": [dir("apps")], apps });
    expect(await findProjectLogoPath(ws.list)).toBeNull();
    expect(ws.listed.length).toBe(2 + PROJECT_LOGO_MAX_APPS);
  });

  it("ignores folders named like a logo and returns null for a missing workspace", async () => {
    expect(await findProjectLogoPath(workspace({ "": [dir("favicon.svg")] }).list)).toBeNull();
    expect(await findProjectLogoPath(workspace({}).list)).toBeNull();
  });
});
