// Stage Mode in Chromium (Part 15 P15-4): the 38 / 62 split, the Glow HUD's geometry, compositor budget (CDP
// LayerTree), occlusion hide and capture fence, and AppLock's same-task yield.
import "../../app.css";
import "../../index.css";
import "../../lift-entry.css";
import { act, type ReactNode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { cdp, page } from "vitest/browser";
import { StageViewport, type StageViewportProps } from "./StageViewport.tsx";
import type { StageCopy, StageHudState, StageIcons, StageSurface } from "./stageTypes.ts";

const copy: StageCopy = {
  region: "Stage", railLabel: "Plan and actions", surfaces: "Live surfaces", exit: "Exit stage mode", appLock: "AppLock",
  appLockOnHint: "on", appLockOffHint: "off", resume: "Resume", stop: "Stop", stopHint: "Stop · Esc",
  inControl: "Paused, you’re in control", yielding: "Pausing the agent…", bootedByYou: "Booted by you — GOAT will not shut down",
  yourDevice: "Your device — GOAT will not shut it down", physical: "Physical device", simulator: "Simulator", empty: "No live surface right now",
  plan: "Plan", actions: "Actions", noActions: "No actions yet", typing: "Typing",
  status: { working: "Working", waiting: "Waiting for you", paused: "Paused", stopped: "Stopped" },
  action: (row) => row.verb,
};
const icon = <svg viewBox="0 0 16 16" className="size-4"><circle cx="8" cy="8" r="5" /></svg>;
const icons: StageIcons = { stage: icon, exit: icon, stop: icon, resume: icon, lock: icon, desktop: icon, browser: icon, device: icon };
const working: StageSurface = { id: "tab", kind: "browser", title: "example.com", status: "working", yielded: false };
const acting: StageHudState = { point: { fx: 0.25, fy: 0.5 }, phase: "acting", needsYou: false, keystroke: { kind: "shortcut", text: "⌘S" } };

/** A 16:10 picture box centred in the viewport, as PreviewSessionPicture's FittedScreen draws it. */
const picture = () => (
  <div className="flex size-full items-center justify-center [container-type:size]">
    <div data-fitted-screen="true" style={{ aspectRatio: 1.6, width: "min(100cqw, 1.6 * 100cqh)", background: "#ddd" }} />
  </div>
);

let host: HTMLDivElement;
let root: Root;
beforeEach(async () => {
  await page.viewport(1400, 820);
  host = document.createElement("div");
  host.setAttribute("data-v1", "");
  host.style.cssText = "width:1400px;height:800px;display:flex";
  document.body.append(host);
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  Reflect.deleteProperty(document, "visibilityState");
});

function view(props: Partial<StageViewportProps> = {}, left: ReactNode = <div data-left="" />) {
  const all: StageViewportProps = {
    copy, icons, surfaces: [working], selectedId: null, onSelect: () => {}, hud: acting, renderPicture: picture, appLock: true,
    onAppLockChange: () => {}, onYield: () => Promise.resolve(true), onResume: () => {}, onStop: () => {}, onExit: () => {}, ...props,
  };
  return <>
    <div data-transcript-column="" style={{ display: "flex", flex: "1 1 0%", minWidth: 0, flexDirection: "column" }}>{left}</div>
    <StageViewport {...all} />
  </>;
}
const frames = (n: number) => new Promise<void>((resolve) => { const step = (k: number) => (k === 0 ? resolve() : requestAnimationFrame(() => step(k - 1))); step(n); });
const q = <T extends Element = HTMLElement>(selector: string) => host.querySelector<T>(selector);

async function layerCount(): Promise<number> {
  const session = cdp();
  let seen = -1;
  const listener = (event: { layers?: unknown[] }) => { if (event.layers) seen = event.layers.length; };
  session.on("LayerTree.layerTreeDidChange", listener);
  await session.send("LayerTree.enable");
  for (let i = 0; i < 60 && seen < 0; i++) await frames(1);
  await frames(2);
  session.off("LayerTree.layerTreeDidChange", listener);
  await session.send("LayerTree.disable");
  return seen;
}

it("splits the main well 38 / 62 between the transcript column and the stage", async () => {
  await act(async () => root.render(view()));
  const total = host.getBoundingClientRect().width;
  const pane = q("[data-stage-surface-pane]")!.getBoundingClientRect().width;
  const left = q("[data-transcript-column]")!.getBoundingClientRect().width;
  expect(Math.abs(pane - total * 0.62)).toBeLessThanOrEqual(1);
  expect(Math.abs(left - total * 0.38)).toBeLessThanOrEqual(1);
});

it("draws the target box, action ring and keystroke chip on the picture, outside it, without a compositor layer", async () => {
  await act(async () => root.render(view({ hud: { ...acting, phase: "resting" } })));
  await frames(3);
  const withoutRing = await layerCount();
  await act(async () => root.render(view()));
  await frames(3);
  const fitted = q("[data-fitted-screen]")!.getBoundingClientRect();
  const box = q("[data-stage-hud-box]")!.getBoundingClientRect();
  expect(Math.abs(box.left - fitted.left)).toBeLessThanOrEqual(2);
  expect(Math.abs(box.width - fitted.width)).toBeLessThanOrEqual(4);
  const ring = q("[data-stage-hud-ring]")!.getBoundingClientRect();
  expect(Math.abs(ring.left + ring.width / 2 - (fitted.left + fitted.width * 0.25))).toBeLessThanOrEqual(2);
  expect(Math.abs(ring.top + ring.height / 2 - (fitted.top + fitted.height * 0.5))).toBeLessThanOrEqual(2);
  expect(q("[data-stage-hud-keystroke]")!.textContent).toBe("⌘S");
  // Capture fence: the HUD is a sibling layer above the picture, never inside it, and takes no input.
  const hud = q("[data-stage-glow-hud]")!;
  expect(q("[data-stage-picture]")!.contains(hud)).toBe(false);
  expect(hud.getAttribute("aria-hidden")).toBe("true");
  expect(getComputedStyle(hud).pointerEvents).toBe("none");
  for (const el of [hud, ...hud.querySelectorAll("*")]) {
    const style = getComputedStyle(el);
    expect([el.tagName, style.filter, style.backdropFilter, style.boxShadow, style.willChange, style.animationName, style.mixBlendMode]).toEqual([el.tagName, "none", "none", "none", "auto", "none", "normal"]);
  }
  expect(document.getAnimations().filter((animation) => hud.contains((animation.effect as KeyframeEffect | null)?.target as Node))).toEqual([]);
  // At most one compositor layer for the whole HUD (PRD budget; IOSurface on macOS).
  expect((await layerCount()) - withoutRing).toBeLessThanOrEqual(1);
});

it("hides the HUD while the window is hidden or occluded and while the person holds the surface", async () => {
  await act(async () => root.render(view()));
  expect(q("[data-stage-glow-hud]")).not.toBeNull();
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "hidden" });
  await act(async () => { document.dispatchEvent(new Event("visibilitychange")); });
  expect(q("[data-stage-glow-hud]")).toBeNull();
  Reflect.deleteProperty(document, "visibilityState");
  await act(async () => { document.dispatchEvent(new Event("visibilitychange")); });
  expect(q("[data-stage-glow-hud]")).not.toBeNull();
  await act(async () => root.render(view({ surfaces: [{ ...working, status: "paused", yielded: true }] })));
  expect(q("[data-stage-glow-hud]")).toBeNull();
});

