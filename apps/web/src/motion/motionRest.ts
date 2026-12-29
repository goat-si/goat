// What the document's motion clock (motionClock.ts) decided, for motion that CSS cannot pause: script timers and Web
// Animations. CSS loops read html[data-motion-rest] themselves (motion.css).

/** After 20 s without input or visual change, ambient motion stops.
 * Hidden pages and unfocused resting windows also pause activity signals. */
export type MotionRest = "awake" | "resting" | "away";

/** A focused webview makes the parent document report lost focus even while the window is in use. */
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
