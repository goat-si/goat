import { describe, expect, it } from "vite-plus/test";
import * as sharedPath from "@goat2/client/path";

import {
  fileBreadcrumbs,
  fileRoutePathSegments,
  isAudioPreviewFile,
  isAbsolutePath,
  isMarkdownPreviewFile,
  needsWorkspaceFileContents,
  resolveFileLinkPath,
  resolveMarkdownFileLinkPath,
  resolveWorkspaceFilePath,
  resolveWorkspaceRelativeFilePath,
} from "./filePath";

describe("fileBreadcrumbs", () => {
  it.each([
    ["/Users/u/docs/doc.md", ["/Users", "/Users/u", "/Users/u/docs", "/Users/u/docs/doc.md"]],
    ["C:/Users/u/doc.md", ["C:/", "C:/Users", "C:/Users/u", "C:/Users/u/doc.md"]],
    ["C:\\Users\\u\\doc.md", ["C:\\", "C:\\Users", "C:\\Users\\u", "C:\\Users\\u\\doc.md"]],
    ["docs/doc.md", ["docs", "docs/doc.md"]],
  ])("preserves roots in %s", (path, paths) => {
    const crumbs = fileBreadcrumbs("Project", path);
    expect(crumbs.slice(1).map((crumb) => crumb.path)).toEqual(paths);
    expect(crumbs.at(-1)?.kind).toBe("file");
  });
});

describe("absolute path classification", () => {
  it("is @goat2/client's rule, not a phone copy", () => {
    expect(isAbsolutePath).toBe(sharedPath.isAbsolutePath);
  });
});

describe("resolveFileLinkPath", () => {
  it.each([
    ["/home/maria/project", "~/.agents/AGENTS.md", "/home/maria/.agents/AGENTS.md"],
    ["/Users/maria/project", "~/notes.md", "/Users/maria/notes.md"],
    ["C:\\Users\\maria\\project", "~\\.agents\\AGENTS.md", "C:\\Users\\maria\\.agents\\AGENTS.md"],
  ])("expands a home link from %s", (cwd, path, expected) => {
    expect(resolveFileLinkPath(cwd, path)).toBe(expected);
    expect(fileRoutePathSegments(expected).join("/")).toBe(expected);
  });

  it("preserves unresolved home paths for host expansion without prefixing workspace root", () => {
    expect(resolveFileLinkPath("/repo", "~/notes.md")).toBe("~/notes.md");
    expect(resolveFileLinkPath(null, "~/notes.md")).toBe("~/notes.md");
    expect(resolveWorkspaceFilePath("/repo", "~/notes.md")).toBe("~/notes.md");
    expect(resolveWorkspaceRelativeFilePath("/repo", "~/notes.md")).toBeNull();
    expect(resolveFileLinkPath("/repo", "~/../secret.txt")).toBeNull();
    expect(resolveFileLinkPath("/repo", "../notes.md")).toBeNull();
  });
});

describe("resolveMarkdownFileLinkPath", () => {
  it("resolves home links from home and other links from the Markdown folder", () => {
    const resolve = (path: string) =>
      resolveMarkdownFileLinkPath("/home/u/repo", "/home/u/repo/docs", path);
    expect(resolve("~/notes.md")).toBe("/home/u/notes.md");
    expect(resolve("other.md")).toBe("/home/u/repo/docs/other.md");
  });
});

describe("resolveWorkspaceRelativeFilePath", () => {
  it("converts absolute paths inside the workspace", () => {
    expect(
      resolveWorkspaceRelativeFilePath("/Users/alex/repo", "/Users/alex/repo/src/main.ts"),
    ).toBe("src/main.ts");
    expect(resolveWorkspaceRelativeFilePath("C:\\repo", "c:\\repo\\src\\main.ts")).toBe(
      "src/main.ts",
    );
  });

  it("recognizes home links inside the workspace", () => {
    expect(resolveWorkspaceRelativeFilePath("/home/maria/project", "~/project/src/main.ts")).toBe(
      "src/main.ts",
    );
    expect(
      resolveWorkspaceRelativeFilePath("/home/maria/project", "~/.agents/AGENTS.md"),
    ).toBeNull();
  });

  it("rejects paths outside the workspace", () => {
    expect(resolveWorkspaceRelativeFilePath("/repo", "/other/main.ts")).toBeNull();
    expect(resolveWorkspaceRelativeFilePath("/repo", "../other/main.ts")).toBeNull();
    expect(resolveWorkspaceRelativeFilePath("/repo", "/repo/../outside.txt")).toBeNull();
    expect(resolveWorkspaceRelativeFilePath(null, "/repo/main.ts")).toBeNull();
  });
});

describe("needsWorkspaceFileContents", () => {
  it("reads a text file while its metadata is still pending, but not a directory", () => {
    const input = { relativePath: "package.json", activeMode: "source" } as const;
    expect(needsWorkspaceFileContents({ ...input, metadataKind: undefined })).toBe(true);
    expect(needsWorkspaceFileContents({ ...input, metadataKind: "directory" })).toBe(false);
  });
});

describe("workspace preview classifiers", () => {
  it("treat # and ? as literal filename characters", () => {
    for (const path of ["notes/clip#1.wav", "notes/clip?1.wav", "notes#old/clip.wav"]) {
      expect(isAudioPreviewFile(path)).toBe(true);
    }
    for (const path of ["docs/draft#1.md", "docs/draft?1.md", "docs#old/draft.md"]) {
      expect(isMarkdownPreviewFile(path)).toBe(true);
    }
  });
});
