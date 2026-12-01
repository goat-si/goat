// @vitest-environment jsdom
import type { AgentCursorSnapshot } from "@goat2/contracts-rs";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { AgentCursor, type AgentCursorProps } from "../src/dom/index.ts";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

const snap = (
  phase: AgentCursorSnapshot["phase"],
  sequence: number,
  extra: Partial<AgentCursorSnapshot> = {},
): AgentCursorSnapshot => ({
  identity: { environmentId: "env", runId: "run", turnId: "turn", targetId: "tab", generation: 1, sequence },
  phase,
  point: { fx: 0.5, fy: 0.25 },
  ...extra,
});

let host: HTMLDivElement;
let root: Root;
const animations: {
  target: Element;
  keyframes: Keyframe[];
  options: KeyframeAnimationOptions;
  cancelled: boolean;
}[] = [];
let reduceMotion = false;

beforeEach(() => {
  animations.length = 0;
  reduceMotion = false;
  window.matchMedia = ((query: string) => ({
    matches: query.includes("reduce") && reduceMotion,
    addEventListener: () => {},
    removeEventListener: () => {},
  })) as unknown as typeof window.matchMedia;
  // jsdom has no Web Animations; record what the cursor asks for.
  Element.prototype.animate = vi.fn(function (this: Element, keyframes: Keyframe[], options: KeyframeAnimationOptions) {
    const record = { target: this, keyframes, options, cancelled: false };
    animations.push(record);
    return { cancel: () => (record.cancelled = true) } as unknown as Animation;
  }) as unknown as Element["animate"];
  Element.prototype.getAnimations = () => [];
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
});

const render = (props: AgentCursorProps) => act(() => root.render(<AgentCursor {...props} />));
const mark = () => host.querySelector<HTMLElement>("[data-agent-cursor]");
const size = { width: 800, height: 600 };

it("places the host's fraction on this surface and draws the spec arrow with its tip on the point", () => {
  render({ snapshot: snap("moving", 1), size });
  expect(mark()?.style.transform).toBe("translate3d(400px, 150px, 0px)");
  expect(mark()?.dataset.phase).toBe("moving");
  const path = host.querySelector("path");
  expect(path?.getAttribute("d")).toBe("M4 2 L4 21 L9 16 L17 16.8 Z");
  expect(path?.getAttribute("fill")).toBe("#0D0D0D");
  const svg = host.querySelector("svg") as SVGElement;
  // 20px arrow from a 24-unit box: the (4, 2) tip sits on the point.
  expect(parseFloat(svg.style.left)).toBeCloseTo((-4 * 20) / 24, 4);
  expect(parseFloat(svg.style.top)).toBeCloseTo((-2 * 20) / 24, 4);
});

it("draws nothing for hidden, yielded or unknown phases, or without a point", () => {
  for (const phase of ["hidden", "yielded", "dancing"]) {
    render({ snapshot: snap(phase, 1), size });
    expect(mark()).toBeNull();
  }
  const { point: _point, ...pointless } = snap("moving", 1);
  render({ snapshot: pointless, size });
  expect(mark()).toBeNull();
});

it("dims at rest and under a person's input in the browser, and hides on a native surface", () => {
  render({ snapshot: snap("resting", 1), size });
  expect(mark()?.style.opacity).toBe("0.35");
  render({ snapshot: snap("moving", 2), size, humanInput: true });
  expect(mark()?.style.opacity).toBe("0.18");
  render({ snapshot: snap("moving", 3), size, humanInput: true, surface: "native" });
  expect(mark()).toBeNull();
});

it("glides with the goat-cu motion from the last point, and the first point only places", () => {
  render({ snapshot: snap("moving", 1), size });
  expect(animations.filter((a) => a.options.easing === "linear")).toHaveLength(0);
  render({ snapshot: snap("moving", 2, { point: { fx: 0.1, fy: 0.9 } }), size });
  const glide = animations.find((a) => a.options.easing === "linear");
  expect(glide).toBeDefined();
  const frames = glide!.keyframes;
  expect(frames[0]?.transform).toBe("translate3d(400px, 150px, 0)");
  expect(frames.at(-1)?.transform).toBe("translate3d(80px, 540px, 0)");
});

it("breathes 4 times while thinking and ripples once when acting", () => {
  render({ snapshot: snap("thinking", 1), size });
  const breathe = animations.find((a) => a.options.iterations === 4);
  expect(breathe?.options.duration).toBe(1200);
  render({ snapshot: snap("acting", 2), size });
  const ripple = animations.find((a) => a.options.duration === 600);
  // CSS ease-out, written out so the canvas painter evaluates the identical curve.
  expect(ripple?.options.easing).toBe("cubic-bezier(0, 0, 0.58, 1)");
  // Same point again: no glide is replayed in place.
  expect(animations.filter((a) => a.options.easing === "linear")).toHaveLength(0);
  expect(animations.every((a) => Number.isFinite(a.options.iterations ?? 1))).toBe(true);
});

