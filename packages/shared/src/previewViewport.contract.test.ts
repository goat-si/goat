import { describe, expect, it } from "vite-plus/test";

import { PREVIEW_VIEWPORT_PRESET_IDS as CONTRACT_PRESET_IDS } from "@goat2/contracts";
import { PREVIEW_VIEWPORT_PRESET_IDS, PREVIEW_VIEWPORT_PRESETS } from "@goat2/client/preview-viewport";

import { resolvePreviewViewport } from "./previewViewport.ts";

describe("preview viewport contract parity", () => {
  it("lists the contract's preset ids in the contract's order", () => {
    expect(PREVIEW_VIEWPORT_PRESET_IDS).toEqual(CONTRACT_PRESET_IDS);
    expect(PREVIEW_VIEWPORT_PRESETS.map((preset) => preset.id)).toEqual(CONTRACT_PRESET_IDS);
  });

  it("resolves fill, rotated presets and custom sizes", () => {
    expect(resolvePreviewViewport({ mode: "fill" })).toEqual({ _tag: "fill" });
    expect(
      resolvePreviewViewport({ mode: "preset", preset: "iphone-se", orientation: "landscape" }),
    ).toEqual({ _tag: "preset", width: 667, height: 375, presetId: "iphone-se" });
    expect(resolvePreviewViewport({ mode: "freeform", width: 800, height: 600 })).toEqual({
      _tag: "freeform",
      width: 800,
      height: 600,
    });
    expect(() => resolvePreviewViewport({ mode: "freeform", width: 800 })).toThrow(
      "Custom preview viewport requires width and height",
    );
  });
});
