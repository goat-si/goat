// @vitest-environment jsdom
import { describe, expect, it, vi } from "vitest";
import { createHostFromLocation, loadHostFromLocation } from "./HostProvider.tsx";
import { hostAuthToken, hostHttpBase } from "./hostHttpBase.ts";
import { confirmHostAccount } from "./hostIdentity.ts";
import { SwitchableTransport } from "./switchableTransport.ts";
import { WebSocketTransport } from "./transport.ts";

const loc = (search: string) => ({ search } as Location);

describe("host selection", () => {
  it("without a host config and without the prototype flag shows the real disconnected state", () => {
    delete window.goat2Host;
    const h = createHostFromLocation(loc(""))!;
    const s = h.client.getSnapshot();
    expect(s.connection).toBe("closed");
    expect(s.demo).toBeNull();
    expect(Object.keys(s.state.cards)).toHaveLength(0);
  });
  it("uses the fake host only when asked for a scene, loaded on demand", async () => {
    // P4-C: the fake host is a separate chunk; the synchronous path leaves it to loadHostFromLocation.
    expect(createHostFromLocation(loc("?fake=2R-1"))).toBeNull();
    const h = await loadHostFromLocation(loc("?fake=2R-1"));
    expect(h.client.getSnapshot().demo).toBe("2R-1");
    expect(h.rawTransport?.constructor.name).toBe("FakeHost");
    h.client.close();
  });
  it("desktop before the host is up (wsUrl null) shows the disconnected state with the stamp", () => {
    window.goat2Host = { wsUrl: null, token: "t", build: { commit: "53ef8fac777", branch: "goat2", builtAt: "now", dirty: false } };
    const h = createHostFromLocation(loc(""))!;
    expect(h.desktop).toBe(true);
    expect(h.build?.commit).toBe("53ef8fac777");
    expect(h.client.getSnapshot().connection).toBe("closed");
    delete window.goat2Host;
  });
  it("uses the preload config as the real host and marks desktop", () => {
    window.goat2Host = { wsUrl: "ws://127.0.0.1:1/ws", token: "t", build: { commit: "abc1234def", branch: "goat2", builtAt: "now" } };
    const h = createHostFromLocation(loc(""))!;
    expect(h.desktop).toBe(true);
    expect(h.build?.commit).toBe("abc1234def");
    expect(h.client.getSnapshot().demo).toBeNull();
    h.client.close();
    delete window.goat2Host;
  });
});

describe("desktop host endpoint handover (P4-A)", () => {
  it("binds the desktop transport to the endpoint when the host comes online, without a reload", () => {
    let listener: ((endpoint: { wsUrl: string | null; token: string | null; status?: "pending" | "ready" | "down" }) => void) | null = null;
    let current: { wsUrl: string | null; token: string | null; status?: "pending" | "ready" | "down" } = { wsUrl: null, token: null, status: "pending" };
    window.goat2Host = {
      wsUrl: null,
      token: null,
      build: { commit: "53ef8fac777", branch: "goat2", builtAt: "now", dirty: false },
      getHostEndpoint: () => current,
      onHostEndpointChanged: (cb) => {
        listener = cb;
        return () => {
          listener = null;
        };
      },
    };
    const h = createHostFromLocation(loc(""))!;
    expect(h.desktop).toBe(true);
    // P4-C over P4-A: HostClient talks to a SwitchableTransport whose inner socket rebinds in place.
    expect(h.transport).toBeInstanceOf(SwitchableTransport);
    expect(h.rawTransport).toBe(h.transport);
    expect(h.client.getSnapshot().connection).toBe("connecting");
    const setEndpoint = vi.spyOn(WebSocketTransport.prototype, "setEndpoint");
    current = { wsUrl: "ws://127.0.0.1:1/ws", token: "t1", status: "ready" };
    listener!(current);
    expect(setEndpoint).toHaveBeenCalledWith("ws://127.0.0.1:1/ws", "t1", "pending");
    setEndpoint.mockRestore();
    const owner = h.localSession?.getSnapshot().client;
    expect(owner?.storageScope).toBeTruthy();
    expect(owner?.getSnapshot().connection).toBe("connecting");
    owner?.close();
    h.client.close();
    h.transport!.close();
    expect(listener).toBeNull();
    delete window.goat2Host;
  });

  it("shows the host as down (offline) when the preload says so", () => {
    window.goat2Host = {
      wsUrl: null,
      token: null,
      getHostEndpoint: () => ({ wsUrl: null, token: null, status: "down" }),
      onHostEndpointChanged: () => () => {},
    };
    const h = createHostFromLocation(loc(""))!;
    expect(h.client.getSnapshot().connection).toBe("closed");
    h.transport!.close();
    delete window.goat2Host;
  });

  it("reads the live endpoint for HTTP calls once the host is ready", () => {
    let current: { wsUrl: string | null; token: string | null } = { wsUrl: null, token: null };
    window.goat2Host = { wsUrl: null, token: null, getHostEndpoint: () => current, onHostEndpointChanged: () => () => {} };
    expect(hostHttpBase(loc(""))).toBeNull();
    expect(hostAuthToken(loc(""))).toBeNull();
    current = { wsUrl: "ws://127.0.0.1:4123/ws", token: "live-token" };
    expect(hostHttpBase(loc(""))).toBe("http://127.0.0.1:4123");
    expect(hostAuthToken(loc(""))).toBe("live-token");
    delete window.goat2Host;
  });
});

