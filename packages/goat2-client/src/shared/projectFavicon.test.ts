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
const file = (path: string): ProjectLogoEntry => ({ path, kind: "file" });
const dir = (path: string): ProjectLogoEntry => ({ path, kind: "directory" });

describe("findProjectLogoPath", () => {
  it("prefers a root favicon.svg over png, ico and logo files, with one listing", async () => {
    const ws = workspace({ "": [file("logo.svg"), file("favicon.ico"), file("favicon.png"), file("favicon.svg"), dir("public")] });
    expect(await findProjectLogoPath(ws.list)).toBe("favicon.svg");
    expect(ws.listed).toEqual([""]);
  });

  it("falls back to logo.svg, then icon.svg at the root", async () => {
    expect(await findProjectLogoPath(workspace({ "": [file("icon.svg"), file("logo.svg")] }).list)).toBe("logo.svg");
    expect(await findProjectLogoPath(workspace({ "": [file("icon.svg"), file("README.md")] }).list)).toBe("icon.svg");
  });

  it("checks public/, then apps/*/public/, then assets/, listing only folders the root shows", async () => {
    const ws = workspace({
      "": [dir("apps"), dir("assets"), file("README.md")],
      apps: [dir("apps/web"), dir("apps/docs"), file("apps/README.md")],
      "apps/web/public": [file("apps/web/public/favicon.png")],
      assets: [file("assets/icon.svg")],
    });
    // apps sorted by name: docs (no public folder) then web.
    expect(await findProjectLogoPath(ws.list)).toBe("apps/web/public/favicon.png");
    expect(ws.listed).toEqual(["", "apps", "apps/docs/public", "apps/web/public"]);
    const assetsOnly = workspace({ "": [dir("assets")], assets: [file("assets/logo.png"), file("assets/icon.svg")] });
    expect(await findProjectLogoPath(assetsOnly.list)).toBe("assets/icon.svg");
    const publicFirst = workspace({ "": [dir("public"), dir("assets")], public: [file("public/favicon.ico")], assets: [file("assets/icon.svg")] });
    expect(await findProjectLogoPath(publicFirst.list)).toBe("public/favicon.ico");
  });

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
