import { ProjectReadFileError } from "@goat2/contracts";
import { describe, expect, it } from "vitest";
import { filePreviewReadErrorMessage, setMarkdownTaskChecked } from "./filePreviewMode";

describe("filePreviewReadErrorMessage", () => {
  it("maps every file read failure tag to a clear message without raw tags or generic read text", () => {
    expect(
      filePreviewReadErrorMessage(
        new ProjectReadFileError({
          cwd: "/Users/jun/Developer/goat2",
          relativePath: "/Users/jun/missing.txt",
          failure: "deleted_on_disk",
        }),
      ),
    ).toBe("This file does not exist on this computer.");

    expect(
      filePreviewReadErrorMessage(
        new ProjectReadFileError({
          cwd: "/repo",
          relativePath: "a.bin",
          failure: "binary_file",
        }),
      ),
    ).toBe("This file is binary and cannot be shown as text.");

    expect(
      filePreviewReadErrorMessage(
        new ProjectReadFileError({
          cwd: "/repo",
          relativePath: "/etc/secret",
          failure: "operation_failed",
          cause: { code: "permission_denied", reason: "permission_denied", message: "permission_denied" },
        }),
      ),
    ).toBe("You do not have permission to read this file.");

    expect(
      filePreviewReadErrorMessage(
        new ProjectReadFileError({
          cwd: "/repo",
          relativePath: "huge.bin",
          failure: "operation_failed",
          cause: { code: "payload_too_large", reason: "payload_too_large", message: "payload_too_large" },
        }),
      ),
    ).toBe("This file is too large to display here.");

    expect(
      filePreviewReadErrorMessage(
        new ProjectReadFileError({
          cwd: "/repo",
          relativePath: "bad.txt",
          failure: "unsupported_text_format",
        }),
      ),
    ).toBe("This file uses a text encoding that cannot be displayed.");
  });
});

describe("setMarkdownTaskChecked", () => {
  const markdown = "- [ ] First\n- [x] Second\n";

  it("checks and unchecks the task marker at the supplied offset", () => {
    expect(setMarkdownTaskChecked(markdown, 2, true)).toBe("- [x] First\n- [x] Second\n");
    expect(setMarkdownTaskChecked(markdown, 14, false)).toBe("- [ ] First\n- [ ] Second\n");
    expect(setMarkdownTaskChecked("1. [X] Ordered\n", 3, false)).toBe("1. [ ] Ordered\n");
  });

  it("leaves the document unchanged for a stale or invalid marker offset", () => {
    expect(setMarkdownTaskChecked(markdown, 0, true)).toBe(markdown);
    expect(setMarkdownTaskChecked(markdown, 200, true)).toBe(markdown);
  });
});
