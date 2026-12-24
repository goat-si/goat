// The mark styles in real Chromium: each shape and intensity, High Contrast, and the text a screen reader gets.
import "../index.css";
import "../app.css";
import { cdp } from "vitest/browser";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it } from "vitest";
import ChatMarkdown from "../components/ChatMarkdown.tsx";
import { applyMarkStyle, readMarkStyle, startMarkTheme } from "./markTheme.ts";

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
