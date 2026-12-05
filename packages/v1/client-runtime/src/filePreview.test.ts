import { ProjectReadFileError } from "@goat/contracts";
import { describe, expect, it } from "vite-plus/test";
import {
  formatWorkspaceFileReadError,
  isAbsoluteWorkspacePath,
  joinWorkspaceDirectoryPath,
  stripWorkspaceDirectoryPrefix,
} from "./filePreview.ts";

describe("formatWorkspaceFileReadError", () => {
  it("maps every failure tag and host error cause to a clear message without raw tags or generic read text", () => {
    const cases: ReadonlyArray<readonly [unknown, string]> = [
      [
        new ProjectReadFileError({
          cwd: "/Users/jun/Developer/goat2",
          relativePath: "/Users/jun/.codex/skills/missing.md",
          failure: "deleted_on_disk",
        }),
        "This file does not exist on this computer.",
      ],
      [
        new ProjectReadFileError({
          cwd: "/repo",
          relativePath: "missing.txt",
          failure: "operation_failed",
          cause: { code: "not_found", reason: "not_found", message: "not_found" },
        }),
        "This file does not exist on this computer.",
      ],
      [
        new ProjectReadFileError({
          cwd: "/repo",
          relativePath: "image.bin",
          failure: "binary_file",
        }),
        "This file is binary and cannot be shown as text.",
      ],
      [
        new ProjectReadFileError({
          cwd: "/repo",
          relativePath: "/etc/master.passwd",
          failure: "operation_failed",
          cause: { code: "permission_denied", reason: "permission_denied", message: "EACCES" },
        }),
        "You do not have permission to read this file.",
      ],
      [
        new ProjectReadFileError({
          cwd: "/repo",
          relativePath: "\\\\server\\share\\file.txt",
          failure: "workspace_path_outside_root",
        }),
        "Access to this path is restricted.",
      ],
      [
        new ProjectReadFileError({
          cwd: "/repo",
          relativePath: "huge.log",
          failure: "operation_failed",
          cause: { code: "payload_too_large", reason: "payload_too_large", message: "too large" },
        }),
        "This file is too large to display here.",
      ],
      [
        new ProjectReadFileError({
          cwd: "/repo",
          relativePath: "utf16.txt",
          failure: "unsupported_text_format",
        }),
        "This file uses a text encoding that cannot be displayed.",
      ],
      [
        new ProjectReadFileError({
          cwd: "/repo",
          relativePath: "notes.md",
          failure: "changed_on_disk",
        }),
        "This file changed on disk. Refresh to reload it.",
      ],
      [
        new ProjectReadFileError({
          cwd: "/Users/jun/Developer/goat2",
          relativePath: "/Users/jun/.codex/skills/aside-jun",
          failure: "path_not_file",
        }),
        "This path is a folder or special file, not a regular file.",
      ],
      [
        new ProjectReadFileError({
          cwd: "/Users/jun/Developer/goat2",
          relativePath: "/Users/jun/.codex/skills/broken.md",
          failure: "operation_failed",
        }),
        "This file could not be read on this computer.",
      ],
    ];

    for (const [error, expected] of cases) {
      const formatted = formatWorkspaceFileReadError(error);
      expect(formatted).toBe(expected);
      expect(formatted).not.toContain("Failed to read workspace file");
      expect(formatted).not.toMatch(/\b(?:path_not_file|deleted_on_disk|binary_file|operation_failed|payload_too_large|permission_denied)\b/);
    }
  });

  it("never echoes a raw snake_case tag or ProjectReadFileError generic fallback string", () => {
    expect(formatWorkspaceFileReadError("path_not_file")).toBe(
      "This path is a folder or special file, not a regular file.",
    );
    expect(
      formatWorkspaceFileReadError(
        "Failed to read workspace file '/Users/jun/.codex/skills/aside-jun' in '/Users/jun/Developer/goat2'.",
      ),
    ).toBe("This file could not be read on this computer.");
    expect(formatWorkspaceFileReadError("This thread is not on this machine.")).toBe(
      "This thread is not on this machine.",
    );
    expect(
      formatWorkspaceFileReadError({
        code: "failed_precondition",
        reason: "remote_outdated",
        message: "Update GOAT on Mac Studio to open this file.",
      }),
    ).toBe("Update GOAT on Mac Studio to open this file.");
  });
});

describe("workspace directory base helpers", () => {
  it("joins and strips both relative and outside-repo absolute base folders", () => {
    expect(joinWorkspaceDirectoryPath("", "")).toBe("");
    expect(joinWorkspaceDirectoryPath("///", "etc")).toBe("/etc");
    expect(isAbsoluteWorkspacePath("/Users/jun")).toBe(true);
    expect(isAbsoluteWorkspacePath("C:\\Users\\jun")).toBe(true);
    expect(isAbsoluteWorkspacePath("\\\\server\\share\\file.md")).toBe(true);
    expect(isAbsoluteWorkspacePath("docs/README.md")).toBe(false);
    expect(joinWorkspaceDirectoryPath("/Users/jun/.codex/skills/aside-jun", "")).toBe(
      "/Users/jun/.codex/skills/aside-jun",
    );
    expect(joinWorkspaceDirectoryPath("/Users/jun/.codex/skills/aside-jun/", "references")).toBe(
      "/Users/jun/.codex/skills/aside-jun/references",
    );
    expect(joinWorkspaceDirectoryPath("docs/lanes", "sub")).toBe("docs/lanes/sub");

    expect(
      stripWorkspaceDirectoryPrefix(
        "/Users/jun/.codex/skills/aside-jun/SKILL.md",
        "/Users/jun/.codex/skills/aside-jun",
      ),
    ).toBe("SKILL.md");
    expect(
      stripWorkspaceDirectoryPrefix(
        "/Users/jun/.codex/skills/aside-jun/references/codemode.md",
        "/Users/jun/.codex/skills/aside-jun/",
      ),
    ).toBe("references/codemode.md");
    expect(stripWorkspaceDirectoryPrefix("docs/lanes/PART1.md", "docs/lanes")).toBe("PART1.md");
    expect(stripWorkspaceDirectoryPrefix("SKILL.md", "/Users/jun/.codex/skills/aside-jun")).toBe(
      "SKILL.md",
    );
  });
});
