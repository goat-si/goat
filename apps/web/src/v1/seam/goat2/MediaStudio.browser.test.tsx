import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import "../../../app.css";
import "../../index.css";
import "../v1-entry.css";
import { MediaStudioMode } from "../../../media-gen/MediaStudioMode.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function swatch(width: number, height: number, hue: number): string {
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext("2d");
  if (ctx) {
    ctx.fillStyle = `hsl(${hue} 32% 42%)`;
    ctx.fillRect(0, 0, width, height);
    ctx.fillStyle = `hsl(${hue} 40% 70%)`;
    ctx.beginPath();
    ctx.arc(width / 2, height / 2, Math.min(width, height) / 4, 0, Math.PI * 2);
    ctx.fill();
  }
  return canvas.toDataURL("image/png");
}

const SHAPES: ReadonlyArray<readonly [number, number, string]> = [
  [1536, 1024, "3:2"], [1024, 1536, "2:3"], [1024, 1024, "1:1"], [1600, 900, "16:9"], [1200, 1500, "4:5"], [1500, 1000, "3:2"],
];

afterEach(() => {
  delete window.goat2Host;
  vi.restoreAllMocks();
});

describe("Media Studio page, light and dark", () => {
  for (const theme of ["light", "dark"] as const) {
    it(`${theme}: gallery, sidebar options and prompt bar fit without overflow`, async () => {
      await page.viewport(1280, 820);
      document.documentElement.classList.toggle("dark", theme === "dark");
      document.documentElement.style.colorScheme = theme;
      window.goat2Host = { wsUrl: "ws://127.0.0.1:41234/ws", token: "tok-visual" };
      const items = SHAPES.map(([w, h, ratio], i) => {
        const src = swatch(w / 8, h / 8, 20 + i * 50);
        return {
          id: `ml_${String(i).padStart(32, "0")}`, kind: "image", operation: "generate_image", origin: "studio",
          provider: "openai", model: "img-1", prompt: `Sample ${i}`, aspectRatio: ratio, width: w, height: h,
          mimeType: "image/png", sizeBytes: 1, sha256: "x", createdAtMs: 1_700_000_000_000 - i, saved: i === 1,
          inputPath: `/x/${i}.png`, fileName: `goat-image-${i}.png`, url: src, thumbUrl: src, urlsExpireAtMs: Date.now() + 3_600_000,
        };
      });
      vi.spyOn(globalThis, "fetch").mockImplementation(async (input) => {
        const url = String(input);
        const body = url.endsWith("/api/media-gen/capabilities")
          ? { models: [{ provider: "openai", modelId: "img-1", displayName: "Image One", kind: "image", operations: ["generate_image", "edit_image"], configured: true, maxReferenceImages: 4, supportsTransparentBackground: false, supportsMask: true, supportsSvg: false, supportsFirstFrame: false, supportsLastFrame: false, maxKeyframes: 0, supportsAudio: false, supportsVideoEdit: false, supportsVideoExtend: false, aspectRatios: ["1:1", "16:9", "9:16", "4:5", "3:2"], resolutions: [], durationsSeconds: [] }] }
          : { items, total: items.length };
        return new Response(JSON.stringify(body), { status: 200, headers: { "Content-Type": "application/json" } });
      });

      const host = document.createElement("div");
      host.style.width = "1180px";
      host.style.height = "780px";
      host.style.display = "flex";
      document.body.append(host);
      const root = createRoot(host);
      try {
        await act(async () => {
          root.render(<MediaStudioMode top={null} rail={null} wrapSidebar={(c) => c} onConnectKey={() => undefined} />);
        });
        await expect.poll(() => host.querySelectorAll("[data-media-tile]").length).toBe(6);
        expect(host.querySelector("[data-media-prompt-bar]")).not.toBeNull();
        expect(host.querySelectorAll("[data-media-ratio]").length).toBe(5);
        expect(host.scrollWidth).toBeLessThanOrEqual(host.clientWidth + 2);
        await page.screenshot({ element: host, path: `../../../../../../.vitest/media-studio-web-${theme}.png` });
      } finally {
        await act(async () => root.unmount());
        host.remove();
      }
    });
  }
});
