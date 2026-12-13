import { describe, expect, it, vi } from "vite-plus/test";

const penNative = vi.hoisted(() => ({
  openSocket: vi.fn(async () => "sock-1"),
  cancelOpen: vi.fn(async () => {}),
  sendText: vi.fn(async (_id: string, _text: string) => {}),
  closeSocket: vi.fn(async () => {}),
  onSocketMessage: vi.fn(() => ({ remove() {} })),
  onSocketClose: vi.fn((_id: string, _cb: (event: { code: number; reason: string; clean: boolean }) => void) => ({
    remove() {},
  })),
  onTransportActivity: vi.fn(() => ({ remove() {} })),
  allowedRelays: vi.fn(async () => ["wss://relay.example"]),
}));

const expoMock = vi.hoisted(() => ({
  module: null as unknown,
}));

vi.mock("react-native", () => ({
  AppState: { currentState: "active", addEventListener: () => ({ remove: () => {} }) },
  Platform: { OS: "ios" },
}));
vi.mock("@goat/mobile-pen-native", () => penNative);
vi.mock("../native/lazyNativeModules", () => ({
  loadExpo: async () => ({
    requireOptionalNativeModule: (name: string) => (name === "GoatPenRs" ? expoMock.module : null),
  }),
  loadPenNative: async () => penNative,
}));

import {
  attachMobileClientCoreIfEnabled,
  clientCoreInBuild,
  createSocketClientCoreSession,
  parseRoutableOutboundFrame,
  type ClientCoreErrorEvent,
  type ClientCoreNative,
} from "./client-core";
import { PenSocket } from "./penSocket";

function makeNativeMock() {
  const errorListeners = new Set<(event: ClientCoreErrorEvent) => void>();
  const calls: string[] = [];
  const native: ClientCoreNative = {
    attachSocket: vi.fn((socketId: string) => {
      calls.push(`attach:${socketId}`);
      return true;
    }),
    detachSocket: vi.fn((socketId: string) => {
      calls.push(`detach:${socketId}`);
      return true;
    }),
    routeSubscription: vi.fn((socketId: string, subId: string) => {
      calls.push(`route:${socketId}:${subId}`);
      return true;
    }),
    unrouteSubscription: vi.fn((socketId: string, subId: string) => {
      calls.push(`unroute:${socketId}:${subId}`);
      return true;
    }),
    stats: vi.fn(() => ({
      revision: 1,
      pendingChanges: 0,
      scopes: 1,
      routes: 1,
      jsItems: 0,
      rawConsumed: 12,
      rawRejected: 0,
      activityListeners: 1,
      listenerFailures: 0,
    })),
    addListener: vi.fn((_event: "onCoreError", listener: (event: ClientCoreErrorEvent) => void) => {
      errorListeners.add(listener);
      return { remove: () => errorListeners.delete(listener) };
    }),
  };
  return {
    native,
    calls,
    emitError: (event: ClientCoreErrorEvent) => {
      for (const listener of [...errorListeners]) listener(event);
    },
  };
}

