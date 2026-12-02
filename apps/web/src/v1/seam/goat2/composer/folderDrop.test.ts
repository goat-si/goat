import { afterEach, describe, expect, it, vi } from "vitest";
import { droppedFolderChip } from "./folderDrop.ts";

afterEach(() => vi.unstubAllGlobals());

describe("droppedFolderChip", () => {
  const folder = new File([], "folder");

  it("uses the native path to construct a directory mention", () => {
    vi.stubGlobal("window", { goat2Desktop: { getPathForFile: () => "/work/My folder" } });
    expect(droppedFolderChip(folder)).toEqual({
      type: "composer-mention",
      attrs: { path: "/work/My folder", pathKind: "directory", label: "My folder", source: "[My folder](/work/My%20folder)" },
    });
  });

  it("does not guess a path when the bridge is missing, empty, or throws", () => {
    for (const bridge of [undefined, { getPathForFile: () => "" }, { getPathForFile: () => { throw new Error("unavailable"); } }]) {
      vi.stubGlobal("window", { goat2Desktop: bridge });
      expect(droppedFolderChip(folder)).toBeNull();
    }
  });
});
