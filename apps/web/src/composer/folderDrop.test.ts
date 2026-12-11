import { afterEach, describe, expect, it, vi } from "vitest";
import { addComposerFolders, droppedFolderChip } from "./folderDrop.ts";
import { toastManager } from "../components/ui/toast";

afterEach(() => vi.unstubAllGlobals());

describe("droppedFolderChip", () => {
  const folder = new File([], "folder");

  it("rejects ephemeral folders", () => {
    vi.stubGlobal("window", { goat2Desktop: { getPathForFile: () => "/var/folders/ab/cd/T/TemporaryItems/NSIRD_x/folder" } });
    expect(droppedFolderChip(folder)).toBeNull();
  });

  it("keeps network-share folders as directory mentions", () => {
    vi.stubGlobal("window", { goat2Desktop: { getPathForFile: () => "\\\\server\\share\\folder" } });
    expect((droppedFolderChip(folder) as { attrs: { path: string } } | null)?.attrs.path).toBe("\\\\server\\share\\folder");
  });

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

it("inserts a folder chip at the end of the editor", () => {
  vi.stubGlobal("window", { goat2Desktop: { getPathForFile: () => "/work/folder" } });
  const editor = { focusAtEnd: vi.fn(), insertChips: vi.fn() };
  addComposerFolders({ folders: [new File([], "folder")], editor, remote: false });
  expect(editor.focusAtEnd).toHaveBeenCalledOnce();
  expect(editor.insertChips).toHaveBeenCalledOnce();
});

it("reports remote, missing path, and busy editor errors", () => {
  const toast = vi.spyOn(toastManager, "add").mockImplementation(() => "test");
  const folder = new File([], "folder");
  addComposerFolders({ folders: [folder], editor: null, remote: true });
  expect(toast).toHaveBeenLastCalledWith(expect.objectContaining({ title: "Folders can only be referenced on a server running on this computer" }));
  vi.stubGlobal("window", {});
  addComposerFolders({ folders: [folder], editor: null });
  expect(toast).toHaveBeenLastCalledWith(expect.objectContaining({ title: `Couldn't get the path of "folder"` }));
  vi.stubGlobal("window", { goat2Desktop: { getPathForFile: () => "/repo/folder" } });
  addComposerFolders({ folders: [folder], editor: null });
  expect(toast).toHaveBeenLastCalledWith(expect.objectContaining({ title: "Unable to add folder" }));
  toast.mockRestore();
});

it("explains why a temporary folder cannot be added", () => {
  const toast = vi.spyOn(toastManager, "add").mockImplementation(() => "test");
  vi.stubGlobal("window", { goat2Desktop: { getPathForFile: () => "/var/folders/ab/cd/T/TemporaryItems/NSIRD_x/folder" } });
  const editor = { focusAtEnd: vi.fn(), insertChips: vi.fn() };
  addComposerFolders({ folders: [new File([], "folder")], editor });
  expect(editor.insertChips).not.toHaveBeenCalled();
  expect(toast).toHaveBeenCalledWith(expect.objectContaining({ description: "This temporary folder will disappear. Choose a permanent folder instead." }));
  toast.mockRestore();
});
