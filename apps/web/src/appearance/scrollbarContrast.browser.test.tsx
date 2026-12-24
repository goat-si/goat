// A shown scroll bar thumb has 3:1 on every surface it can lie on, takes the system's colour in forced colours, and the
// placeholder of a field reads at 4.5:1.
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { flushSync } from "react-dom";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { cdp } from "vitest/browser";
import { Input } from "../components/ui/input.tsx";
import { Select, SelectTrigger, SelectValue } from "../components/ui/select.tsx";

const root = document.documentElement;
const SURFACES = ["shell", "sidebar", "well", "code-well", "page", "card", "popover", "bevel-outer", "bevel-inner", "row-hover", "row-active", "row-selected"];
const THEMES = [["light", false, null], ["dark", true, null], ["dark, lifted halfway", true, "50%"], ["dark, fully lifted", true, "100%"]] as const;
const cleanups: Array<() => void> = [];
const media = (features: ReadonlyArray<{ name: string; value: string }>) =>
  (cdp() as unknown as { send(method: string, params: unknown): Promise<unknown> }).send("Emulation.setEmulatedMedia", { features });

afterEach(async () => {
  for (const cleanup of cleanups.splice(0).reverse()) cleanup();
  root.classList.remove("dark");
  root.removeAttribute("data-dark-brightness");
  root.style.removeProperty("--dark-lift");
  await media([]);
});

function theme(dark: boolean, lift: string | null) {
  root.classList.toggle("dark", dark);
  if (lift === null) return;
  root.setAttribute("data-dark-brightness", "");
  root.style.setProperty("--dark-lift", lift);
}

const canvas = document.createElement("canvas");
canvas.width = canvas.height = 1;
const paint = canvas.getContext("2d", { willReadFrequently: true })!;
/** The lightness left after these colours are painted over each other on white. */
function lightness(colors: readonly string[]): number {
  for (const color of ["#fff", ...colors]) {
    paint.fillStyle = color;
    paint.fillRect(0, 0, 1, 1);
  }
  const [r = 0, g = 0, b = 0] = [...paint.getImageData(0, 0, 1, 1).data].map((byte) => {
    const value = byte / 255;
    return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}
function contrast(front: string, ground: readonly string[]): number {
  const [low = 0, high = 0] = [lightness(ground), lightness([...ground, front])].sort((a, b) => a - b);
  return (high + 0.05) / (low + 0.05);
}
function add(style: string, className = "", parent: Element = document.body): HTMLElement {
  const element = document.createElement("div");
  element.className = className;
  element.style.cssText = style;
  parent.append(element);
  if (parent === document.body) {
    element.setAttribute("data-v1", "");
    cleanups.push(() => element.remove());
  }
  return element;
}
const fill = (element: Element, value: string) => {
  (element as HTMLElement).style.backgroundColor = value;
  return getComputedStyle(element).backgroundColor;
};

it.each(THEMES)("a shown thumb has 3:1 on every surface: %s", (_name, dark, lift) => {
  theme(dark, lift);
  const host = add("");
  const low: string[] = [];
  for (const token of ["--app-scrollbar-thumb", "--app-scrollbar-thumb-hover", "--goat2-scrollbar-thumb"]) {
    const thumb = fill(host, `var(${token})`);
    for (const surface of SURFACES) {
      const ratio = contrast(thumb, [fill(host, `var(--surface-${surface})`)]);
      if (ratio < 3) low.push(`${token} on ${surface}: ${ratio.toFixed(2)}`);
    }
  }
  expect(low).toEqual([]);
});

it.each(THEMES)("a code block's thumb has 3:1 on the block: %s", (_name, dark, lift) => {
  theme(dark, lift);
  const host = add("background-color:var(--surface-well)", "chat-markdown");
  const pre = document.createElement("pre");
  host.append(pre);
  pre.setAttribute("data-goat2-scrolling", "");
  const thumb = getComputedStyle(pre, "::-webkit-scrollbar-thumb").backgroundColor;
  const ground = [host, pre].map((element) => getComputedStyle(element).backgroundColor);
  expect(contrast(thumb, ground)).toBeGreaterThanOrEqual(3);
});

it("a shown thumb takes the system's text colour in forced colours, and hides at rest as before", async () => {
  await media([{ name: "forced-colors", value: "active" }]);
  const system = getComputedStyle(add("forced-color-adjust:none;background-color:CanvasText")).backgroundColor;
  const list = add("height:40px;overflow-y:auto");
  add("height:400px", "", list);
  const thumb = () => getComputedStyle(list, "::-webkit-scrollbar-thumb");
  expect(thumb().backgroundColor).toBe("rgba(0, 0, 0, 0)");
  list.setAttribute("data-goat2-scrolling", "");
  expect(thumb().backgroundColor).toBe(system);
  expect(thumb().forcedColorAdjust).toBe("none");
});

it.each(THEMES)("placeholders read at 4.5:1 on a page, a card and an overlay: %s", (_name, dark, lift) => {
  theme(dark, lift);
  const low: string[] = [];
  for (const surface of ["well", "page", "card", "popover"]) {
    const host = add(`background-color:var(--surface-${surface})`);
    const mount = createRoot(host);
    cleanups.push(() => mount.unmount());
    flushSync(() => mount.render(
      <>
        <Select value={null}><SelectTrigger><SelectValue placeholder="Choose one" /></SelectTrigger></Select>
        <Input placeholder="Name" />
      </>,
    ));
    const measure = (name: string, element: Element, color: string) => {
      const ground: string[] = [];
      for (let at: Element | null = element; at; at = at === host ? null : at.parentElement) ground.unshift(getComputedStyle(at).backgroundColor);
      const ratio = contrast(color, ground);
      if (ratio < 4.5) low.push(`${name} on ${surface}: ${ratio.toFixed(2)}`);
    };
    const value = host.querySelector('[data-slot="select-value"]')!;
    const input = host.querySelector("input")!;
    measure("select", value, getComputedStyle(value).color);
    measure("input", input, getComputedStyle(input, "::placeholder").color);
  }
  expect(low).toEqual([]);
});
