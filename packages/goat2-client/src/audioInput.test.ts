import { describe, expect, it } from "vitest";
import { classifyAudioDelivery, resolveModelAudioInput } from "./audioInput.ts";

const CODEX_AUDIO = {
  maxBytes: 50 * 1024 * 1024,
  maxTotalBytes: 50 * 1024 * 1024,
  mimeTypes: ["audio/wav", "audio/mpeg", "audio/mp4", "audio/webm", "audio/ogg"],
} as const;

describe("resolveModelAudioInput", () => {
  it("resolves audioInput by slug, alias, and default fallback", () => {
    const models = [
      {
        slug: "gpt-6.3-astra",
        aliases: ["codex-default"],
        isDefault: true,
        capabilities: { audioInput: CODEX_AUDIO },
      },
      {
        slug: "gpt-6.1-terra",
        capabilities: {},
      },
    ];
    expect(resolveModelAudioInput(models, "gpt-6.3-astra")).toEqual(CODEX_AUDIO);
    expect(resolveModelAudioInput(models, "codex-default")).toEqual(CODEX_AUDIO);
    expect(resolveModelAudioInput(models, "gpt-6.1-terra")).toBeNull();
    expect(resolveModelAudioInput(models, null)).toEqual(CODEX_AUDIO);
    expect(resolveModelAudioInput(models, "")).toEqual(CODEX_AUDIO);
    expect(resolveModelAudioInput(models, "custom-default")).toEqual(CODEX_AUDIO);
    expect(resolveModelAudioInput(undefined, "gpt-6.3-astra")).toBeNull();
  });
});

describe("classifyAudioDelivery", () => {
  it("marks supported audio within limit as native and canonicalizes MIME aliases", () => {
    expect(classifyAudioDelivery(CODEX_AUDIO, { mimeType: "audio/x-wav", sizeBytes: 2048 })).toEqual({
      mode: "native",
      reason: "native",
      maxBytes: CODEX_AUDIO.maxBytes,
    });
    expect(classifyAudioDelivery(CODEX_AUDIO, { mimeType: "audio/x-m4a", sizeBytes: 2048 })).toEqual({
      mode: "native",
      reason: "native",
      maxBytes: CODEX_AUDIO.maxBytes,
    });
  });

  it("marks unsupported models, formats, empty files, and oversized files as path-only", () => {
    expect(classifyAudioDelivery(null, { mimeType: "audio/wav", sizeBytes: 1024 })).toEqual({
      mode: "path-only",
      reason: "unsupported-model",
      maxBytes: null,
    });
    expect(classifyAudioDelivery(CODEX_AUDIO, { mimeType: "audio/flac", sizeBytes: 1024 })).toEqual({
      mode: "path-only",
      reason: "unsupported-format",
      maxBytes: CODEX_AUDIO.maxBytes,
    });
    expect(classifyAudioDelivery(CODEX_AUDIO, { mimeType: "audio/wav", sizeBytes: 0 })).toEqual({
      mode: "path-only",
      reason: "unsupported-format",
      maxBytes: CODEX_AUDIO.maxBytes,
    });
    expect(
      classifyAudioDelivery(CODEX_AUDIO, { mimeType: "audio/mpeg", sizeBytes: CODEX_AUDIO.maxBytes + 1 }),
    ).toEqual({
      mode: "path-only",
      reason: "too-large",
      maxBytes: CODEX_AUDIO.maxBytes,
    });
  });
});
