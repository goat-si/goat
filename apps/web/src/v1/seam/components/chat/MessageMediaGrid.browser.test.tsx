import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { EnvironmentId } from "@goat2/contracts";
import "../../../../app.css";
import "../../../index.css";
import "../../v1-entry.css";
import type { ChatImageAttachment } from "../../../types.ts";
import { ComposerAttachmentStrip } from "../../goat2/composer/ComposerAttachmentStrip.tsx";
import { V1I18n } from "../../goat2/i18n.tsx";
import { ChatMarkdownDirectMedia } from "./ChatMarkdownMedia.tsx";
import { MessageMediaGrid } from "./MessageMediaGrid.tsx";

const ENV_ID = EnvironmentId.make("goat2-local");

function makeDataPng(width: number, height: number, fill: string, label: string): string {
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext("2d");
  if (ctx) {
    ctx.fillStyle = fill;
    ctx.fillRect(0, 0, width, height);
    ctx.strokeStyle = "rgba(255,255,255,0.28)";
    ctx.lineWidth = 6;
    ctx.strokeRect(12, 12, width - 24, height - 24);
    ctx.fillStyle = "#ffffff";
    ctx.font = "600 28px system-ui, sans-serif";
    ctx.fillText(label, 28, Math.round(height / 2));
  }
  return canvas.toDataURL("image/png");
}

let cleanup: (() => void) | null = null;

function mount(node: React.ReactElement): HTMLDivElement {
  cleanup?.();
  const container = document.createElement("div");
  container.setAttribute("data-v1", "");
  container.className = "min-h-screen w-full bg-background p-4 text-foreground";
  document.body.appendChild(container);
  const root: Root = createRoot(container);
  act(() => {
    root.render(createElement(V1I18n, null, node));
  });
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
    cleanup = null;
  };
  return container;
}

afterEach(() => {
  cleanup?.();
  document.documentElement.classList.remove("dark");
  document.documentElement.removeAttribute("data-theme");
});

const CASES = [
  { name: "desktop-light", width: 1280, height: 800, dark: false },
  { name: "desktop-dark", width: 1280, height: 800, dark: true },
  { name: "phone-light", width: 390, height: 844, dark: false },
  { name: "phone-dark", width: 390, height: 844, dark: true },
] as const;

