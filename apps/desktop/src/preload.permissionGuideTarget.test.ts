// Verifies preload.cts forwards an explicit "this app" permission guide target ({ self: true }) to main,
// so callers whose TCC grantee is GOAT 2 itself (SnapShot runs screencapture) never get the helper app.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { it } from "node:test";
import { runInNewContext } from "node:vm";
import { preloadRequire } from "./testing/preloadRequire.ts";

function loadPreload(invoked: Array<ReadonlyArray<unknown>>) {
  const exposed: Record<string, unknown> = {};
  const ipcRenderer = {
    sendSync: () => ({ wsUrl: null, token: null, build: { commit: "a", branch: "b", builtAt: null, dirty: false } }),
    send: () => undefined,
    invoke: (...args: ReadonlyArray<unknown>) => {
      invoked.push(args);
      return Promise.resolve(true);
    },
    on: () => undefined,
    removeListener: () => undefined,
  };
  const source = readFileSync(new URL("./preload.cts", import.meta.url), "utf8");
  runInNewContext(stripTypeScriptTypes(source, { mode: "strip" }), {
    require: preloadRequire(() => ({
      ipcRenderer,
      contextBridge: { exposeInMainWorld: (name: string, value: unknown) => { exposed[name] = value; } },
      webUtils: {},
    })),
    process,
    Date,
  });
  return exposed["goat2Desktop"] as {
    readonly openPermissionGuide: (pane: string, target?: unknown) => Promise<boolean>;
    readonly openSystemSettings: (pane: string, target?: unknown) => Promise<boolean>;
  };
}

it("forwards a self permission guide target and rejects it mixed with a bundle path", async () => {
  const invoked: Array<ReadonlyArray<unknown>> = [];
  const desktop = loadPreload(invoked);

  assert.equal(await desktop.openPermissionGuide("screen-recording", { self: true }), true);
  assert.equal(await desktop.openSystemSettings("accessibility", { self: true }), true);
  // The preload runs in its own vm realm: compare plain JSON, not prototypes.
  assert.deepEqual(JSON.parse(JSON.stringify(invoked)), [
    ["goat2:open-permission-guide", "screen-recording", { self: true }],
    ["goat2:open-system-settings", "accessibility", { self: true }],
  ]);

  assert.equal(await desktop.openPermissionGuide("screen-recording", { self: true, bundlePath: "/Applications/X.app" }), false);
  assert.equal(await desktop.openPermissionGuide("screen-recording", { self: false }), false);
  assert.equal(invoked.length, 2);
});
