// Runs the real main.ts under node, without an Electron binary (mainStartupDataDir.test.ts): node --import this file, then
// main.ts. This file is also the "electron" module main.ts gets. It does what matters to a startup that cannot use its
// data folder: Chromium makes userData once the app is ready, a crashing GPU process is reported to main.ts, and the
// dialog and the exit code are written to stdout as one JSON line.
import { EventEmitter } from "node:events";
import { mkdirSync, writeSync } from "node:fs";
import { registerHooks } from "node:module";
import { join } from "node:path";

registerHooks({
  resolve: (specifier, context, next) => (specifier === "electron" ? { url: import.meta.url, shortCircuit: true } : next(specifier, context)),
});

/** Every Electron object this startup only registers with: any property, call or construction answers itself. */
const inert = new Proxy(function () {}, {
  get: (_target, key) => (key === "then" || typeof key === "symbol" ? undefined : inert),
  apply: () => inert,
  construct: () => inert,
});

const dialogs = [];
const copied = [];
const events = new EventEmitter();
const home = process.env.HOME ?? "";
const paths = { userData: join(home, "default-user-data") };
const finish = (code, lock = false) => {
  writeSync(1, JSON.stringify({ code, lock, dialogs, copied, userData: paths.userData }) + "\n");
  process.exit(code);
};
const ready = new Promise((resolve) => {
  setTimeout(() => {
    try {
      mkdirSync(paths.userData, { recursive: true });
    } catch {
      // Chromium goes on without a profile folder.
    }
    events.emit("child-process-gone", {}, { type: "GPU", reason: "crashed" });
    resolve();
  }, 50);
});

export const app = Object.assign(events, {
  isPackaged: false,
  commandLine: { hasSwitch: () => false, getSwitchValue: () => "", appendSwitch() {} },
  getAppPath: () => process.cwd(),
  getVersion: () => "0.0.0",
  getPath: (name) => paths[name] ?? join(home, name),
  setPath: (name, path) => void (paths[name] = path),
  setName() {},
  setAppUserModelId() {},
  setToastActivatorCLSID() {},
  setAboutPanelOptions() {},
  disableHardwareAcceleration() {},
  isReady: () => false,
  whenReady: () => ready,
  // A normal startup gets this far; the test needs no window.
  requestSingleInstanceLock: () => finish(0, true),
  quit() {},
  exit: (code = 0) => finish(code),
});
export const dialog = {
  // Answers with the second button, Copy Details.
  showMessageBoxSync: (options) => (dialogs.push(options), 1),
};
export const clipboard = { writeText: async (text) => void copied.push(text) };
export {
  inert as BrowserWindow, inert as ClipboardItem, inert as crashReporter, inert as globalShortcut, inert as ipcMain, inert as Menu,
  inert as MessageChannelMain, inert as nativeImage, inert as nativeTheme, inert as net, inert as Notification, inert as powerMonitor,
  inert as powerSaveBlocker, inert as protocol, inert as screen, inert as session, inert as shell, inert as systemPreferences, inert as Tray,
  inert as webContents,
};
