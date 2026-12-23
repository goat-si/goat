// GOAT 2 adaptation (PERF-P0-04, INV-08, docs/parity/sidebar-spinner-steps.md). One shared timer turns every visible
// working row's spinner in 80 ms discrete 30-degree steps (12 steps = 960 ms full rotation, 12.5 Hz) through its
// inline `rotate`: painted in the sidebar's own layer with zero compositor animation, and nothing scheduled while no
// spinner is on screen, the window is hidden, or reduced motion is active, or once an unfocused window is at rest.
import { readMotionRest, subscribeMotionRest } from "../../motion/motionRest.ts";

/** One discrete step of the running ring (80 ms, 12 steps of 30 deg per 960 ms cycle, INV-08). */
export const SIDEBAR_SPINNER_STEP_MS = 80;
export const SIDEBAR_SPINNER_STEPS = 12;

interface ObservedSpinner {
  readonly element: SVGSVGElement;
  intersecting: boolean;
  angle: string | null;
}

const spinners = new Map<Element, ObservedSpinner>();
let observer: IntersectionObserver | null = null;
let reducedMotion: MediaQueryList | null = null;
let unsubscribeRest: (() => void) | null = null;
let timer: ReturnType<typeof setTimeout> | null = null;

/** The shared discrete angle at a document time (80 ms, 30 deg per step, 12 steps = 960 ms cycle). */
export function sidebarSpinnerAngle(nowMs: number): number {
  const step = Math.floor(Math.max(0, nowMs) / SIDEBAR_SPINNER_STEP_MS) % SIDEBAR_SPINNER_STEPS;
  return (step * 360) / SIDEBAR_SPINNER_STEPS;
}

function motionReduced(): boolean {
  return reducedMotion?.matches === true || document.documentElement.getAttribute("data-reduced-motion") === "true";
}

function turning(spinner: ObservedSpinner): boolean {
  return spinner.intersecting && document.visibilityState === "visible" && !motionReduced() && readMotionRest() !== "away";
}

function setAngle(spinner: ObservedSpinner, angle: string | null): void {
  if (spinner.angle === angle) return;
  spinner.angle = angle;
  if (angle === null) spinner.element.style.removeProperty("rotate");
  else spinner.element.style.setProperty("rotate", angle);
}

function tick(): void {
  timer = null;
  const now = performance.now();
  const angle = `${sidebarSpinnerAngle(now)}deg`;
  let any = false;
  for (const spinner of spinners.values()) {
    if (!turning(spinner)) continue;
    any = true;
    setAngle(spinner, angle);
  }
  // Next step boundary; nothing is scheduled while no spinner turns (the observer, a visibility change or the end of the rest restarts it).
  if (any) timer = setTimeout(tick, SIDEBAR_SPINNER_STEP_MS - (now % SIDEBAR_SPINNER_STEP_MS) + 1);
}

function reschedule(): void {
  if (timer !== null) clearTimeout(timer);
  timer = null;
  for (const spinner of spinners.values()) if (motionReduced()) setAngle(spinner, null);
  tick();
}

/** Ref callback for a working row's spinner: it turns in steps while on screen, and stops when it leaves. */
export function observeSidebarSpinner(element: SVGSVGElement | null): (() => void) | undefined {
  if (element === null || typeof IntersectionObserver === "undefined") return;
  if (observer === null) {
    reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
    reducedMotion.addEventListener("change", reschedule);
    document.addEventListener("visibilitychange", reschedule);
    unsubscribeRest = subscribeMotionRest(reschedule);
    observer = new IntersectionObserver((entries, source) => {
      if (source !== observer) return;
      for (const entry of entries) {
        const spinner = spinners.get(entry.target);
        if (spinner) spinner.intersecting = entry.isIntersecting;
      }
      reschedule();
    });
  }
  const spinner: ObservedSpinner = { element, intersecting: false, angle: null };
  spinners.set(element, spinner);
  observer.observe(element);
  return () => {
    if (spinners.get(element) !== spinner) return;
    spinners.delete(element);
    observer?.unobserve(element);
    setAngle(spinner, null);
    if (spinners.size > 0) return;
    if (timer !== null) clearTimeout(timer);
    timer = null;
    observer?.disconnect();
    observer = null;
    reducedMotion?.removeEventListener("change", reschedule);
    reducedMotion = null;
    document.removeEventListener("visibilitychange", reschedule);
    unsubscribeRest?.();
    unsubscribeRest = null;
  };
}
