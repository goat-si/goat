import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import "./app.css";
import "./index.css";
import "./lift-entry.css";
import { MediaStudioMode } from "./slot-features/media-studio/MediaStudioMode.tsx";

// Each prompt-bar menu opens above the chip that opened it, clamped to the bar, and at phone width the scrolling chip
// row fades on the side that has more chips. Both come from ref callbacks, so they must hold whatever React does with
// ref identity (a chip ref detached and attached again in the same commit as the menu).
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const BASE = { kind: "image", operations: ["generate_image", "edit_image"], configured: true, maxReferenceImages: 4, supportsTransparentBackground: true, supportsMask: false, supportsSvg: false, supportsFirstFrame: false, supportsLastFrame: false, maxKeyframes: 0, supportsAudio: false, supportsVideoEdit: false, supportsVideoExtend: false, durationsSeconds: [] };
const CAPABILITIES = {
  models: [
    { ...BASE, provider: "openai", modelId: "gpt-image-test", displayName: "GPT Image 2.6 Sunburst", routeKind: "byok", routeDetail: "OPENAI_API_KEY", requiredSecretName: "OPENAI_API_KEY", aspectRatios: ["1:1", "3:2", "2:3"], resolutions: ["auto", "1024x1024", "1536x1024", "1024x1536"], qualities: ["auto", "low", "medium", "high"], outputFormats: ["png", "jpeg", "webp"], outputSizes: [{ aspectRatio: "1:1", resolution: "1024x1024", width: 1024, height: 1024 }, { aspectRatio: "3:2", resolution: "1536x1024", width: 1536, height: 1024 }, { aspectRatio: "2:3", resolution: "1024x1536", width: 1024, height: 1536 }] },
  ],
  providers: [
    { provider: "openai", displayName: "OpenAI", routeKind: "byok", detected: true, enabled: true, ready: true, secretName: "OPENAI_API_KEY", hasStoredKey: true, routeDetail: "OPENAI_API_KEY" },
  ],
};

beforeEach(() => {
  localStorage.clear();
  window.goat2Host = { wsUrl: "ws://127.0.0.1:41234/ws", token: "tok-placement" };
  vi.spyOn(globalThis, "fetch").mockImplementation(async (input) => {
    const body = String(input).endsWith("/api/media-gen/capabilities") ? CAPABILITIES : { items: [], total: 0 };
    return new Response(JSON.stringify(body), { status: 200, headers: { "Content-Type": "application/json" } });
  });
});

afterEach(() => {
  delete window.goat2Host;
  vi.restoreAllMocks();
  localStorage.clear();
});

async function mountStudio(width: number, narrow: boolean) {
  await page.viewport(width, 844);
  const host = document.createElement("div");
  host.style.width = width + "px";
  host.style.height = "844px";
  host.style.display = "flex";
  document.body.append(host);
  const root = createRoot(host);
  await act(async () => {
    root.render(<MediaStudioMode top={null} rail={null} wrapSidebar={narrow ? null : (c) => c} layout={{ railWidth: 44, titlebarInsetLeft: 0 }} openSettings={() => undefined} />);
  });
  await expect.poll(() => host.querySelector('[data-media-prompt-bar] [data-media-chip="size"]')).not.toBeNull();
  return {
    host,
    async unmount() {
      await act(async () => root.unmount());
      host.remove();
    },
  };
}

const chipIn = (host: HTMLElement, chip: string) => host.querySelector<HTMLElement>('[data-media-prompt-bar] [data-media-chip="' + chip + '"]')!;

