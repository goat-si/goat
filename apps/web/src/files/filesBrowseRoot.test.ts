// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, describe, expect, it } from "vitest";
import {
  browseMachineKey,
  browsePathsEqual,
  folderDisplayName,
  hasParentDirSegment,
  isPathInsideBrowseRoot,
  joinSubdirRelativePath,
  normalizeBrowseRootPath,
  parentDirectoryOf,
  readRecentBrowseRoots,
  recordRecentBrowseRoot,
  relativeSubdirWithinWorkspace,
  stripSelectedPathForRoot,
  usePersistedFilesSurfaceSelection,
} from "./filesBrowseRoot";

describe("filesBrowseRoot path normalization and containment", () => {
  it("normalizes valid POSIX, Windows, UNC, and home paths while rejecting traversal and control chars", () => {
    expect(normalizeBrowseRootPath("/Users/jun/projects/")).toBe("/Users/jun/projects");
    expect(normalizeBrowseRootPath("/Users/jun/./projects/.")).toBe("/Users/jun/projects");
    expect(normalizeBrowseRootPath("/")).toBe("/");
    expect(normalizeBrowseRootPath("~")).toBe("~");
    expect(normalizeBrowseRootPath("~/")).toBe("~");
    expect(normalizeBrowseRootPath("~/Documents/./notes/")).toBe("~/Documents/notes");
    expect(normalizeBrowseRootPath("c:\\Users\\jun\\repo\\")).toBe("C:\\Users\\jun\\repo");
    expect(normalizeBrowseRootPath("c:\\")).toBe("C:\\");
    expect(normalizeBrowseRootPath("\\\\server\\share\\docs\\")).toBe("\\\\server\\share\\docs");

    // Reject relative paths, traversal, control characters, and bare UNC server.
    for (const bad of [
      "",
      "   ",
      "relative/dir",
      "./sub",
      "/a/../b",
      "/a/b/..",
      "~/../secret",
      "C:\\Users\\..\\Windows",
      "C:\\Users\\.. \\Windows",
      "C:\\Users\\..:$DATA\\Windows",
      "/Users/jun\0/repo",
      "//double-slash",
      "\\\\server-only",
    ]) {
      expect(normalizeBrowseRootPath(bad), bad).toBeNull();
    }
  });

  it("detects parent-dir segments across POSIX and Windows spellings", () => {
    expect(hasParentDirSegment("a/../b")).toBe(true);
    expect(hasParentDirSegment("..")).toBe(true);
    expect(hasParentDirSegment("a\\.. \\b")).toBe(true);
    expect(hasParentDirSegment("a\\..:$DATA\\b")).toBe(true);
    expect(hasParentDirSegment("a/.../file.ts")).toBe(false);
    expect(hasParentDirSegment("a/..hidden/file.ts")).toBe(false);
    expect(hasParentDirSegment("a/foo..bar/file.ts")).toBe(false);
  });

  it("computes parent directories safely and stops at filesystem roots", () => {
    expect(parentDirectoryOf("/Users/jun/projects")).toBe("/Users/jun");
    expect(parentDirectoryOf("/Users")).toBe("/");
    expect(parentDirectoryOf("/")).toBeNull();
    expect(parentDirectoryOf("~/projects/app")).toBe("~/projects");
    expect(parentDirectoryOf("~/projects")).toBe("~");
    expect(parentDirectoryOf("~")).toBeNull();
    expect(parentDirectoryOf("C:\\Users\\jun")).toBe("C:\\Users");
    expect(parentDirectoryOf("C:\\Users")).toBe("C:\\");
    expect(parentDirectoryOf("C:\\")).toBeNull();
    expect(parentDirectoryOf("\\\\server\\share\\docs")).toBe("\\\\server\\share");
    expect(parentDirectoryOf("\\\\server\\share")).toBeNull();
  });

  it("classifies default root, workspace subdirs, and external roots", () => {
    expect(relativeSubdirWithinWorkspace("/repo", "/repo/")).toBe("");
    expect(relativeSubdirWithinWorkspace("/repo", "/repo/apps/web")).toBe("apps/web");
    expect(relativeSubdirWithinWorkspace("/repo", "/repo-other")).toBeNull();
    expect(relativeSubdirWithinWorkspace("/repo", "/other")).toBeNull();
    expect(relativeSubdirWithinWorkspace("C:\\Repo", "c:\\repo\\Packages\\Web")).toBe("Packages/Web");
    expect(browsePathsEqual("C:\\Repo\\", "c:/repo")).toBe(true);
    expect(folderDisplayName("/Users/jun/app")).toBe("app");
    expect(folderDisplayName("/")).toBe("/");
    expect(folderDisplayName("~")).toBe("~");
    expect(folderDisplayName("C:\\")).toBe("C:\\");
  });

  it("maps selected paths cleanly across default, subdir, and external modes", () => {
    expect(stripSelectedPathForRoot("src/index.ts", "/repo", "")).toBe("src/index.ts");
    expect(stripSelectedPathForRoot("/other/file.ts", "/repo", "")).toBeNull();

    expect(stripSelectedPathForRoot("apps/web/src/App.tsx", "/repo/apps/web", "apps/web")).toBe("src/App.tsx");
    expect(stripSelectedPathForRoot("packages/core/a.ts", "/repo/apps/web", "apps/web")).toBeNull();
    expect(isPathInsideBrowseRoot("apps/web/src/App.tsx", "/repo/apps/web", "apps/web")).toBe(true);
    expect(isPathInsideBrowseRoot("README.md", "/repo/apps/web", "apps/web")).toBe(false);

    expect(stripSelectedPathForRoot("/other/docs/guide.md", "/other", null)).toBe("docs/guide.md");
    expect(stripSelectedPathForRoot("/elsewhere/guide.md", "/other", null)).toBeNull();
    expect(stripSelectedPathForRoot("/other-project/guide.md", "/other", null)).toBeNull();

    expect(joinSubdirRelativePath("apps/web", "src/App.tsx")).toBe("apps/web/src/App.tsx");
    expect(joinSubdirRelativePath("apps/web", "../secret.txt")).toBeNull();
  });
});

