import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { it } from "node:test";
import { IPC_CHANNELS } from "./ipcChannels.ts";

it("keeps sandboxed preload channels and main handlers in sync", () => {
  const preload = readFileSync(new URL("./preload.cts", import.meta.url), "utf8");
  const main = readFileSync(new URL("./main.ts", import.meta.url), "utf8");
  const literals = new Set([...preload.matchAll(/["'](goat2:[a-z-]+)["']/gu)].map((match) => match[1]));
  const values = Object.values(IPC_CHANNELS);
  assert.equal(new Set(values).size, values.length);
  assert.deepEqual([...literals].sort(), [...values].sort());
  const used = new Set([...main.matchAll(/(?:ipcMain\.(?:on|handle)|(?:contents|win\.webContents)\.send)\(IPC_CHANNELS\.([A-Z_]+)/gu)].map((match) => match[1]));
  assert.deepEqual([...used].sort(), Object.keys(IPC_CHANNELS).sort());
  assert.doesNotMatch(main, /["']goat2:[a-z-]+["']/u);
});
