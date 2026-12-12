/**
 * Reference-counted OS screen-capture protection for windows that show a revealed secret.
 *
 * The first reveal in a window turns BrowserWindow content protection on and the last release
 * turns it off. Protection is dropped only when the revealed value can no longer be on screen:
 * - the renderer masks the value (on hide, auto-hide, blur, visibility loss or unmount), waits
 *   until a frame without it has been presented, and then releases its hold;
 * - after a main-frame navigation or a renderer crash the old frame may stay painted, so the old
 *   document's holds are dropped only when the next document has loaded (or failed to load); a
 *   reveal in the new document keeps protection on;
 * - a closed window or destroyed web contents clear at once.
 * There is no timer: a renderer that stops responding while a secret is shown keeps its window
 * protected until it recovers, reloads or closes. Holders are per-reveal tokens, so a release from
 * an old document never ends a later reveal.
 */

interface WindowHold {
  readonly holders: Set<string>;
  readonly stale: Set<string>;
}

export class SecretCaptureGuard {
  private readonly holds = new WeakMap<Electron.BrowserWindow, WindowHold>();
  private readonly tracked = new WeakSet<Electron.BrowserWindow>();
  private nextId = 0;

  /**
   * Wires a window's own cleanup (closed, destroyed contents, navigation, crash) before its page can reveal anything.
   * Every app window has its own holds: a reveal in a thread popout protects that popout, never the main window.
   */
  register(win: Electron.BrowserWindow): void {
    if (!win.isDestroyed()) this.track(win);
  }

  /** Whether a reveal in the window holds its content protection on now. */
  isProtected(win: Electron.BrowserWindow): boolean {
    return (this.holds.get(win)?.holders.size ?? 0) > 0;
  }

  acquire(win: Electron.BrowserWindow, token = `local-${this.nextId++}`): void {
    if (win.isDestroyed()) return;
    this.track(win);
    let hold = this.holds.get(win);
    if (!hold) {
      hold = { holders: new Set(), stale: new Set() };
      this.holds.set(win, hold);
    }
    if (hold.holders.has(token)) return;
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
    const now = () => this.clear(win);
    const markStale = () => this.markStale(win);
    const dropStale = () => this.dropStale(win);
    win.on("closed", now);
    win.webContents.on("destroyed", now);
    win.webContents.on("render-process-gone", markStale);
    win.webContents.on("did-navigate", markStale);
    win.webContents.on("did-finish-load", dropStale);
    win.webContents.on("did-fail-load", (_event, _code, _description, _url, isMainFrame) => {
      if (isMainFrame) dropStale();
    });
  }

  /** The current document's holds outlive it: drop them once the next document has loaded. */
  private markStale(win: Electron.BrowserWindow): void {
    const hold = this.holds.get(win);
    if (!hold) return;
    for (const token of hold.holders) hold.stale.add(token);
  }

  private dropStale(win: Electron.BrowserWindow): void {
    const hold = this.holds.get(win);
    if (!hold || hold.stale.size === 0) return;
    for (const token of hold.stale) hold.holders.delete(token);
    hold.stale.clear();
    if (hold.holders.size === 0) this.clear(win);
  }

  private clear(win: Electron.BrowserWindow): void {
    if (!this.holds.has(win)) return;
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

