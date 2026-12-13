import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { stripTypeScriptTypes } from "node:module";
import { describe, it } from "node:test";
import { runInNewContext } from "node:vm";
import { IPC_CHANNELS } from "./ipcChannels.ts";
import { preloadRequire } from "./testing/preloadRequire.ts";

interface Endpoint {
  readonly wsUrl: string | null;
  readonly token: string | null;
  readonly status: string;
  readonly serviceVersion?: string;
  readonly reason?: string;
}
interface ExposedHost {
  readonly wsUrl: string | null;
  readonly token: string | null;
  readonly build: unknown;
  readonly getHostEndpoint: () => Endpoint;
  readonly onHostEndpointChanged: (listener: (endpoint: Endpoint) => void) => () => void;
}

// The preload runs in its own vm realm: compare plain copies (deepStrictEqual checks prototypes).
const plain = (value: Endpoint): Endpoint => ({ wsUrl: value.wsUrl, token: value.token, status: value.status });

const BUILD = { commit: "abc123", branch: "goat2", builtAt: null, dirty: false };

function loadPreload(answer: { wsUrl: string | null; token: string | null; build: typeof BUILD | null }) {
  const listeners = new Map<string, (event: unknown, payload: unknown) => void>();
  const sendSyncs: string[] = [];
  const exposed: Record<string, unknown> = {};
  const ipcRenderer = {
    sendSync: (channel: string) => {
      sendSyncs.push(channel);
      return channel === IPC_CHANNELS.HOST_INFO ? answer : undefined;
    },
    send: () => undefined,
    invoke: () => Promise.resolve(undefined),
    on: (name: string, fn: (event: unknown, payload: unknown) => void) => {
      listeners.set(name, fn);
    },
    removeListener: () => undefined,
  };
  const source = readFileSync(new URL("./preload.cts", import.meta.url), "utf8");
  runInNewContext(stripTypeScriptTypes(source, { mode: "strip" }), {
    require: preloadRequire(() => ({
      ipcRenderer,
      contextBridge: { exposeInMainWorld: (name: string, value: unknown) => (exposed[name] = value) },
      webFrame: { getZoomFactor: () => 1 },
      webUtils: {},
    })),
    process,
    Date,
  });
  const push = (payload: unknown) => listeners.get(IPC_CHANNELS.HOST_ENDPOINT_CHANGED)?.({}, payload);
  return { host: exposed["goat2Host"] as ExposedHost, listeners, push, sendSyncs };
}

