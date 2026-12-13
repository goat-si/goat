import { describe, expect, it, vi } from "vite-plus/test";
import type { Goat2PenConnectionTarget } from "@goat2/client-runtime/connection";
import { fetchMobileMediaCapabilities, generateMobileVideo } from "./api";
import {
  openMobileMediaStudio,
} from "./events";
import {
  formatMobileMediaModelLabel,
  formatMobileRatioDescriptor,
  sanitizeMobileMediaError,
} from "./displayFormat";

const FAKE_TARGET = {
  id: "env-1",
  kind: "goat2-pen",
} as unknown as Goat2PenConnectionTarget;

describe("mobile media-gen Pen HTTP client & studio events", () => {
  it("fetches /api/media-gen/capabilities over Pen HTTP tunnel", async () => {
    const fetchFn = vi.fn(async (url: string) => {
      expect(url).toContain("/api/media-gen/capabilities");
      return new Response(JSON.stringify({ models: [] }), {
        status: 200,
        headers: { "Content-Type": "application/json" },
      });
    });
    const caps = await fetchMobileMediaCapabilities(FAKE_TARGET, fetchFn as never);
    expect(caps.models).toEqual([]);
  });

  it("posts /api/media-gen/generate-video with threadId and keyframes", async () => {
    const fetchFn = vi.fn(async (url: string, init?: RequestInit) => {
      expect(url).toContain("/api/media-gen/generate-video");
      const parsed = JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>;
      expect(parsed.threadId).toBe("thr_mob_1");
      expect(parsed.prompt).toBe("Ocean mist at sunrise");
      return new Response(
        JSON.stringify({
          jobId: "job-1",
          kind: "video",
          operation: "generate_video",
          provider: "xai",
          model: "grok-imagine-video-1.5",
          attachmentId: "att-1",
          blobPath: "blobs/att-1.mp4",
          mimeType: "video/mp4",
          sizeBytes: 1024,
          sha256: "abc",
          prompt: "Ocean mist at sunrise",
          referenceCount: 0,
          keyframeCount: 1,
          mediaGen: { kind: "video", attachmentId: "att-1" },
        }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      );
    });

    const result = await generateMobileVideo(
      FAKE_TARGET,
      "thr_mob_1",
      {
        prompt: "Ocean mist at sunrise",
        keyframes: [{ imagePath: "assets/kf.png", timestampSeconds: 2 }],
      },
      fetchFn as never,
    );
    expect(result.attachmentId).toBe("att-1");
    expect(result.kind).toBe("video");
  });

  it("forwards cancellation to the Pen generation request", async () => {
    const controller = new AbortController();
    const fetchFn = vi.fn((_url: string, init?: RequestInit) =>
      new Promise<Response>((_resolve, reject) => {
        init?.signal?.addEventListener("abort", () => reject(Object.assign(new Error("aborted"), { name: "AbortError" })));
      }),
    );
    const pending = generateMobileVideo(FAKE_TARGET, "thr_1", { prompt: "test" }, fetchFn as never, controller.signal);
    expect(fetchFn.mock.calls[0]?.[1]?.signal).toBe(controller.signal);
    controller.abort();
    await expect(pending).rejects.toMatchObject({ name: "AbortError" });
  });

  it("opens and closes studio prefill events without throwing in Hermes/Node", () => {
    openMobileMediaStudio({ environmentId: "env-1" as never, mode: "video", prompt: "Orbiting camera" });
  });

  it("formats provider/model labels, ratio descriptors and raw errors without leaking technical slugs", () => {
    const gt = (source: string) => source;
    expect(formatMobileMediaModelLabel("codex_cli", "codex-cli-image", {
      models: [{ provider: "codex_cli", modelId: "codex-cli-image", displayName: "Codex CLI Image" } as never],
      providers: [{ provider: "codex_cli", displayName: "Codex (ChatGPT)" } as never],
    })).toBe("Codex (ChatGPT) · Codex CLI Image");
    expect(formatMobileMediaModelLabel("xai", "grok-imagine-video-1.5")).toBe("xAI · grok-imagine-video-1.5");
    expect(formatMobileRatioDescriptor("16:9", gt)).toBe("Widescreen");
    expect(formatMobileRatioDescriptor("1:1", gt)).toBe("Square");
    expect(sanitizeMobileMediaError('{"error":"rate_limit_exceeded"}', "Generation failed", gt)).toBe(
      "Too many requests. Please wait a moment and try again.",
    );
    expect(sanitizeMobileMediaError("HTTP 503 Service Unavailable", "Generation failed", gt)).toBe(
      "Generation failed",
    );
    expect(sanitizeMobileMediaError("Quota exceeded", "Generation failed", gt)).toBe("Quota exceeded");
  });
});
