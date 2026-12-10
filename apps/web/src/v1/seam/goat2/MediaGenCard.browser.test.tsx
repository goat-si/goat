import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { page, userEvent } from "vitest/browser";
import "../../../app.css";
import "../../index.css";
import "../v1-entry.css";
import type { MediaGenCardData } from "@goat2/client";
import { MediaGenCard } from "../../../media-gen/MediaGenCard.tsx";
import { MediaGenStudioDock } from "../../../media-gen/MediaGenStudioPanel.tsx";
import { closeMediaGenStudio, requestOpenMediaGenStudio } from "../../../media-gen/events.ts";
import { ensureMediaCapabilitiesLoaded } from "../../../media-gen/capabilitiesStore.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function makeSampleImageDataUrl(dark: boolean): string {
  const canvas = document.createElement("canvas");
  canvas.width = 640;
  canvas.height = 360;
  const ctx = canvas.getContext("2d");
  if (ctx) {
    ctx.fillStyle = dark ? "#141416" : "#f4f4f6";
    ctx.fillRect(0, 0, 640, 360);
    ctx.strokeStyle = dark ? "#3f3f46" : "#d4d4d8";
    ctx.lineWidth = 2;
    for (let x = 40; x < 640; x += 40) {
      ctx.beginPath();
      ctx.moveTo(x, 0);
      ctx.lineTo(x, 360);
      ctx.stroke();
    }
    ctx.strokeStyle = dark ? "#e4e4e7" : "#18181b";
    ctx.lineWidth = 4;
    ctx.beginPath();
    ctx.arc(320, 180, 78, 0, Math.PI * 2);
    ctx.stroke();
    ctx.beginPath();
    ctx.moveTo(320, 84);
    ctx.lineTo(342, 180);
    ctx.lineTo(320, 276);
    ctx.lineTo(298, 180);
    ctx.closePath();
    ctx.stroke();
  }
  return canvas.toDataURL("image/png");
}

afterEach(() => {
  closeMediaGenStudio();
  delete window.goat2Host;
  vi.restoreAllMocks();
});

describe("MediaGen Web Light & Dark Visual Proof", () => {
  for (const theme of ["light", "dark"] as const) {
    it(`${theme}: renders Image & Video cards + Media Studio panel with zero overflow`, async () => {
      await page.viewport(1280, 1560);
      document.documentElement.classList.toggle("dark", theme === "dark");
      document.documentElement.style.colorScheme = theme;

      window.goat2Host = { wsUrl: "ws://127.0.0.1:41234/ws", token: "tok-visual" };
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
                aspectRatios: ["1:1", "16:9", "4:3"],
                resolutions: ["1K", "2K", "4K"],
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
                aspectRatios: ["16:9", "9:16", "1:1"],
                resolutions: ["480p", "720p"],
                durationsSeconds: [6, 10, 15],
              },
            ],
          }),
          { status: 200, headers: { "Content-Type": "application/json" } },
        ),
      );
      ensureMediaCapabilitiesLoaded(true);

      const imageCard: MediaGenCardData = {
        jobId: "job-img-visual",
        kind: "image",
        operation: "generate_image",
        status: "completed",
        provider: "google",
        model: "gemini-nano-banana-3",
        attachmentId: "att-img-1",
        savedPath: "assets/compass-mark.png",
        mimeType: "image/png",
        width: 1024,
        height: 1024,
        prompt: "Minimal monochrome geometric compass mark on matte drafting grid",
        aspectRatio: "16:9",
        resolution: "2K",
        referenceCount: 2,
        keyframeCount: 0,
        transparentBackground: true,
      };

      const videoCard: MediaGenCardData = {
        jobId: "job-vid-visual",
        kind: "video",
        operation: "generate_video",
        status: "completed",
        provider: "xai",
        model: "grok-imagine-video-1.5",
        attachmentId: "att-vid-1",
        savedPath: "assets/studio-dolly.mp4",
        mimeType: "video/mp4",
        width: 1280,
        height: 720,
        durationMs: 6000,
        prompt: "Slow architectural dolly along brushed aluminum facade in morning mist",
        aspectRatio: "16:9",
        resolution: "720p",
        referenceCount: 2,
        keyframeCount: 3,
        hasAudio: true,
      };

      const host = document.createElement("div");
      host.setAttribute("data-v1", "");
      host.style.width = "1160px";
      host.style.padding = "24px";
      host.style.background = theme === "dark" ? "#0d0d0f" : "#ffffff";
      document.body.append(host);
      const root = createRoot(host);

      try {
        await act(async () => {
          root.render(
            <div className="grid grid-cols-2 items-start gap-6">
              <div className="space-y-4">
                <MediaGenCard
                  threadId="thr_visual"
                  data={imageCard}
                  mediaSrc={makeSampleImageDataUrl(theme === "dark")}
                />
                <MediaGenCard threadId="thr_visual" data={videoCard} />
              </div>
              <div>
                <MediaGenStudioDock threadId="thr_visual" />
              </div>
            </div>,
          );
        });

        await act(async () => {
          requestOpenMediaGenStudio({
            threadId: "thr_visual",
            operation: "generate_video",
            prompt: "Slow architectural dolly along brushed aluminum facade in morning mist",
            aspectRatio: "16:9",
            resolution: "720p",
            referenceImage: "assets/compass-mark.png",
            outputPath: "assets/studio-dolly.mp4",
          });
        });

        await expect.poll(() => host.textContent).toContain("Grok Imagine Video 1.5");

        const saveBtn = host.querySelector<HTMLButtonElement>("button");
        if (saveBtn && saveBtn.textContent?.includes("Save to path")) {
          await act(async () => {
            await userEvent.click(saveBtn);
          });
        }

        expect(host.scrollWidth).toBeLessThanOrEqual(host.clientWidth + 2);
        await page.screenshot({
          element: host,
          path: `../../../../../../.vitest/media-gen-web-${theme}.png`,
        });
      } finally {
        await act(async () => root.unmount());
        host.remove();
      }
    });
  }
});
