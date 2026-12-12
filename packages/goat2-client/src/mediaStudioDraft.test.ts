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
  it("resolves composite (provider, modelId) without silent fallback on stale or colliding selections", () => {
    expect(resolveMediaStudioModel(caps, { mode: "image", provider: null, modelId: null })?.modelId).toBe("img-1");
    // Unconfigured explicit selection returns null instead of silently billing another route.
    expect(resolveMediaStudioModel(caps, { mode: "image", provider: "openai", modelId: "off" })).toBeNull();
    // Stale model from another mode does not silently switch to video model.
    expect(resolveMediaStudioModel(caps, { mode: "video", provider: "openai", modelId: "img-1" })).toBeNull();
    expect(resolveMediaStudioModel(caps, { mode: "video", provider: null, modelId: null })?.modelId).toBe("vid-1");
    expect(resolveMediaStudioModel(null, { mode: "image", provider: null, modelId: null })).toBeNull();

    // Cross-route collision: same modelId active on two providers requires explicit provider.
    const colliding: MediaCapabilitiesResponse = {
      models: [
        model({ provider: "openai", modelId: "shared-image", routeKind: "byok" }),
        model({ provider: "grok_cli", modelId: "shared-image", routeKind: "byos_cli" }),
      ],
    };
    expect(resolveMediaStudioModel(colliding, { mode: "image", provider: null, modelId: "shared-image" })).toBeNull();
    expect(resolveMediaStudioModel(colliding, { mode: "image", provider: "grok_cli", modelId: "shared-image" })?.provider).toBe("grok_cli");
    expect(resolveMediaStudioModel(colliding, { mode: "image", provider: "openai", modelId: "shared-image" })?.provider).toBe("openai");
  });

  it("preserves BYOS CLI providers (codex_cli, grok_cli) in built requests", () => {
    const codexCli = model({ provider: "codex_cli", modelId: "codex-cli-image", routeKind: "byos_cli" });
    const res = buildMediaStudioRequest({ ...EMPTY_MEDIA_STUDIO_DRAFT, prompt: "minimal compass" }, codexCli);
    expect(res).toEqual({
      ok: true,
      count: 1,
      request: { operation: "generate_image", args: { prompt: "minimal compass", model: "codex-cli-image", provider: "codex_cli", aspectRatio: "1:1" } },
    });
    const grokCli = model({ provider: "grok_cli", modelId: "grok-cli-image", routeKind: "byos_cli" });
    const grokRes = buildMediaStudioRequest({ ...EMPTY_MEDIA_STUDIO_DRAFT, prompt: "ceramic mug" }, grokCli);
    expect(grokRes).toEqual({
      ok: true,
      count: 1,
      request: { operation: "generate_image", args: { prompt: "ceramic mug", model: "grok-cli-image", provider: "grok_cli", aspectRatio: "1:1" } },
    });
    const grokCliVideo = model({
      provider: "grok_cli",
      modelId: "grok-cli-video",
      kind: "video",
      operations: ["generate_video"],
      routeKind: "byos_cli",
      supportsFirstFrame: true,
      maxReferenceImages: 14,
      aspectRatios: ["16:9", "9:16", "1:1"],
      resolutions: ["480p", "720p", "1080p"],
      durationsSeconds: [6, 10],
      r2vMaxResolution: "720p",
    });
    const grokVidRes = buildMediaStudioRequest(
      { ...EMPTY_MEDIA_STUDIO_DRAFT, mode: "video", prompt: "ocean wave", aspectRatio: "16:9", resolution: "720p", references: [{ path: "/start.png" }, { path: "/style.png" }] },
      grokCliVideo,
    );
    expect(grokVidRes).toEqual({
      ok: true,
      count: 1,
      request: {
        operation: "generate_video",
        args: {
          prompt: "ocean wave",
          model: "grok-cli-video",
          provider: "grok_cli",
          imagePath: "/start.png",
          referenceImages: ["/style.png"],
          durationSeconds: 6,
          aspectRatio: "16:9",
          resolution: "720p",
        },
      },
    });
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
