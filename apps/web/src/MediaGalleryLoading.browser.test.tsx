// Lane G (PR4) Media Studio gallery, lightbox and loading in Chromium: the page at 1440x900 and 390x844 in light and
// dark (screenshots for the PR, written under .vitest/lane-g/), with image tiles, video still cards and an item whose
// delivered shape differs from the request.
import { act, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import "./app.css";
import "./index.css";
import "./lift-entry.css";
import { MediaStudioMode } from "./slot-features/media-studio/MediaStudioMode.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

function swatch(width: number, height: number, hue: number, cutout = false): string {
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext("2d");
  if (ctx && cutout) {
    // A cut-out: one dark-edged shape on a transparent background.
    ctx.fillStyle = "hsl(" + hue + " 30% 20%)";
    ctx.beginPath();
    ctx.arc(width / 2, height / 2, Math.min(width, height) / 3, 0, Math.PI * 2);
    ctx.fill();
    ctx.fillStyle = "hsl(" + hue + " 45% 62%)";
    ctx.beginPath();
    ctx.arc(width / 2, height / 2, Math.min(width, height) / 3.6, 0, Math.PI * 2);
    ctx.fill();
  } else if (ctx) {
    const gradient = ctx.createLinearGradient(0, 0, width, height);
    gradient.addColorStop(0, "hsl(" + hue + " 30% 36%)");
    gradient.addColorStop(1, "hsl(" + ((hue + 40) % 360) + " 34% 62%)");
    ctx.fillStyle = gradient;
    ctx.fillRect(0, 0, width, height);
    ctx.fillStyle = "hsl(" + hue + " 40% 82%)";
    ctx.beginPath();
    ctx.arc(width / 2, height / 2, Math.min(width, height) / 4, 0, Math.PI * 2);
    ctx.fill();
  }
  return canvas.toDataURL("image/png");
}

const SHAPES: ReadonlyArray<readonly [number, number, string, "image" | "video"]> = [
  [1536, 1024, "16:9", "image"], [1024, 1536, "2:3", "image"], [1280, 720, "16:9", "video"], [1024, 1024, "1:1", "image"],
  [1200, 1500, "4:5", "image"], [720, 1280, "9:16", "video"], [1600, 900, "16:9", "image"], [1024, 1024, "1:1", "image"],
  [1500, 1000, "3:2", "image"], [1920, 1080, "16:9", "video"], [1024, 1280, "4:5", "image"], [1024, 1024, "1:1", "image"],
];

export function shotItems() {
  return SHAPES.map(([w, h, ratio, kind], i) => {
    const src = swatch(Math.round(w / 8), Math.round(h / 8), 18 + i * 29, i === 11);
    const video = kind === "video";
    return {
      id: "ml_" + String(i).padStart(32, "0"), kind, operation: video ? "generate_video" : "generate_image", origin: "studio",
      provider: "openai", model: "gpt-image-2.6-sunburst", prompt: "Quiet studio composition " + (i + 1) + ", soft window light",
      aspectRatio: ratio, width: w, height: h, durationMs: video ? 6000 + i * 1000 : undefined,
      mimeType: video ? "video/mp4" : "image/png", sizeBytes: i === 9 ? 83 * 1024 * 1024 : video ? 6 * 1024 * 1024 : 1_840_000 + i * 9000,
      sha256: "sha-" + i, createdAtMs: 1_766_400_000_000 - i * 60_000, saved: i === 1,
      inputPath: "/library/" + i, fileName: "goat-" + i + (video ? ".mp4" : ".png"), url: src, thumbUrl: video ? undefined : src,
      urlsExpireAtMs: Date.now() + 3_600_000,
      resolution: i === 0 ? "2K" : undefined, quality: i === 0 ? "high" : undefined, outputFormat: i === 0 ? "png" : undefined,
      transparentBackground: i === 11 ? true : undefined,
      // Has its source in the library, so the lightbox shows the Before / After control.
      sourceItemId: i === 11 ? "ml_" + String(3).padStart(32, "0") : undefined,
    };
  });
}

const MODEL = {
  provider: "openai", modelId: "gpt-image-2.6-sunburst", displayName: "GPT Image 2.6", kind: "image", operations: ["generate_image", "edit_image"],
  configured: true, routeKind: "byok", routeDetail: "OPENAI_API_KEY", requiredSecretName: "OPENAI_API_KEY", maxReferenceImages: 4,
  supportsTransparentBackground: true, supportsMask: true, supportsSvg: false, supportsFirstFrame: false, supportsLastFrame: false, maxKeyframes: 0,
  supportsAudio: false, supportsVideoEdit: false, supportsVideoExtend: false, aspectRatios: ["1:1", "16:9", "9:16", "4:5", "3:2"], resolutions: ["1K", "2K"],
  durationsSeconds: [],
};

function stubHost(items: ReturnType<typeof shotItems>) {
  window.goat2Host = { wsUrl: "ws://127.0.0.1:41234/ws", token: "tok-visual" };
  vi.spyOn(globalThis, "fetch").mockImplementation(async (input) => {
    const url = String(input);
    const body = url.endsWith("/api/media-gen/capabilities")
      ? { models: [MODEL], providers: [{ provider: "openai", displayName: "OpenAI", routeKind: "byok", detected: true, enabled: true, ready: true, secretName: "OPENAI_API_KEY", hasStoredKey: true, routeDetail: "OPENAI_API_KEY" }] }
      : { items, total: items.length };
    return new Response(JSON.stringify(body), { status: 200, headers: { "Content-Type": "application/json" } });
  });
}

afterEach(() => {
  delete window.goat2Host;
  vi.restoreAllMocks();
  document.documentElement.classList.remove("dark");
});

const VIEWPORTS = [[1440, 900], [390, 844]] as const;

/** What the workspace frame passes: no inline sidebar when its responsive sidebar is closed (narrow windows). */
function frameSidebar(width: number): ((content: ReactNode) => ReactNode) | null {
  return width < 900 ? null : (content) => content;
}

/** Waits until every picture on screen has loaded and the finite animations have ended, so a screenshot is stable. */
async function settleScreen(): Promise<void> {
  // Pictures below the view are lazy and never load, so only the ones on screen count.
  const onScreen = (img: HTMLImageElement) => {
    const box = img.getBoundingClientRect();
    return box.bottom > 0 && box.top < window.innerHeight;
  };
  await expect.poll(() => [...document.images].filter(onScreen).every((img) => img.complete)).toBe(true);
  await settleAnimations();
}

describe("Media Studio gallery and lightbox screenshots", () => {
  for (const [width, height] of VIEWPORTS) {
    for (const theme of ["light", "dark"] as const) {
      it(theme + " " + width + "x" + height, async () => {
        await page.viewport(width, height);
        document.documentElement.classList.toggle("dark", theme === "dark");
        document.documentElement.style.colorScheme = theme;
        const items = shotItems();
        stubHost(items);
        const host = document.createElement("div");
        host.style.cssText = "width:" + width + "px;height:" + height + "px;display:flex;";
        document.body.append(host);
        const root = createRoot(host);
        try {
          await act(async () => {
            root.render(<MediaStudioMode top={null} rail={null} wrapSidebar={frameSidebar(width)} layout={{ railWidth: 44, titlebarInsetLeft: 0 }} openSettings={() => undefined} />);
          });
          await expect.poll(() => host.querySelectorAll("[data-media-tile]").length).toBe(items.length);
          await settleScreen();
          const name = width + "x" + height + "-" + theme;
          await page.screenshot({ element: host, path: "../../../.vitest/lane-g/gallery-" + name + ".png" });
          await act(async () => {
            (host.querySelector('[data-media-tile="' + items[0]?.id + '"]') as HTMLElement).click();
          });
          await expect.poll(() => {
            const el = document.querySelector("[data-media-lightbox]");
            return el ? Number(getComputedStyle(el).opacity) : 0;
          }).toBeGreaterThanOrEqual(0.99);
          await settleScreen();
          await page.screenshot({ path: "../../../.vitest/lane-g/lightbox-" + name + ".png" });
          await act(async () => {
            window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
          });
          await act(async () => {
            (host.querySelector('[data-media-tile="' + items[9]?.id + '"]') as HTMLElement).click();
          });
          await expect.poll(() => document.querySelector("[data-media-lightbox]")).not.toBeNull();
          await settleScreen();
          await page.screenshot({ path: "../../../.vitest/lane-g/video-" + name + ".png" });
          await act(async () => {
            window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
          });
          // The transparent cut-out sits on a checkerboard in the lightbox too, light on the dark stage (ledger row 15).
          await act(async () => {
            (host.querySelector('[data-media-tile="' + items[11]?.id + '"]') as HTMLElement).click();
          });
          await expect.poll(() => document.querySelector("[data-media-lightbox] .ms-lb-frame[data-transparent]")).not.toBeNull();
          await settleScreen();
          const frame = document.querySelector("[data-media-lightbox] .ms-lb-frame[data-transparent]") as HTMLElement;
          expect(getComputedStyle(frame).backgroundImage).toContain("conic-gradient(rgba(255, 255, 255");
          await page.screenshot({ path: "../../../.vitest/lane-g/transparent-" + name + ".png" });
          if (width < 600) {
            // Ledger N2: at phone width every lightbox, inspector and tile button is a 44 px touch target.
            const small = [...document.querySelectorAll<HTMLElement>(".ms-lb-round, .ms-lb-compare [role=radio], .ms-inspector .ms-icon-btn, .ms-ins-copy")]
              .map((el) => el.getBoundingClientRect())
              .filter((box) => box.width > 0 && (box.width < 44 || box.height < 44));
            expect(document.querySelectorAll(".ms-lb-compare [role=radio]")).toHaveLength(2);
            expect(small).toEqual([]);
          }
          await act(async () => {
            window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
          });
          if (width < 600) {
            const tileButtons = [...host.querySelectorAll<HTMLElement>(".ms-tile .ms-chip-btn")];
            expect(tileButtons.length).toBeGreaterThan(0);
            const small = tileButtons.map((el) => el.getBoundingClientRect()).filter((box) => box.width < 44 || box.height < 44);
            expect(small).toEqual([]);
          }
        } finally {
          await act(async () => root.unmount());
          host.remove();
        }
      });
    }
  }
});


async function pngBytes(width: number, height: number, hue: number): Promise<Uint8Array> {
  const response = await fetch(swatch(width, height, hue));
  return new Uint8Array(await response.arrayBuffer());
}

async function settleAnimations(): Promise<void> {
  // Endless loops (the loading shimmer) never finish; wait only for the finite enter/exit/swap animations.
  const finite = document.getAnimations().filter((animation) => animation.effect?.getTiming().iterations !== Number.POSITIVE_INFINITY);
  await Promise.all(finite.map((animation) => animation.finished.catch(() => undefined)));
}

function hostedStudio(items: ReturnType<typeof shotItems>, pen: typeof fetch) {
  const api = (async (input: RequestInfo | URL) => {
    const url = String(input);
    const body = url.endsWith("/api/media-gen/capabilities") ? { models: [MODEL], providers: [] } : { items, total: items.length };
    return new Response(JSON.stringify(body), { status: 200, headers: { "Content-Type": "application/json" } });
  }) as typeof fetch;
  return api;
}

async function mountHosted(items: ReturnType<typeof shotItems>, pen: typeof fetch, width = 1440, height = 900) {
  const hosted = await import("./hosted/hostedHttp.ts");
  const { mediaStudioStore } = await import("./media-gen/studio.ts");
  hosted.setHostedHttpSource(() => hostedStudio(items, pen), () => pen);
  const host = document.createElement("div");
  host.style.cssText = "width:" + width + "px;height:" + height + "px;display:flex;";
  document.body.append(host);
  const root = createRoot(host);
  await act(async () => {
    root.render(<MediaStudioMode top={null} rail={null} wrapSidebar={frameSidebar(width)} layout={{ railWidth: 44, titlebarInsetLeft: 0 }} openSettings={() => undefined} />);
  });
  // The studio store outlives a mount (module state): load this test's library.
  await act(async () => {
    await mediaStudioStore().refresh();
  });
  await expect.poll(() => host.querySelectorAll("[data-media-tile]").length).toBe(items.length);
  return {
    host,
    unmount: async () => {
      await act(async () => root.unmount());
      host.remove();
      hosted.setHostedHttpSource(null);
      hosted.clearHostedAssetBlobs();
    },
  };
}

function hostedItems(count: number) {
  const shapes = shotItems();
  return Array.from({ length: count }, (_, i) => {
    const base = shapes[i % shapes.length] ?? shapes[0];
    const id = "ml_" + String(i).padStart(32, "0");
    return {
      ...base,
      id,
      sha256: "sha-" + i,
      url: "/api/media-gen/file/full-" + i,
      ...(base?.kind === "video" ? { thumbUrl: undefined } : { thumbUrl: "/api/media-gen/file/thumb-" + i }),
    } as ReturnType<typeof shotItems>[number];
  });
}

describe("Media Studio loading in Chromium", () => {
  it("keeps tile boxes and the lightbox box still while the original replaces the preview", async () => {
    await page.viewport(1440, 900);
    const items = hostedItems(12);
    const preview = await pngBytes(192, 128, 30);
    const original = await pngBytes(768, 512, 30);
    let releaseOriginal: () => void = () => undefined;
    const originalGate = new Promise<void>((resolve) => {
      releaseOriginal = resolve;
    });
    const pen = (async (input: RequestInfo | URL) => {
      const url = String(input);
      if (url.includes("/full-")) await originalGate;
      const bytes = url.includes("/full-") ? original : preview;
      return new Response(bytes.slice(), { status: 200, headers: { "content-type": "image/png", "content-length": String(bytes.byteLength) } });
    }) as typeof fetch;
    const view = await mountHosted(items, pen);
    try {
      const tile = view.host.querySelector('[data-media-tile="' + items[0]?.id + '"]') as HTMLElement;
      // The box is reserved from the recorded shape before any byte arrives, and the loaded image does not change it.
      const before = tile.getBoundingClientRect();
      expect(Math.abs(before.width / before.height - 1536 / 1024)).toBeLessThan(0.01);
      await expect.poll(() => tile.getAttribute("data-media-file")).toBe("ready");
      await expect.poll(() => (tile.querySelector("img") as HTMLImageElement | null)?.complete === true).toBe(true);
      const after = tile.getBoundingClientRect();
      expect(Math.abs(after.width / after.height - 1536 / 1024)).toBeLessThan(0.01);

      await act(async () => tile.click());
      await expect.poll(() => document.querySelector('[data-media-lb-frame] [data-layer="preview"]')).not.toBeNull();
      await settleAnimations();
      const frame = document.querySelector("[data-media-lb-frame]") as HTMLElement;
      expect(frame.getAttribute("data-media-lb-original")).toBe("loading");
      expect(document.querySelector('[data-media-lb-status="loading"]')).not.toBeNull();
      const opened = frame.getBoundingClientRect();

      releaseOriginal();
      await expect.poll(() => frame.getAttribute("data-media-lb-original")).toBe("shown");
      await settleAnimations();
      const swapped = frame.getBoundingClientRect();
      expect([swapped.x, swapped.y, swapped.width, swapped.height]).toEqual([opened.x, opened.y, opened.width, opened.height]);
      // The box takes the recorded shape (1536x1024), not the preview's natural 192x128.
      expect(Math.abs(swapped.width / swapped.height - 1536 / 1024)).toBeLessThan(0.01);
      expect(swapped.width).toBeGreaterThan(600);
      await act(async () => {
        window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
      });
    } finally {
      await view.unmount();
    }
  });

  it("on the hosted web, fetches only tiles near the scroller's view and more only after scrolling", async () => {
    await page.viewport(1440, 900);
    const items = hostedItems(60);
    const png = await pngBytes(48, 48, 200);
    const requests: string[] = [];
    const pen = (async (input: RequestInfo | URL) => {
      requests.push(String(input));
      return new Response(png.slice(), { status: 200, headers: { "content-type": "image/png", "content-length": String(png.byteLength) } });
    }) as typeof fetch;
    const view = await mountHosted(items, pen);
    try {
      await expect.poll(() => requests.length, { timeout: 4000 }).toBeGreaterThan(0);
      // discipline-allow: test-fixed-sleep quiet window: proves no further request follows, no child process or deadline
      await new Promise((resolve) => setTimeout(resolve, 600));
      const firstPaint = requests.length;
      expect(requests.every((url) => url.includes("/thumb-"))).toBe(true);
      expect(firstPaint).toBeLessThan(45);
      const scroller = view.host.querySelector(".ms-canvas") as HTMLElement;
      await act(async () => {
        scroller.scrollTop = scroller.scrollHeight;
      });
      await expect.poll(() => requests.length, { timeout: 4000 }).toBeGreaterThan(firstPaint);
      // discipline-allow: test-fixed-sleep quiet window: proves no further request follows, no child process or deadline
      await new Promise((resolve) => setTimeout(resolve, 600));
      expect(requests.every((url) => url.includes("/thumb-"))).toBe(true);
      expect(new Set(requests).size).toBe(requests.length);
    } finally {
      await view.unmount();
    }
  });
});

describe("Media Studio hosted web states, screenshots", () => {
  for (const [width, height] of VIEWPORTS) {
    for (const theme of ["light", "dark"] as const) {
      it("hosted " + theme + " " + width + "x" + height, async () => {
        await page.viewport(width, height);
        document.documentElement.classList.toggle("dark", theme === "dark");
        document.documentElement.style.colorScheme = theme;
        const items = hostedItems(12);
        const bytesById = new Map<string, Uint8Array>();
        for (const [i, shape] of shotItems().entries()) {
          if (shape.kind === "image") bytesById.set(String(i), await pngBytes(Math.round((shape.width ?? 800) / 8), Math.round((shape.height ?? 800) / 8), 18 + i * 29));
        }
        const pen = (async (input: RequestInfo | URL) => {
          const url = String(input);
          // Video files never answer here, so an opened video shows its loading state.
          if (url.includes("/full-") && items[Number(url.split("-").pop())]?.kind === "video") return new Promise<Response>(() => undefined);
          const bytes = bytesById.get(url.split("-").pop() ?? "") ?? new Uint8Array([0]);
          return new Response(bytes.slice(), { status: 200, headers: { "content-type": "image/png", "content-length": String(bytes.byteLength) } });
        }) as typeof fetch;
        const view = await mountHosted(items, pen, width, height);
        const name = width + "x" + height + "-" + theme;
        try {
          await expect.poll(() => view.host.querySelectorAll("[data-media-tile] img").length).toBeGreaterThan(0);
          await settleScreen();
          await page.screenshot({ element: view.host, path: "../../../.vitest/lane-g/hosted-gallery-" + name + ".png" });
          for (const [index, shot] of [[9, "hosted-video-too-large"], [2, "hosted-video-loading"]] as const) {
            await act(async () => {
              (view.host.querySelector('[data-media-tile="' + items[index]?.id + '"]') as HTMLElement).click();
            });
            await expect.poll(() => document.querySelector("[data-media-lb-video]")).not.toBeNull();
            await settleAnimations();
            if (index === 9) {
              expect(document.querySelector("[data-media-too-large]")?.textContent).toContain("83");
              expect(document.querySelector('[data-media-action="copy-location"]')).not.toBeNull();
              expect(document.querySelector('.ms-lightbox [data-media-action="download"]')).toBeNull();
            }
            await page.screenshot({ path: "../../../.vitest/lane-g/" + shot + "-" + name + ".png" });
            await act(async () => {
              window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
            });
            await settleAnimations();
          }
        } finally {
          await view.unmount();
          document.documentElement.classList.remove("dark");
        }
      });
    }
  }
});

describe("Media Studio gallery above the prompt dock (ledger row 9)", () => {
  for (const [width, height] of VIEWPORTS) {
    it("the last row clears the dock and can be pressed at " + width + "x" + height, async () => {
      await page.viewport(width, height);
      const items = shotItems();
      stubHost(items);
      const host = document.createElement("div");
      host.style.cssText = "width:" + width + "px;height:" + height + "px;display:flex;";
      document.body.append(host);
      const root = createRoot(host);
      try {
        await act(async () => {
          root.render(<MediaStudioMode top={null} rail={null} wrapSidebar={frameSidebar(width)} layout={{ railWidth: 44, titlebarInsetLeft: 0 }} openSettings={() => undefined} />);
        });
        const { mediaStudioStore } = await import("./media-gen/studio.ts");
        await act(async () => {
          await mediaStudioStore().refresh();
        });
        await expect.poll(() => host.querySelectorAll("[data-media-tile]").length).toBe(items.length);
        await expect.poll(() => Number(host.querySelector("[data-media-gallery]")?.getAttribute("data-media-dock-clearance") ?? 0)).toBeGreaterThan(0);
        const scroller = host.querySelector(".ms-canvas") as HTMLElement;
        await act(async () => {
          scroller.scrollTop = scroller.scrollHeight;
        });
        await expect.poll(() => scroller.scrollHeight - scroller.clientHeight - scroller.scrollTop).toBeLessThanOrEqual(1);
        const dockTop = (host.querySelector(".ms-dock") as HTMLElement).getBoundingClientRect().top;
        const tiles = [...host.querySelectorAll<HTMLElement>("[data-media-tile]")];
        const lowest = tiles.reduce((a, b) => (b.getBoundingClientRect().bottom > a.getBoundingClientRect().bottom ? b : a));
        const rect = lowest.getBoundingClientRect();
        expect(rect.bottom).toBeLessThanOrEqual(dockTop);
        const hit = document.elementFromPoint(rect.left + rect.width / 2, rect.bottom - 4);
        expect(hit && lowest.contains(hit)).toBe(true);
      } finally {
        await act(async () => root.unmount());
        host.remove();
      }
    });
  }
});
