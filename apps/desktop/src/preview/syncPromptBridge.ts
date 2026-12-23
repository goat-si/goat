// window.prompt() for the pages of the built-in browser, shared by the guest and popup preloads (bundled into each).
// Electron replaces prompt() with a function that throws; this one asks the main process over one synchronous IPC message
// (BrowserJavaScriptDialogs.ts answers it on the page's own ipc, so only a page the browser manages gets an answer).
import type { ContextBridge, IpcRenderer } from "electron";

// Inlined: a sandboxed preload requires only electron. guestPreload.test.ts checks it against GuestProtocol.ts.
const PREVIEW_SYNC_PROMPT_CHANNEL = "preview:sync-prompt";

/**
 * Puts prompt() on Window.prototype, so the window gains no property of its own a page cannot replace, with the
 * native function's name, length (0) and attributes. The arguments become strings in the page's world, as Web IDL does.
 */
export function installSyncPromptBridge(electron: {
  readonly contextBridge: Pick<ContextBridge, "executeInMainWorld">;
  readonly ipcRenderer: Pick<IpcRenderer, "sendSync">;
}): void {
  const ask = (message: string, defaultPromptText: string): string | null => {
    const answer: unknown = electron.ipcRenderer.sendSync(PREVIEW_SYNC_PROMPT_CHANNEL, { message, defaultPromptText });
    return typeof answer === "string" ? answer : null;
  };
  electron.contextBridge.executeInMainWorld({
    // Runs from its own source text in the page: it must not name anything outside itself. bind() keeps that text from
    // the page.
    func: (askPrompt: (message: string, defaultPromptText: string) => string | null) => {
      Reflect.deleteProperty(window, "prompt");
      Object.defineProperty(Window.prototype, "prompt", {
        value: Object.defineProperties(
          (function (message?: unknown, defaultText?: unknown) {
            return askPrompt(message === undefined ? "" : `${message as string}`, defaultText === undefined ? "" : `${defaultText as string}`);
          }).bind(undefined),
          { name: { value: "prompt", configurable: true }, length: { value: 0, configurable: true } },
        ),
        writable: true,
        enumerable: true,
        configurable: true,
      });
    },
    args: [ask],
  });
}
