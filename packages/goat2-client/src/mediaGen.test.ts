import { describe, expect, it } from "vitest";
import type { MediaCapabilitiesResponse, MediaModelCapability } from "@goat2/contracts-rs";
import {
  classifyMediaGenerationError,
  defaultMediaModel,
  extractMediaGenCardData,
  filterMediaModels,
  formatMediaDimensions,
  formatMediaDuration,
  formatMediaProviderLabel,
  isMediaGenToolName,
  mediaProviderCliAuth,
  validateMediaImageRequest,
  validateMediaVideoRequest,
} from "./mediaGen.ts";

const VEO_CAP: MediaModelCapability = {
  provider: "google",
  modelId: "veo-3.1-generate-001",
  displayName: "Veo 3.1",
  kind: "video",
  operations: ["generate_video"],
  configured: true,
  requiredSecretName: "GEMINI_API_KEY",
  maxReferenceImages: 3,
  supportsTransparentBackground: false,
  supportsMask: false,
  supportsSvg: false,
  supportsFirstFrame: true,
  supportsLastFrame: true,
  maxKeyframes: 0,
  supportsAudio: true,
  supportsVideoEdit: false,
  supportsVideoExtend: false,
  aspectRatios: ["16:9", "9:16"],
  resolutions: ["720p", "1080p"],
  durationsSeconds: [4, 6, 8],
  r2vMaxResolution: "720p",
};

const NANO_CAP: MediaModelCapability = {
  provider: "google",
  modelId: "gemini-nano-banana-3",
  displayName: "Nano Banana 3",
  kind: "image",
  operations: ["generate_image", "edit_image"],
  configured: true,
  requiredSecretName: "GEMINI_API_KEY",
  maxReferenceImages: 14,
  supportsTransparentBackground: true,
  supportsMask: true,
  supportsSvg: false,
  supportsFirstFrame: false,
  supportsLastFrame: false,
  maxKeyframes: 0,
  supportsAudio: false,
  supportsVideoEdit: false,
  supportsVideoExtend: false,
  aspectRatios: ["1:1", "16:9"],
  resolutions: ["1K", "2K", "4K"],
  durationsSeconds: [],
};

describe("mediaGen pure helpers", () => {
  it("recognizes first-class MCP and Path A media generation tool names", () => {
    expect(isMediaGenToolName("media.generate_image")).toBe(true);
    expect(isMediaGenToolName("media.edit_image")).toBe(true);
    expect(isMediaGenToolName("media.generate_video")).toBe(true);
    expect(isMediaGenToolName("generate_image_tool_call")).toBe(true);
    expect(isMediaGenToolName("generate_video_tool_call")).toBe(true);
    expect(isMediaGenToolName("generateImage")).toBe(true);
    expect(isMediaGenToolName("generateVideo")).toBe(true);
    expect(isMediaGenToolName("image-generator")).toBe(true);
    expect(isMediaGenToolName("shell")).toBe(false);
    expect(isMediaGenToolName("thread.read")).toBe(false);
  });

  it("extracts card data from compact outputMeta.mediaGen", () => {
    const card = extractMediaGenCardData({
      toolName: "media.generate_video",
      status: "completed",
      outputMeta: {
        mediaGen: {
          jobId: "job-1",
          kind: "video",
          operation: "generate_video",
          provider: "xai",
          model: "grok-imagine-video-1.5",
          attachmentId: "att-vid-1",
          savedPath: "assets/rain.mp4",
          mimeType: "video/mp4",
          durationMs: 6000,
          prompt: "Rain on glass",
          aspectRatio: "16:9",
          referenceCount: 2,
          keyframeCount: 3,
          status: "completed",
        },
      },
    });
    expect(card).not.toBeNull();
    expect(card?.kind).toBe("video");
    expect(card?.provider).toBe("xai");
    expect(card?.attachmentId).toBe("att-vid-1");
    expect(card?.savedPath).toBe("assets/rain.mp4");
    expect(card?.referenceCount).toBe(2);
    expect(card?.keyframeCount).toBe(3);
  });

  it("extracts running Cursor generateImage card data from tool input", () => {
    const card = extractMediaGenCardData({
      toolName: "generateImage",
      status: "in_progress",
      input: {
        description: "Minimal compass icon",
        filePath: "assets/compass.png",
        aspectRatio: "1:1",
      },
    });
    expect(card).not.toBeNull();
    expect(card?.status).toBe("running");
    expect(card?.provider).toBe("cursor");
    expect(card?.savedPath).toBe("assets/compass.png");
    expect(card?.prompt).toBe("Minimal compass icon");
  });

  it("validates image and video constraints offline", () => {
    const imgIssues = validateMediaImageRequest(
      {
        prompt: "Sticker",
        transparentBackground: true,
        outputFormat: "jpeg",
        outputPath: "../escape.png",
      },
      NANO_CAP,
    );
    expect(imgIssues.map((i) => i.code)).toEqual(["transparent_jpeg_conflict", "invalid_output_path"]);

    const vidIssues = validateMediaVideoRequest(
      {
        prompt: "Tracking shot",
        model: "sora-2",
        resolution: "1080p",
        referenceImages: ["ref.png"],
        durationSeconds: 6,
        keyframes: [
          { imagePath: "a.png", timestampSeconds: 1.0 },
          { imagePath: "b.png", timestampSeconds: 1.1 },
        ],
      },
      VEO_CAP,
    );
    expect(vidIssues.map((i) => i.code)).toEqual([
      "sunset_model",
      "r2v_resolution_cap",
      "keyframe_grid_collision",
    ]);
  });

  it("filters capabilities and formats labels cleanly", () => {
    const caps: MediaCapabilitiesResponse = { models: [NANO_CAP, VEO_CAP] };
    expect(filterMediaModels(caps, "generate_video")).toHaveLength(1);
    expect(defaultMediaModel(caps, "edit_image")?.modelId).toBe("gemini-nano-banana-3");
    expect(formatMediaDuration(65_000)).toBe("1:05");
    expect(formatMediaDuration(8_000)).toBe("8s");
    expect(formatMediaDimensions(1920, 1080)).toBe("1920x1080");
    expect(formatMediaProviderLabel("xai", "grok-imagine-video-1.5")).toBe("xai · grok-imagine-video-1.5");
  });
});

