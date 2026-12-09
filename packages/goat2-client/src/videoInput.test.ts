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
  it("marks supported videos within limit as native", () => {
    expect(
      classifyVideoDelivery(NATIVE_VIDEO, { mimeType: "video/mp4", sizeBytes: 1024 }),
    ).toEqual({
      mode: "native",
      reason: "native",
      maxBytes: NATIVE_VIDEO.maxBytes,
    });
  });

  it("marks videos as path-only when model lacks capability", () => {
    expect(
      classifyVideoDelivery(null, { mimeType: "video/mp4", sizeBytes: 1024 }),
    ).toEqual({
      mode: "path-only",
      reason: "unsupported-model",
      maxBytes: null,
    });
  });

  it("marks unsupported video containers as path-only", () => {
    expect(
      classifyVideoDelivery(NATIVE_VIDEO, { mimeType: "video/x-matroska", sizeBytes: 1024 }),
    ).toEqual({
      mode: "path-only",
      reason: "unsupported-format",
      maxBytes: NATIVE_VIDEO.maxBytes,
    });
  });

  it("marks oversized or empty videos as path-only", () => {
    expect(
      classifyVideoDelivery(NATIVE_VIDEO, {
        mimeType: "video/mp4",
        sizeBytes: NATIVE_VIDEO.maxBytes + 1,
      }),
    ).toEqual({
      mode: "path-only",
      reason: "too-large",
      maxBytes: NATIVE_VIDEO.maxBytes,
    });
    expect(
      classifyVideoDelivery(NATIVE_VIDEO, { mimeType: "video/mp4", sizeBytes: 0 }),
    ).toEqual({
      mode: "path-only",
      reason: "unsupported-format",
      maxBytes: NATIVE_VIDEO.maxBytes,
    });
  });
});
