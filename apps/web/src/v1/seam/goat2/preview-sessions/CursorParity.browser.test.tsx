// Part 3 done condition #2: one screen_run cell that drives a browser tab and a Mac app shows the same agent cursor in the
// browser preview and over the app's picture: same shape, size, colour, label and motion (GOAT 1 @ 916b5ccc1b2:
// PreviewSessionThumbnail.tsx:293-337 draws the app picture's cursor "with the browser's cursor mark"). In Chromium with
// the fake host: the real BrowserAgentCursorOverlay and the real agent card stack with a live app frame, one host report
// per surface, compared on what is painted (computed styles and boxes) and, for motion, on the running Web Animations
// stepped by hand (the animation clock is the fake clock).
import type { AgentCursorSnapshot } from "@goat2/contracts-rs";
import "../../../../app.css";
import "../../../index.css";
import "../../v1-entry.css";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it } from "vitest";
import { page } from "vitest/browser";
import { HostClient } from "../../../../host/client.ts";
import { demoWorld } from "../../../../host/demoWorld.ts";
import { FakeHost } from "../../../../host/fakeHost.ts";
import { HostProvider, type HostContextValue } from "../../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../../host/outbox.ts";
import { V1Boundary } from "../../V1Boundary";
import { BrowserAgentCursorOverlay } from "../browser/BrowserAgentCursorOverlay.tsx";
import { applyAgentCursorFrame, resetAgentCursorStoreForTests } from "../browser/agentCursorStore.ts";
import { PreviewSessionCards, type PreviewCard } from "./PreviewSessionStack.tsx";
import { usePreviewSessionStack } from "./previewSessionStackStore.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const THREAD = "t-cursor";
const TAB_TARGET = JSON.stringify(["goat2-local", THREAD, null, "agent-tab"]);
const APP_TARGET = "window:42";
const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  resetAgentCursorStoreForTests();
});

/** A fake app window as a JPEG, the way the host streams a window picture. */
function appFrameJpeg(): string {
  const canvas = document.createElement("canvas");
  canvas.width = 640;
  canvas.height = 400;
  const g = canvas.getContext("2d")!;
  g.fillStyle = "#f4f4f2";
  g.fillRect(0, 0, 640, 400);
  g.fillStyle = "#e2e2de";
  g.fillRect(0, 0, 640, 36);
  g.fillStyle = "#ff5f57"; g.beginPath(); g.arc(20, 18, 6, 0, 7); g.fill();
  g.fillStyle = "#febc2e"; g.beginPath(); g.arc(40, 18, 6, 0, 7); g.fill();
  g.fillStyle = "#28c840"; g.beginPath(); g.arc(60, 18, 6, 0, 7); g.fill();
  g.fillStyle = "#333"; g.font = "600 16px system-ui"; g.fillText("Notes", 290, 24);
  g.fillStyle = "#999"; g.font = "15px system-ui";
  for (let i = 0; i < 8; i += 1) g.fillText("The quick brown fox jumps over the lazy dog.", 40, 90 + i * 34);
  return canvas.toDataURL("image/jpeg", 0.85).replace(/^data:image\/jpeg;base64,/, "");
}

const snap = (targetId: string, phase: AgentCursorSnapshot["phase"], sequence: number, point: { fx: number; fy: number }, extra: Partial<AgentCursorSnapshot> = {}): AgentCursorSnapshot => ({
  identity: { environmentId: THREAD, runId: "run-1", turnId: "turn-1", targetId, generation: 2, sequence },
  phase,
  point,
  label: "Reviewer",
  ...extra,
});

/** One report for both surfaces, as one screen_run cell driving a tab and an app sends one per target. */
function report(phase: AgentCursorSnapshot["phase"], sequence: number, point: { fx: number; fy: number }) {
  act(() => {
    applyAgentCursorFrame(THREAD, snap(TAB_TARGET, phase, sequence, point));
    applyAgentCursorFrame(THREAD, snap(APP_TARGET, phase, sequence, point));
  });
}

