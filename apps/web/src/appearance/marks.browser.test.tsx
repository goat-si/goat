// The mark styles in real Chromium: each shape and intensity, High Contrast, and the text a screen reader gets.
import "../index.css";
import "../app.css";
import { cdp } from "vitest/browser";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it } from "vitest";
import ChatMarkdown from "../components/ChatMarkdown.tsx";
import { applyMarkStyle, DEFAULT_MARK_STYLE, readMarkStyle, startMarkTheme } from "./markTheme.ts";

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
  applyMarkStyle(DEFAULT_MARK_STYLE);
  act(() => root.unmount());
  host.remove();
});

const mark = (text: string) => [...host.querySelectorAll("mark")].find((node) => node.textContent === text)!;
const style = (text: string) => getComputedStyle(mark(text));
const painted = (text: string) => {
  const { backgroundColor, backgroundImage, textDecorationColor, textDecorationLine } = style(text);
  return {
    fill: backgroundColor !== "rgba(0, 0, 0, 0)",
    gradient: /gradient/.test(backgroundImage) && !/^linear-gradient\(to top, rgba\(0, 0, 0, 0\)/.test(backgroundImage),
    line: textDecorationLine === "underline" && textDecorationColor !== "rgba(0, 0, 0, 0)",
  };
};

it("shows ranks by intensity", () => {
  const shown = (intensity: string) => {
    applyMarkStyle(readMarkStyle({ shape: "plate", intensity }));
    return ["main point", "key point", "detail"].map((text) => painted(text).fill);
  };
  expect(shown("off")).toEqual([false, false, false]);
  expect(shown("low")).toEqual([true, false, false]);
  expect(shown("medium")).toEqual([true, true, false]);
  expect(shown("high")).toEqual([true, true, true]);
});

it("draws each shape its own way and keeps the line height", () => {
  const height = () => host.querySelector("p")!.getBoundingClientRect().height;
  applyMarkStyle(readMarkStyle({ shape: "none", intensity: "high" }));
  const plain = height();
  expect(painted("main point")).toEqual({ fill: false, gradient: false, line: false });
  for (const [shape, expected] of [
    ["highlighter", { fill: false, gradient: true, line: false }],
    ["plate", { fill: true, gradient: false, line: false }],
    ["pill", { fill: true, gradient: false, line: false }],
    ["underline", { fill: false, gradient: false, line: true }],
  ] as const) {
    applyMarkStyle(readMarkStyle({ shape, intensity: "high" }));
    expect(painted("main point"), shape).toEqual(expected);
    expect(height(), shape).toBe(plain);
  }
  applyMarkStyle(readMarkStyle({ shape: "band", intensity: "low" }));
  expect(painted("main point").fill).toBe(false);
  expect(getComputedStyle(host.querySelector('[data-has-mark-rank="1"]')!).backgroundColor).not.toBe("rgba(0, 0, 0, 0)");
});

it("uses the theme's colors and ignores unsafe or unknown values", () => {
  applyMarkStyle(
    readMarkStyle({ shape: "plate", intensity: "loud", ranks: { 1: "#ff0000", 2: "url(x)" }, tones: { good: "#00ff00" } }),
  );
  expect(document.documentElement.dataset.markIntensity).toBe("medium");
  expect(style("main point").backgroundColor).toMatch(/1 0 0 \/ 0\.22|255, 0, 0, 0\.22/);
  expect(style("passed").backgroundColor).toMatch(/0 1 0 \/ 0\.14|0, 255, 0, 0\.14/);
  expect(document.documentElement.style.getPropertyValue("--mark-rank-2")).toBe("");
});

it("stays visible in Windows High Contrast", async () => {
  await cdp().send("Emulation.setEmulatedMedia", { features: [{ name: "forced-colors", value: "active" }] });
  expect(matchMedia("(forced-colors: active)").matches).toBe(true);
  expect(style("main point").backgroundColor).toBe("rgb(255, 255, 0)");
  expect(style("key point").textDecorationLine).toBe("underline");
  expect(style("detail").textDecorationLine).toBe("none");
});

it("names a mark for screen readers without adding text to the page", async () => {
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