describe("preload host endpoint (P4-A)", () => {
  it("starts empty before the host is ready and delivers the endpoint live when it comes online", () => {
    const { host, push } = loadPreload({ wsUrl: null, token: null, build: BUILD });
    assert.deepEqual(plain(host.getHostEndpoint()), { wsUrl: null, token: null, status: "pending" });
    const seen: Endpoint[] = [];
    const stop = host.onHostEndpointChanged((endpoint) => seen.push(plain(endpoint)));
    push({ wsUrl: "ws://127.0.0.1:47321/ws", token: "t1" });
    assert.deepEqual(plain(host.getHostEndpoint()), { wsUrl: "ws://127.0.0.1:47321/ws", token: "t1", status: "ready" });
    push({ wsUrl: "ws://127.0.0.1:47321/ws", token: "t1" });
    push({ wsUrl: "ws://127.0.0.1:47321/ws", token: "t2" });
    stop();
    push({ wsUrl: "ws://127.0.0.1:47321/ws", token: "t3" });
    assert.deepEqual(seen, [
      { wsUrl: "ws://127.0.0.1:47321/ws", token: "t1", status: "ready" },
      { wsUrl: "ws://127.0.0.1:47321/ws", token: "t2", status: "ready" },
    ]);
    assert.deepEqual(plain(host.getHostEndpoint()), { wsUrl: "ws://127.0.0.1:47321/ws", token: "t3", status: "ready" });
  });

  it("delivers service version changes even when the endpoint stays the same", () => {
    const { host, push } = loadPreload({ wsUrl: "ws://127.0.0.1:47321/ws", token: "t1", build: BUILD });
    const versions: (string | undefined)[] = [];
    host.onHostEndpointChanged((endpoint) => versions.push(endpoint.serviceVersion));
    push({ wsUrl: "ws://127.0.0.1:47321/ws", token: "t1", serviceVersion: "1.0.0" });
    push({ wsUrl: "ws://127.0.0.1:47321/ws", token: "t1", serviceVersion: "1.1.0" });
    push({ wsUrl: null, token: null });
    assert.deepEqual(versions, ["1.0.0", "1.1.0", undefined]);
  });

  it("clears the cached endpoint at once when main pushes the empty one or an unauthenticated one", () => {
    const { host, push } = loadPreload({ wsUrl: "ws://127.0.0.1:47321/ws", token: "t1", build: BUILD });
    assert.equal(host.token, "t1");
    const seen: Endpoint[] = [];
    host.onHostEndpointChanged((endpoint) => seen.push(plain(endpoint)));
    push({ wsUrl: null, token: null });
    assert.deepEqual(plain(host.getHostEndpoint()), { wsUrl: null, token: null, status: "pending" });
    push({ wsUrl: "ws://127.0.0.1:47321/ws", token: "t2" });
    push({ wsUrl: "ws://127.0.0.1:47321/ws", token: null });
    assert.deepEqual(plain(host.getHostEndpoint()), { wsUrl: null, token: null, status: "pending" }, "an address without a token is no endpoint");
    push("garbage");
    assert.deepEqual(seen, [
      { wsUrl: null, token: null, status: "pending" },
      { wsUrl: "ws://127.0.0.1:47321/ws", token: "t2", status: "ready" },
      { wsUrl: null, token: null, status: "pending" },
    ]);
  });

  it("tells a host that is down from one that is starting and delivers down reason changes", () => {
    const { host, push } = loadPreload({ wsUrl: null, token: null, build: BUILD });
    const reasons: (string | undefined)[] = [];
    host.onHostEndpointChanged((endpoint) => reasons.push(endpoint.reason));
    push({ wsUrl: null, token: null, status: "down", reason: "port 4193 is already used" });
    assert.deepEqual(plain(host.getHostEndpoint()), { wsUrl: null, token: null, status: "down" });
    assert.equal(host.getHostEndpoint().reason, "port 4193 is already used");
    push({ wsUrl: null, token: null, status: "down", reason: "Host did not become ready within 30s" });
    assert.equal(host.getHostEndpoint().reason, "Host did not become ready within 30s");
    push({ wsUrl: null, token: null, status: "pending" });
    assert.deepEqual(plain(host.getHostEndpoint()), { wsUrl: null, token: null, status: "pending" });
    assert.equal(host.getHostEndpoint().reason, undefined);
    assert.deepEqual(reasons, ["port 4193 is already used", "Host did not become ready within 30s", undefined]);
  });

  it("a page main refused never holds an endpoint or listens for one", () => {
    const { host, listeners, push } = loadPreload({ wsUrl: "ws://leak", token: "leak", build: null });
    assert.equal(host.wsUrl, null);
    assert.equal(host.token, null);
    assert.deepEqual(plain(host.getHostEndpoint()), { wsUrl: null, token: null, status: "pending" });
    assert.equal(listeners.has(IPC_CHANNELS.HOST_ENDPOINT_CHANGED), false);
    let called = false;
    host.onHostEndpointChanged(() => (called = true));
    push({ wsUrl: "ws://127.0.0.1:47321/ws", token: "t1" });
    assert.equal(called, false);
  });

  it("keeps the other listeners when one throws", () => {
    const { host, push } = loadPreload({ wsUrl: null, token: null, build: BUILD });
    const seen: string[] = [];
    host.onHostEndpointChanged(() => {
      throw new Error("boom");
    });
    host.onHostEndpointChanged((endpoint) => seen.push(endpoint.token ?? "none"));
    push({ wsUrl: "ws://127.0.0.1:47321/ws", token: "t1" });
    assert.deepEqual(seen, ["t1"]);
  });
});

// #5624: a port-busy host's reasonKind and port survive the preload's rebuild of every endpoint main pushes (validated),
// so the page can name the cause instead of showing only the raw stderr line.
describe("preload host endpoint: a port another server holds (#5624)", () => {
  const busy = "goat2-host: port 3874 is already used by another server on this machine (Address already in use (os error 48))";

  it("keeps a valid port-busy kind and port on a down endpoint, and a change of kind alone is a change", () => {
    const { host, push } = loadPreload({ wsUrl: null, token: null, build: BUILD });
    const seen: Endpoint[] = [];
    host.onHostEndpointChanged((endpoint) => seen.push(endpoint));
    push({ wsUrl: null, token: null, status: "down", reason: busy });
    push({ wsUrl: null, token: null, status: "down", reason: busy, reasonKind: "port_busy", port: 3874 });
    assert.equal(seen.length, 2);
    assert.deepEqual({ ...host.getHostEndpoint() }, { wsUrl: null, token: null, status: "down", reason: busy, reasonKind: "port_busy", port: 3874 });
  });

  it("drops a kind it does not know or a port that is not one", () => {
    const { host, push } = loadPreload({ wsUrl: null, token: null, build: BUILD });
    for (const extra of [{ reasonKind: "disk_full", port: 3874 }, { reasonKind: "port_busy", port: 70_000 }, { reasonKind: "port_busy", port: "3874" }]) {
      push({ wsUrl: null, token: null, status: "down", reason: busy, ...extra });
      const endpoint = host.getHostEndpoint() as Endpoint & { readonly reasonKind?: unknown; readonly port?: unknown };
      assert.equal(endpoint.reasonKind, undefined, JSON.stringify(extra));
      assert.equal(endpoint.port, undefined, JSON.stringify(extra));
    }
  });
});
