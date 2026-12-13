// P14-6: the page's half of idle memory reclaim. The desktop app's main process gives V8 and Blink memory back
// (apps/desktop/src/window/idleMemoryReclaim.ts); this module lets the page drop what only the page holds: the
// Ghostty scrollback of terminals hidden for a minute, the shared syntax highlighter, idle diff and image workers and
// cached canvases. Each owner registers a reclaimer and re-creates what it dropped on its next use.
//
// Like the desktop controller it holds no timer and polls nothing: a pass runs only after one of the same candidate
// events. thread-switch, panel-close and stream-idle come from the view signals (host/desktopIdleReclaim.ts, in every
// browser); window-hidden and window-blur from the document. The pass runs in the next idle callback, which waits at
// most IDLE_RECLAIM_PASS_TIMEOUT_MS (a hidden page may give no idle period until it is shown again), or at once where
// the browser has none; candidates before it share it.

/** What may start a reclaim pass: the desktop controller's candidates (ReclaimCandidate there) plus low-memory watchdog signals. */
export type IdleReclaimCandidate =
  | "thread-switch"
  | "panel-close"
  | "stream-idle"
  | "window-hidden"
  | "window-blur"
  | "memory-watchdog";

export interface IdleReclaimPass {
  /** Date.now() when the pass runs. */
  readonly now: number;
  readonly reason: IdleReclaimCandidate;
  /** A turn is streaming somewhere: keep what a streaming view draws with. */
  readonly busy: boolean;
}

export type IdleReclaimer = (pass: IdleReclaimPass) => void;

/** The longest a pass waits for an idle period after its candidate event. */
const IDLE_RECLAIM_PASS_TIMEOUT_MS = 10_000;

const reclaimers = new Set<IdleReclaimer>();
let busy = false;
let queued: IdleReclaimCandidate | null = null;
let listening = false;
let rpcListening = false;

function runPass(): void {
  const reason = queued;
  queued = null;
  if (reason === null) return;
  const pass: IdleReclaimPass = { now: Date.now(), reason, busy };
  for (const reclaimer of [...reclaimers]) {
    try {
      reclaimer(pass);
    } catch (error) {
      // One owner's failure is reported and never keeps the others from giving their memory back.
      if (typeof reportError === "function") reportError(error);
      else queueMicrotask(() => {
        throw error;
      });
    }
  }
}

function listen(): void {
  if (typeof window === "undefined" || typeof document === "undefined") return;
  if (!listening) {
    listening = true;
    document.addEventListener("visibilitychange", () => {
      if (document.visibilityState === "hidden") noteIdleReclaimCandidate("window-hidden");
    });
    window.addEventListener("blur", () => noteIdleReclaimCandidate("window-blur"));
  }
  if (!rpcListening && typeof window.goat2Desktop?.rpc?.subscribe === "function") {
    rpcListening = true;
    // H-23: subscribe to desktop low-memory watchdog pushes over the unified MessagePort RPC bridge.
    window.goat2Desktop.rpc.subscribe("memory:watchdog", (payload) => {
      const severity =
        typeof payload === "object" && payload !== null && "severity" in payload
          ? (payload as { readonly severity?: unknown }).severity
          : undefined;
      if (severity === "critical") {
        queued = "memory-watchdog";
        runPass();
      } else {
        noteIdleReclaimCandidate("memory-watchdog");
      }
    });
  }
}

/** Runs `reclaimer` on every pass until the returned function unregisters it. */
export function registerIdleReclaimer(reclaimer: IdleReclaimer): () => void {
  reclaimers.add(reclaimer);
  listen();
  return () => {
    reclaimers.delete(reclaimer);
  };
}

/** A candidate event: one pass in the next idle period. */
export function noteIdleReclaimCandidate(reason: IdleReclaimCandidate): void {
  if (reason === "stream-idle") busy = false;
  if (reclaimers.size === 0 || queued !== null) return;
  queued = reason;
  if (typeof requestIdleCallback === "function") requestIdleCallback(runPass, { timeout: IDLE_RECLAIM_PASS_TIMEOUT_MS });
  else runPass();
}

/** Whether a turn is streaming (the view signals' busy state). */
export function setIdleReclaimBusy(value: boolean): void {
  busy = value;
}
