// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { MediaGenCardData } from "@goat2/client";
import { MediaGenCard } from "./MediaGenCard.tsx";
import { MediaGenStudioDock, MediaGenStudioTrigger } from "./MediaGenStudioPanel.tsx";
import { closeMediaGenStudio, requestOpenMediaGenStudio } from "./events.ts";
import { ensureMediaCapabilitiesLoaded } from "./capabilitiesStore.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function mount(node: React.ReactElement) {
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => {
    root.render(node);
  });
  return {
    container,
    unmount: () => {
      act(() => root.unmount());
      container.remove();
    },
  };
}

afterEach(() => {
  closeMediaGenStudio();
  delete window.goat2Host;
  vi.restoreAllMocks();
});

describe("MediaGenCard & MediaGenStudioPanel", () => {
  it("renders completed video card with metadata chips, save-path controls, and reroll/edit actions", () => {
    const data: MediaGenCardData = {
      jobId: "job-vid-1",
      kind: "video",
      operation: "generate_video",
      status: "completed",
      provider: "xai",
      model: "grok-imagine-video-1.5",
      attachmentId: "att-vid-1",
      savedPath: "assets/street.mp4",
      mimeType: "video/mp4",
      width: 1280,
      height: 720,
      durationMs: 6000,
      prompt: "Rain-slicked street at dusk",
      aspectRatio: "16:9",
      resolution: "720p",
      referenceCount: 2,
      keyframeCount: 3,
      hasAudio: true,
    };
    const { container, unmount } = mount(
      createElement(MediaGenCard, {
        threadId: "thr_1",
        data,
        mediaSrc: "blob:test-video",
      }),
    );

    expect(container.querySelector("video")?.getAttribute("src")).toBe("blob:test-video");
    expect(container.textContent).toContain("xai · grok-imagine-video-1.5");
    expect(container.textContent).toContain("1280x720");
    expect(container.textContent).toContain("6s");
    expect(container.textContent).toContain("2 refs");
    expect(container.textContent).toContain("3 keyframes");
    expect(container.textContent).toContain("Save to path");
    expect(container.textContent).toContain("Copy path");
    expect(container.textContent).toContain("Re-roll");
    expect(container.textContent).toContain("Edit");
    unmount();
  });

  it("renders running skeleton and failed alert states cleanly", () => {
    const running: MediaGenCardData = {
      kind: "image",
      operation: "generate_image",
      status: "running",
      prompt: "Architectural blueprint",
      referenceCount: 0,
      keyframeCount: 0,
    };
    const m1 = mount(createElement(MediaGenCard, { threadId: "thr_1", data: running }));
    expect(m1.container.querySelector('[data-media-gen-loading="true"]')).not.toBeNull();
    m1.unmount();

    const failed: MediaGenCardData = {
      kind: "video",
      operation: "generate_video",
      status: "failed",
      errorMessage: "Missing XAI_API_KEY in Settings > Secrets.",
      referenceCount: 0,
      keyframeCount: 0,
    };
    const m2 = mount(createElement(MediaGenCard, { threadId: "thr_1", data: failed }));
    expect(m2.container.querySelector('[role="alert"]')?.textContent).toContain("XAI_API_KEY");
    m2.unmount();
  });

  it("opens MediaGenStudioDock on trigger click and shows keyframe/reference controls in Video mode", async () => {
    window.goat2Host = { wsUrl: "ws://127.0.0.1:41234/ws", token: "tok-test" };
    vi.spyOn(globalThis, "fetch").mockResolvedValue(
      new Response(
        JSON.stringify({
          models: [
            {
              provider: "google",
              modelId: "gemini-nano-banana-3",
              displayName: "Nano Banana 3",
              kind: "image",
              operations: ["generate_image", "edit_image"],
              configured: false,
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
              resolutions: ["1K", "2K"],
              durationsSeconds: [],
            },
            {
              provider: "xai",
              modelId: "grok-imagine-video-1.5",
              displayName: "Grok Imagine Video 1.5",
              kind: "video",
              operations: ["generate_video"],
              configured: true,
              requiredSecretName: "XAI_API_KEY",
              maxReferenceImages: 7,
              supportsTransparentBackground: false,
              supportsMask: false,
              supportsSvg: false,
              supportsFirstFrame: true,
              supportsLastFrame: true,
              maxKeyframes: 7,
              supportsAudio: true,
              supportsVideoEdit: true,
              supportsVideoExtend: true,
              aspectRatios: ["16:9", "9:16"],
              resolutions: ["480p", "720p"],
              durationsSeconds: [6, 10, 15],
            },
          ],
        }),
        { status: 200, headers: { "Content-Type": "application/json" } },
      ),
    );
    ensureMediaCapabilitiesLoaded(true);

    const { container, unmount } = mount(
      createElement(
        "div",
        null,
        createElement(MediaGenStudioTrigger, { threadId: "thr_studio_1" }),
        createElement(MediaGenStudioDock, { threadId: "thr_studio_1" }),
      ),
    );

    const trigger = container.querySelector<HTMLButtonElement>('[data-media-gen-trigger="true"]');
    expect(trigger).not.toBeNull();
    act(() => {
      requestOpenMediaGenStudio({
        threadId: "thr_studio_1",
        operation: "generate_video",
        prompt: "Orbital camera over studio desk",
      });
    });

    await vi.waitFor(() => {
      expect(container.querySelector('[data-media-gen-studio="true"]')).not.toBeNull();
      expect(container.textContent).toContain("Keyframes");
    });
    expect(container.textContent).toContain("First frame");
    expect(container.textContent).toContain("Save path (optional)");
    let signal: AbortSignal | null | undefined;
    vi.mocked(globalThis.fetch).mockImplementation((_url, init) => {
      signal = init?.signal;
      return new Promise((_resolve, reject) => {
        signal?.addEventListener("abort", () => reject(Object.assign(new Error("cancelled"), { name: "AbortError" })));
      });
    });
    const generate = [...container.querySelectorAll("button")].find((button) => button.textContent === "Generate");
    expect(generate).toBeDefined();
    await act(async () => { generate?.click(); });
    expect(signal?.aborted).toBe(false);
    unmount();
    expect(signal?.aborted).toBe(true);
  });
});
