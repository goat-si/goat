// A stalled renderer can leave a secret visible indefinitely. Wait for a masked frame before
// releasing a hold. Per-reveal tokens keep stale releases from ending a new reveal.

interface WindowHold {
  readonly holders: Set<string>;
  readonly stale: Set<string>;
}

export class SecretCaptureGuard {
  private readonly holds = new WeakMap<Electron.BrowserWindow, WindowHold>();
  private readonly tracked = new WeakSet<Electron.BrowserWindow>();
  private nextId = 0;

  // Register each window before its page can reveal a secret.
  register(win: Electron.BrowserWindow): void {
    if (!win.isDestroyed()) this.track(win);
  }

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

  // A crash or navigation can leave the old frame visible until the next load succeeds or fails.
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

