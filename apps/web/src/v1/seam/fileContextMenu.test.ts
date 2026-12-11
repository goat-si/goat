import { afterEach, describe, expect, it, vi } from "vitest";
import { EnvironmentId } from "@goat2/contracts";
import type { AtomRegistry } from "effect/reactivity";

import { threadKey } from "../../host/threadIdentity";
import { isRemoteThreadKey } from "./editorPreferences";
import {
  buildFileContextMenuItems,
  resolveFileContextMenuAbsolutePath,
  type FileContextMenuCapabilities,
} from "./fileContextMenu.ts";
import {
  loadDesktopAvailableEditors,
  resetDesktopEditorsCacheForTest,
  shellEnvironment,
} from "./state/shell.ts";

const ENV_ID = EnvironmentId.make("goat2-local");
const FAKE_REGISTRY = {} as AtomRegistry.AtomRegistry;

afterEach(() => {
  resetDesktopEditorsCacheForTest();
  delete (globalThis as { window?: unknown }).window;
});

describe("fileContextMenu seam", () => {
  it("builds Open, Reveal in Finder, Open with submenu, and Copy items", () => {
    const capabilities: FileContextMenuCapabilities = {
      revealLabel: "Reveal in Finder",
      canOpenDefault: true,
      editorIds: ["cursor", "vscode", "file-manager"],
    };
    const items = buildFileContextMenuItems({
      hasAbsolutePath: true,
      hasRelativePath: true,
      hasFullPath: true,
      capabilities,
    });

    expect(items.map((item) => item.id)).toEqual([
      "open",
      "reveal-in-folder",
      "open-with",
      "copy-relative",
      "copy-full",
    ]);
    const reveal = items.find((item) => item.id === "reveal-in-folder");
    expect(reveal?.label).toBe("Reveal in Finder");
    const openWith = items.find((item) => item.id === "open-with");
    expect(openWith?.children).toEqual([
      { id: "editor:cursor", label: "Cursor" },
      { id: "editor:vscode", label: "VS Code" },
    ]);
  });

  it("omits shell actions when capabilities or absolute path are absent", () => {
    const items = buildFileContextMenuItems({
      hasAbsolutePath: false,
      hasRelativePath: true,
      hasFullPath: false,
      capabilities: {
        revealLabel: "Reveal in Finder",
        canOpenDefault: true,
        editorIds: ["cursor", "file-manager"],
      },
    });
    expect(items.map((item) => item.id)).toEqual(["copy-relative"]);
  });

  it("resolves absolute paths from workspace and repository roots", () => {
    expect(
      resolveFileContextMenuAbsolutePath({
        environmentId: ENV_ID,
        filePath: "src/app.ts",
        workspaceRoot: "/Users/jun/repo",
      }),
    ).toBe("/Users/jun/repo/src/app.ts");
    expect(
      resolveFileContextMenuAbsolutePath({
        environmentId: ENV_ID,
        filePath: "/Users/jun/repo/README.md",
        workspaceRoot: "/Users/jun/repo",
      }),
    ).toBe("/Users/jun/repo/README.md");
    expect(
      resolveFileContextMenuAbsolutePath({
        environmentId: ENV_ID,
        filePath: "packages/app/src/main.ts",
        workspaceRoot: "/Users/jun/repo/packages/app",
        repositoryRoot: "/Users/jun/repo",
      }),
    ).toBe("/Users/jun/repo/packages/app/src/main.ts");
    expect(
      resolveFileContextMenuAbsolutePath({
        environmentId: ENV_ID,
        filePath: "/outside/secret.txt",
        workspaceRoot: "/Users/jun/repo",
      }),
    ).toBeNull();
  });
});

describe("shellEnvironment.openInEditor seam", () => {
  it("dispatches openInEditor and revealInFinder to window.goat2Desktop", async () => {
    const openInEditor = vi.fn().mockResolvedValue(undefined);
    const revealInFinder = vi.fn().mockResolvedValue(undefined);
    const getAvailableEditors = vi.fn().mockResolvedValue({
      editors: ["cursor", "vscode", "file-manager", "bogus-id"],
      revealKind: "finder",
    });

    (globalThis as { window?: unknown }).window = {
      goat2Desktop: {
        platform: "darwin",
        openInEditor,
        revealInFinder,
        getAvailableEditors,
      },
    };

    const snapshot = await loadDesktopAvailableEditors();
    expect(snapshot).toEqual({
      editors: ["cursor", "vscode", "file-manager"],
      revealKind: "finder",
    });

    const editResult = await shellEnvironment.openInEditor.run(FAKE_REGISTRY, {
      environmentId: ENV_ID,
      input: { cwd: "/repo/src/a.ts:10:2", editor: "cursor", projectRoot: "/repo" },
    });
    expect(editResult._tag).toBe("Success");
    expect(openInEditor).toHaveBeenCalledWith({
      path: "/repo/src/a.ts:10:2",
      editor: "cursor",
      projectRoot: "/repo",
    });

    const revealResult = await shellEnvironment.openInEditor.run(FAKE_REGISTRY, {
      environmentId: ENV_ID,
      input: { cwd: "/repo/src/a.ts", editor: "file-manager", reveal: true },
    });
    expect(revealResult._tag).toBe("Success");
    expect(revealInFinder).toHaveBeenCalledWith("/repo/src/a.ts");
  });

  it("fails cleanly when window.goat2Desktop is unavailable", async () => {
    const result = await shellEnvironment.openInEditor.run(FAKE_REGISTRY, {
      environmentId: ENV_ID,
      input: { cwd: "/repo/src/a.ts", editor: "cursor" },
    });
    expect(result._tag).toBe("Failure");
  });

  it("F-4: identifies remote thread keys so local editor/Finder actions refuse remote paths", () => {
    expect(isRemoteThreadKey(threadKey("thr_1", { nodeId: "node-studio" }))).toBe(true);
    expect(isRemoteThreadKey("thr_local")).toBe(false);
    expect(isRemoteThreadKey(null)).toBe(false);
    expect(isRemoteThreadKey(undefined)).toBe(false);
  });
});
