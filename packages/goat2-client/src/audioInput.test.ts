import { describe, expect, it } from "vitest";
import { classifyAudioDelivery } from "./audioInput.ts";

const CODEX_AUDIO = {
  maxBytes: 50 * 1024 * 1024,
  maxTotalBytes: 50 * 1024 * 1024,
  mimeTypes: ["audio/wav", "audio/mpeg", "audio/mp4", "audio/webm", "audio/ogg"],
} as const;

describe("classifyAudioDelivery", () => {
  it("marks supported audio within limit as native and canonicalizes MIME aliases", () => {
    for (const mimeType of ["audio/x-wav", "audio/x-m4a"]) {
      expect(classifyAudioDelivery(CODEX_AUDIO, { mimeType, sizeBytes: 2048 })).toEqual({
        mode: "native", reason: "native", maxBytes: CODEX_AUDIO.maxBytes,
      });
    }
  });

  it("marks unsupported models, formats, empty files, and oversized files as path-only", () => {
    for (const [model, mimeType, sizeBytes, reason] of [
      [null, "audio/wav", 1024, "unsupported-model"],
      [CODEX_AUDIO, "audio/flac", 1024, "unsupported-format"],
      [CODEX_AUDIO, "audio/wav", 0, "unsupported-format"],
      [CODEX_AUDIO, "audio/mpeg", CODEX_AUDIO.maxBytes + 1, "too-large"],
    ] as const) {
      expect(classifyAudioDelivery(model, { mimeType, sizeBytes })).toEqual({
        mode: "path-only", reason, maxBytes: model?.maxBytes ?? null,
      });
    }
  });
});
