import { describe, expect, it } from "vitest";
import type { MediaLibraryItem, MediaModelCapability } from "@goat2/contracts-rs";
import {
  EMPTY_MEDIA_STUDIO_DRAFT,
  buildMediaStudioRequest,
  mediaStudioDraftFromItem,
  mediaStudioRatios,
  withMediaStudioMode,
  type MediaStudioDraft,
} from "./mediaStudioDraft.ts";
import {
  defaultMediaStudioTier,
  isLargeMediaTier,
  MEDIA_STUDIO_OPTIONS_STORAGE_KEY,
  mediaStudioEffectiveOptions,
  mediaStudioExpectedOutput,
  mediaStudioShapes,
  mediaStudioTiers,
  parseMediaStudioOptionsMemory,
  rememberMediaStudioOptions,
  serializeMediaStudioOptionsMemory,
  withMediaStudioModel,
  withMediaStudioShape,
  withMediaStudioTransparent,
  withRememberedMediaStudioOptions,
} from "./mediaStudioDraftOptions.ts";

function model(extra: Partial<MediaModelCapability>): MediaModelCapability {
  return {
    provider: "openai", modelId: "img-1", displayName: "Img", kind: "image", operations: ["generate_image", "edit_image"],
    configured: true, maxReferenceImages: 4, supportsTransparentBackground: false, supportsMask: false, supportsSvg: false,
    supportsFirstFrame: false, supportsLastFrame: false, maxKeyframes: 0, supportsAudio: false, supportsVideoEdit: false,
    supportsVideoExtend: false, aspectRatios: ["1:1", "3:2", "2:3"], resolutions: [], durationsSeconds: [], ...extra,
  };
}

const STD = ["1:1", "4:3", "3:4", "16:9", "9:16", "3:2", "2:3"];
/** OpenAI on an older host: pixel strings, no outputSizes, no qualities or formats. */
const gptOld = model({ modelId: "gpt-image", aspectRatios: STD, resolutions: ["auto", "1024x1024", "1536x1024", "1024x1536"], supportsTransparentBackground: true });
const gptNew = model({
  modelId: "gpt-image", aspectRatios: STD, resolutions: ["auto", "1024x1024", "1536x1024", "1024x1536"], supportsTransparentBackground: true,
  qualities: ["low", "medium", "high"], outputFormats: ["png", "jpeg", "webp"],
  outputSizes: [{ aspectRatio: "1:1", width: 1024, height: 1024 }, { aspectRatio: "3:2", width: 1536, height: 1024 }, { aspectRatio: "2:3", width: 1024, height: 1536 }],
});
const gemini = model({
  provider: "google", modelId: "nano", aspectRatios: [...STD, "21:9"], resolutions: ["1K", "2K", "4K", "8K"], supportsTransparentBackground: true,
  outputFormats: ["png", "jpeg"],
  outputSizes: [
    { aspectRatio: "1:1", resolution: "1K", width: 1024, height: 1024 },
    { aspectRatio: "1:1", resolution: "2K", width: 2048, height: 2048 },
    { aspectRatio: "16:9", resolution: "1K", width: 1376, height: 768 },
    { aspectRatio: "21:9", resolution: "4K", width: 6336, height: 2688 },
  ],
});
const grok = model({ provider: "xai", modelId: "grok-img", aspectRatios: ["1:1", "4:3", "3:4", "16:9", "9:16"], resolutions: ["1k", "1.5k", "2k"] });
const codex = model({
  provider: "codex_cli", modelId: "codex-cli-image", aspectRatios: STD, supportsTransparentBackground: true, outputSizesApproximate: true,
  outputSizes: [{ aspectRatio: "1:1", width: 1024, height: 1024 }, { aspectRatio: "3:2", width: 1536, height: 1024 }, { aspectRatio: "16:9", width: 1536, height: 864 }],
});
const agy = model({ provider: "antigravity_cli", modelId: "agy", aspectRatios: ["1:1", "16:9"] });
const video = model({ provider: "xai", modelId: "vid", kind: "video", operations: ["generate_video"], aspectRatios: ["16:9", "9:16"], resolutions: ["480p", "720p", "1080p"], durationsSeconds: [5, 8, 10], supportsAudio: true });
const draft = (extra: Partial<MediaStudioDraft> = {}): MediaStudioDraft => ({ ...EMPTY_MEDIA_STUDIO_DRAFT, prompt: "a fox", ...extra });

