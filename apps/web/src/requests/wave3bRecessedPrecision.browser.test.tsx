// Chromium WCAG AA contrast check for Stop-button destructive hover in Light and Dark themes.
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { PreviewSessionCards, type PreviewCard } from "../preview-sessions/PreviewSessionStack.tsx";

let root: Root | null = null;
let host: HTMLDivElement | null = null;
let prevRootFontSize = "";

function mount(node: React.ReactNode): HTMLDivElement {
  prevRootFontSize = document.documentElement.style.fontSize;
  document.documentElement.style.fontSize = "14px";
  const container = document.createElement("div");
  container.setAttribute("data-v1", "");
  document.body.appendChild(container);
  host = container;
  root = createRoot(container);
  act(() => {
    root!.render(node);
  });
  return container;
}

function parseOpaqueRgb(color: string): [number, number, number] {
  const srgb = color.match(/color\(srgb\s+([\d.]+)\s+([\d.]+)\s+([\d.]+)(?:\s*\/\s*([\d.]+))?\s*\)/);
  if (srgb) {
    const alpha = srgb[4] === undefined ? 1 : Number(srgb[4]);
    if (alpha < 0.99) throw new Error(`Expected opaque color (alpha >= 0.99), got: ${color}`);
    return [Number(srgb[1]) * 255, Number(srgb[2]) * 255, Number(srgb[3]) * 255];
  }
  const match = color.match(/rgba?\(\s*([\d.]+)[,\s]+([\d.]+)[,\s]+([\d.]+)(?:[\s,/]+([\d.]+))?\s*\)/);
  if (!match) throw new Error(`Expected rgb()/rgba()/color(srgb ...) color, got: ${color}`);
  const alpha = match[4] === undefined ? 1 : Number(match[4]);
  if (alpha < 0.99) throw new Error(`Expected opaque color (alpha >= 0.99), got: ${color}`);
  return [Number(match[1]), Number(match[2]), Number(match[3])];
}

function relativeLuminance([r, g, b]: [number, number, number]): number {
  const channel = (v: number) => {
    const s = v / 255;
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  };
  return 0.2126 * channel(r) + 0.7152 * channel(g) + 0.0722 * channel(b);
}

function contrastRatio(a: string, b: string): number {
  const l1 = relativeLuminance(parseOpaqueRgb(a));
  const l2 = relativeLuminance(parseOpaqueRgb(b));
  return (Math.max(l1, l2) + 0.05) / (Math.min(l1, l2) + 0.05);
}

afterEach(() => {
  if (root) {
    act(() => root!.unmount());
    root = null;
  }
  if (host) {
    host.remove();
    host = null;
  }
  document.documentElement.style.fontSize = prevRootFontSize;
  document.documentElement.classList.remove("dark");
  document.documentElement.removeAttribute("data-dark-brightness");
  document.documentElement.style.removeProperty("--dark-lift");
});

describe("Stop-button destructive hover WCAG AA contrast", () => {
  it("maintains >= 4.5:1 Stop-button destructive hover contrast in both Light and Dark themes", () => {
    const card: PreviewCard = {
      id: "card-1",
      threadId: "t-1",
      target: "Notes",
      thread: "Work",
      status: "working",
      kind: "desktop",
    };
    const dom = mount(
      <PreviewSessionCards
        cards={[card]}
        stopped={false}
        onStop={() => {}}
        onTakeOver={() => {}}
        onResume={() => {}}
      />,
    );
    const stopBtn = dom.querySelector<HTMLButtonElement>('button[aria-label="Stop"]')!;
    expect(stopBtn.className).toContain("hover:bg-(--danger-fill)");
    expect(stopBtn.className).toContain("hover:text-(--fg-on-danger)");
    expect(stopBtn.className).not.toContain("hover:text-foreground");

    // Verify the exact token pair (--danger-fill under --fg-on-danger) passes WCAG AA in Light & Dark modes.
    for (const mode of [
      { dark: false, lift: null },
      { dark: true, lift: null },
      { dark: true, lift: "50%" },
      { dark: true, lift: "100%" },
    ]) {
      document.documentElement.classList.toggle("dark", mode.dark);
      if (mode.lift) {
        document.documentElement.setAttribute("data-dark-brightness", mode.lift);
        document.documentElement.style.setProperty("--dark-lift", mode.lift);
      } else {
        document.documentElement.removeAttribute("data-dark-brightness");
        document.documentElement.style.removeProperty("--dark-lift");
      }
      const probe = document.createElement("div");
      probe.className = "bg-(--danger-fill) text-(--fg-on-danger)";
      dom.appendChild(probe);
      const style = getComputedStyle(probe);
      const ratio = contrastRatio(style.backgroundColor, style.color);
      probe.remove();
      expect(ratio, `dark=${mode.dark} lift=${mode.lift} destructive hover contrast`).toBeGreaterThanOrEqual(4.5);
    }
  });
});
