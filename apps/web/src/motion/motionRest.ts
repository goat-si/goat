// What the document's motion clock (motionClock.ts) decided, for motion that CSS cannot pause: script timers and Web
// Animations. CSS loops read html[data-motion-rest] themselves (motion.css).

/**
 * "awake": ambient motion runs. "resting": 20 s without input or a change on screen, or a hidden page; ambient motion is
 * still. "away": resting while another window has the focus; activity signals (a running row, a working face) are still too.
 */
export type MotionRest = "awake" | "resting" | "away";

/**
 * Whether the person is in this window. A browser tab shown inside it is a page of its own: while that has the focus this
 * document reports none, and nothing here tells it from another window's, so it counts as this window.
 */
export function windowInUse(doc: Document = document): boolean {
  if (doc.hidden || doc.visibilityState === "hidden") return false;
  return doc.hasFocus() || doc.activeElement?.tagName === "WEBVIEW";
}

export function readMotionRest(): MotionRest {
  if (typeof document === "undefined") return "awake";
  if (document.hidden || document.visibilityState === "hidden") return "away";
  if (document.documentElement.getAttribute("data-motion-rest") !== "true") return "awake";
  return windowInUse() ? "resting" : "away";
}

const listeners = new Set<() => void>();
let stop: (() => void) | null = null;

function start(): () => void {
  const notify = () => { for (const listener of [...listeners]) listener(); };
  const observer = new MutationObserver(notify);
  observer.observe(document.documentElement, { attributes: true, attributeFilter: ["data-motion-rest", "data-reduced-motion"] });
  window.addEventListener("focus", notify);
  window.addEventListener("blur", notify);
  document.addEventListener("visibilitychange", notify);
  return () => {
    observer.disconnect();
    window.removeEventListener("focus", notify);
    window.removeEventListener("blur", notify);
    document.removeEventListener("visibilitychange", notify);
  };
}

/** Told when the rest, the window's focus or the in-app Reduce motion setting changes. */
export function subscribeMotionRest(listener: () => void): () => void {
  listeners.add(listener);
  stop ??= start();
  return () => {
    listeners.delete(listener);
    if (listeners.size > 0) return;
    stop?.();
    stop = null;
  };
}
