// Electron's side of the Chromium sandbox state: this run's monitor (chromiumSandbox.ts) and, only when the app runs without
// a sandbox, the gate that asks before external pages open (preview/unsandboxedPageGate.ts).
import { dirname, join } from "node:path";
import { app, type BrowserWindow, dialog, webContents } from "electron";
import { desktopText } from "../i18n/desktopText.ts";
import { createUnsandboxedPageGate, type UnsandboxedPageGate } from "../preview/unsandboxedPageGate.ts";
import { createChromiumSandboxMonitor, type ChromiumSandboxMonitor } from "./chromiumSandbox.ts";

let monitor: ChromiumSandboxMonitor | undefined;

/** One per run; null off Linux, where no launcher turns the sandbox off. */
export function chromiumSandbox(log: (line: string) => void): ChromiumSandboxMonitor | null {
  if (process.platform !== "linux") return null;
  return (monitor ??= createChromiumSandboxMonitor({
    // Chromium's own parsed switches, which the launcher's flag and ELECTRON_DISABLE_SANDBOX both reach.
    noSandboxSwitch: app.commandLine.hasSwitch("no-sandbox"),
    helperPath: join(dirname(process.execPath), "chrome-sandbox"),
    stateFile: join(app.getPath("userData"), "chromium-sandbox.json"),
    appVersion: app.getVersion(),
    log,
  }));
}

const AGENT_NOTICE = {
  waiting:
    "[GOAT] An external page in this tab is waiting for the person: GOAT runs without Chromium's sandbox, and a dialog on this computer asks whether external pages may open.",
  refused:
    "[GOAT] An external page in this tab was not opened: GOAT runs without Chromium's sandbox and the person did not allow external pages. Settings > Security & System shows how to turn the sandbox on.",
} as const;

export function createChromiumSandboxPageGate(deps: {
  readonly log: (line: string) => void;
  readonly mainWindow: () => BrowserWindow | undefined;
  readonly notice: (webContentsId: number, message: string) => void;
}): UnsandboxedPageGate | null {
  const current = chromiumSandbox(deps.log);
  if (current === null || current.sandboxed) return null;
  return createUnsandboxedPageGate({
    monitor: current,
    confirm: async () => {
      const options: Electron.MessageBoxOptions = {
        type: "warning",
        buttons: [desktopText("sandbox.openPages"), desktopText("cancel")],
        defaultId: 1,
        cancelId: 1,
        noLink: true,
        message: desktopText("sandbox.question"),
        detail: desktopText("sandbox.questionDetail"),
      };
      const parent = deps.mainWindow();
      const shown = parent && !parent.isDestroyed() && parent.isVisible();
      return (await (shown ? dialog.showMessageBox(parent, options) : dialog.showMessageBox(options))).response === 0;
    },
    guest: (webContentsId) => webContents.fromId(webContentsId) as ReturnType<Parameters<typeof createUnsandboxedPageGate>[0]["guest"]>,
    notice: (webContentsId, state) => deps.notice(webContentsId, AGENT_NOTICE[state]),
    log: deps.log,
  });
}
