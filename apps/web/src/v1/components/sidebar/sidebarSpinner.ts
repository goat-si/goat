// GOAT 2 adaptation (PERF-P0-04, docs/parity/sidebar-spinner-steps.md). v1 rotates each working row's spinner with a
// stepped CSS animation (`visible-animate-sidebar-spin`, 16 steps in 1.6 s) aligned to the document timeline by
// `synchronizeSidebarSpinner`. A running transform animation keeps a compositor layer (and its GPU surfaces) per spinner,
// and a CSS custom-property animation instead recalculates style every frame. Here one timer turns every visible spinner to
// the same angle ten times a second through its inline `rotate`: the same 16 angles in the same shared phase, painted in
// the sidebar's own layer, with nothing scheduled while no spinner is on screen, the window is hidden or motion is reduced.

/** One step of the spinner: 16 steps per 1.6 s turn, as v1's `animation: spin 1.6s steps(16, end) infinite`. */
export const SIDEBAR_SPINNER_STEP_MS = 100;
export const SIDEBAR_SPINNER_STEPS = 16;

interface ObservedSpinner {
  readonly element: SVGSVGElement;
  intersecting: boolean;
  angle: string | null;
}

const spinners = new Map<Element, ObservedSpinner>();
let observer: IntersectionObserver | null = null;
let reducedMotion: MediaQueryList | null = null;
let timer: ReturnType<typeof setTimeout> | null = null;

/** The shared angle at a document time: v1's steps(16, end) from start time 0. */
export function sidebarSpinnerAngle(nowMs: number): number {
  const step = Math.floor(Math.max(0, nowMs) / SIDEBAR_SPINNER_STEP_MS) % SIDEBAR_SPINNER_STEPS;
  return (step * 360) / SIDEBAR_SPINNER_STEPS;
}

function turning(spinner: ObservedSpinner): boolean {
  return spinner.intersecting && document.visibilityState === "visible" && reducedMotion?.matches !== true;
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
  // Next step boundary; nothing is scheduled while no spinner turns (the observer or visibility change restarts it).
  if (any) timer = setTimeout(tick, SIDEBAR_SPINNER_STEP_MS - (now % SIDEBAR_SPINNER_STEP_MS) + 1);
}

function reschedule(): void {
  if (timer !== null) clearTimeout(timer);
  timer = null;
  for (const spinner of spinners.values()) if (!turning(spinner) && reducedMotion?.matches === true) setAngle(spinner, null);
  tick();
}

/** Ref callback for a working row's spinner: it turns in steps while on screen, and stops when it leaves. */
export function observeSidebarSpinner(element: SVGSVGElement | null): (() => void) | undefined {
  if (element === null || typeof IntersectionObserver === "undefined") return;
  if (observer === null) {
    reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
    reducedMotion.addEventListener("change", reschedule);
    document.addEventListener("visibilitychange", reschedule);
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
  };
}
