// The mark styles in real Chromium: each shape and intensity, High Contrast, and the text a screen reader gets.
import "../index.css";
import "../app.css";
import { cdp } from "vitest/browser";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it } from "vitest";
import ChatMarkdown from "../components/ChatMarkdown.tsx";
import { applyMarkStyle, markGround, readMarkStyle, startMarkTheme } from "./markTheme.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
const TEXT =
  "The :mark[main point]{rank=1}, a :mark[key point]{rank=2}, a :mark[detail]{rank=3}, :mark[passed]{rank=2 tone=good} and :mark[blocked]{rank=1 tone=danger}.";
let host: HTMLDivElement;
let root: Root;

beforeEach(async () => {
  host = document.createElement("div");
  host.setAttribute("data-v1", "");
  document.body.append(host);
  root = createRoot(host);
  startMarkTheme();
  await act(async () => root.render(<ChatMarkdown text={TEXT} cwd={undefined} />));
});
afterEach(async () => {
  await cdp().send("Emulation.setEmulatedMedia", { features: [] });
  applyMarkStyle(null, "light");
  document.documentElement.classList.remove("dark");
  act(() => root.unmount());
  host.remove();
});

const mark = (text: string) => [...host.querySelectorAll("mark")].find((node) => node.textContent === text)!;
const style = (text: string) => getComputedStyle(mark(text));
const apply = (marks: unknown, appearance: "light" | "dark" = "light") => applyMarkStyle(readMarkStyle(marks), appearance);
const CLEAR = "rgba(0, 0, 0, 0)";
/** How a mark shows: its fill and its underline's width. */
const painted = (text: string) => {
  const { backgroundColor, textDecorationLine, textDecorationThickness } = style(text);
  return [backgroundColor === CLEAR ? "" : "fill", textDecorationLine === "underline" ? textDecorationThickness : ""].join("");
};
const POINTS = ["main point", "key point", "detail"];

/** The contrast of an element's text with everything painted behind it. */
function contrast(element: Element): number {
  const drawing = document.createElement("canvas");
  drawing.width = drawing.height = 1;
  const paint = drawing.getContext("2d", { willReadFrequently: true })!;
  const layers: string[] = [];
  for (let at: Element | null = element; at; at = at.parentElement) layers.unshift(getComputedStyle(at).backgroundColor);
  const light = (color: string) => {
    paint.fillStyle = color;
    paint.fillRect(0, 0, 1, 1);
    const [r = 0, g = 0, b = 0] = [...paint.getImageData(0, 0, 1, 1).data].map((byte) => {
      const value = byte / 255;
      return value <= 0.04045 ? value / 12.92 : ((value + 0.055) / 1.055) ** 2.4;
    });
    return 0.2126 * r + 0.7152 * g + 0.0722 * b;
  };
  let ground = light("#fff");
  for (const layer of layers) ground = light(layer);
  const text = light(getComputedStyle(element).color);
  return (Math.max(ground, text) + 0.05) / (Math.min(ground, text) + 0.05);
}
const FILLS = ["highlighter", "plate", "pill"] as const;
function mode(appearance: "light" | "dark") {
  document.documentElement.classList.toggle("dark", appearance === "dark");
  host.style.background = "var(--surface-well)";
}

it("is plain text until the theme has marks", () => {
  for (const marks of [null, { intensity: "off" }, { shape: "none", intensity: "high" }]) {
    apply(marks);
    expect(POINTS.map(painted)).toEqual(["", "", ""]);
    expect(style("main point").fontWeight).toBe(getComputedStyle(host.querySelector("p")!).fontWeight);
  }
});

it("shows ranks by intensity", () => {
  const shown = (intensity: string) => {
    apply({ shape: "plate", intensity });
    return POINTS.map(painted);
  };
  expect(shown("low")).toEqual(["fill", "", ""]);
  expect(shown("medium")).toEqual(["fill", "2px", ""]);
  expect(shown("high")).toEqual(["fill", "2px", "1px"]);
});

it("draws the conclusion in each shape and keeps the line height", () => {
  // Room for the sentence on one line in any font, so a shape's side padding never wraps it.
  host.style.width = "2400px";
  const height = () => host.querySelector("p")!.getBoundingClientRect().height;
  apply(null);
  const plain = height();
  for (const [shape, expected] of [
    ["highlighter", "fill"],
    ["plate", "fill"],
    ["pill", "fill"],
    ["underline", "3px"],
    ["band", ""],
  ] as const) {
    apply({ shape, intensity: "high" });
    expect(painted("main point"), shape).toBe(expected);
    expect(height(), shape).toBe(plain);
  }
  expect(getComputedStyle(host.querySelector('[data-has-mark-rank="1"]')!).backgroundColor).not.toBe(CLEAR);
});

it("uses the theme's colors over the stock ones and keeps text readable on a fill", () => {
  apply({ shape: "plate", intensity: "loud", ranks: { 1: "#ffff00", 2: "url(x)" }, tones: { neutral: "#0000ff" } });
  expect(document.documentElement.dataset.markIntensity).toBe("low");
  expect([style("main point").backgroundColor, style("main point").color]).toEqual(["rgb(255, 255, 0)", "rgb(17, 17, 17)"]);
  expect([style("blocked").backgroundColor, style("blocked").color]).toEqual(["rgb(185, 28, 28)", "rgb(255, 255, 255)"]);
  apply({ intensity: "medium", tones: { neutral: "#0000ff" } }, "dark");
  expect(style("key point").textDecorationColor).toBe("rgb(0, 0, 255)");
  expect(style("blocked").backgroundColor).toBe("rgb(248, 113, 113)");
});

