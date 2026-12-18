// App-mode window popup fallback:
// In normal browser windows (`type === "normal"`), uses `chrome.sidePanel.open` when available.
// In `type !== "normal"` app-mode windows (or when sidePanel is unsupported/fails), falls back
// cleanly to a single de-duplicated popup window.

export const FALLBACK_POPUP_WIDTH = 380;
export const FALLBACK_POPUP_HEIGHT = 560;

export type PanelOpenResult =
  | { readonly mode: "side_panel"; readonly windowId: number }
  | { readonly mode: "popup_created"; readonly windowId: number }
  | { readonly mode: "popup_reused"; readonly windowId: number };

export interface PanelFallbackChromeApi {
  readonly getWindow: (windowId: number) => Promise<chrome.windows.Window | null>;
  readonly createWindow: (createData: chrome.windows.CreateData) => Promise<chrome.windows.Window>;
  readonly updateWindow: (
    windowId: number,
    updateInfo: chrome.windows.UpdateInfo,
  ) => Promise<chrome.windows.Window>;
  readonly openSidePanel?: (options: { readonly windowId: number }) => Promise<void>;
  readonly getPopupUrl: () => string;
}

export class AppModePopupFallbackManager {
  private readonly api: PanelFallbackChromeApi;
  private popupWindowId: number | null = null;
  private popupOpenInFlight: Promise<PanelOpenResult> | null = null;

  constructor(api: PanelFallbackChromeApi) {
    this.api = api;
  }

  getFallbackPopupWindowId(): number | null {
    return this.popupWindowId;
  }

  handleWindowRemoved(windowId: number): void {
    if (this.popupWindowId === windowId) {
      this.popupWindowId = null;
    }
  }

  /**
   * Open the extension panel for `windowId`.
   * Uses `sidePanel.open` ONLY when `win.type === "normal"` and `sidePanel.open` is supported;
   * otherwise opens or reuses a single de-duplicated popup window.
   */
  async openForWindow(windowId: number): Promise<PanelOpenResult> {
    const win = await this.api.getWindow(windowId).catch(() => null);
    if (win !== null && win.type === "normal" && typeof this.api.openSidePanel === "function") {
      try {
        await this.api.openSidePanel({ windowId });
        return { mode: "side_panel", windowId };
      } catch {
        // Fall through to single de-duplicated popup fallback if sidePanel rejects.
      }
    }
    return this.openOrReuseFallbackPopup();
  }

  private openOrReuseFallbackPopup(): Promise<PanelOpenResult> {
    if (this.popupOpenInFlight !== null) {
      return this.popupOpenInFlight;
    }
    const task = this.openOrReuseFallbackPopupInternal().finally(() => {
      if (this.popupOpenInFlight === task) {
        this.popupOpenInFlight = null;
      }
    });
    this.popupOpenInFlight = task;
    return task;
  }

  private async openOrReuseFallbackPopupInternal(): Promise<PanelOpenResult> {
    if (this.popupWindowId !== null) {
      const existingId = this.popupWindowId;
      const existing = await this.api.getWindow(existingId).catch(() => null);
      if (existing !== null && existing.id !== undefined) {
        try {
          await this.api.updateWindow(existing.id, { focused: true });
          return { mode: "popup_reused", windowId: existing.id };
        } catch {
          this.popupWindowId = null;
        }
      } else {
        this.popupWindowId = null;
      }
    }

    const created = await this.api.createWindow({
      url: this.api.getPopupUrl(),
      type: "popup",
      width: FALLBACK_POPUP_WIDTH,
      height: FALLBACK_POPUP_HEIGHT,
      focused: true,
    });
    const createdId = created.id ?? -1;
    if (createdId >= 0) {
      this.popupWindowId = createdId;
    }
    return { mode: "popup_created", windowId: createdId };
  }
}
