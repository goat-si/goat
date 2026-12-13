import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { it } from "node:test";
import { runInNewContext } from "node:vm";
import { preloadRequire } from "./testing/preloadRequire.ts";

it("exposes goat2Desktop.openExternal on preload and invokes goat2:open-external", async () => {
  const invoked: Array<{ readonly channel: string; readonly arg: unknown }> = [];
  const exposed: Record<string, unknown> = {};
  const ipcRenderer = {
    sendSync: () => ({ wsUrl: null, token: null, build: null }),
    send: () => undefined,
    invoke: (channel: string, arg: unknown) => {
      invoked.push({ channel, arg });
      return Promise.resolve(true);
    },
    on: () => undefined,
    removeListener: () => undefined,
  };
  const source = readFileSync(new URL("./preload.cts", import.meta.url), "utf8");
  runInNewContext(stripTypeScriptTypes(source, { mode: "strip" }), {
    require: preloadRequire(() => ({
      ipcRenderer,
      contextBridge: {
        exposeInMainWorld: (name: string, value: unknown) => {
          exposed[name] = value;
        },
      },
      webUtils: {},
    })),
    process,
    Date,
  });

  const desktop = exposed["goat2Desktop"] as {
    readonly openExternal: (url: string) => Promise<boolean>;
  };
  assert.equal(typeof desktop.openExternal, "function");
  const result = await desktop.openExternal("https://auth.trygoat.ai/device?code=8HZE-9X0V");
  assert.equal(result, true);
  assert.deepEqual(invoked, [
    { channel: "goat2:open-external", arg: "https://auth.trygoat.ai/device?code=8HZE-9X0V" },
  ]);
});
