import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { it } from "node:test";
import { IPC_CHANNELS } from "./ipcChannels.ts";
import { LOGIN_OFFER_CHANNELS } from "./preview/loginOfferIpc.ts";

const read = (path: string): string => readFileSync(new URL(path, import.meta.url), "utf8");

// Everything bundled into a preload. The bench probe is one of them, main's bench side sends its command channel.
const PRELOADS = [
  "./preload.cts", "./mac-permission-preload.cts", "./security/docViewerPreload.ts", "./cua/autoStagePreload.ts",
  "./updates/readySnoozePreload.ts", "./window/panelZoomPreload.ts", "./window/savedDownloadsPreload.ts", "./bench/benchProbe.ts",
  "./preview/loginOfferPreload.ts",
];
// Where main handles or sends each channel, and how. Settings, permission-guide and retired Mini-HUD handlers live in the
// settings bridge main.ts registers. Every app window's hooks send the trackpad scroll end.
const MAIN_CALL = /(?:ipcMain\.(?:on|handle)|(?:contents|win\.webContents)\.send)\(IPC_CHANNELS\.([A-Z_]+)/gu;
const HANDLE_OR_TARGET = /(?:ipcMain\.handle|target\.send)\(\s*IPC_CHANNELS\.([A-Z_]+)/gu;
const MAIN_SOURCES: ReadonlyArray<readonly [path: string, use: RegExp, mayHoldLiterals?: true]> = [
  ["./main.ts", MAIN_CALL],
  ["./mainIpcHandlers.ts", MAIN_CALL, true],
  ["./mainSettingsBridge.ts", /ipcMain\.handle\(IPC_CHANNELS\.([A-Z_]+)/gu],
  ["./window/appWindowLifecycle.ts", /contents\.send\(IPC_CHANNELS\.([A-Z_]+)/gu, true],
  ["./window/savedDownloads.ts", /contents\.send\(IPC_CHANNELS\.([A-Z_]+)/gu, true],
  ["./bench/mainBench.ts", /win\.webContents\.send\(IPC_CHANNELS\.([A-Z_]+)/gu],
  ["./updates/DesktopUpdaterIpc.ts", HANDLE_OR_TARGET],
  ["./snapShot/ipc.ts", HANDLE_OR_TARGET],
  ["./passkeys/DesktopPasskeyIpc.ts", HANDLE_OR_TARGET],
  ["./notifications/desktopNotificationIpc.ts", /(?:ipc\.(?:on|handle)|\.send)\(\s*IPC_CHANNELS\.([A-Z_]+)/gu],
  ["./rpc/mainMessagePortRpc.ts", /\.postMessage\(\s*IPC_CHANNELS\.([A-Z_]+)/gu],
  ["./security/docViewerIsolation.ts", /(?:ipcMain\.handle|owner\.send)\(\s*IPC_CHANNELS\.([A-Z_]+)/gu],
  ["./preview/loginOfferIpc.ts", /(?:ipcMain\.handle|contents\.send)\(LOGIN_OFFER_CHANNELS\.([A-Z_]+)/gu, true],
  ["./permissions/MacPermissionHelper.ts", /IPC_CHANNELS\.(MAC_PERMISSION_HELPER)/gu, true],
];

it("keeps sandboxed preload channels and main handlers in sync", () => {
  const literals = new Set(PRELOADS.flatMap((path) => [...read(path).matchAll(/["'](goat2:[a-z-]+)["']/gu)].map((match) => match[1])));
  const channels = { ...IPC_CHANNELS, ...LOGIN_OFFER_CHANNELS };
  const values = Object.values(channels);
  assert.equal(new Set(values).size, values.length);
  assert.deepEqual([...literals].sort(), [...values].sort());
  const used = new Set(MAIN_SOURCES.flatMap(([path, use]) => [...read(path).matchAll(use)].map((match) => match[1])));
  assert.deepEqual([...used].sort(), Object.keys(channels).sort());
  for (const [path, , mayHoldLiterals] of MAIN_SOURCES) {
    if (!mayHoldLiterals) assert.doesNotMatch(read(path), /["']goat2:[a-z-]+["']/u, path);
  }
  assert.equal(read("./preview/loginOfferIpc.ts").match(/["']goat2:[a-z-]+["']/gu)?.length, Object.keys(LOGIN_OFFER_CHANNELS).length);
  // The Mini-HUD is retired: the preload's legacy enable getter/setter always answer false.
  const settingsIpc = read("./mainSettingsBridge.ts");
  assert.match(settingsIpc, /CUA_MINI_HUD_GET_ENABLED,\s*\(\)\s*=>\s*false/u);
  assert.match(settingsIpc, /CUA_MINI_HUD_SET_ENABLED,\s*\(\)\s*=>\s*false/u);
  assert.match(read("./main.ts"), /registerDesktopSettingsIpc\(/u);
});