async function mountBoth() {
  await page.viewport(1100, 700);
  usePreviewSessionStack.setState({ shown: {}, hidden: {}, expanded: {} });
  const fake = new FakeHost(demoWorld(), { connect: "never", runStepMs: 60_000 });
  const client = new HostClient(fake, { outbox: memoryStorage(), cache: null, demo: "test" });
  fake.reconnect();
  const card: PreviewCard = { id: "card-notes", threadId: THREAD, target: "Notes", bundleId: "com.apple.Notes", thread: "Cursor parity", status: "working", kind: "desktop", runId: "run-1" };
  const box = document.createElement("div");
  box.style.cssText = "display:flex;gap:24px;align-items:flex-start;padding:24px;background:#fff";
  document.body.append(box);
  const root = createRoot(box);
  await act(async () => {
    root.render(
      <HostProvider value={{ client, now: () => new Date(), desktop: true, build: null } as HostContextValue}>
        <V1Boundary style={{ display: "contents" }}>
        <div data-test-browser-surface="" style={{ position: "relative", width: 480, height: 300, overflow: "hidden", borderRadius: 8, border: "1px solid #ddd", background: "linear-gradient(#fafafa, #eef2f7)", font: "15px system-ui", color: "#666" }}>
          <div style={{ padding: 16 }}><b style={{ color: "#333" }}>agent.test</b><p>A page the agent drives in the browser preview.</p></div>
          <BrowserAgentCursorOverlay threadId={THREAD} tabId="agent-tab" runtimeTabId={TAB_TARGET} controller="none" />
        </div>
        <div data-test-app-surface="" style={{ width: 520, height: 420, display: "flex" }}>
          <PreviewSessionCards cards={[card]} stopped={false} onStop={() => {}} onTakeOver={() => {}} onResume={() => {}} />
        </div>
        </V1Boundary>
      </HostProvider>,
    );
  });
  cleanups.push(() => {
    act(() => root.unmount());
    client.close();
    box.remove();
  });
  await expect.poll(() => fake.getPreviewFrameSubscriptions().length).toBe(1);
  act(() => fake.emitPreviewFrame(THREAD, { type: "frame", seq: 1, width: 640, height: 400, mime: "image/jpeg", data: appFrameJpeg(), capturedAt: Date.now(), ageMs: 5 }));
  await expect.poll(() => document.querySelector("[data-test-app-surface] [data-fitted-screen] img")).not.toBeNull();
  // The browser surface takes the app picture's exact size, so one fraction lands on the same local pixel on both.
  const fitted = document.querySelector<HTMLElement>("[data-test-app-surface] [data-fitted-screen]")!.getBoundingClientRect();
  const surface = document.querySelector<HTMLElement>("[data-test-browser-surface]")!;
  surface.style.boxSizing = "content-box";
  surface.style.width = fitted.width + "px";
  surface.style.height = fitted.height + "px";
  // A second agent on another tab makes the minimal name pill show on both surfaces (two agents share the thread).
  act(() => applyAgentCursorFrame(THREAD, { ...snap("tab:other", "resting", 1, { fx: 0.9, fy: 0.9 }), identity: { environmentId: THREAD, runId: "run-2", turnId: "turn-2", targetId: "tab:other", generation: 1, sequence: 1 } }));
  await new Promise((resolve) => requestAnimationFrame(() => requestAnimationFrame(resolve)));
  return { fake, fitted };
}

const browserMark = () => document.querySelector<HTMLElement>("[data-browser-agent-cursor-layer] [data-agent-cursor]");
const appMark = () => document.querySelector<HTMLElement>("[data-app-picture-agent-cursor] [data-agent-cursor]");
const marks = () => [browserMark(), appMark()] as const;

function painted(mark: HTMLElement) {
  const svg = mark.querySelector<SVGSVGElement>("svg")!;
  const path = svg.querySelector("path")!;
  const label = mark.querySelector<HTMLElement>("[data-agent-cursor-label]");
  const origin = mark.getBoundingClientRect();
  const arrow = svg.getBoundingClientRect();
  const p = getComputedStyle(path);
  const l = label ? getComputedStyle(label) : null;
  const labelBox = label?.getBoundingClientRect();
  return {
    d: path.getAttribute("d"),
    fill: p.fill,
    stroke: p.stroke,
    strokeWidth: p.strokeWidth,
    filter: getComputedStyle(svg).filter,
    arrow: { dx: arrow.left - origin.left, dy: arrow.top - origin.top, width: arrow.width, height: arrow.height },
    opacity: getComputedStyle(mark).opacity,
    label: l && labelBox ? {
      text: label!.textContent,
      dx: labelBox.left - origin.left,
      dy: labelBox.top - origin.top,
      height: labelBox.height,
      width: Math.round(labelBox.width),
      background: l.backgroundColor,
      color: l.color,
      fontSize: l.fontSize,
      fontWeight: l.fontWeight,
      radius: l.borderTopLeftRadius,
      border: l.borderTopColor,
    } : null,
  };
}

/** The mark's local translate as painted right now (getComputedStyle reads the running animation's value). */
function at(mark: HTMLElement) {
  const m = new DOMMatrixReadOnly(getComputedStyle(mark).transform);
  return { x: m.m41, y: m.m42 };
}

function expectSamePixel(a: { x: number; y: number }, b: { x: number; y: number }) {
  expect(Math.abs(a.x - b.x)).toBeLessThan(0.5);
  expect(Math.abs(a.y - b.y)).toBeLessThan(0.5);
}

/** Pauses every animation on the element and puts it at timeMs: the fake clock for what the person sees mid-motion. */
function seek(root: Element, timeMs: number) {
  for (const animation of root.getAnimations({ subtree: true })) {
    animation.pause();
    animation.currentTime = timeMs;
  }
}

