// Verifies preload.cts refcounts preview.permissions.onRequest subscriptions and signals
// desktop:preview-permission-dock-ready active=true on first listener and active=false when the last leaves.
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { it } from "node:test";
import { runInNewContext } from "node:vm";
import { preloadRequire } from "./testing/preloadRequire.ts";

it("announces permission dock readiness only while at least one onRequest listener is attached", () => {
  const sent: Array<{ readonly channel: string; readonly active: unknown }> = [];
  const exposed: Record<string, unknown> = {};
  const ipcRenderer = {
    sendSync: () => ({ wsUrl: null, token: null, build: { commit: "a", branch: "b", builtAt: null, dirty: false } }),
    send: (channel: string, payload: unknown) => {
      sent.push({ channel, active: (payload as { readonly active?: unknown } | null)?.active });
    },
    invoke: () => Promise.resolve(),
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
    readonly preview: {
      readonly permissions: {
        readonly onRequest: (listener: (req: unknown) => void) => () => void;
      };
    };
  };

  assert.equal(sent.length, 0);

  const off1 = desktop.preview.permissions.onRequest(() => undefined);
  const off2 = desktop.preview.permissions.onRequest(() => undefined);
  assert.deepEqual(sent, [{ channel: "desktop:preview-permission-dock-ready", active: true }]);

  // Idempotent unsubscribe on first listener keeps active=true until second leaves.
  off1();
  off1();
  assert.equal(sent.length, 1);

  off2();
  assert.deepEqual(sent, [
    { channel: "desktop:preview-permission-dock-ready", active: true },
    { channel: "desktop:preview-permission-dock-ready", active: false },
  ]);

  // Re-subscribing announces active=true again.
  const off3 = desktop.preview.permissions.onRequest(() => undefined);
  assert.equal(sent.length, 3);
  assert.deepEqual(sent[2], { channel: "desktop:preview-permission-dock-ready", active: true });
  off3();
  assert.deepEqual(sent[3], { channel: "desktop:preview-permission-dock-ready", active: false });
});
