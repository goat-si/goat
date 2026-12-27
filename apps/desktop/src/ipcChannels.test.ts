import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { it } from "node:test";
import { IPC_CHANNELS } from "./ipcChannels.ts";

it("keeps sandboxed preload channels and main handlers in sync", () => {
  const preload = readFileSync(new URL("./preload.cts", import.meta.url), "utf8");
  // The bench probe is preload code (bundled into preload.cjs) and main's bench side sends its command channel.
  const benchProbe = readFileSync(new URL("./bench/benchProbe.ts", import.meta.url), "utf8");
  const mainBench = readFileSync(new URL("./bench/mainBench.ts", import.meta.url), "utf8");
  const helperPreload = readFileSync(new URL("./mac-permission-preload.cts", import.meta.url), "utf8");
  const helper = readFileSync(new URL("./permissions/MacPermissionHelper.ts", import.meta.url), "utf8");
  const updaterIpc = readFileSync(new URL("./updates/DesktopUpdaterIpc.ts", import.meta.url), "utf8");
  const snapshotIpc = readFileSync(new URL("./snapShot/ipc.ts", import.meta.url), "utf8");
  const passkeyIpc = readFileSync(new URL("./passkeys/DesktopPasskeyIpc.ts", import.meta.url), "utf8");
  const notificationIpc = readFileSync(new URL("./notifications/desktopNotificationIpc.ts", import.meta.url), "utf8");
  const rpcIpc = readFileSync(new URL("./rpc/mainMessagePortRpc.ts", import.meta.url), "utf8");
  const docViewerIpc = readFileSync(new URL("./security/docViewerIsolation.ts", import.meta.url), "utf8");
  const main = readFileSync(new URL("./main.ts", import.meta.url), "utf8");
  const mainIpc = readFileSync(new URL("./mainIpcHandlers.ts", import.meta.url), "utf8");
  // Settings, permission-guide and retired Mini-HUD handlers live in the settings bridge main.ts registers.
  const settingsIpc = readFileSync(new URL("./mainSettingsBridge.ts", import.meta.url), "utf8");
  // Every app window's hooks (the main window's and each thread popout's) send the trackpad scroll end.
  const appWindowLifecycle = readFileSync(new URL("./window/appWindowLifecycle.ts", import.meta.url), "utf8");
  const savedDownloads = readFileSync(new URL("./window/savedDownloads.ts", import.meta.url), "utf8");
  const literals = new Set([...preload.matchAll(/["'](goat2:[a-z-]+)["']/gu)].map((match) => match[1]));
  for (const match of helperPreload.matchAll(/["'](goat2:[a-z-]+)["']/gu)) literals.add(match[1]);
  for (const bundled of ["./security/docViewerPreload.ts", "./cua/autoStagePreload.ts", "./updates/readySnoozePreload.ts", "./window/panelZoomPreload.ts", "./window/savedDownloadsPreload.ts"]) {
    const source = readFileSync(new URL(bundled, import.meta.url), "utf8");
    for (const match of source.matchAll(/["'](goat2:[a-z-]+)["']/gu)) literals.add(match[1]);
  }
  for (const match of benchProbe.matchAll(/["'](goat2:[a-z-]+)["']/gu)) literals.add(match[1]);
  const values = Object.values(IPC_CHANNELS);
  assert.equal(new Set(values).size, values.length);
  assert.deepEqual([...literals].sort(), [...values].sort());
  const used = new Set([...main.matchAll(/(?:ipcMain\.(?:on|handle)|(?:contents|win\.webContents)\.send)\(IPC_CHANNELS\.([A-Z_]+)/gu)].map((match) => match[1]));
  for (const match of mainIpc.matchAll(/(?:ipcMain\.(?:on|handle)|(?:contents|win\.webContents)\.send)\(IPC_CHANNELS\.([A-Z_]+)/gu)) {
    if (match[1]) used.add(match[1]);
  }
  for (const match of settingsIpc.matchAll(/ipcMain\.handle\(IPC_CHANNELS\.([A-Z_]+)/gu)) {
    if (match[1]) used.add(match[1]);
  }
  for (const match of appWindowLifecycle.matchAll(/contents\.send\(IPC_CHANNELS\.([A-Z_]+)/gu)) {
    if (match[1]) used.add(match[1]);
  }
  for (const match of savedDownloads.matchAll(/contents\.send\(IPC_CHANNELS\.([A-Z_]+)/gu)) {
    if (match[1]) used.add(match[1]);
  }
  for (const match of mainBench.matchAll(/win\.webContents\.send\(IPC_CHANNELS\.([A-Z_]+)/gu)) {
    if (match[1]) used.add(match[1]);
  }
  for (const match of updaterIpc.matchAll(/(?:ipcMain\.handle|target\.send)\(\s*IPC_CHANNELS\.([A-Z_]+)/gu)) {
    if (match[1]) used.add(match[1]);
  }
  for (const match of snapshotIpc.matchAll(/(?:ipcMain\.handle|target\.send)\(\s*IPC_CHANNELS\.([A-Z_]+)/gu)) {
    if (match[1]) used.add(match[1]);
  }
  for (const match of passkeyIpc.matchAll(/(?:ipcMain\.handle|target\.send)\(\s*IPC_CHANNELS\.([A-Z_]+)/gu)) {
    if (match[1]) used.add(match[1]);
  }
  for (const match of notificationIpc.matchAll(/(?:ipc\.(?:on|handle)|\.send)\(\s*IPC_CHANNELS\.([A-Z_]+)/gu)) {
    if (match[1]) used.add(match[1]);
  }
  for (const match of rpcIpc.matchAll(/\.postMessage\(\s*IPC_CHANNELS\.([A-Z_]+)/gu)) {
    if (match[1]) used.add(match[1]);
  }
  for (const match of docViewerIpc.matchAll(/(?:ipcMain\.handle|owner\.send)\(\s*IPC_CHANNELS\.([A-Z_]+)/gu)) {
    if (match[1]) used.add(match[1]);
  }
  assert.match(helper, /IPC_CHANNELS\.MAC_PERMISSION_HELPER/u);
  used.add("MAC_PERMISSION_HELPER");
  assert.deepEqual([...used].sort(), Object.keys(IPC_CHANNELS).sort());
  // The Mini-HUD is retired: the preload's legacy enable getter/setter always answer false.
  assert.match(settingsIpc, /CUA_MINI_HUD_GET_ENABLED,\s*\(\)\s*=>\s*false/u);
  assert.match(settingsIpc, /CUA_MINI_HUD_SET_ENABLED,\s*\(\)\s*=>\s*false/u);
  assert.match(main, /registerDesktopSettingsIpc\(/u);
  assert.doesNotMatch(main, /["']goat2:[a-z-]+["']/u);
  assert.doesNotMatch(settingsIpc, /["']goat2:[a-z-]+["']/u);
  assert.doesNotMatch(mainBench, /["']goat2:[a-z-]+["']/u);
  assert.doesNotMatch(updaterIpc, /["']goat2:[a-z-]+["']/u);
  assert.doesNotMatch(snapshotIpc, /["']goat2:[a-z-]+["']/u);
  assert.doesNotMatch(passkeyIpc, /["']goat2:[a-z-]+["']/u);
  assert.doesNotMatch(notificationIpc, /["']goat2:[a-z-]+["']/u);
  assert.doesNotMatch(rpcIpc, /["']goat2:[a-z-]+["']/u);
  assert.doesNotMatch(docViewerIpc, /["']goat2:[a-z-]+["']/u);
});
