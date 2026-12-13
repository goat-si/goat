// UX audit: files GOAT 2 has no viewer for (archives, SQLite, office documents) show a "no preview" state that tells
// the person to save the file and open it elsewhere. That line must be readable: WCAG 2.2 AA's 4.5:1 and DESIGN.md's
// 12px floor, in Light and Dark. Chromium paints the app's own CSS tokens. (It replaced the retired "Planned" badge.)
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import "../../app.css";
import "../../index.css";
import "../../lift-entry.css";
import { V1I18n } from "../../i18n.tsx";
import { BinaryFilePreview } from "./BinaryFilePreview.tsx";
import { OfficeFilePreview } from "./OfficeFilePreview.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.documentElement.classList.remove("dark");
});

// Painted contrast: text color composited over every ancestor background from white (CSS colors normalized by canvas).
function paintedText(el: HTMLElement) {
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

describe("no preview state", () => {
  const cases = [
    ["archive", () => <BinaryFilePreview src="data:," name="logs.tar.gz" kind="archive" />, "gz"],
    ["sqlite", () => <BinaryFilePreview src="data:," name="state.sqlite" kind="sqlite" />, "sqlite"],
    ["office", () => <OfficeFilePreview src="data:," name="report.docx" kind="docx" />, "docx"],
  ] as const;
  for (const theme of ["light", "dark"] as const) {
    for (const [label, preview, extension] of cases) {
      it(`is readable in ${theme} for an ${label} file`, () => {
        document.documentElement.classList.toggle("dark", theme === "dark");
        const container = document.createElement("div");
        document.body.append(container);
        const root = createRoot(container);
        act(() => {
          root.render(<V1I18n>{preview()}</V1I18n>);
        });
        cleanup = () => {
          act(() => root.unmount());
          container.remove();
        };
        const state = container.querySelector<HTMLElement>("[data-no-file-preview]");
        expect(state).not.toBeNull();
        expect(state!.textContent).toContain("No preview for this file");
        const hint = state!.querySelector<HTMLElement>("p:last-child")!;
        expect(hint.textContent).toBe(`Save it to open in an app that supports ${extension} files.`);
        const text = paintedText(hint);
        expect(text.contrast, "contrast").toBeGreaterThanOrEqual(4.5);
        expect(text.fontSize, "font size").toBeGreaterThanOrEqual(12);
      });
    }
  }
});
