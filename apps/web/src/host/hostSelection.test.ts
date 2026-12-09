// @vitest-environment jsdom
import { describe, expect, it, vi } from "vitest";
import { createHostFromLocation, loadHostFromLocation } from "./HostProvider.tsx";
import { hostAuthToken, hostHttpBase } from "./hostHttpBase.ts";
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
