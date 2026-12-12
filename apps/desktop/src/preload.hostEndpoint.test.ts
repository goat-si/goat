import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { describe, it } from "node:test";
import { runInNewContext } from "node:vm";
import { IPC_CHANNELS } from "./ipcChannels.ts";

// #5624: the preload rebuilds every endpoint main pushes; a port-busy host's reasonKind and port must survive that hop
// (validated), or the page could only show the raw stderr line.
const source = stripTypeScriptTypes(readFileSync(new URL("./preload.cts", import.meta.url), "utf8"), { mode: "strip" });

function load() {
  const listeners = new Map<string, (event: unknown, payload: unknown) => void>();
  const exposed: Record<string, unknown> = {};
  const ipcRenderer = {
    sendSync: () => ({ wsUrl: null, token: null, status: "pending", build: { commit: "a", branch: "b", builtAt: null, dirty: false } }),
    send: () => undefined,
    invoke: async () => undefined,
    on: (name: string, fn: (event: unknown, payload: unknown) => void) => void listeners.set(name, fn),
    removeListener: () => undefined,
  };
  runInNewContext(source, {
    require: () => ({
      ipcRenderer,
      contextBridge: { exposeInMainWorld: (name: string, value: unknown) => void (exposed[name] = value) },
      webFrame: { getZoomFactor: () => 1, clearCache: () => undefined, getResourceUsage: () => ({}) },
      webUtils: {},
    }),
    process: { platform: "darwin", getHeapStatistics: () => ({}), getBlinkMemoryInfo: () => ({}) },
    Date,
  });
  const host = exposed["goat2Host"] as {
    getHostEndpoint: () => Record<string, unknown>;
    onHostEndpointChanged: (listener: (endpoint: Record<string, unknown>) => void) => () => void;
  };
  const push = (value: unknown) => listeners.get(IPC_CHANNELS.HOST_ENDPOINT_CHANGED)?.({}, value);
  return { host, push };
}

const busy = "goat2-host: port 3874 is already used by another server on this machine (Address already in use (os error 48))";

describe("preload host endpoint (#5624)", () => {
  it("keeps a valid port-busy kind and port on a down endpoint", () => {
    const { host, push } = load();
    const seen: Array<Record<string, unknown>> = [];
    host.onHostEndpointChanged((endpoint) => seen.push(endpoint));
    push({ wsUrl: null, token: null, status: "down", reason: busy });
    push({ wsUrl: null, token: null, status: "down", reason: busy, reasonKind: "port_busy", port: 3874 });
    assert.equal(seen.length, 2, "a change of kind alone is a change");
    assert.deepEqual({ ...host.getHostEndpoint() }, { wsUrl: null, token: null, status: "down", reason: busy, reasonKind: "port_busy", port: 3874 });
  });

  it("drops a kind it does not know or a port that is not one", () => {
    const { host, push } = load();
    for (const extra of [{ reasonKind: "disk_full", port: 3874 }, { reasonKind: "port_busy", port: 70_000 }, { reasonKind: "port_busy", port: "3874" }]) {
      push({ wsUrl: null, token: null, status: "down", reason: busy, ...extra });
      const endpoint = host.getHostEndpoint();
      assert.equal(endpoint.reasonKind, undefined, JSON.stringify(extra));
      assert.equal(endpoint.port, undefined, JSON.stringify(extra));
    }
  });
});
