/** Which windows are minimized, and what the host was last told about the window of each tab. */
export class WindowStates {
  private readonly getWindow: (windowId: number) => Promise<chrome.windows.Window | null>;
  private readonly reported = new Map<number, boolean>();

  constructor(getWindow: (windowId: number) => Promise<chrome.windows.Window | null>) {
    this.getWindow = getWindow;
  }

  /** Undefined when the browser does not say. That is never the same as a window that is not minimized. */
  async isMinimized(windowId: number): Promise<boolean | undefined> {
    const state = (await this.getWindow(windowId).catch(() => null))?.state;
    return state === undefined ? undefined : state === "minimized";
  }

  isNews(tabId: number, minimized: boolean | undefined): boolean {
    return minimized !== undefined && this.reported.get(tabId) !== minimized;
  }

  noteReported(tabId: number, minimized: boolean | undefined): void {
    if (minimized !== undefined) this.reported.set(tabId, minimized);
  }

  /** The host also reads the state from listings and claims, so a report they contradict counts no more. */
  noteAnswered(tabId: number, minimized: boolean | undefined): void {
    if (this.isNews(tabId, minimized)) this.reported.delete(tabId);
  }

  forget(tabId: number): void {
    this.reported.delete(tabId);
  }
}
