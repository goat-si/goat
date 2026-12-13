import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { describe, it } from "node:test";
import { runInNewContext } from "node:vm";
import { IPC_CHANNELS } from "./ipcChannels.ts";
import { preloadRequire } from "./testing/preloadRequire.ts";

// Perf-R1: the preload's half of idle memory reclaim (window/idleMemoryReclaimWindow.ts).
const source = stripTypeScriptTypes(readFileSync(new URL("./preload.cts", import.meta.url), "utf8"), { mode: "strip" });

function load(trusted: boolean) {
  const listeners = new Map<string, (event: unknown, payload: unknown) => void>();
  const exposed: Record<string, unknown> = {};
  const sends: unknown[][] = [];
  const webFrameCalls: string[] = [];
  const ipcRenderer = {
    sendSync: () => ({ wsUrl: null, token: null, build: trusted ? { commit: "a", branch: "b", builtAt: null, dirty: false } : null }),
    send: (...args: unknown[]) => void sends.push(args),
    invoke: async () => undefined,
    on: (name: string, fn: (event: unknown, payload: unknown) => void) => void listeners.set(name, fn),
    removeListener: () => undefined,
  };
  const rendererProcess = {
    platform: "darwin",
    getHeapStatistics: () => ({ usedHeapSize: 1000, totalHeapSize: 3000 }),
    getBlinkMemoryInfo: () => ({ allocated: 500, total: 900 }),
  };
  runInNewContext(source, {
    require: preloadRequire(() => ({
      ipcRenderer,
      contextBridge: { exposeInMainWorld: (name: string, value: unknown) => void (exposed[name] = value) },
      webFrame: {
        getZoomFactor: () => 1,
        clearCache: () => void webFrameCalls.push("clearCache"),
        getResourceUsage: () => {
          webFrameCalls.push("getResourceUsage");
          return {
            images: { count: 3, size: 5_000_000, liveSize: 1_000_000 },
            scripts: { count: 1, size: 200, liveSize: 300 },
            cssStyleSheets: { count: 1, size: 100, liveSize: 40 },
          };
        },
      },
      webUtils: {},
    })),
    process: rendererProcess,
    Date,
  });
  return { listeners, exposed, sends, webFrameCalls };
}

describe("preload idle reclaim bridge", () => {
  it("reports view changes and answers main's memory probe in a trusted page", () => {
    const { listeners, exposed, sends, webFrameCalls } = load(true);
    const bridge = exposed["goat2Desktop"] as { noteRendererActivity: (kind: string) => void };
    bridge.noteRendererActivity("thread-switch");
    assert.deepEqual(sends.at(-1), [IPC_CHANNELS.RENDERER_ACTIVITY, "thread-switch"]);
    const probe = listeners.get(IPC_CHANNELS.RENDERER_MEMORY_PROBE);
    assert.ok(probe, "the trusted page answers main's probe");
    probe({}, { id: 4, op: "sample" });
    assert.deepEqual(webFrameCalls, ["getResourceUsage"], "a sample alone clears nothing");
    // The payload was built inside the vm context: compare its JSON, as structured clone sends it.
    assert.deepEqual(JSON.parse(JSON.stringify(sends.at(-1))), [
      IPC_CHANNELS.RENDERER_MEMORY_SAMPLE,
      { id: 4, heapUsedBytes: 1000 * 1024, heapTotalBytes: 3000 * 1024, blinkAllocatedBytes: 500 * 1024, webCacheReclaimableBytes: 4_000_060 },
    ]);
    probe({}, { id: 5, op: "clear-web-cache" });
    assert.deepEqual(webFrameCalls, ["getResourceUsage", "clearCache", "getResourceUsage"]);
    const count = sends.length;
    probe({}, { id: "5" });
    probe({}, null);
    assert.equal(sends.length, count, "a malformed probe gets no answer");
  });

  it("gives an untrusted page neither the signal nor the probe", () => {
    const { listeners, exposed } = load(false);
    const bridge = exposed["goat2Desktop"] as Record<string, unknown>;
    assert.equal(bridge["noteRendererActivity"], undefined);
    assert.equal(listeners.has(IPC_CHANNELS.RENDERER_MEMORY_PROBE), false);
  });
});