it("stays visible in Windows High Contrast", async () => {
  apply({ shape: "band", intensity: "medium" });
  await cdp().send("Emulation.setEmulatedMedia", { features: [{ name: "forced-colors", value: "active" }] });
  expect(matchMedia("(forced-colors: active)").matches).toBe(true);
  expect(style("main point").backgroundColor).toBe("rgb(255, 255, 0)");
  expect(style("key point").textDecorationLine).toBe("underline");
  expect(style("detail").textDecorationLine).toBe("none");
});

it("names a mark for screen readers without adding text to the page", async () => {
  apply({ intensity: "medium" });
  // The test page is a frame of the runner's page.
  type Frame = { frame: { id: string }; childFrames?: Frame[] };
  const { frameTree } = (await cdp().send("Page.getFrameTree")) as { frameTree: Frame };
  const frameId = frameTree.childFrames?.[0]?.frame.id ?? frameTree.frame.id;
  const { nodes } = (await cdp().send("Accessibility.getFullAXTree", { frameId })) as {
    nodes: ReadonlyArray<{ name?: { value?: string } }>;
  };
  const names = nodes.flatMap((node) => node.name?.value ?? []).join("|");
  expect(names).toContain("Main point:");
  expect(names).toContain("Positive:");
  expect(names).toContain("Risk:");
  expect(names).not.toContain("Detail:");
  expect(host.textContent).toBe("The main point, a key point, a detail, passed and blocked.");
  const selection = getSelection()!;
  selection.selectAllChildren(host);
  expect(selection.toString().replace(/\u2060/g, "")).toBe(host.textContent);
  selection.removeAllRanges();
});

it.each(["light", "dark"] as const)("keeps links, code and file links readable on a fill (%s)", async (appearance) => {
  mode(appearance);
  const text = ":mark[Read [the guide](https://example.com/guide), `pnpm test` and [events.ts](/Users/jun/events.ts) first]{rank=1}.";
  await act(async () => root.render(<ChatMarkdown text={text} cwd="/Users/jun" />));
  for (const shape of FILLS) {
    apply({ shape, intensity: "low" }, appearance);
    const filled = host.querySelector("mark")!;
    const link = filled.querySelector('a[href="https://example.com/guide"]')!;
    const file = filled.querySelector(".chat-markdown-file-link")!;
    for (const part of [link, filled.querySelector("code")!, file]) {
      await expect.poll(() => contrast(part), { message: `${shape} ${part.tagName}` }).toBeGreaterThanOrEqual(4.5);
    }
    // It has the ink of the words around it, so a line shows that it is a link.
    expect(getComputedStyle(link).textDecorationLine).toBe("underline");
  }
});

it.each(["light", "dark"] as const)("finds an ink of 4.5 for a middle tone and for a see-through fill (%s)", async (appearance) => {
  mode(appearance);
  for (const color of ["#7a7a7a", "#d0502f", "rgba(180, 83, 9, 0.8)", "rgba(251, 191, 36, 0.75)", "rgba(120, 120, 120, 0.9)"]) {
    applyMarkStyle(readMarkStyle({ shape: "plate", ranks: { 1: color } }), appearance, undefined, markGround(null, appearance));
    expect(contrast(mark("main point")), color).toBeGreaterThanOrEqual(4.5);
  }
});

it.each(FILLS)("covers no text beside it (%s)", (shape) => {
  apply({ shape, intensity: "high" });
  // A shadow is painted over what comes before a mark, and under the comma after it.
  expect(style("main point").boxShadow).toBe("none");
});

it.each(["light", "dark"] as const)("shows every mark in the system's colors in Windows High Contrast (%s)", async (appearance) => {
  mode(appearance);
  const features = [{ name: "forced-colors", value: "active" }, { name: "prefers-color-scheme", value: appearance }];
  await cdp().send("Emulation.setEmulatedMedia", { features });
  const system = (color: string) => {
    const probe = document.createElement("i");
    probe.style.cssText = `forced-color-adjust:none;color:${color}`;
    host.append(probe);
    const value = getComputedStyle(probe).color;
    probe.remove();
    return value;
  };
  for (const shape of ["highlighter", "plate", "pill", "band", "underline"]) {
    apply({ shape, intensity: "high" }, appearance);
    expect([style("main point").backgroundColor, style("main point").color], shape).toEqual([system("Mark"), system("MarkText")]);
    expect([style("key point").color, style("detail").color, style("passed").color], shape).toEqual(Array(3).fill(system("CanvasText")));
  }
  apply(null);
  expect(POINTS.map((text) => style(text).color)).toEqual(Array(3).fill(system("CanvasText")));

  const text = ":mark[See [the guide](https://example.com/guide) and `pnpm test`]{rank=1} or :mark[[the list](https://example.com/list) and `pnpm lint`]{rank=2}.";
  await act(async () => root.render(<ChatMarkdown text={text} cwd={undefined} />));
  apply({ shape: "underline", intensity: "high" }, appearance);
  const [first, second] = [...host.querySelectorAll("mark")];
  await expect.poll(() => getComputedStyle(first!.querySelector("a")!).color).toBe(system("MarkText"));
  await expect.poll(() => getComputedStyle(second!.querySelector("a")!).color).toBe(system("LinkText"));
  for (const part of [first!, second!]) {
    const { color, backgroundColor } = getComputedStyle(part.querySelector("code")!);
    expect([color, backgroundColor]).toEqual([system("CanvasText"), system("Canvas")]);
  }
});
