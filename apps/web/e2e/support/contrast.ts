// WCAG 2.2 AA (4.5:1) for the text inside the given parts of the page, measured from the computed colours.
import type { Page } from "@playwright/test";

export interface LowContrast {
  readonly text: string;
  readonly ratio: number;
}

/** dangerProbe: also measures the theme's error colour there, although no error is on screen. */
export function lowContrastText(page: Page, parts: string, dangerProbe: string): Promise<ReadonlyArray<LowContrast>> {
  return page.evaluate(([selector, probeSelector]) => {
    for (const animation of document.getAnimations()) {
      // An endless animation cannot be finished.
      if (animation.effect?.getComputedTiming().endTime !== Infinity) animation.finish();
    }
    const canvas = Object.assign(document.createElement("canvas"), { width: 1, height: 1 });
    const ctx = canvas.getContext("2d", { willReadFrequently: true });
    if (!ctx) throw new Error("no canvas");
    const rgba = (color: string): number[] => {
      ctx.clearRect(0, 0, 1, 1);
      ctx.fillStyle = color;
      ctx.fillRect(0, 0, 1, 1);
      const [r = 0, g = 0, b = 0, a = 0] = ctx.getImageData(0, 0, 1, 1).data;
      return [r, g, b, a / 255];
    };
    const over = (top: number[], below: number[]) => [0, 1, 2].map((i) => (top[i] ?? 0) * (top[3] ?? 1) + (below[i] ?? 0) * (1 - (top[3] ?? 1)));
    const luminance = (color: number[]) => {
      const [r = 0, g = 0, b = 0] = color.map((v) => (v / 255 <= 0.04045 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4));
      return 0.2126 * r + 0.7152 * g + 0.0722 * b;
    };
    const probes = [...document.querySelectorAll(probeSelector)].map((part) => {
      const probe = Object.assign(document.createElement("p"), { textContent: "error colour" });
      probe.style.color = "var(--goat2-danger-text)";
      part.append(probe);
      return probe;
    });
    const low: { text: string; ratio: number }[] = [];
    for (const el of document.querySelectorAll<HTMLElement>(selector.split(",").map((part) => part + " *").join(","))) {
      const field = el instanceof HTMLInputElement && el.type !== "checkbox" ? el : null;
      const own = field ? field.value || field.placeholder : [...el.childNodes].map((n) => (n.nodeType === Node.TEXT_NODE ? (n.textContent ?? "").trim() : "")).join("");
      if (!own || el.closest("svg, [aria-hidden=true], :disabled") || el.getClientRects().length === 0) continue;
      const layers: number[][] = [];
      let opacity = 1;
      for (let node: HTMLElement | null = el; node; node = node.parentElement) {
        const style = getComputedStyle(node);
        opacity *= Number(style.opacity);
        const background = rgba(style.backgroundColor);
        layers.unshift(background);
        if (background[3] === 1) break;
      }
      const background = layers.reduce((below, layer) => over(layer, below), [255, 255, 255]);
      const [r = 0, g = 0, b = 0, a = 0] = rgba(getComputedStyle(el, field && !field.value ? "::placeholder" : null).color);
      const pair = [luminance(over([r, g, b, a * opacity], background)), luminance(background)];
      const ratio = (Math.max(...pair) + 0.05) / (Math.min(...pair) + 0.05);
      if (ratio < 4.5) low.push({ text: own.slice(0, 60), ratio: Math.round(ratio * 100) / 100 });
    }
    for (const probe of probes) probe.remove();
    return low;
  }, [parts, dangerProbe] as const);
}
