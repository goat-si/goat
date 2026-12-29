import { describe, expect, it } from "vitest";

import {
  filePreviewKind,
  decodeFilePreviewText,
  FILE_TEXT_PREVIEW_MAX_BYTES,
  isWorkspaceFontPreviewPath,
  officePreviewKind,
} from "./filePreview.ts";

describe("workspace file previews", () => {
  const genericMimes = [
    "", "application/octet-stream", "binary/octet-stream", "application/unknown",
    " APPLICATION/UNKNOWN ; charset=utf-8", "text/plain",
  ];
  it.each([
    ["zip", "archive", "application/zip"],
    ["sqlite", "sqlite", "application/vnd.sqlite3"],
  ])("recognizes binary preview %s", (extension, kind, mimeType) => {
    const name = `files#draft/sample.${extension.toUpperCase()}`;
    for (const genericMime of genericMimes) {
      expect(filePreviewKind({ name, mimeType: genericMime })).toBe(kind);
    }
    expect(filePreviewKind({ name: "download", mimeType })).toBe(kind);
  });
  it("previews a TypeScript file the OS labels as MPEG transport stream as text", () => {
    expect(filePreviewKind({ name: "clamp.ts", mimeType: "video/mp2t" })).toBe("text");
  });
  it.each(["ttf", "otf", "woff", "woff2"])(
    "previews %s fonts through signed host assets",
    (extension) => {
      expect(
        filePreviewKind({ name: `sample.${extension}`, mimeType: "application/octet-stream" }),
      ).toBe("font");
      expect(filePreviewKind({ name: "download", mimeType: `font/${extension}` })).toBe("font");
      expect(isWorkspaceFontPreviewPath(`/tmp/sample.${extension.toUpperCase()}`)).toBe(true);
      expect(isWorkspaceFontPreviewPath(`sample.${extension}?download=1`)).toBe(false);
      expect(filePreviewKind({ name: `sample.${extension}`, mimeType: "application/zip" })).toBe(
        "archive",
      );
    },
  );
  it.each([
    [
      "finance#q4/operating-plan.xlsx",
      "xlsx",
      "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
    ],
    [
      "slides?review/quarterly-review.pptx",
      "pptx",
      "application/vnd.openxmlformats-officedocument.presentationml.presentation",
    ],
    ["분기 보고서.HWP", "hwp", "application/x-hwp"],
  ])("recognizes Office assets at literal path %s", (name, kind, mimeType) => {
    expect(officePreviewKind({ name })).toBe(kind);
    for (const genericMime of genericMimes) {
      expect(filePreviewKind({ name, mimeType: genericMime })).toBe(kind);
    }
    expect(filePreviewKind({ name: "download", mimeType })).toBe(kind);
    expect(filePreviewKind({ name, mimeType: "application/zip" })).toBe("archive");
  });
});

describe("attachment preview classification", () => {
  it.each([
    ["misleading.zip", "application/pdf", "pdf"],
    ["diagram.MERMAID", "text/plain", "mermaid"],
    ["source-code.otf", "application/vnd.oasis.opendocument.formula-template", "font"],
    ["analysis.IPYNB", "application/json", "ipynb"],
    ["recording.webm", "audio/webm", "audio"],
    ["photo.heic", "text/plain", "image"],
    ["misleading.json", "application/pdf", "pdf"],
    ["misleading.pdf", "application/zip", "archive"],
  ])("classifies %s (%s) as %s", (name, mimeType, expected) => {
    expect(filePreviewKind({ name, mimeType })).toBe(expected);
  });
  it("rejects binary and invalid UTF-8 data", () => {
    expect(() => decodeFilePreviewText(new Uint8Array([65, 0, 66]))).toThrow("binary");
    expect(() => decodeFilePreviewText(new Uint8Array([255]))).toThrow("UTF-8");
  });
  it.each(["doc", "xls", "ppt", "7z", "rar"])(
    "retains the binary fallback for %s, which opencode does not render",
    (extension) => {
      expect(filePreviewKind({ name: `sample.${extension}` })).toBe("unsupported");
    },
  );
  it("does not corrupt a multi-byte character at the preview boundary", () => {
    const bytes = new Uint8Array(FILE_TEXT_PREVIEW_MAX_BYTES + 1).fill(97);
    bytes[FILE_TEXT_PREVIEW_MAX_BYTES - 1] = 0xe2;
    bytes[FILE_TEXT_PREVIEW_MAX_BYTES] = 0x82;
    const preview = decodeFilePreviewText(bytes);
    expect(preview.truncated).toBe(true);
    expect(preview.text.endsWith("�")).toBe(false);
    expect(preview.text.length).toBe(FILE_TEXT_PREVIEW_MAX_BYTES - 1);
  });
});
