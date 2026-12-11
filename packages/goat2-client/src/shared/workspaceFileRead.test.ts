import { describe, expect, it } from "vitest";
import {
  formatWorkspaceFileReadError,
  isAbsoluteWorkspacePath,
  joinWorkspaceDirectoryPath,
  stripWorkspaceDirectoryPrefix,
} from "./workspaceFileRead.ts";

describe("formatWorkspaceFileReadError", () => {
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
  it("uses the generic message for a contract read error", () => {
    expect(formatWorkspaceFileReadError({ message: "private detail" })).toBe("private detail");
    expect(
      formatWorkspaceFileReadError({ message: "private detail" }, { readFileError: true }),
    ).toBe("This file could not be read on this computer.");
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

describe("readFilePreviewResponse", () => {
  it("reads and cancels a stream after decoding its contents", async () => {
    const { readFilePreviewResponse } = await import("./workspaceFileRead.ts");
    let reads = 0;
    let cancelled = false;
    const response = {
      ok: true,
      body: {
        cancel: async () => {},
        getReader: () => ({
          read: async () =>
            reads++ === 0
              ? { done: false as const, value: new Uint8Array([104, 105]) }
              : { done: true as const },
          cancel: async () => {
            cancelled = true;
          },
        }),
      },
    };
    const signal = { aborted: false, addEventListener: () => {}, removeEventListener: () => {} };
    const result = await readFilePreviewResponse(response, signal);
    expect(result).toMatchObject({ text: "hi" });
    expect(cancelled).toBe(true);
  });
});