it("shows the name tag when asked or when the agent needs you, with the blue dot only then", () => {
  render({ snapshot: snap("moving", 1, { label: "Reviewer" }), size });
  expect(host.querySelector("[data-agent-cursor-label]")).toBeNull();
  render({ snapshot: snap("moving", 2, { label: "Reviewer" }), size, showLabel: true });
  expect(host.querySelector("[data-agent-cursor-label]")?.textContent).toBe("Reviewer");
  expect(host.querySelector("[data-needs-you]")).toBeNull();
  render({ snapshot: snap("moving", 3, { label: "Reviewer", needsYou: true }), size });
  expect(host.querySelector("[data-needs-you]")).not.toBeNull();
});

it("stacks a further name tag one step lower (PRD 3-3)", () => {
  render({ snapshot: snap("moving", 1, { label: "Writer" }), size, showLabel: true, labelStackIndex: 2 });
  const tag = host.querySelector<HTMLElement>("[data-agent-cursor-label]");
  expect(tag?.style.top).toBe(`${18 + 2 * 22}px`);
});

it("leans the arrow on a long glide, upright at both ends and within the spec's 15 degrees", () => {
  render({ snapshot: snap("moving", 1, { point: { fx: 0, fy: 0 } }), size });
  render({ snapshot: snap("moving", 2, { point: { fx: 1, fy: 1 } }), size });
  const lean = animations.find((a) => a.target instanceof SVGElement);
  expect(lean).toBeDefined();
  const degrees = lean!.keyframes.map((k) => parseFloat(String(k.transform).replace("rotate(", "")));
  expect(degrees[0]).toBe(0);
  expect(degrees.at(-1)).toBe(0);
  expect(Math.max(...degrees.map(Math.abs))).toBeLessThanOrEqual(15 + 1e-9);
  expect(Math.max(...degrees.map(Math.abs))).toBeGreaterThan(1);
});

it("under reduced motion fades the body child, so a dimmed cursor never brightens past its phase", () => {
  reduceMotion = true;
  render({ snapshot: snap("resting", 1), size });
  render({ snapshot: snap("resting", 2, { point: { fx: 0.1, fy: 0.1 } }), size });
  const fade = animations.find((a) => a.options.duration === 100);
  expect(fade).toBeDefined();
  expect(fade!.target.hasAttribute("data-agent-cursor")).toBe(false);
  expect(mark()?.contains(fade!.target)).toBe(true);
  expect(animations.some((a) => a.options.easing === "linear")).toBe(false);
  expect(mark()?.style.opacity).toBe("0.35");
});

it("starts the thinking breathe once the surface gets a size, without a new report", () => {
  const thinking = snap("thinking", 1);
  render({ snapshot: thinking, size: { width: 0, height: 0 } });
  expect(mark()).toBeNull();
  render({ snapshot: thinking, size });
  expect(animations.some((a) => a.options.iterations === 4)).toBe(true);
});

it("cancels a running reduced-motion fade when the cursor hides", () => {
  reduceMotion = true;
  render({ snapshot: snap("moving", 1), size });
  render({ snapshot: snap("moving", 2, { point: { fx: 0.9, fy: 0.9 } }), size });
  const fade = animations.find((a) => a.options.duration === 100);
  expect(fade?.cancelled).toBe(false);
  render({ snapshot: snap("hidden", 3), size });
  expect(fade?.cancelled).toBe(true);
});

it("runs a bounded 4000ms idle float that parks after 10s while resting, and disables it under reduced motion", () => {
  render({ snapshot: snap("resting", 1), size });
  const idleFloat = animations.find((a) => a.options.duration === 4000);
  expect(idleFloat).toBeDefined();
  expect(idleFloat?.options.iterations).toBe(2.5);
  expect(Number.isFinite(idleFloat?.options.iterations)).toBe(true);

  animations.length = 0;
  render({ snapshot: snap("resting", 2), size, reducedMotion: true });
  expect(animations.find((a) => a.options.duration === 4000)).toBeUndefined();
});

it("renders the subtle ambient halo during active phases and hides it while resting", () => {
  render({ snapshot: snap("moving", 1), size });
  const halo = host.querySelector<HTMLElement>("[data-agent-cursor-halo]");
  expect(halo).not.toBeNull();
  expect(halo?.style.opacity).toBe("0.11");
  expect(halo?.style.width).toBe("28px");
  render({ snapshot: snap("resting", 2), size });
  expect(host.querySelector<HTMLElement>("[data-agent-cursor-halo]")?.style.opacity).toBe("0");
});
