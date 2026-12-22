import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import "./app.css";
import "./index.css";
import "./lift-entry.css";
import { MediaStudioMode } from "./slot-features/media-studio/MediaStudioMode.tsx";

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
          provider: "openai", model: "gpt-image-2.6-sunburst", prompt: `Minimal studio composition ${i + 1}`, aspectRatio: ratio, width: w, height: h,
          mimeType: "image/png", sizeBytes: 1, sha256: "x", createdAtMs: 1_700_000_000_000 - i, saved: i === 1,
          inputPath: `/x/${i}.png`, fileName: `goat-image-${i}.png`, url: src, thumbUrl: src, urlsExpireAtMs: Date.now() + 3_600_000,
        };
      });
      vi.spyOn(globalThis, "fetch").mockImplementation(async (input) => {
        const url = String(input);
        if (url.endsWith("/api/media-gen/generate-image")) {
          return new Promise<Response>(() => undefined);
        }
        const body = url.endsWith("/api/media-gen/capabilities")
          ? {
              models: [
                { provider: "codex_cli", modelId: "codex-cli-image", displayName: "Codex CLI Image", kind: "image", operations: ["generate_image", "edit_image"], configured: true, routeKind: "byos_cli", routeDetail: "codex CLI", maxReferenceImages: 4, supportsTransparentBackground: true, supportsMask: false, supportsSvg: false, supportsFirstFrame: false, supportsLastFrame: false, maxKeyframes: 0, supportsAudio: false, supportsVideoEdit: false, supportsVideoExtend: false, aspectRatios: ["1:1", "16:9", "9:16", "4:5", "3:2"], resolutions: [], durationsSeconds: [] },
                { provider: "antigravity_cli", modelId: "antigravity-cli-image", displayName: "Nano Banana (Antigravity)", kind: "image", operations: ["generate_image", "edit_image"], configured: true, routeKind: "byos_cli", routeDetail: "agy CLI", maxReferenceImages: 3, supportsTransparentBackground: false, supportsMask: false, supportsSvg: false, supportsFirstFrame: false, supportsLastFrame: false, maxKeyframes: 0, supportsAudio: false, supportsVideoEdit: false, supportsVideoExtend: false, aspectRatios: ["1:1", "16:9", "9:16", "4:3", "3:4"], resolutions: [], durationsSeconds: [] },
                { provider: "grok_cli", modelId: "grok-cli-image", displayName: "Grok CLI Image", kind: "image", operations: ["generate_image", "edit_image"], configured: true, routeKind: "byos_cli", routeDetail: "grok CLI", maxReferenceImages: 8, supportsTransparentBackground: false, supportsMask: false, supportsSvg: false, supportsFirstFrame: false, supportsLastFrame: false, maxKeyframes: 0, supportsAudio: false, supportsVideoEdit: false, supportsVideoExtend: false, aspectRatios: ["1:1", "16:9", "9:16", "4:3", "3:4"], resolutions: [], durationsSeconds: [] },
                { provider: "google", modelId: "gemini-nano-banana-3", displayName: "Gemini 3 Image", kind: "image", operations: ["generate_image", "edit_image"], configured: true, routeKind: "byok", routeDetail: "GEMINI_API_KEY", requiredSecretName: "GEMINI_API_KEY", maxReferenceImages: 8, supportsTransparentBackground: true, supportsMask: true, supportsSvg: false, supportsFirstFrame: false, supportsLastFrame: false, maxKeyframes: 0, supportsAudio: false, supportsVideoEdit: false, supportsVideoExtend: false, aspectRatios: ["1:1", "16:9", "9:16", "4:3", "3:4"], resolutions: ["1K", "2K"], durationsSeconds: [] },
                { provider: "openai", modelId: "gpt-image-2.6-sunburst", displayName: "GPT Image 2.6", kind: "image", operations: ["generate_image", "edit_image"], configured: true, routeKind: "byok", routeDetail: "OPENAI_API_KEY", requiredSecretName: "OPENAI_API_KEY", maxReferenceImages: 4, supportsTransparentBackground: true, supportsMask: true, supportsSvg: false, supportsFirstFrame: false, supportsLastFrame: false, maxKeyframes: 0, supportsAudio: false, supportsVideoEdit: false, supportsVideoExtend: false, aspectRatios: ["1:1", "16:9", "9:16", "4:5", "3:2"], resolutions: [], durationsSeconds: [] },
                { provider: "xai", modelId: "grok-imagine-image", displayName: "Grok Imagine", kind: "image", operations: ["generate_image", "edit_image"], configured: false, routeKind: "byok", routeDetail: "XAI_API_KEY", requiredSecretName: "XAI_API_KEY", maxReferenceImages: 1, supportsTransparentBackground: false, supportsMask: false, supportsSvg: false, supportsFirstFrame: false, supportsLastFrame: false, maxKeyframes: 0, supportsAudio: false, supportsVideoEdit: false, supportsVideoExtend: false, aspectRatios: ["1:1", "16:9"], resolutions: [], durationsSeconds: [] },
              ],
              providers: [
                { provider: "codex_cli", displayName: "Codex (ChatGPT)", routeKind: "byos_cli", detected: true, enabled: true, ready: true, hasStoredKey: false, routeDetail: "codex CLI" },
                { provider: "antigravity_cli", displayName: "Antigravity (Gemini)", routeKind: "byos_cli", detected: true, enabled: true, ready: true, hasStoredKey: false, routeDetail: "agy CLI" },
                { provider: "grok_cli", displayName: "Grok", routeKind: "byos_cli", detected: true, enabled: true, ready: true, hasStoredKey: false, routeDetail: "grok CLI" },
                { provider: "openai", displayName: "OpenAI", routeKind: "byok", detected: true, enabled: true, ready: true, secretName: "OPENAI_API_KEY", hasStoredKey: true, routeDetail: "OPENAI_API_KEY" },
                { provider: "google", displayName: "Google Gemini", routeKind: "byok", detected: true, enabled: true, ready: true, secretName: "GEMINI_API_KEY", hasStoredKey: false, routeDetail: "GEMINI_API_KEY" },
                { provider: "xai", displayName: "xAI", routeKind: "byok", detected: false, enabled: true, ready: false, secretName: "XAI_API_KEY", hasStoredKey: false, routeDetail: "XAI_API_KEY" },
              ],
            }
          : { items, total: items.length };
        return new Response(JSON.stringify(body), { status: 200, headers: { "Content-Type": "application/json" } });
      });

      const host = document.createElement("div");
      host.style.width = "1280px";
      host.style.height = "820px";
      host.style.display = "flex";
      document.body.append(host);
      const root = createRoot(host);
      try {
        await act(async () => {
          root.render(<MediaStudioMode top={null} rail={null} wrapSidebar={(c) => c} layout={{ railWidth: 44, titlebarInsetLeft: 0 }} openSettings={() => undefined} />);
        });
        await expect.poll(() => host.querySelectorAll("[data-media-tile]").length).toBe(6);
        await expect.poll(() => host.querySelector("[data-media-providers-toggle]")).not.toBeNull();
        await act(async () => {
          (host.querySelector("[data-media-providers-toggle]") as HTMLElement).click();
        });
        await expect.poll(() => host.querySelector("[data-media-providers-panel]")).not.toBeNull();
        expect(host.querySelector("[data-media-prompt-bar]")).not.toBeNull();
        await act(async () => (host.querySelector("[data-media-sidebar] [data-media-model-open]") as HTMLElement).click());
        expect(host.querySelector('[data-media-model="antigravity-cli-image"]')).not.toBeNull();
        expect(host.querySelector('[data-media-model="grok-imagine-image"]')).toBeNull();
        expect(host.querySelectorAll("[data-media-ratio]").length).toBe(5);
        expect(host.scrollWidth).toBeLessThanOrEqual(host.clientWidth + 2);
        // Trigger an in-flight generation card so the gallery screenshot also verifies the pending shimmer card.
        const promptInput = host.querySelector("[data-media-prompt-input]") as HTMLTextAreaElement;
        await act(async () => {
          const setter = Object.getOwnPropertyDescriptor(HTMLTextAreaElement.prototype, "value")?.set;
          setter?.call(promptInput, "Architectural glass atrium at dusk");
          promptInput.dispatchEvent(new Event("input", { bubbles: true }));
        });
        await act(async () => {
          (host.querySelector("[data-media-generate]") as HTMLElement).click();
        });
        await expect.poll(() => host.querySelectorAll("[data-media-pending]").length).toBe(1);
        await page.screenshot({ element: host, path: `../../../.vitest/media-studio-web-${theme}.png` });

        // Open lightbox to verify stage + inspector polish in both light & dark modes.
        await act(async () => {
          (host.querySelector('[data-media-tile="ml_00000000000000000000000000000000"]') as HTMLElement).click();
        });
        await expect.poll(() => document.querySelector("[data-media-lightbox]")).not.toBeNull();
        // Wait for the open transition to reach full opacity before capturing the lightbox screenshot.
        await expect.poll(() => {
          const el = document.querySelector("[data-media-lightbox]");
          return el ? Number(getComputedStyle(el).opacity) : 0;
        }).toBeGreaterThanOrEqual(0.99);
        await page.screenshot({ path: `../../../.vitest/media-studio-lightbox-${theme}.png` });
        await act(async () => {
          window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
        });
        expect(document.querySelector("[data-media-lightbox]")).toBeNull();

        // Cancel the in-flight job so the shared studio store is clean for the next theme pass.
        await act(async () => {
          (host.querySelector('[data-media-pending] [data-media-action="cancel"]') as HTMLElement | null)?.click();
        });
        await expect.poll(() => host.querySelectorAll("[data-media-pending]").length).toBe(0);
      } finally {
        await act(async () => root.unmount());
        host.remove();
      }
    });
  }
});