describe("filesBrowseRoot per-machine recent isolation", () => {
  const storage = new Map<string, string>();
  beforeEach(() => {
    storage.clear();
    Object.defineProperty(globalThis, "localStorage", {
      configurable: true,
      value: {
        getItem: (key: string) => storage.get(key) ?? null,
        setItem: (key: string, value: string) => {
          storage.set(key, value);
        },
        removeItem: (key: string) => {
          storage.delete(key);
        },
        clear: () => {
          storage.clear();
        },
      },
    });
  });

  it("isolates recent custom roots between local and remote machines", () => {
    const localKey = browseMachineKey(null);
    const remoteKey = browseMachineKey("node-macmini");
    recordRecentBrowseRoot(localKey, "/Users/jun/local-docs");
    recordRecentBrowseRoot(remoteKey, "/home/dev/remote-docs");

    expect(readRecentBrowseRoots(localKey)).toEqual(["/Users/jun/local-docs"]);
    expect(readRecentBrowseRoots(remoteKey)).toEqual(["/home/dev/remote-docs"]);
  });
});

describe("usePersistedFilesSurfaceSelection per-surface and per-client isolation", () => {
  it("persists selection across remounts, isolates surfaces and HostClients, and respects reveal IDs", () => {
    (globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
    const container = document.createElement("div");
    document.body.appendChild(container);
    const clientA = { id: "a" };
    const clientB = { id: "b" };
    let latest!: ReturnType<typeof usePersistedFilesSurfaceSelection>;
    function Harness(props: Parameters<typeof usePersistedFilesSurfaceSelection>[0]) {
      latest = usePersistedFilesSurfaceSelection(props);
      return null;
    }
    const base = { isCustomRoot: false, activeRoot: "/repo", subRel: "" };
    let root = createRoot(container);
    const render = (props: Parameters<typeof usePersistedFilesSurfaceSelection>[0]) =>
      act(() => root.render(createElement(Harness, props)));

    render({ ...base, client: clientA, rootScopeKey: "tab-1", initialPath: null, initialLine: null, initialRevealId: undefined });
    expect(latest.selected).toBeNull();
    act(() => latest.updateSelected({ path: "src/b.ts", line: null, revealId: 1 }));
    expect(latest.selected?.path).toBe("src/b.ts");

    act(() => root.unmount());
    root = createRoot(container);
    render({ ...base, client: clientA, rootScopeKey: "tab-1", initialPath: null, initialLine: null, initialRevealId: undefined });
    expect(latest.selected?.path).toBe("src/b.ts");

    render({ ...base, client: clientA, rootScopeKey: "tab-2", initialPath: null, initialLine: null, initialRevealId: undefined });
    expect(latest.selected).toBeNull();
    render({ ...base, client: clientB, rootScopeKey: "tab-1", initialPath: null, initialLine: null, initialRevealId: undefined });
    expect(latest.selected).toBeNull();

    render({ ...base, client: clientA, rootScopeKey: "link-tab", initialPath: "src/a.ts", initialLine: 12, initialRevealId: 1 });
    expect(latest.selected?.path).toBe("src/a.ts");
    act(() => latest.updateSelected({ path: "src/b.ts", line: null, revealId: 2 }));
    act(() => root.unmount());
    root = createRoot(container);
    render({ ...base, client: clientA, rootScopeKey: "link-tab", initialPath: "src/a.ts", initialLine: 12, initialRevealId: 1 });
    expect(latest.selected?.path).toBe("src/b.ts");

    render({ ...base, client: clientA, rootScopeKey: "link-tab", initialPath: "src/a.ts", initialLine: 25, initialRevealId: 2 });
    expect(latest.selected?.path).toBe("src/a.ts");

    act(() => root.unmount());
    container.remove();
  });
});