it("draws one cursor on the browser preview and the app picture: same arrow, size, colour and name pill", async () => {
  await mountBoth();
  report("moving", 1, { fx: 0.25, fy: 0.4 });
  await expect.poll(() => marks().every((mark) => mark !== null)).toBe(true);
  const [browser, app] = marks().map((mark) => painted(mark!));
  // GOAT 1's helper arrow (Overlay.swift:132-147): 15 x 22 px, blue, white 2 px edge, tip on the point.
  expect(browser!.d).toBe("M0 0 L0 22 L6 16 L15 17 Z");
  expect(browser!.fill).toBe("rgb(69, 133, 255)");
  expect(browser!.stroke).toBe("rgb(255, 255, 255)");
  expect(browser!.strokeWidth).toBe("2px");
  expect(browser!.arrow).toMatchObject({ dx: 0, dy: 0, width: 15, height: 22 });
  expect(browser!.label).toMatchObject({ text: "Reviewer", dx: 14, dy: 20, height: 18, fontSize: "11px", fontWeight: "600", background: "rgba(0, 0, 0, 0.82)", radius: "7px" });
  expect(app).toEqual(browser);
  // Both marks sit on the same local pixel of their same-size surfaces (the browser overlay rounds its viewport to
  // whole pixels, the app picture measures fractionally as v1 PreviewSessionThumbnail.tsx:309 does: under half a pixel).
  expectSamePixel(at(appMark()!), at(browserMark()!));
});

it("moves, clicks, thinks and dims the same on both surfaces, on GOAT 1's timing", async () => {
  const { fitted } = await mountBoth();
  report("moving", 1, { fx: 0.1, fy: 0.5 });
  await expect.poll(() => marks().every((mark) => mark !== null)).toBe(true);
  report("moving", 2, { fx: 0.9, fy: 0.5 });
  const glides = marks().map((mark) => mark!.getAnimations().find((a) => (a.effect as KeyframeEffect).getKeyframes().length === 21)!);
  const distance = 0.8 * fitted.width;
  const expectedMs = Math.min(450, Math.max(150, 150 + 75 * Math.log2(1 + distance / 16)));
  for (const glide of glides) expect(Number(glide.effect!.getTiming().duration)).toBeCloseTo(expectedMs, 0);
  // A quarter of the way through the glide both marks are 10.35 % of the way along (minimum jerk), on the same pixel.
  for (const mark of marks()) seek(mark!, expectedMs / 4);
  const from = 0.1 * fitted.width;
  const quarter = marks().map((mark) => at(mark!));
  expect(quarter[0]!.x).toBeCloseTo(from + distance * 0.103515625, 0);
  expectSamePixel(quarter[1]!, quarter[0]!);

  // The click ring: halfway through its 600 ms both rings are at opacity 0.45 and scale 1.25.
  report("acting", 3, { fx: 0.9, fy: 0.5 });
  const rings = marks().map((mark) => mark!.querySelector<HTMLElement>("[data-agent-cursor-ripple]")!);
  for (const ring of rings) seek(ring, 300);
  const ringLook = rings.map((ring) => ({ opacity: Number(getComputedStyle(ring).opacity), transform: getComputedStyle(ring).transform }));
  expect(ringLook[0]!.opacity).toBeCloseTo(0.45, 3);
  expect(new DOMMatrixReadOnly(ringLook[0]!.transform).a).toBeCloseTo(1.25, 3);
  expect(ringLook[1]).toEqual(ringLook[0]);

  // The think ring: at the top of its 1.2 s pulse both are at 0.55.
  report("thinking", 4, { fx: 0.9, fy: 0.5 });
  const thinks = marks().map((mark) => mark!.querySelector<HTMLElement>("[data-agent-cursor-think]")!);
  for (const ring of thinks) {
    expect(ring.getAnimations()[0]!.effect!.getTiming()).toMatchObject({ duration: 1200, iterations: 4 });
    seek(ring, 600);
  }
  expect(Number(getComputedStyle(thinks[0]!).opacity)).toBeCloseTo(0.55, 3);
  expect(getComputedStyle(thinks[1]!).opacity).toBe(getComputedStyle(thinks[0]!).opacity);

  // Idle: resting dims both to 0.35 at once.
  report("resting", 5, { fx: 0.9, fy: 0.5 });
  expect(marks().map((mark) => getComputedStyle(mark!).opacity)).toEqual(["0.35", "0.35"]);
});

it("captures both surfaces side by side for the lane's before/after record", async () => {
  await mountBoth();
  report("moving", 1, { fx: 0.3, fy: 0.45 });
  report("moving", 2, { fx: 0.55, fy: 0.5 });
  for (const mark of marks()) if (mark) seek(mark, 10_000);
  await page.screenshot({ path: "__screenshots__/cursor-parity.png" });
  expect(appMark()).not.toBeNull();
});
