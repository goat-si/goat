import { describe, expect, it } from "vitest";
import {
  classifyMarkdownImageSource,
  expandHomeWithCwd,
  inferHomeFromCwd,
  isHomeRelativePath,
  markdownImageSourceFragment,
  MAX_MEDIA_PATH_LENGTH,
  resolveSafeAbsoluteMediaPath,
  resolveSafeWorkspaceRelativePath,
} from "./mediaPath.ts";

describe("mediaPath (shared Web/Desktop/Mobile media & path helpers)", () => {
  it("supports 4096-char paths and ~/ home-relative media paths", () => {
    expect(MAX_MEDIA_PATH_LENGTH).toBe(4096);
    expect(isHomeRelativePath("~/.gestalt/shot.png")).toBe(true);
    expect(isHomeRelativePath("~\\Desktop\\shot.png")).toBe(true);
    expect(isHomeRelativePath("/Users/u/shot.png")).toBe(false);

    expect(resolveSafeAbsoluteMediaPath("~/.gestalt/shot.png")).toBe("~/.gestalt/shot.png");
    expect(resolveSafeAbsoluteMediaPath("~\\Desktop\\fig.png")).toBe("~/Desktop/fig.png");
    expect(resolveSafeAbsoluteMediaPath("/Users/u/Developer/iosforge/stitched.png")).toBe(
      "/Users/u/Developer/iosforge/stitched.png",
    );
    expect(resolveSafeAbsoluteMediaPath("C:\\Users\\u\\shot.png")).toBe("C:/Users/u/shot.png");

    // Deep >512-char path now passes up to 4096.
    const deep = `/Users/u/${"nested/".repeat(90)}sheet.png`;
    expect(deep.length).toBeGreaterThan(512);
    expect(deep.length).toBeLessThanOrEqual(4096);
    expect(resolveSafeAbsoluteMediaPath(deep)).toBe(deep);

    // Rejects traversal, UNC, unsafe schemes, encoded separators, and >4096 paths.
    expect(resolveSafeAbsoluteMediaPath("~/.ssh/../.aws/credentials")).toBeNull();
    expect(resolveSafeAbsoluteMediaPath("/tmp/../etc/passwd")).toBeNull();
    expect(resolveSafeAbsoluteMediaPath("\\\\server\\share\\a.png")).toBeNull();
    expect(resolveSafeAbsoluteMediaPath("//server/share/a.png")).toBeNull();
    expect(resolveSafeAbsoluteMediaPath("javascript:alert(1)")).toBeNull();
    expect(resolveSafeAbsoluteMediaPath("/tmp/a%2fb.png")).toBeNull();
    expect(resolveSafeAbsoluteMediaPath(`/${"a".repeat(4100)}`)).toBeNull();
  });

  it("classifies ~/ and out-of-workspace doc-relative images cleanly", () => {
    expect(classifyMarkdownImageSource("~/.gestalt/diagram.png", "/Users/u/repo")).toEqual({
      _tag: "WorkspaceFile",
      path: "~/.gestalt/diagram.png",
    });
    expect(classifyMarkdownImageSource("./fig.png", "/Users/u/.gestalt")).toEqual({
      _tag: "WorkspaceFile",
      path: "/Users/u/.gestalt/fig.png",
      relative: true,
    });
    expect(classifyMarkdownImageSource("../shared/sheet.png", "/Users/u/.gestalt/sub")).toEqual({
      _tag: "WorkspaceFile",
      path: "/Users/u/.gestalt/shared/sheet.png",
      relative: true,
    });
    expect(classifyMarkdownImageSource("javascript:alert(1)", "/Users/u/repo")).toEqual({
      _tag: "Blocked",
    });
    expect(classifyMarkdownImageSource("\\\\evil\\share\\a.png", "/Users/u/repo")).toEqual({
      _tag: "Blocked",
    });
    expect(classifyMarkdownImageSource("<./My Folder/fig 1.png#top>", "/Users/u/repo")).toEqual({
      _tag: "WorkspaceFile",
      path: "/Users/u/repo/My Folder/fig 1.png",
      relative: true,
    });
    expect(
      classifyMarkdownImageSource("file:///C:/My%20Docs/fig%201.png#section", "/Users/u/repo"),
    ).toEqual({
      _tag: "WorkspaceFile",
      path: "C:/My Docs/fig 1.png",
    });
    expect(
      classifyMarkdownImageSource("./sub%2f..%2f.ssh/id_ed25519", "/Users/u/repo"),
    ).toEqual({
      _tag: "Blocked",
    });
    expect(
      classifyMarkdownImageSource("file:///Users/u/a%2f..%2f.ssh/id_ed25519", "/Users/u/repo"),
    ).toEqual({
      _tag: "Blocked",
    });
    expect(classifyMarkdownImageSource("./fig%00.png", "/Users/u/repo")).toEqual({
      _tag: "Blocked",
    });
    expect(markdownImageSourceFragment("./fig.png#section")).toBe("#section");
  });

  it("expands ~/ when cwd implies home and preserves ~/ verbatim otherwise", () => {
    expect(inferHomeFromCwd("/Users/alice/Developer/goat")).toBe("/Users/alice");
    expect(inferHomeFromCwd("/home/dev/project")).toBe("/home/dev");
    expect(inferHomeFromCwd("C:\\Users\\alice\\repo")).toBe("C:\\Users\\alice");
    expect(inferHomeFromCwd("/tmp/scratch")).toBeUndefined();

    expect(expandHomeWithCwd("~/.gestalt/doc.md", "/Users/alice/Developer/goat")).toBe(
      "/Users/alice/.gestalt/doc.md",
    );
    expect(expandHomeWithCwd("~/.gestalt/doc.md", "/tmp/scratch")).toBe("~/.gestalt/doc.md");
  });

  it("resolves workspace-relative paths safely across POSIX and Windows", () => {
    expect(resolveSafeWorkspaceRelativePath("/repo/docs/a.png", "/repo")).toBe("docs/a.png");
    expect(resolveSafeWorkspaceRelativePath("C:\\Repo\\docs\\a.png", "c:/repo")).toBe("docs/a.png");
    expect(resolveSafeWorkspaceRelativePath("/other/a.png", "/repo")).toBeNull();
    expect(resolveSafeWorkspaceRelativePath("~/.gestalt/a.png", "/repo")).toBeNull();
    expect(resolveSafeWorkspaceRelativePath("../escape.png", "/repo")).toBeNull();
  });
});