it.each(["", "?host=ws://localhost:1/ws&token=fixture"])("never hydrates unscoped cards from another host at %s", (search) => {
  localStorage.setItem("goat2.cards.v1", JSON.stringify({ cards: {}, bots: { prior: { name: "prior" } } }));
  const host = createHostFromLocation(loc(search))!;
  try {
    expect(host.client.getSnapshot().state.bots).toEqual({});
  } finally {
    host.client.close();
    localStorage.removeItem("goat2.cards.v1");
  }
});

it("scopes persisted shell snapshots to the same endpoint and credential only", () => {
  const create = (port: number, token: string) => createHostFromLocation(loc(`?host=ws://localhost:${port}/ws&token=${token}`))!;
  confirmHostAccount({ baseUrl: "http://localhost:1", token: "first-fixture" }, "owner");
  const prior = create(1, "first-fixture");
  const cache = (prior.client as unknown as { cache: import("@goat2/client").CacheStorage }).cache;
  cache.save({ cards: {}, bots: {} });
  window.dispatchEvent(new Event("pagehide"));
  const clients = [create(1, "first-fixture"), create(2, "first-fixture"), create(1, "second-fixture")];
  try {
    expect(clients.map((host) => host.client.getSnapshot().fromCache)).toEqual([true, false, false]);
    expect(JSON.stringify(localStorage)).not.toContain("first-fixture");
  } finally {
    cache.clear?.();
    for (const host of [prior, ...clients]) host.client.close();
  }
});

it("retires the old desktop owner before rebinding a changed credential", () => {
  type Endpoint = { wsUrl: string; token: string };
  const listeners = new Set<(endpoint: Endpoint) => void>();
  let endpoint = { wsUrl: "ws://localhost:1/ws", token: "fixture-a" };
  window.goat2Host = {
    ...endpoint, getHostEndpoint: () => endpoint,
    onHostEndpointChanged: (listener) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
  };
  const host = createHostFromLocation(loc(""))!;
  try {
    for (const cb of [...listeners]) cb(endpoint);
    expect(host.client.getSnapshot().intentionallyClosed).toBe(false);
    endpoint = { ...endpoint, token: "fixture-b" };
    for (const cb of [...listeners]) cb(endpoint);
    expect(host.client.getSnapshot().intentionallyClosed).toBe(true);
  } finally {
    host.localSession?.getSnapshot().client.close();
    delete window.goat2Host;
  }
});

