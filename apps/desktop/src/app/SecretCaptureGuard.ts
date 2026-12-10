export class SecretCaptureGuard {
  private readonly counts = new WeakMap<Electron.BrowserWindow, Set<string>>();
  private readonly tracked = new WeakSet<Electron.BrowserWindow>();
  private nextId = 0;

  acquire(win: Electron.BrowserWindow, token = `local-${this.nextId++}`): void {
    if (win.isDestroyed()) return;
    if (!this.tracked.has(win)) {
      this.tracked.add(win);
      const clear = () => this.clear(win);
      win.on("blur", clear);
      win.on("hide", clear);
      win.on("minimize", clear);
      win.on("close", clear);
      win.on("closed", clear);
      win.webContents.on("render-process-gone", clear);
      win.webContents.on("destroyed", clear);
      win.webContents.on("did-navigate", clear);
      win.webContents.on("did-start-navigation", (_event, _url, inPlace, isMainFrame) => {
        if (isMainFrame && !inPlace) clear();
      });
    }
    const holders = this.counts.get(win) ?? new Set<string>();
    if (holders.has(token)) return;
    if (holders.size === 0) win.setContentProtection(true);
    holders.add(token);
    this.counts.set(win, holders);
  }

  release(win: Electron.BrowserWindow, token?: string): void {
    const holders = this.counts.get(win);
    if (!holders) return;
    const key = token ?? holders.values().next().value;
    if (key === undefined || !holders.delete(key)) return;
    if (holders.size === 0) this.clear(win);
  }

  private clear(win: Electron.BrowserWindow): void {
    if (!this.counts.has(win)) return;
    this.counts.delete(win);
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