describe("mediaProviderCliAuth", () => {
  it("reads the host's cliAuth and falls back to detected for older hosts or unknown states", () => {
    expect(mediaProviderCliAuth({ cliAuth: "not_installed", detected: false })).toBe("not_installed");
    expect(mediaProviderCliAuth({ cliAuth: "not_signed_in", detected: false })).toBe("not_signed_in");
    expect(mediaProviderCliAuth({ cliAuth: "signed_in", detected: true })).toBe("signed_in");
    expect(mediaProviderCliAuth({ detected: true })).toBe("signed_in");
    expect(mediaProviderCliAuth({ detected: false })).toBe("not_signed_in");
    expect(mediaProviderCliAuth({ cliAuth: "needs_update", detected: false })).toBe("not_signed_in");
  });
});

describe("classifyMediaGenerationError", () => {
  it("reads the host's error code first", () => {
    expect(classifyMediaGenerationError({ code: "auth_missing", message: "OPENAI_API_KEY is not set", status: 400 })).toBe("missing_key");
    expect(classifyMediaGenerationError({ code: "content_policy_refused", message: "x" })).toBe("safety");
    expect(classifyMediaGenerationError({ code: "quota_exceeded", message: "x" })).toBe("rate_limit");
    expect(classifyMediaGenerationError({ code: "upstream_timeout", message: "x" })).toBe("timeout");
    expect(classifyMediaGenerationError({ code: "provider_error", message: "x" })).toBe("upstream");
  });

  it("falls back to the status and the wording", () => {
    expect(classifyMediaGenerationError({ code: "request_failed", message: "Request failed (502)", status: 502 })).toBe("upstream");
    expect(classifyMediaGenerationError({ code: "request_failed", message: "slow down", status: 429 })).toBe("rate_limit");
    expect(classifyMediaGenerationError("upstream returned HTTP 503 Service Unavailable")).toBe("upstream");
    expect(classifyMediaGenerationError("GEMINI_API_KEY is missing")).toBe("missing_key");
    expect(classifyMediaGenerationError("401 Unauthorized")).toBe("auth");
    expect(classifyMediaGenerationError("Request blocked by safety system")).toBe("safety");
    expect(classifyMediaGenerationError("The operation timed out")).toBe("timeout");
    expect(classifyMediaGenerationError("Failed to fetch")).toBe("network");
  });

  it("returns null for anything else", () => {
    // A readable provider sentence without a host code stays as the person's message.
    expect(classifyMediaGenerationError("Quota exceeded")).toBeNull();
    expect(classifyMediaGenerationError("Prompt too long")).toBeNull();
    expect(classifyMediaGenerationError(null)).toBeNull();
    expect(classifyMediaGenerationError({ code: "invalid_params", message: "Bad ratio", status: 400 })).toBeNull();
  });
});
