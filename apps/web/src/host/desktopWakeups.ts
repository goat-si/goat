// Port of apps/web/src/connection/desktopWakeups.ts:7-105 @ 502ef3875c5; callbacks replace Effect streams.
export type DesktopWakeup = "suspend" | "application-active-probe" | "application-active-long" | "network-changed";
type WakeEvent = { reason: "suspend" | "resume" | "unlock-screen"; asleepMs: number | null };
export const DESKTOP_LONG_SLEEP_AFTER_MS = 10_000;
export const FOCUS_PROBE_MIN_INTERVAL_MS = 30_000;
export function desktopSystemWakeup(event: WakeEvent): DesktopWakeup {
  if (event.reason === "suspend") return "suspend";
  if (event.reason !== "resume") return "application-active-probe";
  return event.asleepMs === null || event.asleepMs >= DESKTOP_LONG_SLEEP_AFTER_MS ? "application-active-long" : "application-active-probe";
}
export function desktopWakeups(sources: {
  onSystemWake: (cb: (event: WakeEvent) => void) => () => void;
  window: Pick<EventTarget, "addEventListener" | "removeEventListener">;
  document?: Pick<EventTarget, "addEventListener" | "removeEventListener"> & { readonly visibilityState: DocumentVisibilityState };
  nowMs: () => number;
}, callback: (wakeup: DesktopWakeup) => void): () => void {
  let lastWakeupAtMs = -Infinity, lastSystemWakeAtMs = -Infinity;
  let lastSystemWakeup: DesktopWakeup | null = null;
  const emit = (wakeup: DesktopWakeup) => { lastWakeupAtMs = sources.nowMs(); callback(wakeup); };
  const onFocus = () => { if (sources.nowMs() - lastWakeupAtMs >= FOCUS_PROBE_MIN_INTERVAL_MS) emit("application-active-probe"); };
  const onVisibilityChange = () => { if (sources.document?.visibilityState === "visible") onFocus(); };
  const onOnline = () => emit("network-changed");
  const unsubscribe = sources.onSystemWake((event) => {
    const now = sources.nowMs(), wakeup = desktopSystemWakeup(event);
    if (wakeup === "suspend") {
      lastSystemWakeAtMs = -Infinity; lastSystemWakeup = null; lastWakeupAtMs = -Infinity;
      callback(wakeup); return;
    }
    const sleptSinceLastWake = event.reason === "resume" && event.asleepMs !== null && event.asleepMs <= now - lastSystemWakeAtMs;
    if (!sleptSinceLastWake && now - lastSystemWakeAtMs < DESKTOP_LONG_SLEEP_AFTER_MS && (lastSystemWakeup === "application-active-long" || lastSystemWakeup === wakeup)) {
      lastWakeupAtMs = now; return;
    }
    lastSystemWakeAtMs = now; lastSystemWakeup = wakeup; emit(wakeup);
  });
  sources.window.addEventListener("focus", onFocus); sources.window.addEventListener("online", onOnline);
  sources.document?.addEventListener("visibilitychange", onVisibilityChange);
  return () => { unsubscribe(); sources.window.removeEventListener("focus", onFocus); sources.window.removeEventListener("online", onOnline); sources.document?.removeEventListener("visibilitychange", onVisibilityChange); };
}