it("never adopts a queued desktop send from an unbound legacy identity", () => {
  localStorage.setItem("goat2.outbox.v1", JSON.stringify([{ status: "queued", clientRequestId: "prior", text: "prior" }]));
  window.goat2Host = { wsUrl: "ws://localhost:1/ws", token: "fixture" };
  const host = createHostFromLocation(loc(""))!;
  try {
    expect(host.client.getSnapshot().outbox).toEqual([]);
  } finally {
    host.client.close();
    delete window.goat2Host;
    localStorage.removeItem("goat2.outbox.v1");
  }
});

it("does not persist raw question text inside scoped cache storage", () => {
  confirmHostAccount({ baseUrl: "http://localhost:1", token: "fixture" }, "owner");
  const host = createHostFromLocation(loc("?host=ws://localhost:1/ws&token=fixture"))!;
  const cache = (host.client as unknown as { cache: import("@goat2/client").CacheStorage }).cache;
  try {
    cache.save({ cards: {}, bots: {}, lines: { t: [
      { type: "request.opened", summary: "private question", requestId: "req", kind: "question" } as import("./wire.ts").LogLine,
    ] } });
    window.dispatchEvent(new Event("pagehide"));
    expect(JSON.stringify(localStorage)).not.toContain("private question");
  } finally {
    cache.clear?.();
    host.client.close();
  }
});

it("isolates account changes on the same endpoint, including queued work", async () => {
  const { invalidateAccount } = await import("./hostIdentity.ts");
  confirmHostAccount({ baseUrl: "http://localhost:1", token: "account-fixture" }, "owner");
  const host = createHostFromLocation(loc("?host=ws://localhost:1/ws&token=account-fixture"))!;
  const session = host.localSession!;
  const stop = session.subscribe(() => {});
  const prior = session.getSnapshot().client;
  const key = `goat2.outbox.v2.${prior.storageScope}`;
  try {
    localStorage.setItem(key, JSON.stringify([{ status: "queued", clientRequestId: "prior", text: "prior" }]));
    invalidateAccount();
    const current = session.getSnapshot().client;
    expect(current).not.toBe(prior);
    expect(current.getSnapshot().outbox).toEqual([]);
    expect(current.storageScope).not.toBe(prior.storageScope);
  } finally {
    session.getSnapshot().client.close();
    localStorage.removeItem(key);
    stop();
  }
});

it("a cold owner must be confirmed before a saved shell or outbox can hydrate", () => {
  const host = createHostFromLocation(loc("?host=ws://localhost:1/ws&token=cold-fixture"))!;
  try {
    expect(host.client.storageScope?.startsWith("volatile:")).toBe(true);
    expect(host.client.getSnapshot().fromCache).toBe(false);
  } finally {
    host.client.close();
  }
});

it("retires a different desktop credential even with storage blocked", () => {
  const blocked = vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => { throw new Error("disabled"); });
  let next!: (endpoint: { wsUrl: string; token: string }) => void;
  const wsUrl = "ws://localhost:1/ws";
  window.goat2Host = { wsUrl, token: "fixture-a", onHostEndpointChanged(cb) { next = cb; return () => {}; } };
  const host = createHostFromLocation(loc(""))!;
  try {
    host.client.sendMessage({ threadId: "t" }, "held draft", "followup");
    next({ wsUrl, token: "fixture-b" });
    expect(host.client.getSnapshot().intentionallyClosed).toBe(true);
    expect(host.localSession!.getSnapshot().client.getSnapshot().outbox).toEqual([]);
  } finally {
    blocked.mockRestore();
    host.localSession?.getSnapshot().client.close();
    delete window.goat2Host;
  }
});