describe("media studio tiers", () => {
  it("shows only real tiers, smallest first, and starts on the cheaper one", () => {
    expect(mediaStudioTiers(gptOld)).toEqual([]);
    // OpenAI pixel strings stay hidden as tiers also when the host sends outputSizes.
    expect(mediaStudioTiers(gptNew)).toEqual([]);
    expect(mediaStudioTiers(gemini)).toEqual(["1K", "2K", "4K", "8K"]);
    expect(mediaStudioTiers(model({ resolutions: ["4k", "720p", "1080p", "360p"] }))).toEqual(["360p", "720p", "1080p", "4k"]);
    expect(defaultMediaStudioTier(["1K", "2K", "4K"])).toBe("1K");
    expect(defaultMediaStudioTier(["4K", "8K"])).toBe("4K");
    expect(isLargeMediaTier("4K")).toBe(true);
    expect(isLargeMediaTier("8k")).toBe(true);
    expect(isLargeMediaTier("2K")).toBe(false);
    expect(isLargeMediaTier("1080p")).toBe(false);
    expect(mediaStudioEffectiveOptions(draft(), gemini).tier).toBe("1K");
  });

  it("treats missing option lists from an older host as no choice", () => {
    const old = model({ resolutions: ["1K"] });
    expect(mediaStudioEffectiveOptions(draft({ quality: "high", outputFormat: "jpeg" }), old)).toMatchObject({ quality: null, outputFormat: null });
    expect(mediaStudioExpectedOutput(draft(), old)).toMatchObject({ modelDecides: true, approximate: false });
  });
});

describe("media studio expected output", () => {
  it("reads width x height from outputSizes for the shape and tier", () => {
    expect(mediaStudioExpectedOutput(draft({ aspectRatio: "1:1", resolution: "2K" }), gemini)).toEqual({
      aspectRatio: "1:1", tier: "2K", width: 2048, height: 2048, approximate: false, modelDecides: false,
    });
    expect(mediaStudioExpectedOutput(draft({ aspectRatio: "1:1", resolution: "4K" }), gemini)).toMatchObject({ tier: "4K", modelDecides: true, width: null });
  });

  it("marks a target size as approximate", () => {
    expect(mediaStudioExpectedOutput(draft({ aspectRatio: "3:2" }), codex)).toEqual({
      aspectRatio: "3:2", tier: null, width: 1536, height: 1024, approximate: true, modelDecides: false,
    });
    expect(mediaStudioExpectedOutput(draft({ aspectRatio: "4:3" }), codex)).toMatchObject({ modelDecides: true, approximate: false });
  });

  it("lets the shape decide the size on pixel-string models", () => {
    expect(mediaStudioExpectedOutput(draft({ aspectRatio: "3:2" }), gptOld)).toMatchObject({ width: 1536, height: 1024, tier: null, modelDecides: false });
    expect(mediaStudioExpectedOutput(draft({ aspectRatio: "2:3" }), gptNew)).toMatchObject({ width: 1024, height: 1536 });
  });

  it("says the model decides when no size is known", () => {
    expect(mediaStudioExpectedOutput(draft({ aspectRatio: "16:9" }), agy)).toMatchObject({ aspectRatio: "16:9", modelDecides: true, width: null, height: null });
    expect(mediaStudioExpectedOutput(draft(), null)).toMatchObject({ modelDecides: true });
  });
});

describe("media studio shapes on an older host", () => {
  it("offers only shapes one of the pixel strings matches", () => {
    expect(mediaStudioShapes(gptOld)).toEqual(["1:1", "3:2", "2:3"]);
    expect(mediaStudioRatios(gptOld, ["1:1", "16:9", "3:2"])).toEqual(["1:1", "3:2", "2:3"]);
    expect(mediaStudioShapes(gptNew)).toEqual(STD);
    expect(mediaStudioShapes(agy)).toEqual(["1:1", "16:9"]);
  });

  it("sends the shape together with the pixel size it maps to", () => {
    const built = buildMediaStudioRequest(draft({ aspectRatio: "3:2" }), gptOld);
    expect(built.ok && built.request.args).toMatchObject({ aspectRatio: "3:2", resolution: "1536x1024" });
    const landscape = buildMediaStudioRequest(draft({ aspectRatio: "16:9" }), gptOld);
    // 16:9 is not offered there; nothing unlisted is sent.
    expect(landscape.ok && landscape.request.args).not.toHaveProperty("resolution");
    expect(landscape.ok && landscape.request.args).not.toHaveProperty("aspectRatio");
  });

  it("still honours an explicit pixel size or auto the model lists (Mobile picks)", () => {
    const built = buildMediaStudioRequest(draft({ aspectRatio: "1:1", resolution: "auto" }), gptOld);
    expect(built.ok && built.request.args).toMatchObject({ resolution: "auto" });
  });
});

