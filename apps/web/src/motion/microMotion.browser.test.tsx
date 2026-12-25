// Bot view, hover card and toast micro-motion (owner 2026-12-11): every new animation is one-shot, touches only
// compositor properties (opacity, transform), lasts 180 ms or less, never runs on a hidden element and is gone under
// reduced motion. Toasts move with transform and opacity only (no height transition) within the same budget.
import { act, createElement, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import "../app.css";
import "../index.css";
import "../lift-entry.css";
import { BotTranscriptSkeleton } from "../bot-home/BotTranscriptSkeleton.tsx";
import { WorkHistorySkeleton } from "../components/chat/WorkHistorySkeleton.tsx";
import { DiffPanelLoadingState } from "../components/DiffPanelShell.tsx";
import { PullRequestPeopleGhost } from "../components/pullRequest/PullRequestGhosts.tsx";
import { RouteSuspenseFallback } from "../components/RouteSuspenseFallback.tsx";
import { setWebLocaleForTest } from "../i18n/index.ts";
import { TimelineReplaySkeleton } from "../threads/settledLines.tsx";
import { ThreadHoverPreviewCard } from "../preview/ThreadHoverPreviewCard.tsx";
import { FallbackToastProviders } from "../V1AppRootOverlay.tsx";
import { toastManager } from "../components/ui/toast.tsx";
import "./microMotion.css";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
vi.setConfig({ testTimeout: 30_000 });
const cleanups: Array<() => void> = [];
afterEach(() => {
  for (const fn of cleanups.splice(0).reverse()) fn();
  document.documentElement.removeAttribute("data-reduced-motion");
  setWebLocaleForTest(null);
});

function mount(node: ReactNode, style?: Partial<CSSStyleDeclaration>) {
  const container = document.createElement("div");
  container.setAttribute("data-v1", "");
  if (style) Object.assign(container.style, style);
  document.body.appendChild(container);
  const root = createRoot(container);
  act(() => root.render(node));
  cleanups.push(() => { act(() => root.unmount()); container.remove(); });
  return container;
}

const COMPOSITOR = new Set(["opacity", "transform", "offset", "easing", "composite", "computedOffset"]);
function animatedProperties(animation: Animation): string[] {
  const effect = animation.effect as KeyframeEffect | null;
  return [...new Set((effect?.getKeyframes() ?? []).flatMap((frame) => Object.keys(frame)))].filter((key) => !COMPOSITOR.has(key));
}
function timing(animation: Animation) {
  const t = animation.effect?.getComputedTiming();
  return { duration: Number(t?.duration ?? 0), delay: Number(t?.delay ?? 0), iterations: Number(t?.iterations ?? 1) };
}
const anchor = { left: 20, top: 120, right: 260, bottom: 148, width: 240, height: 28 };
const hoverCard = () =>
  createElement(ThreadHoverPreviewCard, { spaces: [], anchorRect: anchor, side: "right", closeIdleCount: 2, onCloseIdle: vi.fn(), onPointerEnter: vi.fn(), onPointerLeave: vi.fn(), onJump: vi.fn() });

it("grows the hover preview card in with a short compositor-only animation", () => {
  act(() => setWebLocaleForTest("en"));
  mount(hoverCard());
  const card = document.querySelector<HTMLElement>("[data-thread-hover-preview-card]");
  expect(card).not.toBeNull();
  const animations = card!.getAnimations();
  expect(animations.map((a) => (a as CSSAnimation).animationName)).toEqual(["goat-pop-enter-right"]);
  for (const animation of animations) {
    expect(animatedProperties(animation)).toEqual([]);
    expect(timing(animation)).toMatchObject({ iterations: 1 });
    expect(timing(animation).duration).toBeGreaterThanOrEqual(120);
    expect(timing(animation).duration).toBeLessThanOrEqual(180);
  }
  // No standing compositor promotion once it has appeared.
  expect(getComputedStyle(card!).willChange).toBe("auto");
});

it("fades a bot view and its loading placeholder in with opacity only, the placeholder after a beat", () => {
  act(() => setWebLocaleForTest("en"));
  const view = mount(createElement("div", { "data-goat-view-enter": "" }, "Transcript"));
  const [enter] = (view.firstElementChild as HTMLElement).getAnimations();
  expect(enter && animatedProperties(enter)).toEqual([]);
  expect(enter && timing(enter).duration).toBeLessThanOrEqual(180);

  mount(createElement(BotTranscriptSkeleton));
  const rows = document.querySelector<HTMLElement>("[data-bot-transcript-pending] [data-goat-skeleton-delay]")!;
  const [fade] = rows.getAnimations();
  expect(fade && animatedProperties(fade)).toEqual([]);
  // Invisible for a beat, so a fast bot switch never flashes skeleton bars; never a looping shimmer.
  expect(fade && timing(fade)).toMatchObject({ iterations: 1 });
  expect(fade && timing(fade).delay).toBeGreaterThanOrEqual(100);
  expect(getComputedStyle(rows).opacity).toBe("0");
});

it("runs nothing on a hidden placeholder and nothing at all under the in-app reduced motion setting", () => {
  act(() => setWebLocaleForTest("en"));
  // The bot panel stays mounted under a hidden wrapper at narrow widths: its placeholder must not animate unseen.
  const hidden = mount(createElement(BotTranscriptSkeleton), { display: "none" });
  expect(hidden.querySelector("[data-goat-skeleton-delay]")!.getAnimations()).toEqual([]);

  document.documentElement.setAttribute("data-reduced-motion", "true");
  mount(hoverCard());
  mount(createElement(BotTranscriptSkeleton));
  const view = mount(createElement("div", { "data-goat-view-enter": "" }, "Transcript"));
  expect(document.querySelector<HTMLElement>("[data-thread-hover-preview-card]")!.getAnimations()).toEqual([]);
  expect(document.querySelectorAll("[data-goat-skeleton-delay]")[1]!.getAnimations()).toEqual([]);
  expect((view.firstElementChild as HTMLElement).getAnimations()).toEqual([]);
});

it("keeps every loading placeholder still, and out of sight for its first moment", () => {
  act(() => setWebLocaleForTest("en"));
  const placeholders = { thread: TimelineReplaySkeleton, work: WorkHistorySkeleton, people: PullRequestPeopleGhost, page: RouteSuspenseFallback, diff: () => createElement(DiffPanelLoadingState, { label: "Loading" }) };
  for (const [name, placeholder] of Object.entries(placeholders)) {
    const view = mount(createElement(placeholder));
    // One fade for the whole placeholder: the thread's six bars used to pulse one by one.
    const animations = view.getAnimations({ subtree: true });
    expect(animations.map((a) => (a as CSSAnimation).animationName), name).toEqual(["goat-view-enter"]);
    expect(timing(animations[0]!).delay, name).toBeGreaterThanOrEqual(100);
  }
  document.documentElement.setAttribute("data-reduced-motion", "true");
  for (const [name, placeholder] of Object.entries(placeholders)) expect(mount(createElement(placeholder)).getAnimations({ subtree: true }), name).toEqual([]);
});

it("moves a toast with transform and opacity only, within 180 ms, and not at all under reduced motion", async () => {
  act(() => setWebLocaleForTest("en"));
  mount(createElement(FallbackToastProviders, null, createElement("div")));
  act(() => { toastManager.add({ type: "success", title: "Saved to Artifacts" }); });
  const root = await vi.waitFor(() => {
    const el = document.querySelector<HTMLElement>('[data-slot="toast-viewport"] > *');
    if (!el) throw new Error("no toast yet");
    return el;
  });
  const style = getComputedStyle(root);
  const properties = style.transitionProperty.split(",").map((p) => p.trim());
  expect(properties.every((p) => p === "transform" || p === "opacity"), "toast transitions " + style.transitionProperty).toBe(true);
  const durations = style.transitionDuration.split(",").map((d) => Number.parseFloat(d) * (d.trim().endsWith("ms") ? 1 : 1000));
  for (const ms of durations) expect(ms).toBeLessThanOrEqual(180);
  document.documentElement.setAttribute("data-reduced-motion", "true");
  const reduced = getComputedStyle(root).transitionDuration.split(",").map((d) => Number.parseFloat(d) * (d.trim().endsWith("ms") ? 1 : 1000));
  for (const ms of reduced) expect(ms).toBeLessThan(1);
  act(() => { toastManager.close(); });
});

