import { ProjectReadFileError } from "@goat2/contracts";
import { describe, expect, it } from "vitest";
import { filePreviewReadErrorMessage } from "./filePreviewMode";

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
