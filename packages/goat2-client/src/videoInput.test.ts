import { describe, expect, it } from "vitest";
import { classifyVideoDelivery, resolveModelVideoInput } from "./videoInput.ts";

const NATIVE_VIDEO = {
  maxBytes: 20 * 1024 * 1024,
  maxTotalBytes: 30 * 1024 * 1024,
  mimeTypes: ["video/mp4", "video/quicktime", "video/webm", "video/x-msvideo"],
} as const;

describe("resolveModelVideoInput", () => {
  const models = [
    {
      slug: "gemini-4-neon",
      aliases: ["antigravity-default"],
      isDefault: true,
      capabilities: { videoInput: NATIVE_VIDEO },
    },
    {
      slug: "claude-opus-5-5",
      aliases: [],
      isDefault: false,
      capabilities: {},
    },
  ];

  it("matches by slug, alias, or default fallback", () => {
    expect(resolveModelVideoInput(models, "gemini-4-neon")).toEqual(NATIVE_VIDEO);
    expect(resolveModelVideoInput(models, "antigravity-default")).toEqual(NATIVE_VIDEO);
    expect(resolveModelVideoInput(models, "claude-opus-5-5")).toBeNull();
    expect(resolveModelVideoInput(models, null)).toEqual(NATIVE_VIDEO);
    expect(resolveModelVideoInput(undefined, "gemini-4-neon")).toBeNull();
  });

  it("falls back to default model for empty or -default sentinel selections", () => {
    expect(resolveModelVideoInput(models, "")).toEqual(NATIVE_VIDEO);
    expect(resolveModelVideoInput(models, "custom-default")).toEqual(NATIVE_VIDEO);
  });
});

describe("classifyVideoDelivery", () => {
  const max = NATIVE_VIDEO.maxBytes;
  it.each([
    [NATIVE_VIDEO, "video/mp4", 1024, "native", "native", max],
    [null, "video/mp4", 1024, "path-only", "unsupported-model", null],
    [NATIVE_VIDEO, "video/x-matroska", 1024, "path-only", "unsupported-format", max],
    [NATIVE_VIDEO, "video/mp4", max + 1, "path-only", "too-large", max],
    [NATIVE_VIDEO, "video/mp4", 0, "path-only", "unsupported-format", max],
  ] as const)("classifies video delivery %#", (model, mimeType, sizeBytes, mode, reason, maxBytes) => {
    expect(classifyVideoDelivery(model, { mimeType, sizeBytes })).toEqual({ mode, reason, maxBytes });
  });
});
