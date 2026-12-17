// Phase 18 Permanent Recessed Precision Chromium Browser Gate (DESIGN.md §1–§11, INV-04..INV-10).
// Deterministic computed-style, WAAPI single-owner bot face arbiter, and IntersectionObserver offscreen
// Live Voice Orb assertions — strictly ZERO performance.now() or fixed setTimeout sleeps.
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import "../popup/popupPolish.css";
import "../voice/liveVoiceOrb.css";
import { createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { page } from "vitest/browser";
import { Alert, AlertDescription, AlertTitle } from "../components/ui/alert.tsx";
import { Button } from "../components/ui/button.tsx";
import { BotFaceDrawing } from "../face/BotFaceV1.tsx";
import {
  __resetAppearancePrefsForTests,
  setReducedMotion,
} from "../hooks/useAppearancePrefs.ts";
import { V1I18n } from "../i18n.tsx";
import { ThreadFrame } from "../threads/ThreadFrame.tsx";
import { LiveVoiceOrbCanvas } from "../voice/LiveVoiceOrbCanvas.tsx";

const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  setReducedMotion(false);
  __resetAppearancePrefsForTests();
  const root = document.documentElement;
  root.classList.remove("dark", "light");
  root.removeAttribute("data-theme");
  root.removeAttribute("data-appearance-preset");
  root.removeAttribute("data-liquid-glass");
  root.removeAttribute("data-reduced-motion");
});

function mount(node: ReturnType<typeof createElement>): HTMLElement {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  root.render(node);
  cleanups.push(() => {
    root.unmount();
    host.remove();
  });
  return host;
}

function collectActiveBackdropFilters(root: Element): string[] {
  const hits: string[] = [];
  for (const el of [root, ...root.querySelectorAll("*")]) {
    for (const pseudo of [null, "::before", "::after"] as const) {
      const style = pseudo ? getComputedStyle(el, pseudo) : getComputedStyle(el);
      if (style.backdropFilter && style.backdropFilter !== "none") {
        hits.push(`${el.tagName.toLowerCase()}${pseudo ?? ""}:${style.backdropFilter}`);
      }
    }
  }
  return hits;
}

function activeAnimatedBotFaceRoots(container: ParentNode): HTMLElement[] {
  const faces = [...container.querySelectorAll<HTMLElement>("[data-bot-face]")];
  return faces.filter((face) => {
    const layers = face.querySelectorAll<HTMLElement>(
      "[data-face-eyes], [data-face-eye], [data-face-body]",
    );
    return [...layers].some((layer) =>
      layer.getAnimations().some((anim) => anim.playState === "running"),
    );
  });
}

