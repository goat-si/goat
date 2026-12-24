import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { describe, it } from "node:test";
import { runInNewContext } from "node:vm";
import { preloadRequire } from "./testing/preloadRequire.ts";

interface ThreadPopoutsBridge {
  open(request: unknown): Promise<unknown>;
  close(ref: unknown): Promise<unknown>;
  dock(ref: unknown): Promise<unknown>;
  list(): Promise<unknown>;
  onClosed(listener: (ref: unknown) => void): () => void;
}

function loadPreload(build: unknown) {
  const invoked: Array<{ readonly channel: string; readonly arg: unknown }> = [];
  const listeners = new Map<string, (event: unknown, payload: unknown) => void>();
  const exposed: Record<string, unknown> = {};
  const ipcRenderer = {
    sendSync: () => ({ wsUrl: null, token: null, build }),
    send: () => undefined,
    invoke: (channel: string, arg: unknown) => {
      invoked.push({ channel, arg });
      return Promise.resolve({ ok: true, focused: false });
    },
    on: (channel: string, listener: (event: unknown, payload: unknown) => void) => {
      listeners.set(channel, listener);
    },
    removeListener: (channel: string) => {
      listeners.delete(channel);
    },
  };
  const source = readFileSync(new URL("./preload.cts", import.meta.url), "utf8");
  runInNewContext(stripTypeScriptTypes(source, { mode: "strip" }), {
    require: preloadRequire(() => ({
      ipcRenderer,
      contextBridge: { exposeInMainWorld: (name: string, value: unknown) => (exposed[name] = value) },
      webUtils: {},
    })),
    process,
    Date,
  });
  const desktop = exposed["goat2Desktop"] as { readonly threadPopouts?: ThreadPopoutsBridge };
  return { desktop, invoked, listeners };
}
const BUILD = { commit: "c", branch: "b", builtAt: "t", dirty: false };

describe("preload thread popouts", () => {
  it("gives a page main trusts open, close, dock and list on the thread popout channels", async () => {
    const { desktop, invoked } = loadPreload(BUILD);
    const popouts = desktop.threadPopouts;
    assert.ok(popouts !== undefined && Object.isFrozen(popouts));
    const ref = { threadId: "t-1", machineId: "node-b" };
    await popouts.open({ ...ref, bounds: { width: 600, height: 700 } });
    await popouts.close(ref);
    await popouts.dock(ref);
    await popouts.list();
    // The spread payload is built in the preload's own realm: compare plain data.
    assert.deepEqual(JSON.parse(JSON.stringify(invoked)), [
      { channel: "goat2:thread-popout-open", arg: { ...ref, bounds: { width: 600, height: 700 } } },
      { channel: "goat2:thread-popout-close", arg: ref },
      { channel: "goat2:thread-popout-close", arg: { ...ref, dock: true } },
      { channel: "goat2:thread-popout-list" },
    ]);
  });

  it("hands the page the tab a popout sent with its thread, and only as text", async () => {
    const { desktop, listeners, invoked } = loadPreload(BUILD);
    await desktop.threadPopouts?.dock({ threadId: "t-1", machineId: null, keepOpen: true, panelTab: "{}" });
    assert.deepEqual(JSON.parse(JSON.stringify(invoked)), [{ channel: "goat2:thread-popout-close", arg: { threadId: "t-1", machineId: null, keepOpen: true, panelTab: "{}", dock: true } }]);
    const heard: unknown[] = [];
    (desktop as unknown as { onDeepLink(listener: (link: unknown) => void): () => void }).onDeepLink((link) => heard.push(link));
    const link = { kind: "thread", threadId: "t-1", url: "goat-thread://v1/t-1" };
    listeners.get("goat2:deep-link")?.({}, { ...link, panelTab: "{}" });
    listeners.get("goat2:deep-link")?.({}, { ...link, panelTab: { id: "x" } });
    assert.deepEqual(JSON.parse(JSON.stringify(heard)), [{ ...link, panelTab: "{}" }, link]);
  });

  it("tells the page which popout closed until it stops listening", () => {
    const { desktop, listeners } = loadPreload(BUILD);
    const heard: unknown[] = [];
    const stop = desktop.threadPopouts?.onClosed((ref) => heard.push(ref));
    listeners.get("goat2:thread-popout-closed")?.({}, { threadId: "t-1", machineId: null });
    stop?.();
    assert.equal(listeners.has("goat2:thread-popout-closed"), false);
    assert.deepEqual(JSON.parse(JSON.stringify(heard)), [{ threadId: "t-1", machineId: null }]);
  });

  it("gives a page main does not trust no popout bridge", () => {
    const { desktop } = loadPreload(null);
    assert.equal(desktop.threadPopouts, undefined);
  });
});