describe("mobile client-core routing (P16-3)", () => {
  it("reports clientCoreInBuild accurately for linked, unlinked, and partial builds", async () => {
    expoMock.module = null;
    expect(await clientCoreInBuild()).toBe(false);

    expoMock.module = { attachSocket: () => true };
    expect(await clientCoreInBuild()).toBe(false);

    expoMock.module = makeNativeMock().native;
    expect(await clientCoreInBuild()).toBe(true);
  });

  it("parses thread, remote-machine, GOAT Bot, and unsubscribe frames while ignoring non-subscription frames", () => {
    expect(parseRoutableOutboundFrame('{"type":"ping"}', "env-1")).toBeNull();
    expect(parseRoutableOutboundFrame("not-json", "env-1")).toBeNull();

    expect(
      parseRoutableOutboundFrame(
        JSON.stringify({ type: "subscribe_thread", subId: "sub-1", threadId: "thr-1" }),
        "env-1",
      ),
    ).toEqual({
      kind: "route",
      subId: "sub-1",
      scope: { accountGeneration: 0, environmentId: "env-1", threadId: "thr-1" },
    });

    expect(
      parseRoutableOutboundFrame(
        JSON.stringify({
          type: "subscribe_thread",
          subId: "sub-2",
          threadId: "thr-2",
          machine: { nodeId: "node-remote", name: "Studio" },
        }),
        "env-1",
        3,
      ),
    ).toEqual({
      kind: "route",
      subId: "sub-2",
      scope: { accountGeneration: 3, environmentId: "env-1", machineId: "node-remote", threadId: "thr-2" },
    });

    expect(
      parseRoutableOutboundFrame(
        JSON.stringify({ type: "subscribe_thread", subId: "sub-bot", threadId: "goat-bot-session:abc" }),
        "env-1",
      ),
    ).toEqual({
      kind: "route",
      subId: "sub-bot",
      scope: { accountGeneration: 0, environmentId: "env-1", botId: "goat-bot-session:abc" },
    });

    expect(parseRoutableOutboundFrame(JSON.stringify({ type: "unsubscribe", subId: "sub-1" }), "env-1")).toEqual({
      kind: "unroute",
      subId: "sub-1",
    });
  });

  it("never touches native when mobile.clientCore is 'rn', and attaches only when 'rust' and linked", async () => {
    const resolveNative = vi.fn(async () => makeNativeMock().native);
    expect(await attachMobileClientCoreIfEnabled("sock-1", "env-1", { flagValue: "rn", resolveNative })).toBeNull();
    expect(resolveNative).not.toHaveBeenCalled();

    const unlinked = await attachMobileClientCoreIfEnabled("sock-1", "env-1", {
      flagValue: "rust",
      resolveNative: async () => null,
    });
    expect(unlinked).toBeNull();

    const mock = makeNativeMock();
    const session = await attachMobileClientCoreIfEnabled("sock-1", "env-1", {
      flagValue: "rust",
      resolveNative: async () => mock.native,
    });
    expect(session?.isActive()).toBe(true);
    expect(session?.stats()?.rawConsumed).toBe(12);
    session?.detach();
    expect(session?.isActive()).toBe(false);
    expect(mock.calls).toEqual(["attach:sock-1", "detach:sock-1"]);
  });

  it("falls open to JS passthrough on native core error or route throw", () => {
    const mock = makeNativeMock();
    const errors: unknown[] = [];
    const session = createSocketClientCoreSession(mock.native, "sock-err", "env-1", {
      onError: (cause) => errors.push(cause),
    });
    expect(session?.isActive()).toBe(true);

    // Errors for another socket are ignored.
    mock.emitError({ socketId: "sock-other", message: "other" });
    expect(session?.isActive()).toBe(true);

    mock.emitError({ socketId: "sock-err", message: "engine poisoned" });
    expect(session?.isActive()).toBe(false);
    expect(mock.native.detachSocket).toHaveBeenCalledWith("sock-err");
    expect(errors).toEqual(["engine poisoned"]);

    // A throw during routeSubscription detaches cleanly instead of throwing out of send().
    const throwing = makeNativeMock();
    (throwing.native.routeSubscription as ReturnType<typeof vi.fn>).mockImplementationOnce(() => {
      throw new Error("boom");
    });
    const session2 = createSocketClientCoreSession(throwing.native, "sock-throw", "env-1", {
      onError: (cause) => errors.push(cause),
    });
    expect(() =>
      session2?.beforeSend(JSON.stringify({ type: "subscribe_thread", subId: "s1", threadId: "t1" })),
    ).not.toThrow();
    expect(session2?.isActive()).toBe(false);
    expect(throwing.native.detachSocket).toHaveBeenCalledWith("sock-throw");
  });

  it("wires PenSocket to route subscribe_thread BEFORE sendText, unroute on unsubscribe, and detach on close", async () => {
    const mock = makeNativeMock();
    penNative.sendText.mockReset().mockImplementation(async (id: string, text: string) => {
      mock.calls.push(`send:${id}:${JSON.parse(text).type}`);
    });
    let closeCb: ((event: { code: number; reason: string; clean: boolean }) => void) | undefined;
    penNative.onSocketClose.mockReset().mockImplementation((_id: string, cb: typeof closeCb) => {
      closeCb = cb;
      return { remove() {} };
    });

    const socket = new PenSocket({
      nodeId: "node-1",
      environmentId: "env-1",
      noisePub: "pub",
      relays: ["wss://relay.example"],
      loadNoiseKey: async () => "key",
      attachClientCore: (socketId, envId) =>
        attachMobileClientCoreIfEnabled(socketId, envId, {
          flagValue: "rust",
          resolveNative: async () => mock.native,
        }),
    });

    await vi.waitFor(() => expect(socket.readyState).toBe(1));
    expect(socket.clientCoreAttached()).toBe(true);

    socket.send(JSON.stringify({ type: "subscribe_thread", subId: "sub-9", threadId: "thr-9" }));
    socket.send(JSON.stringify({ type: "unsubscribe", subId: "sub-9" }));
    closeCb?.({ code: 1000, reason: "done", clean: true });

    expect(socket.clientCoreAttached()).toBe(false);
    expect(mock.calls).toEqual([
      "attach:sock-1",
      "route:sock-1:sub-9",
      "send:sock-1:subscribe_thread",
      "unroute:sock-1:sub-9",
      "send:sock-1:unsubscribe",
      "detach:sock-1",
    ]);
  });
});
