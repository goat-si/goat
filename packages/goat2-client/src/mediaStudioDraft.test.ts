import { describe, expect, it } from "vitest";
import type { MediaCapabilitiesResponse, MediaLibraryItem, MediaModelCapability } from "@goat2/contracts-rs";
import {
  EMPTY_MEDIA_STUDIO_DRAFT,
  buildMediaStudioRequest,
  mediaStudioDraftFromItem,
  mediaStudioRatios,
  resolveMediaStudioModel,
  withMediaStudioMode,
} from "./mediaStudioDraft.ts";

function model(extra: Partial<MediaModelCapability>): MediaModelCapability {
  return {
    provider: "openai", modelId: "img-1", displayName: "Img", kind: "image", operations: ["generate_image", "edit_image"],
    configured: true, maxReferenceImages: 4, supportsTransparentBackground: false, supportsMask: true, supportsSvg: false,
    supportsFirstFrame: false, supportsLastFrame: false, maxKeyframes: 0, supportsAudio: false, supportsVideoEdit: false,
    supportsVideoExtend: false, aspectRatios: ["1:1", "3:2", "2:3"], resolutions: [], durationsSeconds: [], ...extra,
  };
}
const video = model({ provider: "xai", modelId: "vid-1", kind: "video", operations: ["generate_video"], supportsFirstFrame: true, supportsAudio: true, aspectRatios: ["16:9", "9:16"], durationsSeconds: [6, 10] });
const caps: MediaCapabilitiesResponse = { models: [model({ modelId: "off", configured: false }), model({}), video] };
const item: MediaLibraryItem = {
  id: "ml_1", kind: "image", operation: "generate_image", origin: "studio", provider: "openai", model: "img-1", prompt: "a fox",
  aspectRatio: "3:2", mimeType: "image/png", sizeBytes: 1, sha256: "x", createdAtMs: 1, saved: false, inputPath: "/d/ml_1.png",
  fileName: "f.png", thumbUrl: "/t",
};

describe("media studio draft", () => {
  it("resolves the chosen model or the first configured one", () => {
    expect(resolveMediaStudioModel(caps, { mode: "image", modelId: null })?.modelId).toBe("img-1");
    expect(resolveMediaStudioModel(caps, { mode: "image", modelId: "off" })?.modelId).toBe("off");
    expect(resolveMediaStudioModel(caps, { mode: "video", modelId: "img-1" })?.modelId).toBe("vid-1");
    expect(resolveMediaStudioModel(null, { mode: "image", modelId: null })).toBeNull();
  });

  it("orders ratios with the studio's preference first", () => {
    expect(mediaStudioRatios(model({}), ["1:1", "16:9", "3:2"])).toEqual(["1:1", "3:2", "2:3"]);
  });

  it("builds an image request and drops options the model does not take", () => {
    const res = buildMediaStudioRequest({ ...EMPTY_MEDIA_STUDIO_DRAFT, prompt: " a fox ", aspectRatio: "16:9", count: 9 }, model({}));
    expect(res).toEqual({ ok: true, count: 4, request: { operation: "generate_image", args: { prompt: "a fox", model: "img-1", provider: "openai" } } });
  });

  it("reports an empty prompt and a missing edit source by code", () => {
    const empty = buildMediaStudioRequest(EMPTY_MEDIA_STUDIO_DRAFT, model({}));
    expect(empty.ok ? null : empty.issue.code).toBe("empty_prompt");
    const edit = buildMediaStudioRequest({ ...EMPTY_MEDIA_STUDIO_DRAFT, mode: "edit", prompt: "x" }, model({}));
    expect(edit.ok ? null : edit.issue.code).toBe("needs_source");
    expect(buildMediaStudioRequest(EMPTY_MEDIA_STUDIO_DRAFT, null).ok).toBe(false);
  });

  it("uses the first reference as the first frame for video", () => {
    const draft = { ...EMPTY_MEDIA_STUDIO_DRAFT, mode: "video" as const, prompt: "wave", aspectRatio: "16:9", references: [{ path: "/a.png" }, { path: "/b.png" }] };
    const res = buildMediaStudioRequest(draft, video);
    expect(res).toEqual({ ok: true, count: 1, request: { operation: "generate_video", args: {
      prompt: "wave", model: "vid-1", provider: "xai", imagePath: "/a.png", referenceImages: ["/b.png"], durationSeconds: 6, aspectRatio: "16:9", audio: true,
    } } });
  });

  it("fills the draft from a library item", () => {
    const edit = mediaStudioDraftFromItem({ ...EMPTY_MEDIA_STUDIO_DRAFT, prompt: "old" }, item, "edit");
    expect(edit).toMatchObject({ mode: "edit", prompt: "", references: [{ path: "/d/ml_1.png", previewUrl: "/t", itemId: "ml_1" }] });
    const reuse = mediaStudioDraftFromItem(EMPTY_MEDIA_STUDIO_DRAFT, item, "reuse");
    expect(reuse).toMatchObject({ mode: "image", prompt: "a fox", modelId: "img-1", aspectRatio: "3:2" });
    const ref = mediaStudioDraftFromItem(EMPTY_MEDIA_STUDIO_DRAFT, item, "reference");
    expect(mediaStudioDraftFromItem(ref, item, "reference").references).toHaveLength(1);
    expect(withMediaStudioMode(edit, "video")).toMatchObject({ mode: "video", modelId: null, maskPath: null });
  });
});
