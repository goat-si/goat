// UX audit: the shared "Planned" badge (apps/web/src/planned/Planned.tsx) marks controls that are not built yet. It
// rendered 10.5px text at 4.48:1 in Light, under WCAG 2.2 AA's 4.5:1 and DESIGN.md's 12px floor. A person must be able
// to read why a control does nothing, so the badge text meets both in Light and Dark. Measured on the archive preview's
// badge (files-archive), a Planned surface that ships; Chromium paints the app's own CSS tokens.
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import "../../../../app.css";
import "../../../index.css";
import "../../v1-entry.css";
import { V1I18n } from "../../goat2/i18n.tsx";
import { BinaryFilePreview } from "./BinaryFilePreview.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.documentElement.classList.remove("dark");
});

// Painted contrast: text color composited over every ancestor background from white (CSS colors normalized by canvas).
function badgeText(el: HTMLElement) {
  const ctx = document.createElement("canvas").getContext("2d", { willReadFrequently: true })!;
  const rgba = (css: string) => {
    ctx.clearRect(0, 0, 1, 1);
    ctx.fillStyle = "#000";
    ctx.fillStyle = css;
    ctx.fillRect(0, 0, 1, 1);
    const d = ctx.getImageData(0, 0, 1, 1).data;
    return [d[0]!, d[1]!, d[2]!, d[3]! / 255] as const;
  };
  const over = (top: readonly number[], under: readonly number[]) => [0, 1, 2].map((i) => top[i]! * top[3]! + under[i]! * (1 - top[3]!));
  const chain: Element[] = [];
  for (let node: Element | null = el; node; node = node.parentElement) chain.push(node);
  let bg = [255, 255, 255];
  for (const node of chain.reverse()) {
    const c = rgba(getComputedStyle(node).backgroundColor);
    if (c[3] > 0) bg = over(c, bg);
  }
  const style = getComputedStyle(el);
  const fg = over(rgba(style.color), bg);
  const lum = (c: readonly number[]) => {
    const lin = c.map((v) => { const s = v / 255; return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4; });
    return 0.2126 * lin[0]! + 0.7152 * lin[1]! + 0.0722 * lin[2]!;
  };
  const [a, b] = [lum(fg), lum(bg)].sort((x, y) => y - x);
  return { contrast: (a! + 0.05) / (b! + 0.05), fontSize: parseFloat(style.fontSize), clipped: el.scrollWidth > el.clientWidth + 1 };
}

describe("Planned badge", () => {
  for (const theme of ["light", "dark"] as const) {
    it(`is readable in ${theme}`, () => {
      document.documentElement.classList.toggle("dark", theme === "dark");
      const container = document.createElement("div");
      document.body.append(container);
      const root = createRoot(container);
      act(() => {
        root.render(
          <V1I18n>
            <BinaryFilePreview src="data:," name="logs.zip" kind="archive" />
          </V1I18n>,
        );
      });
      cleanup = () => {
        act(() => root.unmount());
        container.remove();
      };
      const badge = container.querySelector<HTMLElement>('[data-planned-tag="files-archive"]');
      expect(badge).not.toBeNull();
      expect(badge!.textContent).toMatch(/\S/);
      const text = badgeText(badge!);
      expect(text.contrast, "contrast").toBeGreaterThanOrEqual(4.5);
      expect(text.fontSize, "font size").toBeGreaterThanOrEqual(12);
      expect(text.clipped, "text fits the badge").toBe(false);
    });
  }
});
