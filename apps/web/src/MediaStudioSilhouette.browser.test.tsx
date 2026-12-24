import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import "./app.css";
import "./index.css";
import "./lift-entry.css";
import { loadWebLocale, setWebLocaleForTest } from "./i18n/index.ts";
import { MediaStudioMode } from "./slot-features/media-studio/MediaStudioMode.tsx";
import { ModePicker } from "./slot-features/media-studio/MediaStudioOptions.tsx";

// Media Studio keeps its silhouette: the prompt bar's option chips and the sidebar's Size and Quality sections keep
// their slots for a model with no choices (dimmed Auto that says why on hover, focus and in its label), the Size popover
// keeps its size across models (PHIL-04), and the providers pane fits the studio's width instead of a fixed 288px
// column that squeezed the stage.
(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const BASE = { kind: "image", operations: ["generate_image", "edit_image"], configured: true, maxReferenceImages: 4, supportsTransparentBackground: true, supportsMask: false, supportsSvg: false, supportsFirstFrame: false, supportsLastFrame: false, maxKeyframes: 0, supportsAudio: false, supportsVideoEdit: false, supportsVideoExtend: false, durationsSeconds: [] };
const CAPABILITIES = {
  models: [
    { ...BASE, provider: "codex_cli", modelId: "codex-cli-image", displayName: "Codex CLI Image", routeKind: "byos_cli", routeDetail: "codex CLI", aspectRatios: [], resolutions: [] },
    { ...BASE, provider: "openai", modelId: "gpt-image-test", displayName: "GPT Image Test", routeKind: "byok", routeDetail: "OPENAI_API_KEY", requiredSecretName: "OPENAI_API_KEY", aspectRatios: ["1:1", "16:9"], resolutions: ["1K", "2K"], qualities: ["low", "high"] },
    { ...BASE, provider: "xai", modelId: "grok-test", displayName: "Grok Test", routeKind: "byok", routeDetail: "XAI_API_KEY", requiredSecretName: "XAI_API_KEY", aspectRatios: ["1:1", "4:3", "3:4", "16:9", "9:16", "3:2", "2:3"], resolutions: ["1k", "1.5k", "2k"], qualities: ["low", "medium", "high"] },
  ],
  providers: [
    { provider: "codex_cli", displayName: "Codex (ChatGPT)", routeKind: "byos_cli", detected: true, enabled: true, ready: true, hasStoredKey: false, routeDetail: "codex CLI", cliAuth: "signed_in" },
    { provider: "openai", displayName: "OpenAI", routeKind: "byok", detected: true, enabled: true, ready: true, secretName: "OPENAI_API_KEY", hasStoredKey: true, routeDetail: "OPENAI_API_KEY" },
  ],
};

beforeEach(() => {
  localStorage.clear();
  window.goat2Host = { wsUrl: "ws://127.0.0.1:41234/ws", token: "tok-silhouette" };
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

async function mountStudio(width: number) {
  await page.viewport(width, 820);
  const host = document.createElement("div");
  host.style.width = width + "px";
  host.style.height = "820px";
  host.style.display = "flex";
  document.body.append(host);
  const root = createRoot(host);
  await act(async () => {
    root.render(<MediaStudioMode top={null} rail={null} wrapSidebar={(c) => c} layout={{ railWidth: 44, titlebarInsetLeft: 0 }} openSettings={() => undefined} />);
  });
  return {
    host,
    async unmount() {
      await act(async () => root.unmount());
      host.remove();
    },
  };
}

function rgba(value: string): [number, number, number, number] {
  const parts = value.match(/[\d.]+/g)?.map(Number) ?? [0, 0, 0];
  return [parts[0] ?? 0, parts[1] ?? 0, parts[2] ?? 0, parts[3] ?? 1];
}

function luminance([r, g, b]: readonly number[]): number {
  const lin = (c: number) => ((c /= 255) <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4);
  return 0.2126 * lin(r ?? 0) + 0.7152 * lin(g ?? 0) + 0.0722 * lin(b ?? 0);
}

/** The text's contrast after its own opacity, against the nearest opaque background behind it. */
function contrastOnBackground(el: HTMLElement): number {
  let node: HTMLElement | null = el;
  let bg: [number, number, number, number] = [255, 255, 255, 1];
  while (node) {
    const c = rgba(getComputedStyle(node).backgroundColor);
    if (c[3] >= 0.99) {
      bg = c;
      break;
    }
    node = node.parentElement;
  }
  const fg = rgba(getComputedStyle(el).color);
  const alpha = fg[3] * Number(getComputedStyle(el).opacity);
  const mixed = [0, 1, 2].map((i) => (fg[i] ?? 0) * alpha + (bg[i] ?? 0) * (1 - alpha));
  const [a, b] = [luminance(mixed), luminance(bg)];
  return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
}

const chipSlots = (host: HTMLElement) =>
  [...host.querySelectorAll<HTMLElement>("[data-media-prompt-bar] [data-media-chip]")].map((chip) => chip.dataset.mediaChip);

/** The sidebar shows the chosen model; its list opens in a popover that closes on a pick. */
async function pickModel(host: HTMLElement, modelId: string) {
  await expect.poll(() => host.querySelector("[data-media-sidebar] [data-media-model-open]")).not.toBeNull();
  await act(async () => host.querySelector<HTMLElement>("[data-media-sidebar] [data-media-model-open]")!.click());
  await expect.poll(() => host.querySelector(`[data-media-sidebar] [data-media-model="${modelId}"]`)).not.toBeNull();
  await act(async () => {
    host.querySelector<HTMLElement>(`[data-media-sidebar] [data-media-model="${modelId}"]`)!.click();
  });
  await expect.poll(() => host.querySelector("[data-media-sidebar] [data-media-model-open]")?.getAttribute("aria-expanded")).toBe("false");
}

describe("Media Studio silhouette", () => {
  it("keeps every option chip and sidebar section in place when the model offers no choices", async () => {
    const studio = await mountStudio(1280);
    try {
      const { host } = studio;
      await pickModel(host, "gpt-image-test");
      const withChoices = chipSlots(host);
      expect(withChoices).toEqual(["mode", "reference", "model", "size", "quality", "count"]);
      expect(host.querySelectorAll("[data-media-chip-unavailable]")).toHaveLength(0);
      expect(host.querySelectorAll("[data-media-option-unavailable]")).toHaveLength(0);

      await pickModel(host, "codex-cli-image");
      expect(chipSlots(host)).toEqual(withChoices);
      const unavailable = [...host.querySelectorAll<HTMLElement>("[data-media-chip-unavailable]")];
      expect(unavailable.map((chip) => chip.dataset.mediaChip)).toEqual(["size", "quality"]);
      for (const chip of unavailable) {
        expect(chip.getAttribute("aria-disabled")).toBe("true");
        expect(chip.textContent).toBe("Auto");
        expect(Number(getComputedStyle(chip).opacity)).toBeLessThan(1);
        // Dimmed, still readable: at least 3:1 against what it sits on (N10).
        expect(contrastOnBackground(chip)).toBeGreaterThanOrEqual(3);
        // Inert: pressing it opens no option menu.
        await act(async () => chip.click());
        expect(host.querySelector(".ms-menu")).toBeNull();
      }
      for (const section of ["size", "quality"]) {
        const el = host.querySelector(`[data-media-side-section="${section}"]`);
        expect(el, section).not.toBeNull();
        const dimmed = el!.querySelector("[data-media-option-unavailable] [aria-disabled]");
        expect(dimmed, section).not.toBeNull();
        // The reason lives in the accessible name and the hover/focus hint, never as permanent text (PHIL-02).
        expect(dimmed!.getAttribute("aria-label")).toContain("Set by the model");
        expect(el!.textContent).not.toContain("Set by the model");
      }
    } finally {
      await studio.unmount();
    }
  });

  it("keeps the sections under Size in place across models, and the bar's height when the switch notice shows", async () => {
    const studio = await mountStudio(1280);
    try {
      const { host } = studio;
      const qualityTop = () => Math.round(host.querySelector<HTMLElement>('[data-media-sidebar] [data-media-side-section="quality"]')!.getBoundingClientRect().top);
      const barHeight = () => Math.round(host.querySelector<HTMLElement>("[data-media-prompt-bar]")!.getBoundingClientRect().height);
      await pickModel(host, "grok-test");
      const many = qualityTop();
      await act(async () => host.querySelector<HTMLElement>('[data-media-sidebar] [data-media-ratio="3:2"]')!.click());
      const before = barHeight();
      await pickModel(host, "gpt-image-test");
      expect(qualityTop()).toBe(many);
      // 3:2 is not offered here, so the switch says what changed, floating above the bar.
      await expect.poll(() => host.querySelector("[data-media-switch-notice]")).not.toBeNull();
      expect(barHeight()).toBe(before);
    } finally {
      await studio.unmount();
    }
  });

  it("keeps the Size popover's size across models", async () => {
    const studio = await mountStudio(1280);
    try {
      const { host } = studio;
      const popoverBox = async () => {
        await act(async () => host.querySelector<HTMLElement>('[data-media-chip="size"]')!.click());
        await expect.poll(() => host.querySelector('[data-media-menu="size"]')).not.toBeNull();
        const menu = host.querySelector<HTMLElement>('[data-media-menu="size"]')!;
        await Promise.all(menu.getAnimations().map((animation) => animation.finished));
        // A chosen option on the raised popover uses the raised selected fill, not the floor's (DESIGN.md 2.3).
        expect(getComputedStyle(menu).getPropertyValue("--surface-row-selected")).toBe(getComputedStyle(menu).getPropertyValue("--raised-row-selected"));
        const rect = menu.getBoundingClientRect();
        await act(async () => host.querySelector<HTMLElement>('[data-media-chip="size"]')!.click());
        return { width: Math.round(rect.width), height: Math.round(rect.height) };
      };
      await pickModel(host, "gpt-image-test");
      const few = await popoverBox();
      await pickModel(host, "grok-test");
      const many = await popoverBox();
      expect(many).toEqual(few);
    } finally {
      await studio.unmount();
    }
  });

  it("sizes the providers pane to the studio: a side column when wide, the studio's whole width when narrow", async () => {
    for (const width of [1280, 760]) {
      const studio = await mountStudio(width);
      try {
        const { host } = studio;
        await expect.poll(() => host.querySelector("[data-media-providers-toggle]")).not.toBeNull();
        await act(async () => host.querySelector<HTMLElement>("[data-media-providers-toggle]")!.click());
        await expect.poll(() => host.querySelector("[data-media-providers-panel]")).not.toBeNull();
        const paneEl = host.querySelector<HTMLElement>("[data-media-providers-panel]")!;
        // Measure after the pane's entrance animation settles.
        await Promise.all(paneEl.getAnimations().map((animation) => animation.finished));
        const body = host.querySelector<HTMLElement>(".ms-body")!.getBoundingClientRect();
        const stage = host.querySelector<HTMLElement>(".ms-stage")!.getBoundingClientRect();
        const pane = paneEl.getBoundingClientRect();
        expect(pane.right, `${width}: pane stays inside the studio`).toBeLessThanOrEqual(body.right + 0.5);
        if (body.width > 720) {
          expect(getComputedStyle(paneEl).position).toBe("static");
          expect(pane.width).toBeLessThanOrEqual(288);
          expect(pane.width).toBeGreaterThanOrEqual(240);
          expect(stage.width + pane.width).toBeLessThanOrEqual(body.width + 0.5);
        } else {
          // The pane takes the studio's place; the stage, its prompt bar and menus leave the page and the focus
          // order until the pane closes, so nothing sits half hidden under it.
          expect(Math.abs(pane.width - body.width)).toBeLessThanOrEqual(0.5);
          expect(getComputedStyle(host.querySelector<HTMLElement>(".ms-stage")!).display).toBe("none");
          const prompt = host.querySelector<HTMLTextAreaElement>("[data-media-prompt-input]")!;
          prompt.focus();
          expect(document.activeElement).not.toBe(prompt);
          await act(async () => host.querySelector<HTMLElement>("[data-media-providers-close]")!.click());
          await expect.poll(() => getComputedStyle(host.querySelector<HTMLElement>(".ms-stage")!).display).toBe("flex");
        }
      } finally {
        await studio.unmount();
      }
    }
  });
});
describe("Media Studio controls with the shared look", () => {
  it("shows a focus ring on every studio control and leaves the control in its place", async () => {
    const studio = await mountStudio(1280);
    try {
      const { host } = studio;
      await pickModel(host, "grok-test");
      const controls = {
        generate: "[data-media-generate]",
        row: "[data-media-sidebar] [data-media-model-open]",
        shape: '[data-media-sidebar] [data-media-ratio="1:1"]',
        starter: "[data-media-starter]",
      };
      for (const [name, selector] of Object.entries(controls)) {
        await expect.poll(() => host.querySelector(selector), { message: name }).not.toBeNull();
        const el = host.querySelector<HTMLElement>(selector)!;
        (document.activeElement as HTMLElement | null)?.blur();
        const before = el.getBoundingClientRect();
        const positionBefore = getComputedStyle(el).position;
        const shadowBefore = getComputedStyle(el).boxShadow;
        await act(async () => el.focus({ preventScroll: true }));
        expect(el.matches(":focus-visible"), name).toBe(true);
        const style = getComputedStyle(el);
        expect(style.position, name).toBe(positionBefore);
        if (name === "starter") {
          // The app's shared button draws its ring as a shadow inside its edge: a 1px gap, then the 2px ring.
          expect(shadowBefore, name).not.toMatch(/0px 0px 0px 1px inset, .* 0px 0px 0px 3px inset/);
          await expect.poll(() => getComputedStyle(el).boxShadow, { message: name }).toMatch(/0px 0px 0px 1px inset, .* 0px 0px 0px 3px inset/);
        } else {
          expect(style.outlineStyle, name).toBe("solid");
          expect(style.outlineWidth, name).toBe("2px");
        }
        expect(Math.round(el.getBoundingClientRect().width), name).toBe(Math.round(before.width));
      }
    } finally {
      await studio.unmount();
    }
  });

  it("drops the mode icons together when a German label does not fit, and brings them back with more room", async () => {
    await loadWebLocale("de");
    setWebLocaleForTest("de");
    const group = document.createElement("div");
    group.style.width = "190px";
    document.body.append(group);
    const root = createRoot(group);
    try {
      await act(async () => root.render(<ModePicker mode="image" onChange={() => undefined} />));
      await expect.poll(() => group.querySelector('[data-media-mode="edit"]')?.textContent).toBe("Bearbeiten");
      const segments = () => [...group.querySelectorAll<HTMLElement>("[data-media-mode]")];
      const iconsShown = () => segments().map((segment) => getComputedStyle(segment.querySelector("svg")!).display !== "none");
      await expect.poll(iconsShown).toEqual([false, false, false]);
      // Without the icons the three labels fit in the group.
      const picker = group.querySelector<HTMLElement>("[data-media-mode-picker]")!;
      expect(picker.scrollWidth).toBeLessThanOrEqual(picker.clientWidth + 1);
      group.style.width = "360px";
      await expect.poll(iconsShown).toEqual([true, true, true]);

      // The chosen label is heavier. At the narrowest width that fits with Bild chosen, choosing Bearbeiten is too wide.
      for (let width = 359; picker.scrollWidth <= picker.clientWidth && width > 190; width -= 1) group.style.width = width + "px";
      group.style.width = Number.parseInt(group.style.width, 10) + 1 + "px";
      expect(picker.scrollWidth).toBeLessThanOrEqual(picker.clientWidth);
      await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
      expect(iconsShown()).toEqual([true, true, true]);
      await act(async () => root.render(<ModePicker mode="edit" onChange={() => undefined} />));
      await expect.poll(iconsShown).toEqual([false, false, false]);
    } finally {
      await act(async () => root.unmount());
      group.remove();
      setWebLocaleForTest(null);
    }
  });
});