describe("S2 Inline Chat Media real browser layout & visual audit", () => {
  for (const variant of CASES) {
    it(`renders single natural-ratio image, 3-image collage, broken-image retry, and composer strip cleanly at ${variant.name}`, async () => {
      await page.viewport(variant.width, variant.height);
      document.documentElement.classList.toggle("dark", variant.dark);
      document.documentElement.setAttribute("data-theme", variant.dark ? "dark" : "light");

      const widePng = makeDataPng(640, 360, "#1d4ed8", "16:9 Wide Screenshot");
      const tallPng = makeDataPng(360, 520, "#047857", "Portrait");
      const sqPng = makeDataPng(420, 420, "#7c3aed", "Chart");

      const singleImage: ChatImageAttachment = {
        type: "image",
        id: "single-1",
        name: "release-dashboard.png",
        mimeType: "image/png",
        sizeBytes: 24000,
        previewUrl: widePng,
      };
      const collageImages: ChatImageAttachment[] = [
        { type: "image", id: "col-1", name: "portrait.png", mimeType: "image/png", sizeBytes: 18000, previewUrl: tallPng },
        { type: "image", id: "col-2", name: "dashboard.png", mimeType: "image/png", sizeBytes: 16000, previewUrl: widePng },
        { type: "image", id: "col-3", name: "metrics.png", mimeType: "image/png", sizeBytes: 14000, previewUrl: sqPng },
      ];
      const brokenImage: ChatImageAttachment = {
        type: "image",
        id: "broken-1",
        name: "missing-capture.png",
        mimeType: "image/png",
        sizeBytes: 1024,
      };

      const container = mount(
        createElement(
          "div",
          { className: "mx-auto flex max-w-2xl flex-col gap-5" },
          // 1. User bubble with single standalone image (natural aspect ratio, NOT squished)
          createElement(
            "div",
            { className: "flex justify-end" },
            createElement(
              "div",
              { className: "max-w-[85%] rounded-2xl bg-message px-4 py-3 text-message-foreground" },
              createElement(MessageMediaGrid, {
                environmentId: ENV_ID,
                images: [singleImage],
                videos: [],
                onImageExpand: vi.fn(),
              }),
              createElement("p", { className: "text-sm" }, "Check the spacing on this wide capture."),
            ),
          ),
          // 2. User bubble with 3-image T3 collage
          createElement(
            "div",
            { className: "flex justify-end" },
            createElement(
              "div",
              { className: "max-w-[85%] rounded-2xl bg-message px-4 py-3 text-message-foreground" },
              createElement(MessageMediaGrid, {
                environmentId: ENV_ID,
                images: collageImages,
                videos: [],
                onImageExpand: vi.fn(),
              }),
              createElement("p", { className: "text-sm" }, "Three captures from the latest run."),
            ),
          ),
          // 3. Broken/unavailable attachment & markdown fallback
          createElement(
            "div",
            { className: "flex flex-col gap-3" },
            createElement(MessageMediaGrid, {
              environmentId: ENV_ID,
              images: [brokenImage],
              videos: [],
              onImageExpand: vi.fn(),
            }),
            createElement(ChatMarkdownDirectMedia, {
              environmentId: ENV_ID,
              uri: "javascript:alert(1)",
              kind: "image",
              alt: "missing-diagram.png",
              copyMarkdown: "![missing-diagram.png](missing-diagram.png)",
              standalone: true,
            }),
          ),
          // 4. Composer strip with image + video tile + file row
          createElement(
            "div",
            { className: "rounded-xl border border-border/80 bg-card p-3" },
            createElement(ComposerAttachmentStrip, {
              items: [
                {
                  id: "cmp-img",
                  type: "image",
                  name: "mock.png",
                  mimeType: "image/png",
                  sizeBytes: 12000,
                  previewUrl: sqPng,
                  status: "ready",
                },
                {
                  id: "cmp-vid",
                  type: "file",
                  name: "screen-demo.mp4",
                  mimeType: "video/mp4",
                  sizeBytes: 2_400_000,
                  previewUrl: "blob:https://example.com/demo",
                  status: "ready",
                },
                {
                  id: "cmp-doc",
                  type: "file",
                  name: "trace.json",
                  mimeType: "application/json",
                  sizeBytes: 4200,
                  status: "ready",
                },
              ],
              onRemove: vi.fn(),
            }),
          ),
        ),
      );

      // Wait for data-URI images to settle layout
      await new Promise((resolve) => setTimeout(resolve, 80));

      // Verify zero horizontal overflow at viewport width
      expect(document.documentElement.scrollWidth).toBeLessThanOrEqual(variant.width + 1);

      // Verify single standalone image is NOT squished to ~100px wide
      const singleImg = container.querySelector<HTMLImageElement>(
        '[data-message-media-grid="single"] img',
      );
      expect(singleImg).not.toBeNull();
      const singleRect = singleImg!.getBoundingClientRect();
      expect(singleRect.width).toBeGreaterThan(200);
      expect(singleRect.height).toBeGreaterThan(110);

      // Verify 3-image collage has pixel-aligned top/bottom edges across left hero and right stack
      const collageTiles = container.querySelectorAll('[data-message-media-grid="collage-3"] [data-message-image-tile]');
      expect(collageTiles.length).toBe(3);
      const heroRect = collageTiles[0]!.getBoundingClientRect();
      const topRightRect = collageTiles[1]!.getBoundingClientRect();
      const bottomRightRect = collageTiles[2]!.getBoundingClientRect();
      expect(Math.abs(heroRect.top - topRightRect.top)).toBeLessThanOrEqual(2);
      expect(Math.abs(heroRect.bottom - bottomRightRect.bottom)).toBeLessThanOrEqual(2);
      for (const tile of collageTiles) {
        const rect = tile.getBoundingClientRect();
        expect(rect.width).toBeGreaterThan(80);
        expect(rect.height).toBeGreaterThan(60);
        expect(rect.right).toBeLessThanOrEqual(variant.width + 1);
      }

      // Verify composer video tile is rendered
      expect(container.querySelector('[data-composer-attachment="cmp-vid"]')?.getAttribute("data-attachment-type")).toBe(
        "video",
      );

      await page.screenshot({
        path: `../../../../../../../.vitest/s2-inline-media-${variant.name}.png`,
        fullPage: true,
      });
    });
  }
});