it("yields in the same task as the person's press or key, under 50 ms after the event", async () => {
  const latencies: number[] = [];
  let calls = 0;
  const onYield = vi.fn(() => {
    calls++;
    return new Promise<boolean>(() => {});
  });
  await act(async () => root.render(view({ onYield })));
  const viewport = q<HTMLDivElement>("[data-stage-viewport]")!;
  const press = new PointerEvent("pointerdown", { bubbles: true, cancelable: true });
  viewport.dispatchEvent(press);
  expect(calls).toBe(1);
  latencies.push(performance.now() - press.timeStamp);
  await act(async () => {});
  expect(q("[data-stage-in-control]")?.getAttribute("data-stage-in-control")).toBe("pending");
  await act(async () => root.render(view({ onYield, surfaces: [{ ...working, id: "other" }] })));
  const key = new KeyboardEvent("keydown", { key: "x", bubbles: true, cancelable: true });
  viewport.dispatchEvent(key);
  expect(calls).toBe(2);
  expect(key.defaultPrevented).toBe(true);
  latencies.push(performance.now() - key.timeStamp);
  expect(Math.max(...latencies)).toBeLessThan(50);
});

it("shows who owns a device the stage shows", async () => {
  const phone: StageSurface = { id: "p", kind: "device", title: "iPhone", status: "working", yielded: false, device: { platform: "ios", physical: true }, ownership: "yourDevice" };
  const sim: StageSurface = { id: "s", kind: "device", title: "GOAT Dev iPhone", status: "working", yielded: false, device: { platform: "ios", physical: false }, ownership: "bootedByYou" };
  await act(async () => root.render(view({ surfaces: [phone] })));
  expect(q("[data-stage-boot-badge]")?.textContent).toContain(copy.yourDevice);
  await act(async () => root.render(view({ surfaces: [sim] })));
  expect(q("[data-stage-boot-badge]")?.textContent).toContain(copy.bootedByYou);
  expect(q("[data-stage-device-kind]")?.textContent).toBe("Simulator");
  await act(async () => root.render(view({ surfaces: [{ ...sim, ownership: undefined }] })));
  expect(q("[data-stage-boot-badge]")).toBeNull();
});
