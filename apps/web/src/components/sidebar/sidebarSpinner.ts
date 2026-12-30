// INV-08 uses one timer and inline rotation to keep spinners in the sidebar's layer.
// Pause when none are visible, the document is hidden, motion is reduced or the page rests.
import { prefersReducedMotion, subscribePrefersReducedMotion } from "../../lib/reducedMotion.ts";
import { readMotionRest, subscribeMotionRest } from "../../motion/motionRest.ts";

export const SIDEBAR_SPINNER_STEP_MS = 80;
export const SIDEBAR_SPINNER_STEPS = 12;

interface ObservedSpinner {
  readonly element: SVGSVGElement;
  intersecting: boolean;
  angle: string | null;
}

const spinners = new Map<Element, ObservedSpinner>();
let observer: IntersectionObserver | null = null;
let unsubscribeReduced: (() => void) | null = null;
let unsubscribeRest: (() => void) | null = null;
let timer: ReturnType<typeof setTimeout> | null = null;

export function sidebarSpinnerAngle(nowMs: number): number {
  const step = Math.floor(Math.max(0, nowMs) / SIDEBAR_SPINNER_STEP_MS) % SIDEBAR_SPINNER_STEPS;
  return (step * 360) / SIDEBAR_SPINNER_STEPS;
}

function turning(spinner: ObservedSpinner): boolean {
  return (
    spinner.intersecting &&
    !document.hidden &&
    document.visibilityState === "visible" &&
    !prefersReducedMotion() &&
    readMotionRest() === "awake"
  );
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
  for (const spinner of spinners.values()) if (prefersReducedMotion()) setAngle(spinner, null);
  tick();
}

/** Ref callback for a working row's spinner: it turns in steps while on screen, and stops when it leaves. */
export function observeSidebarSpinner(element: SVGSVGElement | null): (() => void) | undefined {
  if (element === null || typeof IntersectionObserver === "undefined") return;
  if (observer === null) {
    unsubscribeReduced = subscribePrefersReducedMotion(reschedule);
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
    unsubscribeReduced?.();
    unsubscribeReduced = null;
    document.removeEventListener("visibilitychange", reschedule);
    unsubscribeRest?.();
    unsubscribeRest = null;
  };
}