describe("GOAT 2 Recessed Precision — Phase 18 Chromium Browser Gate", () => {
  it.each(["light", "dark"] as const)(
    "INV-04/06/07: renders core web surfaces with zero default backdrop-filter, >=12px chrome text, Korean --font-sans, opaque overlays, and 14px left-rounded well (%s)",
    async (theme) => {
      await page.viewport(1280, 800);
      document.documentElement.classList.toggle("dark", theme === "dark");
      document.documentElement.classList.toggle("light", theme === "light");
      document.documentElement.setAttribute("data-theme", theme);

      const host = mount(
        createElement(
          V1I18n,
          null,
          createElement(
            "div",
            { "data-v1": "", style: { width: 1200, height: 700, position: "relative" } },
            createElement(ThreadFrame, {
              rail: createElement("div", null, "Rail"),
              lights: createElement("div", null),
              sidebar: createElement("div", { className: "p-2 text-xs" }, "Sidebar"),
              toggle: createElement("button", { type: "button", className: "text-xs" }, "Toggle"),
              bottom: {},
              panel: {},
              stamp: null,
              sidebarWidth: 236,
              header: createElement("span", { className: "text-[13px]" }, "project / thread"),
              main: createElement(
                "div",
                { className: "flex flex-col gap-2 p-4" },
                createElement("p", { className: "text-sm" }, "Recessed Precision Workspace 한국어 본문"),
                createElement("span", { className: "text-xs" }, "12px floor caption"),
                createElement("span", { className: "text-2xs" }, "Clamped 2xs metadata"),
                createElement("span", { className: "text-3xs" }, "Clamped 3xs metadata"),
                createElement(Button, { size: "micro" }, "Micro action"),
                createElement(
                  "div",
                  { "data-slot": "menu-popup", className: "dropdown-glass rounded-lg" },
                  createElement(
                    "div",
                    { className: "p-1" },
                    createElement(
                      "div",
                      { "data-slot": "menu-item", className: "rounded-sm" },
                      "Runtime Mode",
                      createElement("kbd", { "data-slot": "menu-shortcut" }, "⌘M"),
                    ),
                  ),
                ),
                createElement("div", { "data-slot": "dialog-backdrop", className: "dialog-backdrop" }),
                createElement("div", {
                  "data-slot": "dialog-popup",
                  className: "dialog-glass rounded-2xl border",
                }),
                createElement(
                  Alert,
                  { surface: "glass", variant: "warning", "data-gate-alert": "" } as Record<string, unknown>,
                  createElement(AlertTitle, null, "Workspace alert"),
                  createElement(AlertDescription, null, "Opaque in default mode."),
                ),
              ),
            }),
          ),
        ),
      );

      await expect.poll(() => host.querySelector("[data-main-well]")).not.toBeNull();

      // INV-06: Zero computed backdrop-filter across all rendered elements & pseudos in default mode.
      expect(collectActiveBackdropFilters(host)).toEqual([]);

      // INV-06: Opaque default overlays (#FFFFFF Light / #363940 Dark).
      const expectedOverlayBg = theme === "light" ? "rgb(255, 255, 255)" : "rgb(54, 57, 64)";
      const menu = host.querySelector<HTMLElement>('[data-slot="menu-popup"]')!;
      const dialog = host.querySelector<HTMLElement>('[data-slot="dialog-popup"]')!;
      expect(getComputedStyle(menu).backgroundColor).toBe(expectedOverlayBg);
      expect(getComputedStyle(dialog).backgroundColor).toBe(expectedOverlayBg);

      // INV-04: Flush-dock left-only 14px well corners.
      const well = host.querySelector<HTMLElement>("[data-main-well]")!;
      const wellStyle = getComputedStyle(well);
      expect(wellStyle.borderTopLeftRadius).toBe("14px");
      expect(wellStyle.borderBottomLeftRadius).toBe("14px");
      expect(wellStyle.borderTopRightRadius).toBe("0px");
      expect(wellStyle.borderBottomRightRadius).toBe("0px");

      // INV-07: Korean sans fallback stack present in computed --font-sans.
      const computedFontSans = getComputedStyle(document.documentElement)
        .getPropertyValue("--font-sans")
        .trim();
      for (const family of ["Pretendard Variable", "Pretendard", "Apple SD Gothic Neo", "Malgun Gothic"]) {
        expect(computedFontSans).toContain(family);
      }

      // INV-07: Zero <12px computed font-size across rendered chrome text elements.
      for (const el of host.querySelectorAll<HTMLElement>("p, span, button, kbd, [data-slot='menu-item']")) {
        const px = Number.parseFloat(getComputedStyle(el).fontSize);
        expect(px, el.textContent ?? el.tagName).toBeGreaterThanOrEqual(12);
      }
    },
  );

  it("INV-10: enforces <= 1 animating GOAT Bot face per screen via single-owner WAAPI arbiter and pauses under reduced motion", async () => {
    await page.viewport(1280, 800);
    setReducedMotion(false);

    const host = mount(
      createElement(
        "div",
        { style: { display: "flex", gap: 24, padding: 24 } },
        createElement(
          "div",
          { "data-face-slot": "header" },
          createElement(BotFaceDrawing, {
            shape: "goat",
            color: "zinc",
            main: true,
            size: 48,
            place: "header",
            state: "working",
            since: 1000,
            seed: "gate-header",
          }),
        ),
        createElement(
          "div",
          { "data-face-slot": "list" },
          createElement(BotFaceDrawing, {
            shape: "cloud",
            color: "moss",
            main: false,
            size: 36,
            place: "list",
            state: "working",
            since: 2000,
            seed: "gate-list",
          }),
        ),
        createElement(
          "div",
          { "data-face-slot": "rail" },
          createElement(BotFaceDrawing, {
            shape: "goat",
            color: "zinc",
            main: true,
            size: 24,
            place: "rail",
            state: "working",
            since: 3000,
            seed: "gate-rail",
          }),
        ),
      ),
    );

    // Wait for IntersectionObserver + WAAPI arbiter to grant motion to the single highest-ranked face.
    await vi.waitFor(
      () => {
        const active = activeAnimatedBotFaceRoots(host);
        expect(active.length).toBe(1);
      },
      { timeout: 5000 },
    );

    const winners = activeAnimatedBotFaceRoots(host);
    expect(winners.length).toBe(1);
    expect(winners[0]!.closest("[data-face-slot]")?.getAttribute("data-face-slot")).toBe("header");

    // Enabling GOAT reduced motion via setReducedMotion(true) halts all face animations cleanly.
    setReducedMotion(true);
    await vi.waitFor(
      () => {
        expect(activeAnimatedBotFaceRoots(host).length).toBe(0);
      },
      { timeout: 5000 },
    );
  });

  it("INV-10: pauses LiveVoiceOrbCanvas CSS animations and sets data-orb-paused when scrolled offscreen, resuming on re-entry", async () => {
    await page.viewport(1280, 800);
    setReducedMotion(false);

    const wrapper = document.createElement("div");
    wrapper.style.cssText = "position:fixed;top:24px;left:24px;width:64px;height:64px;";
    document.body.append(wrapper);
    const root = createRoot(wrapper);
    root.render(createElement(LiveVoiceOrbCanvas, { visualState: "thinking", muted: false, size: 56 }));
    cleanups.push(() => {
      root.unmount();
      wrapper.remove();
    });

    const orb = () => wrapper.querySelector<HTMLElement>("[data-live-orb]")!;
    const ring = () => wrapper.querySelector<HTMLElement>("[data-orb-ring-sweep]")!;
    const core = () => wrapper.querySelector<HTMLElement>("[data-orb-core]")!;

    await expect.poll(() => orb()).not.toBeNull();
    await expect.poll(() => orb().hasAttribute("data-orb-paused")).toBe(false);
    await expect.poll(() => getComputedStyle(ring()).animationPlayState).toBe("running");

    // Move offscreen: IntersectionObserver sets data-orb-paused and pauses CSS animations.
    wrapper.style.top = "-2000px";
    await expect.poll(() => orb().hasAttribute("data-orb-paused")).toBe(true);
    expect(getComputedStyle(ring()).animationPlayState).toBe("paused");
    expect(getComputedStyle(core()).animationPlayState).toBe("paused");

    // Move back onscreen: resumes cleanly.
    wrapper.style.top = "24px";
    await expect.poll(() => orb().hasAttribute("data-orb-paused")).toBe(false);
    expect(getComputedStyle(ring()).animationPlayState).toBe("running");
  });
});
