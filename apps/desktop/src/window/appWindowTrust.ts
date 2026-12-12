// Which renderer IPC main trusts (P5-N; preview/ipc.ts:279-301 keeps the same rule for the browser bridge): only the
// current top frame of a live app window, on the app's own origin. App windows are the main window and, since P15, the
// thread popouts (window/threadPopoutWindow.ts); any other window (a permission guide, a devtools page) is refused.
export interface TrustedSenderEvent {
  readonly sender: Electron.WebContents;
  readonly senderFrame: Electron.WebFrameMain | null;
}

export function createTrustedInvoke(deps: {
  readonly windowOf: (contents: Electron.WebContents) => Electron.BrowserWindow | null;
  readonly isAppWindow: (win: Electron.BrowserWindow) => boolean;
  readonly isAppUrl: (url: string | undefined) => boolean;
}): (event: TrustedSenderEvent) => boolean {
  return (event) => {
    try {
      const sender = event.sender;
      if (sender.isDestroyed()) return false;
      const win = deps.windowOf(sender);
      if (win === null || win.isDestroyed() || !deps.isAppWindow(win) || win.webContents !== sender) return false;
      const frame = event.senderFrame;
      return frame !== null && frame === sender.mainFrame && deps.isAppUrl(frame.url);
    } catch {
      return false;
    }
  };
}