describe("Media Studio prompt-bar menus and chip row", () => {
  it("opens each option menu above its own chip, clamped to the bar", async () => {
    const studio = await mountStudio(1440, false);
    try {
      const { host } = studio;
      const dock = host.querySelector<HTMLElement>("[data-media-prompt-bar]")!;
      await expect.poll(() => host.querySelector('[data-media-prompt-bar] [data-media-chip="model"]')).not.toBeNull();
      for (const chip of ["size", "quality", "count"]) {
        await act(async () => chipIn(host, chip).click());
        await expect.poll(() => host.querySelector('[data-media-menu="' + chip + '"]')).not.toBeNull();
        const menu = host.querySelector<HTMLElement>('[data-media-menu="' + chip + '"]')!;
        await Promise.all(menu.getAnimations().map((animation) => animation.finished));
        const chipLeft = chipIn(host, chip).getBoundingClientRect().left;
        const bar = dock.getBoundingClientRect();
        const box = menu.getBoundingClientRect();
        const expected = Math.min(chipLeft, bar.right - box.width);
        expect(Math.abs(box.left - expected), chip).toBeLessThanOrEqual(1);
        expect(box.left, chip).toBeGreaterThan(bar.left + 1);
        expect(box.right, chip).toBeLessThanOrEqual(bar.right + 1);
        // The menu took focus once; a later render does not pull focus back from a control inside it.
        expect(menu.contains(document.activeElement), chip).toBe(true);
        await act(async () => chipIn(host, chip).click());
        await expect.poll(() => host.querySelector(".ms-menu")).toBeNull();
      }
    } finally {
      await studio.unmount();
    }
  });

  it("keeps an open menu above its chip when the chips move under it", async () => {
    const studio = await mountStudio(1440, false);
    try {
      const { host } = studio;
      // Opened before the model has loaded: the model chip then appears and pushes Size to the right.
      await act(async () => chipIn(host, "size").click());
      await expect.poll(() => host.querySelector('[data-media-prompt-bar] [data-media-chip="model"]')).not.toBeNull();
      const menu = host.querySelector<HTMLElement>('[data-media-menu="size"]')!;
      await expect.poll(() => Math.abs(menu.getBoundingClientRect().left - chipIn(host, "size").getBoundingClientRect().left)).toBeLessThanOrEqual(1);
    } finally {
      await studio.unmount();
    }
  });

  it("gives every bar control and the sheet's Close a 44 px touch target at 390 px", async () => {
    const studio = await mountStudio(390, true);
    try {
      const { host } = studio;
      await expect.poll(() => host.querySelector('[data-media-prompt-bar] [data-media-chip="model"]')).not.toBeNull();
      const row = host.querySelector<HTMLElement>("[data-media-prompt-bar] .ms-capsule-chips")!.getBoundingClientRect();
      const chips = [...host.querySelectorAll<HTMLElement>("[data-media-prompt-bar] [data-media-chip]")];
      let checked = 0;
      for (const chip of chips) {
        const box = chip.getBoundingClientRect();
        const x = box.left + box.width / 2;
        if (chip.closest(".ms-capsule-chips") && (x < row.left + 24 || x > row.right - 24)) continue;
        const y = box.top + box.height / 2;
        for (const dy of [-21, 21]) {
          expect(document.elementFromPoint(x, y + dy)?.closest("[data-media-chip]"), chip.dataset.mediaChip + " " + dy).toBe(chip);
        }
        checked += 1;
      }
      expect(checked).toBeGreaterThanOrEqual(3);
      const generate = host.querySelector<HTMLElement>("[data-media-generate]")!.getBoundingClientRect();
      expect(generate.height).toBeGreaterThanOrEqual(44);
      await act(async () => chipIn(host, "options").click());
      const close = host.querySelector<HTMLElement>("[data-media-options-close]")!;
      const box = close.getBoundingClientRect();
      for (const [dx, dy] of [[-21, 0], [21, 0], [0, -21], [0, 21]] as const) {
        expect(document.elementFromPoint(box.left + box.width / 2 + dx, box.top + box.height / 2 + dy)?.closest("[data-media-options-close]")).toBe(close);
      }
    } finally {
      await studio.unmount();
    }
  });

  it("fades the 390 px chip row on the side that has more chips", async () => {
    const studio = await mountStudio(390, true);
    try {
      const { host } = studio;
      const row = host.querySelector<HTMLElement>("[data-media-prompt-bar] .ms-capsule-chips")!;
      await expect.poll(() => row.scrollWidth > row.clientWidth).toBe(true);
      await expect.poll(() => row.getAttribute("data-overflow-end")).toBe("true");
      expect(row.getAttribute("data-overflow-start")).toBe("false");
      expect(getComputedStyle(row).maskImage).not.toBe("none");
      await act(async () => {
        row.scrollLeft = row.scrollWidth;
        row.dispatchEvent(new Event("scroll"));
      });
      await expect.poll(() => row.getAttribute("data-overflow-start")).toBe("true");
      await expect.poll(() => row.getAttribute("data-overflow-end")).toBe("false");
    } finally {
      await studio.unmount();
    }
  });
});