describe("media studio request options", () => {
  it("sends the cheaper tier, quality and format the draft runs with", () => {
    const built = buildMediaStudioRequest(draft({ aspectRatio: "1:1" }), gemini);
    expect(built.ok && built.request.args).toMatchObject({ resolution: "1K", outputFormat: "png" });
    const gpt = buildMediaStudioRequest(draft({ aspectRatio: "1:1", quality: "high", outputFormat: "webp" }), gptNew);
    expect(gpt.ok && gpt.request.args).toMatchObject({ quality: "high", outputFormat: "webp", resolution: "1024x1024" });
    const defaults = buildMediaStudioRequest(draft({ aspectRatio: "1:1" }), gptNew);
    expect(defaults.ok && defaults.request.args).toMatchObject({ quality: "medium" });
  });

  it("never sends JPEG with a transparent background, and no transparency a model cannot make", () => {
    const built = buildMediaStudioRequest(draft({ transparentBackground: true, outputFormat: "jpeg" }), gptNew);
    expect(built.ok && built.request.args).toMatchObject({ transparentBackground: true, outputFormat: "png" });
    const none = buildMediaStudioRequest(draft({ transparentBackground: true }), grok);
    expect(none.ok && none.request.args).not.toHaveProperty("transparentBackground");
    const jpegOnly = model({ supportsTransparentBackground: true, outputFormats: ["jpeg"] });
    const j = buildMediaStudioRequest(draft({ transparentBackground: true }), jpegOnly);
    expect(j.ok && j.request.args).toMatchObject({ outputFormat: "jpeg" });
    expect(j.ok && j.request.args).not.toHaveProperty("transparentBackground");
  });

  it("turning transparency on moves a JPEG choice to a format that keeps it", () => {
    expect(withMediaStudioTransparent(draft({ outputFormat: "jpeg" }), gptNew, true)).toMatchObject({ transparentBackground: true, outputFormat: "png" });
    expect(withMediaStudioTransparent(draft({ outputFormat: "webp" }), gptNew, true).outputFormat).toBe("webp");
    expect(withMediaStudioTransparent(draft({ transparentBackground: true }), gptNew, false).transparentBackground).toBe(false);
  });

  it("picking a shape drops a kept pixel size so the shape decides again", () => {
    expect(withMediaStudioShape(draft({ resolution: "1536x1024" }), "1:1")).toMatchObject({ aspectRatio: "1:1", resolution: null });
    expect(withMediaStudioShape(draft({ resolution: "2K" }), "1:1").resolution).toBe("2K");
  });
});

