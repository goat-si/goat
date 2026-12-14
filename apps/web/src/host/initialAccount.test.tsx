// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { __resetCloudAccountStoreForTests } from "../auth/cloudAccountClient.ts";
import { startThreadPopoutOutboxAdoption } from "../desktop/threadPopoutOutbox.ts";
import { createHostFromLocation, HostProvider, useClient } from "./HostProvider.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;
afterEach(() => {
  delete window.goat2Host;
  __resetCloudAccountStoreForTests();
  localStorage.clear();
  vi.unstubAllGlobals();
});

function editor(pathname: string) {
  const config = { baseUrl: "http://localhost:1", token: "local-fixture" };
  const pending = Promise.withResolvers<Response>();
  const fetchImpl = vi.fn(() => pending.promise);
  __resetCloudAccountStoreForTests({ config, fetchImpl });
  const socket = Promise.withResolvers<() => void>();
  vi.stubGlobal("fetch", async () => Response.json({ ticket: "fixture" }));
  vi.stubGlobal("WebSocket", class {
    static OPEN = 1;
    readyState = 0;
    onopen?: () => void;
    constructor() { socket.resolve(() => { this.readyState = 1; this.onopen?.(); }); }
    send() {}
    close() { this.readyState = 3; }
  });
  window.goat2Host = { wsUrl: "ws://localhost:1/ws", token: config.token };
  const host = createHostFromLocation({ pathname, search: "" } as Location)!;
  const container = document.createElement("div");
  const root = createRoot(container);
  const mounted: string[] = [];
  function Composer() {
    const client = useClient();
    mounted.push(client.storageScope ?? "");
    return <textarea />;
  }
  act(() => root.render(<HostProvider value={host}><Composer /></HostProvider>));
  return {
    host, mounted, fetchImpl, container,
    open: async () => { const connect = await socket.promise; act(connect); },
    confirm: () => act(async () => { pending.resolve(Response.json({ authenticated: true, account: { accountId: "first" } })); await pending.promise; }),
    close() { act(() => root.unmount()); host.localSession!.getSnapshot().client.close(); },
  };
}

it("socket first cannot mount an editable draft under a temporary identity", async () => {
  const app = editor("/");
  try {
    await app.open();
    expect(app.host.client.getSnapshot().connection).toBe("open");
    expect(app.mounted).toEqual([]);
    await app.confirm();
    expect(app.container.querySelector("textarea")).not.toBeNull();
    expect(app.mounted.every((key) => key.length > 0 && !key.startsWith("volatile:"))).toBe(true);
  } finally { app.close(); }
});

it("a cold popout verifies the owner and the main window adopts its encrypted offline queue after close", async () => {
  const popout = editor("/popout/thread/t");
  try {
    expect(popout.fetchImpl).toHaveBeenCalledTimes(1);
    await popout.confirm();
    const owner = popout.host.localSession!.getSnapshot().client;
    expect(owner.storageScope).not.toMatch(/^volatile:/);
    act(() => { owner.sendMessage({ threadId: "t" }, "held in popout", "followup"); });
    expect(JSON.stringify(localStorage)).not.toContain("held in popout");
  } finally { popout.close(); }
  const main = createHostFromLocation({ pathname: "/", search: "" } as Location)!;
  const stop = startThreadPopoutOutboxAdoption(main.client, { open: vi.fn(), close: vi.fn(), dock: vi.fn(), list: async () => [] });
  try {
    await Promise.resolve();
    expect(main.client.getSnapshot().outbox.map((entry) => entry.text)).toEqual(["held in popout"]);
  } finally { stop(); main.client.close(); }
});

it("does not allow edits while the preload is still waiting for its first endpoint", async () => {
  const config = { wsUrl: "ws://localhost:2/ws", token: "fixture-ready" };
  const listeners = new Set<(value: typeof config) => void>();
  let ready = false;
  const pending = Promise.withResolvers<Response>();
  __resetCloudAccountStoreForTests({ fetchImpl: () => pending.promise });
  vi.stubGlobal("fetch", () => new Promise<Response>(() => {}));
  window.goat2Host = {
    wsUrl: null, token: null,
    getHostEndpoint: () => ready ? config : { wsUrl: null, token: null, status: "pending" },
    onHostEndpointChanged: (cb) => { listeners.add(cb); return () => { listeners.delete(cb); }; },
  };
  const host = createHostFromLocation()!;
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    act(() => root.render(<HostProvider value={host}><textarea /></HostProvider>));
    expect(container.querySelector("textarea")).toBeNull();
    act(() => { ready = true; for (const cb of [...listeners]) cb(config); });
    expect(container.querySelector("textarea")).toBeNull();
    await act(async () => { pending.resolve(Response.json({ authenticated: true, account: { accountId: "desktop" } })); });
    expect(container.querySelector("textarea")).not.toBeNull();
  } finally {
    act(() => root.unmount());
    host.localSession?.getSnapshot().client.close();
  }
});

it("starts B's own read while A's background refresh is still in flight", async () => {
  const { refreshCloudAccountStatus, useCloudAccountStore } = await import("../auth/cloudAccountClient.ts");
  function Observer() { useCloudAccountStore(); return null; }
  let endpoint = { wsUrl: "ws://localhost:3/ws", token: "fixture-a" };
  const listeners = new Set<(value: typeof endpoint) => void>();
  const a = Promise.withResolvers<Response>();
  const b = Promise.withResolvers<Response>();
  const status = (accountId: string) => Response.json({ authenticated: true, account: { accountId } });
  const fetchImpl = vi.fn<typeof fetch>().mockResolvedValueOnce(status("a")).mockReturnValueOnce(a.promise).mockReturnValueOnce(b.promise);
  __resetCloudAccountStoreForTests({ fetchImpl });
  vi.stubGlobal("fetch", () => new Promise<Response>(() => {}));
  window.goat2Host = {
    ...endpoint, getHostEndpoint: () => endpoint,
    onHostEndpointChanged(cb) { listeners.add(cb); return () => { listeners.delete(cb); }; },
  };
  const host = createHostFromLocation()!;
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () => root.render(<><Observer /><HostProvider value={host}><textarea /></HostProvider></>));
    expect(container.querySelector("textarea")).not.toBeNull();
    const refresh = refreshCloudAccountStatus({ silent: true });
    act(() => {
      endpoint = { wsUrl: "ws://localhost:4/ws", token: "fixture-b" };
      for (const cb of [...listeners]) cb(endpoint);
    });
    expect(container.querySelector("textarea")).toBeNull();
    expect(fetchImpl).toHaveBeenCalledTimes(3);
    await act(async () => { b.resolve(status("b")); });
    const owner = host.localSession!.getSnapshot().client;
    expect(owner.storageScope).not.toMatch(/^volatile:/);
    expect(container.querySelector("textarea")).not.toBeNull();
    await act(async () => { a.resolve(status("a")); await refresh; });
    expect(host.localSession!.getSnapshot().client).toBe(owner);
  } finally {
    act(() => root.unmount());
    host.localSession?.getSnapshot().client.close();
  }
});
