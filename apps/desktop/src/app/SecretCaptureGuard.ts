/**
 * Reference-counted OS screen-capture protection for windows that show a revealed secret.
 *
 * The first reveal in a window turns BrowserWindow content protection on and the last release
 * turns it off. Protection is only dropped once the secret can no longer be on screen:
 * - blur, hide and minimize: the renderer masks the value first and then releases its hold;
 *   if it never does, a fallback timer clears the hold after [SECRET_CAPTURE_CLEAR_GRACE_MS];
 * - main-frame navigation and renderer crash: the old frame may stay painted, so the old
 *   document's holds are dropped when the next document finishes loading (navigation also arms
 *   the fallback timer); a reveal in the new document keeps protection on;
 * - closed or destroyed window: cleared at once.
 * Holders are per-reveal tokens, so a release from before a forced clear never ends a later reveal.
 */

/** How long a blurred, hidden or navigated window may keep protection without a renderer release. */
export const SECRET_CAPTURE_CLEAR_GRACE_MS = 1_000;

export interface SecretCaptureTimers {
  readonly set: (callback: () => void, ms: number) => unknown;
  readonly clear: (handle: unknown) => void;
}

const DEFAULT_TIMERS: SecretCaptureTimers = {
  set: (callback, ms) => setTimeout(callback, ms),
  clear: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
};

interface WindowHold {
  readonly holders: Set<string>;
  readonly stale: Set<string>;
  blurFallback: unknown;
  staleFallback: unknown;
}

export class SecretCaptureGuard {
  private readonly holds = new WeakMap<Electron.BrowserWindow, WindowHold>();
  private readonly tracked = new WeakSet<Electron.BrowserWindow>();
  private readonly timers: SecretCaptureTimers;
  private nextId = 0;

  constructor(timers: SecretCaptureTimers = DEFAULT_TIMERS) {
    this.timers = timers;
  }

  acquire(win: Electron.BrowserWindow, token = `local-${this.nextId++}`): void {
    if (win.isDestroyed()) return;
    this.track(win);
    let hold = this.holds.get(win);
    if (!hold) {
      hold = { holders: new Set(), stale: new Set(), blurFallback: undefined, staleFallback: undefined };
      this.holds.set(win, hold);
    }
    if (hold.holders.has(token)) return;
    // A new reveal means the window is in use again: a pending blur fallback no longer applies.
    this.cancel(hold, "blurFallback");
    if (hold.holders.size === 0) win.setContentProtection(true);
    hold.holders.add(token);
  }

  release(win: Electron.BrowserWindow, token?: string): void {
    const hold = this.holds.get(win);
    if (!hold) return;
    const key = token ?? hold.holders.values().next().value;
    if (key === undefined || !hold.holders.delete(key)) return;
    hold.stale.delete(key);
    if (hold.holders.size === 0) this.clear(win);
  }

  private track(win: Electron.BrowserWindow): void {
    if (this.tracked.has(win)) return;
    this.tracked.add(win);
    const deferred = () => this.armBlurFallback(win);
    const active = () => {
      const hold = this.holds.get(win);
      if (hold) this.cancel(hold, "blurFallback");
    };
    const now = () => this.clear(win);
    win.on("blur", deferred);
    win.on("hide", deferred);
    win.on("minimize", deferred);
    win.on("focus", active);
    win.on("show", active);
    win.on("restore", active);
    win.on("closed", now);
    win.webContents.on("destroyed", now);
    win.webContents.on("render-process-gone", () => this.markStale(win, false));
    win.webContents.on("did-navigate", () => this.markStale(win, true));
    win.webContents.on("did-finish-load", () => this.dropStale(win));
  }

  private armBlurFallback(win: Electron.BrowserWindow): void {
    const hold = this.holds.get(win);
    if (!hold || hold.blurFallback !== undefined) return;
    hold.blurFallback = this.timers.set(() => {
      hold.blurFallback = undefined;
      if (this.holds.get(win) === hold) this.clear(win);
    }, SECRET_CAPTURE_CLEAR_GRACE_MS);
  }

  /** The current document's holds outlive it: drop them once the next document has loaded. */
  private markStale(win: Electron.BrowserWindow, withFallback: boolean): void {
    const hold = this.holds.get(win);
    if (!hold) return;
    for (const token of hold.holders) hold.stale.add(token);
    if (!withFallback || hold.staleFallback !== undefined) return;
    hold.staleFallback = this.timers.set(() => {
      hold.staleFallback = undefined;
      if (this.holds.get(win) === hold) this.dropStale(win);
    }, SECRET_CAPTURE_CLEAR_GRACE_MS);
  }

  private dropStale(win: Electron.BrowserWindow): void {
    const hold = this.holds.get(win);
    if (!hold || hold.stale.size === 0) return;
    for (const token of hold.stale) hold.holders.delete(token);
    hold.stale.clear();
    this.cancel(hold, "staleFallback");
    if (hold.holders.size === 0) this.clear(win);
  }

  private cancel(hold: WindowHold, which: "blurFallback" | "staleFallback"): void {
    if (hold[which] === undefined) return;
    this.timers.clear(hold[which]);
    hold[which] = undefined;
  }

  private clear(win: Electron.BrowserWindow): void {
    const hold = this.holds.get(win);
    if (!hold) return;
    this.cancel(hold, "blurFallback");
    this.cancel(hold, "staleFallback");
    this.holds.delete(win);
    if (!win.isDestroyed()) win.setContentProtection(false);
  }
}

export function handleSecretCapture(
  guard: SecretCaptureGuard,
  trusted: boolean,
  win: Electron.BrowserWindow | null,
  payload: unknown,
  platform: NodeJS.Platform,
): { applied: boolean } {
  if (!trusted) throw new Error("Untrusted IPC sender.");
  if (typeof payload !== "object" || payload === null) throw new Error("Invalid capture request.");
  const { active, token } = payload as { active?: unknown; token?: unknown };
  if (typeof active !== "boolean" || typeof token !== "string" || token.length < 1 || token.length > 128) throw new Error("Invalid capture request.");
  if (!win || win.isDestroyed()) throw new Error("Capture window unavailable.");
  if (active) guard.acquire(win, token);
  else guard.release(win, token);
  return { applied: platform !== "linux" };
}

