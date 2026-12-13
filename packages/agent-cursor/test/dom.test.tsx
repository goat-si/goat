// @vitest-environment jsdom
// The one agent cursor every TS surface draws, checked on the rendered DOM against GOAT 1 @ 916b5ccc1b2:
// the helper's arrow, colour, glide, retarget and think ring (apps/desktop/native/computer-use-helper/Overlay.swift
// :132-154,200,256-306), the web mark's dims (apps/web/src/components/preview/agentBrowserCursorLogic.ts:3-6) and the
// recording compositor's click ring (apps/web/src/browser/recordingCompositor.ts:157-183). Motion timing runs on a
// fake clock (performance.now) and the Web Animations the cursor asks for.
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
let now = 0;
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
  now = 1000;
  vi.spyOn(performance, "now").mockImplementation(() => now);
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
  Element.prototype.getAnimations = function (this: Element) {
    return animations
      .filter((a) => a.target === this && !a.cancelled)
      .map((a) => ({ cancel: () => (a.cancelled = true) }) as unknown as Animation);
  };
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});

afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.restoreAllMocks();
});

const render = (props: AgentCursorProps) => act(() => root.render(<AgentCursor {...props} />));
const mark = () => host.querySelector<HTMLElement>("[data-agent-cursor]");
const size = { width: 800, height: 600 };
const flat = (value: string | null | undefined) => (value ?? "").replace(/\s+/g, "").toLowerCase();
const glides = () => animations.filter((a) => a.target.hasAttribute("data-agent-cursor"));
const xy = (frame: Keyframe | undefined) => {
  const m = /translate3d\(([-\d.e]+)px, ([-\d.e]+)px, 0\)/.exec(String(frame?.transform));
  return m ? { x: Number(m[1]), y: Number(m[2]) } : null;
};

it("draws GOAT 1's helper arrow: 15 x 22 px, blue fill, white 2 px edge, soft shadow, tip on the point", () => {
  render({ snapshot: snap("moving", 1), size });
  expect(mark()?.style.transform).toBe("translate3d(400px, 150px, 0px)");
  const svg = host.querySelector<SVGSVGElement>("svg[data-agent-cursor-arrow]");
  expect(svg?.getAttribute("width")).toBe("15");
  expect(svg?.getAttribute("height")).toBe("22");
  expect(svg?.getAttribute("viewBox")).toBe("0 0 15 22");
  // The tip (0, 0) sits on the point.
  expect(svg?.style.left).toBe("0px");
  expect(svg?.style.top).toBe("0px");
  // The helper's shadow (black 0.3, radius 2, CALayer's default 3 pt drop); browsers may serialise the colour first.
  expect(flat(svg?.style.filter)).toMatch(/^drop-shadow\((0px3px4pxrgba\(0,0,0,0\.3\)|rgba\(0,0,0,0\.3\)0px3px4px)\)$/);
  const path = svg?.querySelector("path");
  expect(path?.getAttribute("d")).toBe("M0 0 L0 22 L6 16 L15 17 Z");
  expect(path?.getAttribute("fill")).toBe("#4585FF");
  expect(path?.getAttribute("stroke")).toBe("#FFFFFF");
  expect(path?.getAttribute("stroke-width")).toBe("2");
  expect(path?.getAttribute("stroke-linejoin")).toBe("miter");
});