describe("media studio model switch", () => {
  it("keeps every option the new model supports and reports nothing", () => {
    const start = draft({ provider: "google", modelId: "nano", aspectRatio: "1:1", resolution: "2K" });
    const out = withMediaStudioModel(start, gemini, grok);
    expect(out.draft).toMatchObject({ provider: "xai", modelId: "grok-img", aspectRatio: "1:1", resolution: "2k" });
    expect(out.changes).toEqual([]);
  });

  it("picks the nearest valid value and says what changed", () => {
    const start = draft({ aspectRatio: "21:9", resolution: "4K" });
    const out = withMediaStudioModel(start, gemini, grok);
    expect(out.draft).toMatchObject({ aspectRatio: "16:9", resolution: "2k" });
    expect(out.changes).toEqual([
      { field: "aspectRatio", from: "21:9", to: "16:9" },
      { field: "resolution", from: "4K", to: "2k" },
    ]);
  });

  it("reports options the new model sets itself, and keeps them for a model that has them", () => {
    const start = draft({ aspectRatio: "1:1", resolution: "2K", transparentBackground: true });
    const out = withMediaStudioModel(start, gemini, grok);
    expect(out.changes).toEqual([{ field: "transparentBackground", from: true, to: false }]);
    expect(out.draft.transparentBackground).toBe(true);
    const back = withMediaStudioModel(out.draft, grok, gemini);
    expect(back.draft).toMatchObject({ resolution: "2K", transparentBackground: true });
  });

  it("goes from a tiered model to one without tiers with one change line", () => {
    const out = withMediaStudioModel(draft({ aspectRatio: "1:1", resolution: "2K" }), gemini, codex);
    expect(out.changes.find((c) => c.field === "resolution")).toEqual({ field: "resolution", from: "2K", to: null });
    expect(mediaStudioExpectedOutput(out.draft, codex)).toMatchObject({ width: 1024, height: 1024, approximate: true });
  });

  it("carries quality and length to the nearest value", () => {
    const hq = model({ qualities: ["standard", "hd"] });
    expect(withMediaStudioModel(draft({ quality: "high" }), gptNew, hq).draft.quality).toBe("hd");
    const other = model({ kind: "video", operations: ["generate_video"], aspectRatios: ["16:9"], resolutions: ["720p"], durationsSeconds: [4, 6] });
    const out = withMediaStudioModel(draft({ mode: "video", aspectRatio: "16:9", durationSeconds: 5, resolution: "1080p" }), video, other);
    expect(out.draft).toMatchObject({ durationSeconds: 4, resolution: "720p" });
  });

  it("does not report a default the person never picked", () => {
    const out = withMediaStudioModel(draft({ aspectRatio: "1:1" }), gemini, codex);
    // 1K and PNG were Gemini's defaults; Codex sets both itself.
    expect(out.changes).toEqual([]);
    expect(withMediaStudioModel(draft({ aspectRatio: "1:1", outputFormat: "png" }), gemini, codex).changes).toEqual([{ field: "outputFormat", from: "png", to: null }]);
  });

  it("keeps a default a default across two switches", () => {
    // Gemini starts on 1K by default; that is not the person's choice, so Codex and back say nothing.
    const first = withMediaStudioModel(draft({ aspectRatio: "1:1" }), null, gemini);
    expect(first.draft.resolution).toBeNull();
    const second = withMediaStudioModel(first.draft, gemini, codex);
    expect(second.changes).toEqual([]);
    expect(withMediaStudioModel(second.draft, codex, grok).draft.resolution).toBeNull();
  });

  it("reports nothing when there was no previous model", () => {
    expect(withMediaStudioModel(draft({ aspectRatio: "21:9" }), null, grok).changes).toEqual([]);
  });
});

describe("media studio reuse", () => {
  const base: MediaLibraryItem = {
    id: "ml_1", kind: "image", operation: "generate_image", origin: "studio", provider: "google", model: "nano", prompt: "a fox",
    aspectRatio: "16:9", mimeType: "image/png", sizeBytes: 1, sha256: "x", createdAtMs: 1, saved: false, inputPath: "/d/ml_1.png", fileName: "f.png",
  };

  it("restores every recorded option", () => {
    const item: MediaLibraryItem = { ...base, resolution: "2K", quality: "high", outputFormat: "webp", transparentBackground: true };
    expect(mediaStudioDraftFromItem(draft({ resolution: "1K" }), item, "reuse")).toMatchObject({
      aspectRatio: "16:9", resolution: "2K", quality: "high", outputFormat: "webp", transparentBackground: true,
    });
  });

  it("keeps today's behaviour for items without them", () => {
    const start = draft({ resolution: "1K", quality: "low", outputFormat: "png", transparentBackground: false });
    expect(mediaStudioDraftFromItem(start, base, "reuse")).toMatchObject({ resolution: "1K", quality: "low", outputFormat: "png", transparentBackground: false });
  });

  it("does not restore a recorded file format the item's model does not offer", () => {
    // The host records the real file format: a Codex PNG is not a format the person picked.
    const gem: MediaLibraryItem = { ...base, provider: "codex_cli", model: "codex-cli-image", outputFormat: "png" };
    expect(mediaStudioDraftFromItem(draft(), gem, "reuse", codex).outputFormat).toBeNull();
    expect(mediaStudioDraftFromItem(draft(), { ...base, provider: "xai", model: "grok-img", outputFormat: "jpeg" }, "reuse", grok).outputFormat).toBeNull();
    // A format the model lists comes back; without the model (Mobile today) the recorded value comes back as before.
    expect(mediaStudioDraftFromItem(draft(), { ...base, provider: "openai", model: "gpt-image", outputFormat: "webp" }, "reuse", gptNew).outputFormat).toBe("webp");
    expect(mediaStudioDraftFromItem(draft(), gem, "reuse").outputFormat).toBe("png");
  });

  it("never shows or announces a kept format the model does not list", () => {
    const pngWebp = model({ outputFormats: ["webp", "png"] });
    const jpegOnly = model({ modelId: "jpeg-only", outputFormats: ["jpeg"] });
    const kept = draft({ outputFormat: "gif" });
    // Not a choice: the model's own default is what runs and is checked.
    expect(mediaStudioEffectiveOptions(kept, pngWebp).outputFormat).toBe("png");
    // Not a change: the person's value was never in effect.
    expect(withMediaStudioModel(kept, pngWebp, jpegOnly).changes).toEqual([]);
    expect(withMediaStudioModel(kept, null, pngWebp).changes).toEqual([]);
  });

  it("leaves a recorded pixel size to the restored shape", () => {
    expect(mediaStudioDraftFromItem(draft({ resolution: "2K" }), { ...base, resolution: "1536x1024", aspectRatio: "3:2" }, "reuse").resolution).toBeNull();
  });

  it("restores a video's length and audio", () => {
    const clip: MediaLibraryItem = { ...base, kind: "video", operation: "generate_video", durationMs: 8040, hasAudio: false, resolution: "720p" };
    expect(mediaStudioDraftFromItem(draft(), clip, "reuse")).toMatchObject({ mode: "video", durationSeconds: 8, audio: false, resolution: "720p" });
  });
});

