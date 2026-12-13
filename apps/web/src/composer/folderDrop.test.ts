import { afterEach, describe, expect, it, vi } from "vitest";
import {
  addComposerFolders,
  droppedFolderChip,
  notifyDirectPathPassthrough,
  splitDroppedComposerFiles,
} from "./folderDrop.ts";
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

function fakeSizedFile(name: string, type: string, sizeBytes: number): File {
  const file = new File(["x"], name, { type });
  Object.defineProperty(file, "size", { value: sizeBytes });
  return file;
}

describe("splitDroppedComposerFiles direct-path passthrough", () => {
  const FIFTY_ONE_MIB = 51 * 1024 * 1024;

  it("routes oversized local non-image files to passthroughChips in both drop and picker modes", () => {
    const bigArchive = fakeSizedFile("dataset.tar.gz", "application/gzip", FIFTY_ONE_MIB);
    const smallInWs = fakeSizedFile("notes.md", "text/markdown", 1024);

    const dropped = splitDroppedComposerFiles({
      files: [bigArchive, smallInWs],
      workspaceCwd: "/work/repo",
      remote: false,
      mode: "drop",
      resolveFilePath: (f) => (f === bigArchive ? "/Volumes/data/dataset.tar.gz" : "/work/repo/notes.md"),
    });
    expect(dropped.passthroughChips).toHaveLength(1);
    const ptChip = dropped.passthroughChips[0];
    expect(ptChip?.type === "composer-mention" ? ptChip.attrs.path : null).toBe("/Volumes/data/dataset.tar.gz");
    expect(dropped.workspaceChips).toHaveLength(1);
    const wsChip = dropped.workspaceChips[0];
    expect(wsChip?.type === "composer-mention" ? wsChip.attrs.path : null).toBe("notes.md");
    expect(dropped.uploadFiles).toEqual([]);

    const picked = splitDroppedComposerFiles({
      files: [bigArchive, smallInWs],
      workspaceCwd: "/work/repo",
      remote: false,
      mode: "picker",
      resolveFilePath: (f) => (f === bigArchive ? "/Volumes/data/dataset.tar.gz" : "/work/repo/notes.md"),
    });
    expect(picked.passthroughChips).toHaveLength(1);
    expect(picked.workspaceChips).toEqual([]);
    expect(picked.uploadFiles).toEqual([smallInWs]);
  });

  it("keeps compressible raster images, remote threads, and sensitive oversized paths off passthrough", () => {
    const bigPng = fakeSizedFile("photo.png", "image/png", FIFTY_ONE_MIB);
    const bigSecret = fakeSizedFile("id_rsa", "application/octet-stream", FIFTY_ONE_MIB);
    const bigData = fakeSizedFile("dump.parquet", "application/octet-stream", FIFTY_ONE_MIB);

    const local = splitDroppedComposerFiles({
      files: [bigPng, bigSecret],
      workspaceCwd: "/work/repo",
      remote: false,
      mode: "drop",
      resolveFilePath: (f) => (f === bigPng ? "/Users/alice/photo.png" : "/Users/alice/.ssh/id_rsa"),
    });
    expect(local.passthroughChips).toEqual([]);
    expect(local.uploadFiles).toEqual([bigPng, bigSecret]);

    const remote = splitDroppedComposerFiles({
      files: [bigData],
      workspaceCwd: "/work/repo",
      remote: true,
      mode: "drop",
      resolveFilePath: () => "/Volumes/data/dump.parquet",
    });
    expect(remote.passthroughChips).toEqual([]);
    expect(remote.uploadFiles).toEqual([bigData]);
  });

  it("emits an informational toast when large files use direct-path passthrough", () => {
    const toast = vi.spyOn(toastManager, "add").mockImplementation(() => "test");
    notifyDirectPathPassthrough(1);
    expect(toast).toHaveBeenCalledWith(expect.objectContaining({ type: "info" }));
    notifyDirectPathPassthrough(3);
    expect(toast).toHaveBeenCalledTimes(2);
    toast.mockRestore();
  });
});
