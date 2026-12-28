import { describe, expect, it } from "vitest";
import { FILE_TEXT_PREVIEW_MAX_BYTES } from "./filePreview.ts";
import {
  formatWorkspaceFileReadError,
  isAbsoluteWorkspacePath,
  joinWorkspaceDirectoryPath,
  readFilePreviewResponse,
  stripWorkspaceDirectoryPrefix,
  trimTrailingSlashes,
} from "./workspaceFileRead.ts";
import { seededTextCases } from "./__tests__/seededTextCases.ts";

const ORIGINAL_TRAILING_BACKSLASHES = /\\+$/;
const ORIGINAL_TRAILING_SLASHES = /\/+$/;
const ORIGINAL_TRAILING_PATH_SEPARATORS = /[\\/]+$/;
const ORIGINAL_LEADING_PATH_SEPARATORS = /^[/\\]+/;
const ORIGINAL_TRAILING_CHILD_SEPARATORS = /[/\\]+$/;

function originalTrimTrailingSlashes(path: string): string {
  if (/^\/+$/.test(path)) return "/";
  if (/^[A-Za-z]:[\\/]+$/.test(path)) {
    return path.replace(ORIGINAL_TRAILING_BACKSLASHES, "\\").replace(ORIGINAL_TRAILING_SLASHES, "/");
  }
  return path.replace(ORIGINAL_TRAILING_PATH_SEPARATORS, "");
}

function originalJoinWorkspaceDirectoryPath(baseDir: string, childDir: string): string {
  const cleanBase = originalTrimTrailingSlashes(baseDir.trim());
  const cleanChild = childDir
    .replace(ORIGINAL_LEADING_PATH_SEPARATORS, "")
    .replace(ORIGINAL_TRAILING_CHILD_SEPARATORS, "");
  if (cleanBase.length === 0) return cleanChild;
  if (cleanChild.length === 0) return cleanBase;
  const separator = cleanBase.includes("\\") && !cleanBase.includes("/") ? "\\" : "/";
  const normalizedChild =
    separator === "\\" ? cleanChild.replaceAll("/", "\\") : cleanChild.replaceAll("\\", "/");
  return cleanBase.endsWith(separator)
    ? `${cleanBase}${normalizedChild}`
    : `${cleanBase}${separator}${normalizedChild}`;
}

describe("linear workspace path trims", () => {
  it("matches every original trim and join on fixed and seeded inputs", () => {
    const fixed = [
      "",
      "/",
      "////",
      "C:\\",
      "C://",
      "C:/\\",
      "C:\\/",
      "C:\\//",
      "C:/\\//\\",
      "/repo///",
      "\\\\server\\share\\",
      "문서/🌐///",
    ];
    const random = seededTextCases(0x5678ef01, ["C", ":", "a", "/", "\\", " ", "é", "🌐"]);
    for (const base of [...fixed, ...random]) {
      expect(trimTrailingSlashes(base), JSON.stringify(base)).toBe(originalTrimTrailingSlashes(base));
      for (const child of fixed) {
        expect(joinWorkspaceDirectoryPath(base, child), `${JSON.stringify(base)} + ${JSON.stringify(child)}`).toBe(
          originalJoinWorkspaceDirectoryPath(base, child),
        );
      }
    }
  });

  it("bounds path trimming on 65,000-character hostile inputs", () => {
    for (const hostile of ["/".repeat(65_000), "C:" + "\\".repeat(64_998), "/".repeat(65_000) + "\u0001"]) {
      const meter = { steps: 0 };
      trimTrailingSlashes(hostile, meter);
      expect(meter.steps).toBeLessThanOrEqual(hostile.length * 2 + 2);
    }
  });
});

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
  const signal = { aborted: false, addEventListener: () => {}, removeEventListener: () => {} };

  it("bounds a buffered preview at a split UTF-8 character when the host ignores Range", async () => {
    const prefix = "a".repeat(FILE_TEXT_PREVIEW_MAX_BYTES - 1);
    const bytes = new Uint8Array(prefix.length + 3).fill(0x61);
    bytes.set([0xeb, 0x81, 0x9d], prefix.length); // 끝
    const response = { ok: true, body: undefined, arrayBuffer: async () => bytes.buffer };
    const result = await readFilePreviewResponse(response, signal);
    expect(result.truncated).toBe(true);
    expect(result.text).toBe(prefix);
  });

  it("rejects binary bytes and invalid UTF-8 without a stream", async () => {
    for (const [byte, message] of [[0, "binary"], [255, "UTF-8"]] as const) {
      const response = { ok: true, body: null, arrayBuffer: async () => Uint8Array.of(byte).buffer };
      await expect(readFilePreviewResponse(response, signal)).rejects.toThrow(message);
    }
  });

  it("discards a buffered read cancelled before decode", async () => {
    const cancellable = { ...signal };
    const pending = readFilePreviewResponse(
      { ok: true, arrayBuffer: async () => new ArrayBuffer(0) },
      cancellable,
    );
    cancellable.aborted = true;
    await expect(pending).rejects.toThrow("Preview cancelled");
  });

  it("does not consume failed responses or fabricate missing bytes", async () => {
    const arrayBuffer = async () => {
      throw new Error("Unexpected read");
    };
    await expect(readFilePreviewResponse({ ok: false, arrayBuffer }, signal)).rejects.toThrow(
      "Reconnect",
    );
    await expect(
      readFilePreviewResponse({ ok: true, arrayBuffer }, { ...signal, aborted: true }),
    ).rejects.toThrow("Preview cancelled");
    await expect(readFilePreviewResponse({ ok: true, body: null }, signal)).rejects.toThrow(
      "unavailable",
    );
  });

  it("reads and cancels a stream after decoding its contents", async () => {
    let reads = 0;
    let cancelled = false;
    const response = {
      ok: true,
      arrayBuffer: async () => {
        throw new Error("Must prefer the stream");
      },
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
    const result = await readFilePreviewResponse(response, signal);
    expect(result).toMatchObject({ text: "hi" });
    expect(cancelled).toBe(true);
  });
});