describe("media studio option memory", () => {
  it("remembers options per mode and never the prompt, references or mask", () => {
    const d = draft({ prompt: "secret plan", references: [{ path: "/ref.png" }], maskPath: "/mask.png", provider: "google", modelId: "nano", resolution: "2K", quality: "high", count: 3 });
    const memory = rememberMediaStudioOptions({}, d);
    const raw = serializeMediaStudioOptionsMemory(memory);
    expect(raw).not.toContain("secret plan");
    expect(raw).not.toContain("/ref.png");
    expect(raw).not.toContain("/mask.png");
    const back = parseMediaStudioOptionsMemory(raw);
    expect(back.image).toMatchObject({ provider: "google", modelId: "nano", resolution: "2K", quality: "high", count: 3 });
    expect(rememberMediaStudioOptions(memory, d)).toBe(memory);
    expect(MEDIA_STUDIO_OPTIONS_STORAGE_KEY).toBe("goat2.mediaStudio.options.v1");
  });

  it("drops malformed values", () => {
    expect(parseMediaStudioOptionsMemory("not json")).toEqual({});
    expect(parseMediaStudioOptionsMemory("[]")).toEqual({});
    expect(parseMediaStudioOptionsMemory(JSON.stringify({ image: { count: 99, provider: "x", transparentBackground: "yes", prompt: "p" }, bogus: {} }))).toEqual({
      image: { provider: null, modelId: null, aspectRatio: null, resolution: null, quality: null, outputFormat: null, transparentBackground: false, count: 1, durationSeconds: null, audio: true },
    });
  });

  it("brings a mode's options back on a mode switch and at start", () => {
    let memory = rememberMediaStudioOptions({}, draft({ mode: "video", provider: "xai", modelId: "vid", durationSeconds: 10, resolution: "720p" }));
    memory = rememberMediaStudioOptions(memory, draft({ mode: "image", provider: "google", modelId: "nano", resolution: "2K" }));
    const toVideo = withMediaStudioMode(draft({ mode: "image", prompt: "keep me" }), "video", memory);
    expect(toVideo).toMatchObject({ mode: "video", prompt: "keep me", provider: "xai", modelId: "vid", durationSeconds: 10, resolution: "720p" });
    expect(withMediaStudioMode(draft(), "edit", memory)).toMatchObject({ mode: "edit", provider: null, modelId: null, resolution: null });
    expect(withRememberedMediaStudioOptions(EMPTY_MEDIA_STUDIO_DRAFT, memory)).toMatchObject({ mode: "image", modelId: "nano", resolution: "2K", prompt: "" });
  });
});