it("reuses the pending ticket on the first account confirmation without reusing another account's queue", () => {
  const request = vi.fn(() => new Promise<Response>(() => {}));
  vi.stubGlobal("fetch", request);
  const host = createHostFromLocation(loc("?host=ws://localhost:1/ws&token=parallel-fixture"))!;
  const session = host.localSession!;
  const stop = session.subscribe(() => {});
  try {
    expect(host.client.storageScope).toMatch(/^volatile:/);
    confirmHostAccount({ baseUrl: "http://localhost:1", token: "parallel-fixture" }, "a");
    const a = session.getSnapshot().client;
    expect(a.storageScope).not.toMatch(/^volatile:/);
    expect(request).toHaveBeenCalledTimes(1);
    confirmHostAccount({ baseUrl: "http://localhost:1", token: "parallel-fixture" }, "b");
    expect(session.getSnapshot().client.storageScope).not.toBe(a.storageScope);
    expect(a.getSnapshot().intentionallyClosed).toBe(true);
    expect(request).toHaveBeenCalledTimes(2);
  } finally {
    session.getSnapshot().client.close();
    stop();
    vi.unstubAllGlobals();
  }
});

it("uses the first authoritative account answer and fences a signed-out renderer", async () => {
  const account = await import("../auth/cloudAccountClient.ts");
  const config = { baseUrl: "http://localhost:1", token: "status-fixture" };
  account.__resetCloudAccountStoreForTests({
    config,
    fetchImpl: async () => new Response(JSON.stringify({ authenticated: true, account: { accountId: "first" } })),
  });
  const host = createHostFromLocation(loc("?host=ws://localhost:1/ws&token=status-fixture"))!;
  const session = host.localSession!;
  const stop = session.subscribe(() => {});
  try {
    expect(session.getSnapshot().client.storageScope).toMatch(/^volatile:/);
    await account.refreshCloudAccountStatus();
    const first = session.getSnapshot().client;
    expect(first.storageScope).not.toMatch(/^volatile:/);
    account.applyCloudAccountStatusUpdate(account.parseCloudAccountStatus({ authenticated: true, account: { accountId: "second" } })!);
    const second = session.getSnapshot().client;
    expect(second.storageScope).not.toBe(first.storageScope);
    expect(first.getSnapshot().intentionallyClosed).toBe(true);
    account.applyCloudAccountStatusUpdate(account.parseCloudAccountStatus({ authenticated: false })!);
    expect(second.getSnapshot().intentionallyClosed).toBe(true);
    expect(session.getSnapshot().client.storageScope).toMatch(/^volatile:/);
  } finally {
    stop();
    session.getSnapshot().client.close();
    account.__resetCloudAccountStoreForTests();
  }
});

it("does not expose queued messages or prompt recall to another owner during a switch", async () => {
  const { recordSentPrompt, getRecordedPrompts } = await import("../composer/composerPromptHistory.ts");
  const config = { baseUrl: "http://localhost:1", token: "recall-fixture" };
  confirmHostAccount(config, "a");
  const host = createHostFromLocation(loc("?host=ws://localhost:1/ws&token=recall-fixture"))!;
  const session = host.localSession!;
  const stop = session.subscribe(() => {});
  try {
    const a = session.getSnapshot().client;
    a.sendMessage({ threadId: "shared" }, "held privately", "followup");
    recordSentPrompt("shared", "recall only by A", a);
    expect(getRecordedPrompts(null, a)).toContain("recall only by A");
    const restored = createHostFromLocation(loc("?host=ws://localhost:1/ws&token=recall-fixture"))!;
    try {
      expect(getRecordedPrompts(null, restored.client)).toContain("recall only by A");
      expect(restored.client.getSnapshot().outbox.map((entry) => entry.text)).toContain("held privately");
    } finally {
      restored.client.close();
    }
    confirmHostAccount(config, "b");
    const b = session.getSnapshot().client;
    expect.soft(getRecordedPrompts(null, b)).toEqual([]);
    expect.soft(getRecordedPrompts("shared", b)).toEqual([]);
    expect.soft(JSON.stringify(localStorage)).not.toContain("held privately");
    expect.soft(JSON.stringify(localStorage)).not.toContain("recall only by A");
  } finally {
    stop();
    session.getSnapshot().client.close();
    localStorage.clear();
  }
});
