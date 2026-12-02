import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { it } from "node:test";
import { IPC_CHANNELS } from "./ipcChannels.ts";

it("keeps sandboxed preload channels and main handlers in sync", () => {
  const preload = readFileSync(new URL("./preload.cts", import.meta.url), "utf8");
  const helperPreload = readFileSync(new URL("./mac-permission-preload.cts", import.meta.url), "utf8");
  const hudPreload = readFileSync(new URL("./cua-mini-hud-preload.cts", import.meta.url), "utf8");
  const helper = readFileSync(new URL("./permissions/MacPermissionHelper.ts", import.meta.url), "utf8");
  const miniHud = readFileSync(new URL("./cua/ComputerUseMiniHud.ts", import.meta.url), "utf8");
  const updaterIpc = readFileSync(new URL("./updates/DesktopUpdaterIpc.ts", import.meta.url), "utf8");
  const snapshotIpc = readFileSync(new URL("./snapShot/ipc.ts", import.meta.url), "utf8");
  const passkeyIpc = readFileSync(new URL("./passkeys/DesktopPasskeyIpc.ts", import.meta.url), "utf8");
  const main = readFileSync(new URL("./main.ts", import.meta.url), "utf8");
  const literals = new Set([...preload.matchAll(/["'](goat2:[a-z-]+)["']/gu)].map((match) => match[1]));
  for (const match of helperPreload.matchAll(/["'](goat2:[a-z-]+)["']/gu)) literals.add(match[1]);
  for (const match of hudPreload.matchAll(/["'](goat2:[a-z-]+)["']/gu)) literals.add(match[1]);
  const values = Object.values(IPC_CHANNELS);
  assert.equal(new Set(values).size, values.length);
  assert.deepEqual([...literals].sort(), [...values].sort());
  const used = new Set([...main.matchAll(/(?:ipcMain\.(?:on|handle)|(?:contents|win\.webContents)\.send)\(IPC_CHANNELS\.([A-Z_]+)/gu)].map((match) => match[1]));
  for (const match of updaterIpc.matchAll(/(?:ipcMain\.handle|target\.send)\(\s*IPC_CHANNELS\.([A-Z_]+)/gu)) {
    if (match[1]) used.add(match[1]);
  }
  for (const match of snapshotIpc.matchAll(/(?:ipcMain\.handle|target\.send)\(\s*IPC_CHANNELS\.([A-Z_]+)/gu)) {
    if (match[1]) used.add(match[1]);
  }
  for (const match of passkeyIpc.matchAll(/(?:ipcMain\.handle|target\.send)\(\s*IPC_CHANNELS\.([A-Z_]+)/gu)) {
    if (match[1]) used.add(match[1]);
  }
  assert.match(helper, /IPC_CHANNELS\.MAC_PERMISSION_HELPER/u);
  used.add("MAC_PERMISSION_HELPER");
  assert.match(miniHud, /IPC_CHANNELS\.CUA_MINI_HUD_STATE/u);
  assert.match(miniHud, /IPC_CHANNELS\.CUA_MINI_HUD_ACTION/u);
  used.add("CUA_MINI_HUD_STATE");
  used.add("CUA_MINI_HUD_ACTION");
  assert.deepEqual([...used].sort(), Object.keys(IPC_CHANNELS).sort());
  assert.doesNotMatch(main, /["']goat2:[a-z-]+["']/u);
  assert.doesNotMatch(miniHud, /["']goat2:[a-z-]+["']/u);
  assert.doesNotMatch(updaterIpc, /["']goat2:[a-z-]+["']/u);
  assert.doesNotMatch(snapshotIpc, /["']goat2:[a-z-]+["']/u);
  assert.doesNotMatch(passkeyIpc, /["']goat2:[a-z-]+["']/u);
});