it("turns the arrow the waiting blue while the agent needs you", () => {
  render({ snapshot: snap("thinking", 1, { needsYou: true }), size });
  expect(host.querySelector("svg[data-agent-cursor-arrow] path")?.getAttribute("fill")).toBe("#0169CC");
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

it("dims to 0.35 at rest at once (GOAT 1 has no fade), to 0.18 under a person's input, and hides on a native surface", () => {
  render({ snapshot: snap("moving", 1), size });
  expect(mark()?.style.opacity).toBe("1");
  render({ snapshot: snap("resting", 2), size });
  expect(mark()?.style.opacity).toBe("0.35");
  expect(mark()?.style.transition).toBe("");
  render({ snapshot: snap("moving", 3), size, humanInput: true });
  expect(mark()?.style.opacity).toBe("0.18");
  render({ snapshot: snap("moving", 4), size, humanInput: true, surface: "native" });
  expect(mark()).toBeNull();
});

it("places the first point without a glide, then glides on a minimum-jerk curve for 150 + 75 log2(1 + d/16) ms", () => {
  render({ snapshot: snap("moving", 1), size });
  expect(glides()).toHaveLength(0);
  // 30 px to the right: 150 + 75 * log2(1 + 30/16) ms.
  render({ snapshot: snap("moving", 2, { point: { fx: 430 / 800, fy: 0.25 } }), size });
  const short = glides().at(-1)!;
  expect(short.options.easing).toBe("linear");
  expect(short.options.duration).toBeCloseTo(150 + 75 * Math.log2(1 + 30 / 16), 6);
  expect(short.keyframes).toHaveLength(21);
  // A long move is capped at 450 ms; its middle keyframe is the curve's midpoint (10t^3 - 15t^4 + 6t^5 at 0.5).
  now += 1000;
  render({ snapshot: snap("moving", 3, { point: { fx: 0.1, fy: 0.9 } }), size });
  const long = glides().at(-1)!;
  expect(long.options.duration).toBe(450);
  expect(xy(long.keyframes[0])).toEqual({ x: 430, y: 150 });
  expect(xy(long.keyframes[10])).toEqual({ x: 255, y: 345 });
  expect(xy(long.keyframes.at(-1))).toEqual({ x: 80, y: 540 });
  // At 0.25 of the way the minimum-jerk progress is 0.103515625, not a linear 0.25.
  expect(xy(long.keyframes[5])!.x).toBeCloseTo(430 + (80 - 430) * 0.103515625, 6);
});

it("jumps a move shorter than 4 px and a move reported while thinking or resting, as the helper does", () => {
  render({ snapshot: snap("moving", 1), size });
  render({ snapshot: snap("moving", 2, { point: { fx: 403 / 800, fy: 0.25 } }), size });
  expect(glides()).toHaveLength(0);
  render({ snapshot: snap("thinking", 3, { point: { fx: 0.1, fy: 0.1 } }), size });
  render({ snapshot: snap("resting", 4, { point: { fx: 0.9, fy: 0.9 } }), size });
  expect(glides()).toHaveLength(0);
  expect(mark()?.style.transform).toBe("translate3d(720px, 540px, 0px)");
});

it("retargets a glide still in flight with the helper's 600 ms critically damped spring from where the mark is", () => {
  render({ snapshot: snap("moving", 1, { point: { fx: 0, fy: 0 } }), size });
  render({ snapshot: snap("moving", 2, { point: { fx: 1, fy: 0 } }), size });
  const first = glides().at(-1)!;
  expect(first.options.duration).toBe(450);
  // 100 ms into the 450 ms glide (t = 2/9) the mark is at 800 * (10t^3 - 15t^4 + 6t^5).
  now += 100;
  const t = 100 / 450;
  const at = 800 * (10 * t ** 3 - 15 * t ** 4 + 6 * t ** 5);
  render({ snapshot: snap("acting", 3, { point: { fx: 0.5, fy: 0.5 } }), size });
  expect(first.cancelled).toBe(true);
  const spring = glides().at(-1)!;
  expect(spring.options.duration).toBe(600);
  expect(spring.options.easing).toBe("linear");
  expect(xy(spring.keyframes[0])!.x).toBeCloseTo(at, 6);
  expect(xy(spring.keyframes[0])!.y).toBeCloseTo(0, 6);
  // Critically damped (stiffness 324, damping 36, mass 1: omega 18), starting at rest: x(s) = to + d (1 + 18 s) e^(-18 s).
  const s = 0.15;
  const expected = 400 + (at - 400) * (1 + 18 * s) * Math.exp(-18 * s);
  expect(xy(spring.keyframes[5])!.x).toBeCloseTo(expected, 6);
  expect(xy(spring.keyframes.at(-1))).toEqual({ x: 400, y: 300 });
});

it("under reduced motion never glides: the body fades in from 0.3 over 100 ms, on a child so a dim mark never brightens", () => {
  reduceMotion = true;
  render({ snapshot: snap("resting", 1), size });
  render({ snapshot: snap("resting", 2, { point: { fx: 0.1, fy: 0.1 } }), size });
  const fade = animations.find((a) => a.options.duration === 100);
  expect(fade).toBeDefined();
  expect(fade!.keyframes).toEqual([{ opacity: 0.3 }, { opacity: 1 }]);
  expect(fade!.target.hasAttribute("data-agent-cursor")).toBe(false);
  expect(mark()?.contains(fade!.target)).toBe(true);
  expect(glides()).toHaveLength(0);
  expect(mark()?.style.opacity).toBe("0.35");
});

it("cancels a running reduced-motion fade when the cursor hides", () => {
  reduceMotion = true;
  render({ snapshot: snap("moving", 1), size });
  render({ snapshot: snap("moving", 2, { point: { fx: 0.9, fy: 0.9 } }), size });
  const fade = animations.filter((a) => a.options.duration === 100).at(-1);
  expect(fade?.cancelled).toBe(false);
  render({ snapshot: snap("hidden", 3), size });
  expect(fade?.cancelled).toBe(true);
});

it("pulses the helper's 24 px think ring 4 times (0.15 to 0.55 and back, 1.2 s), never under reduced motion", () => {
  render({ snapshot: snap("thinking", 1), size });
  const ring = host.querySelector<HTMLElement>("[data-agent-cursor-think]");
  expect(ring?.style.width).toBe("24px");
  expect(ring?.style.height).toBe("24px");
  expect(ring?.style.left).toBe("-12px");
  expect(flat(ring?.style.border)).toBe(flat("2px solid rgba(69, 133, 255, 0.55)"));
  expect(ring?.style.opacity).toBe("0.15");
  const pulse = animations.find((a) => a.target === ring);
  expect(pulse?.keyframes).toEqual([{ opacity: 0.15 }, { opacity: 0.55 }, { opacity: 0.15 }]);
  expect(pulse?.options).toMatchObject({ duration: 1200, iterations: 4 });
  animations.length = 0;
  render({ snapshot: snap("thinking", 2), size, reducedMotion: true });
  expect(host.querySelector("[data-agent-cursor-think]")).toBeNull();
});

it("starts the think pulse once the surface gets a size, without a new report", () => {
  const thinking = snap("thinking", 1);
  render({ snapshot: thinking, size: { width: 0, height: 0 } });
  expect(mark()).toBeNull();
  render({ snapshot: thinking, size });
  expect(animations.some((a) => a.options.iterations === 4)).toBe(true);
});

it("rings once per click: a 20 px ring growing to 30 px while it fades from 0.9 over 600 ms", () => {
  render({ snapshot: snap("acting", 1), size });
  const ring = host.querySelector<HTMLElement>("[data-agent-cursor-ripple]");
  expect(ring?.style.width).toBe("42px");
  expect(ring?.style.left).toBe("-21px");
  expect(flat(ring?.style.border)).toBe(flat("2px solid rgb(69, 133, 255)"));
  const ripple = animations.find((a) => a.target === ring);
  expect(ripple?.keyframes).toEqual([
    { opacity: 0.9, transform: "scale(1)" },
    { opacity: 0, transform: "scale(1.5)" },
  ]);
  expect(ripple?.options).toMatchObject({ duration: 600, easing: "linear" });
  render({ snapshot: snap("acting", 2), size, reducedMotion: true });
  expect(animations.filter((a) => a.target.hasAttribute("data-agent-cursor-ripple"))).toHaveLength(1);
});

it("has no lean, float or ambient halo: a resting cursor asks for no animation at all", () => {
  render({ snapshot: snap("moving", 1, { point: { fx: 0, fy: 0 } }), size });
  render({ snapshot: snap("moving", 2, { point: { fx: 1, fy: 1 } }), size });
  expect(animations.some((a) => a.target instanceof SVGElement)).toBe(false);
  expect(host.querySelector("[data-agent-cursor-halo]")).toBeNull();
  now += 1000;
  animations.length = 0;
  render({ snapshot: snap("resting", 3, { point: { fx: 1, fy: 1 } }), size });
  expect(animations).toHaveLength(0);
});

it("shows the helper's name pill when asked or when the agent needs you", () => {
  render({ snapshot: snap("moving", 1, { label: "Reviewer" }), size });
  expect(host.querySelector("[data-agent-cursor-label]")).toBeNull();
  render({ snapshot: snap("moving", 2, { label: "Reviewer" }), size, showLabel: true });
  const tag = host.querySelector<HTMLElement>("[data-agent-cursor-label]");
  expect(tag?.textContent).toBe("Reviewer");
  expect(tag?.style.left).toBe("14px");
  expect(tag?.style.top).toBe("20px");
  expect(tag?.style.height).toBe("18px");
  expect(tag?.style.minWidth).toBe("36px");
  expect(tag?.style.maxWidth).toBe("180px");
  expect(tag?.style.padding).toBe("0px 7px");
  expect(tag?.style.borderRadius).toBe("7px");
  expect(tag?.style.fontSize).toBe("11px");
  expect(tag?.style.fontWeight).toBe("600");
  expect(tag?.style.textOverflow).toBe("ellipsis");
  expect(flat(tag?.style.background)).toBe(flat("rgba(0, 0, 0, 0.82)"));
  expect(flat(tag?.style.border)).toBe(flat("1px solid rgba(255, 255, 255, 0.24)"));
  expect(tag?.hasAttribute("data-needs-you")).toBe(false);
  render({ snapshot: snap("moving", 3, { label: "Reviewer", needsYou: true }), size });
  const waiting = host.querySelector<HTMLElement>("[data-agent-cursor-label]");
  expect(waiting?.hasAttribute("data-needs-you")).toBe(true);
  expect(flat(waiting?.style.background)).toBe(flat("rgba(1, 105, 204, 0.94)"));
});

it("stacks a further name pill one step lower", () => {
  render({ snapshot: snap("moving", 1, { label: "Writer" }), size, showLabel: true, labelStackIndex: 2 });
  expect(host.querySelector<HTMLElement>("[data-agent-cursor-label]")?.style.top).toBe("64px");
});

it("renders target bounding box highlight, swipe trail SVG, and active model+action badge", () => {
  render({
    snapshot: snap("acting", 1, {
      action: "swiping",
      targetBounds: { fx: 0.1, fy: 0.2, fw: 0.25, fh: 0.3 },
      swipeTrail: { from: { fx: 0.1, fy: 0.5 }, to: { fx: 0.6, fy: 0.5 } },
      label: "Browser Bot",
    }),
    size,
    showLabel: true,
    actionLabel: "Swiping",
    modelLabel: "gemini-4-neon",
  });
  const bounds = host.querySelector<HTMLElement>("[data-agent-cursor-target-bounds]");
  expect(bounds?.style.left).toBe("80px");
  expect(bounds?.style.top).toBe("120px");
  expect(bounds?.style.width).toBe("200px");
  expect(bounds?.style.height).toBe("180px");

  const trail = host.querySelector<SVGSVGElement>("svg[data-agent-cursor-swipe-trail]");
  expect(trail).not.toBeNull();
  const line = trail?.querySelector("line");
  expect(line?.getAttribute("x1")).toBe("80");
  expect(line?.getAttribute("y1")).toBe("300");
  expect(line?.getAttribute("x2")).toBe("480");
  expect(line?.getAttribute("y2")).toBe("300");

  const badge = host.querySelector<HTMLElement>("[data-agent-cursor-action-badge]");
  expect(badge?.textContent).toBe("gemini-4-neon · Swiping");
  // Stacked cleanly beneath the name pill so the two pills never collide.
  expect(badge?.style.top).toBe("42px");
});

it("renders a floating status pill for positionless Looking/Navigating phases without inventing coordinates", () => {
  const { point: _omitted, ...positionless } = snap("thinking", 1, { action: "looking" });
  render({
    snapshot: positionless,
    size,
    actionLabel: "Looking",
    modelLabel: "claude-opus-5-5",
  });
  expect(mark()).toBeNull();
  const pill = host.querySelector<HTMLElement>("[data-agent-cursor-status-pill]");
  expect(pill?.textContent).toBe("claude-opus-5-5 · Looking");
  expect(pill?.getAttribute("data-action")).toBe("looking");
});

it("flips the action badge left and above when the cursor approaches right or bottom edges", () => {
  render({
    snapshot: snap("acting", 2, {
      action: "clicking",
      point: { fx: 0.9, fy: 0.95 },
    }),
    size: { width: 400, height: 250 },
    actionLabel: "Clicking",
    modelLabel: "gpt-6.1-terra",
  });
  const badge = host.querySelector<HTMLElement>("[data-agent-cursor-action-badge]");
  expect(badge?.getAttribute("data-edge-flipped-x")).toBe("left");
  expect(badge?.getAttribute("data-edge-flipped-y")).toBe("above");
  expect(badge?.style.transform).toBe("translateX(-100%)");
  expect(badge?.style.top).toBe("-24px");
});

it("ripples only on acting phase, never on thinking/moving snapshots even when action is clicking", () => {
  render({ snapshot: snap("thinking", 1, { action: "clicking", point: { fx: 0.2, fy: 0.2 } }), size });
  const rippleCountAfterThinking = animations.filter((a) =>
    a.target.hasAttribute("data-agent-cursor-ripple"),
  ).length;
  expect(rippleCountAfterThinking).toBe(0);

  render({ snapshot: snap("moving", 2, { action: "clicking", point: { fx: 0.4, fy: 0.4 } }), size });
  const rippleCountAfterMoving = animations.filter((a) =>
    a.target.hasAttribute("data-agent-cursor-ripple"),
  ).length;
  expect(rippleCountAfterMoving).toBe(0);

  render({ snapshot: snap("acting", 3, { action: "clicking", point: { fx: 0.4, fy: 0.4 } }), size });
  const rippleCountAfterActing = animations.filter((a) =>
    a.target.hasAttribute("data-agent-cursor-ripple"),
  ).length;
  expect(rippleCountAfterActing).toBe(1);
});

it("suppresses positionless status pill when surface size is 0x0", () => {
  const { point: _omitted, ...positionless } = snap("thinking", 1, { action: "looking" });
  render({
    snapshot: positionless,
    size: { width: 0, height: 0 },
    actionLabel: "Looking",
    modelLabel: "claude-opus-5-5",
  });
  expect(host.querySelector("[data-agent-cursor-status-pill]")).toBeNull();
});
