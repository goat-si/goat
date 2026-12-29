// Electron's prompt() throws. Only managed guests and popups get a synchronous answer on their own IPC channel.
import type { ContextBridge, IpcRenderer } from "electron";

// Inlined: a sandboxed preload requires only electron. guestPreload.test.ts checks it against GuestProtocol.ts.
const PREVIEW_SYNC_PROMPT_CHANNEL = "preview:sync-prompt";

// Define prompt on Window.prototype so pages can override it. Convert arguments in the page's world.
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
