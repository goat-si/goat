// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { HostClient } from "../../../host/client.ts";
import { HostProvider } from "../../../host/HostProvider.tsx";
import { memoryStorage } from "../../../host/outbox.ts";
import type { ConnectionState, Transport } from "../../../host/transport.ts";
import type { ClientFrame, HostFrame } from "../../../host/wire.ts";
import { DEFAULT_HOST_SETTINGS } from "./generalSettingsHost.ts";
import {
  initialStatusForClient,
  useHostSettingsFeed,
  type HostSettingsFeedState,
  type UseHostSettingsFeedOptions,
} from "./hostSettingsFeed.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

class ManualTransport implements Transport {
  state: ConnectionState;
  readonly sent: ClientFrame[] = [];
  private stateCbs = new Set<(s: ConnectionState) => void>();
  private frameCbs = new Set<(f: HostFrame) => void>();

  constructor(initial: ConnectionState = "open") {
    this.state = initial;
  }
  send(frame: ClientFrame) {
    this.sent.push(frame);
  }
  onState(cb: (s: ConnectionState) => void) {
    this.stateCbs.add(cb);
    return () => {
      this.stateCbs.delete(cb);
    };
  }
  onFrame(cb: (f: HostFrame) => void) {
    this.frameCbs.add(cb);
    return () => {
      this.frameCbs.delete(cb);
    };
  }
  close() {
    this.setState("closed");
  }
  setState(next: ConnectionState) {
    this.state = next;
    for (const cb of [...this.stateCbs]) cb(next);
  }
  emit(frame: HostFrame) {
    for (const cb of [...this.frameCbs]) cb(frame);
  }
  lastSettingsSubId(): string | undefined {
    return [...this.sent]
      .reverse()
      .find((f): f is Extract<ClientFrame, { type: "subscribe_settings" }> => f.type === "subscribe_settings")
      ?.subId;
  }
}

let cleanup: (() => void) | null = null;

afterEach(() => {
  cleanup?.();
  cleanup = null;
  document.body.innerHTML = "";
});

async function flush(ms = 25) {
  await act(async () => {
    await new Promise((resolve) => setTimeout(resolve, ms));
  });
}

function mountFeed(client: HostClient | null, options?: UseHostSettingsFeedOptions) {
  let latest!: HostSettingsFeedState;
  function Probe() {
    latest = useHostSettingsFeed(options);
    return null;
  }
  const container = document.createElement("div");
  document.body.appendChild(container);
  const root = createRoot(container);
  const renderWith = (nextClient: HostClient | null) => {
    const inner = createElement(Probe);
    const tree = nextClient
      ? createElement(HostProvider, {
          value: { client: nextClient, now: () => new Date("2026-11-30T09:00:00.000Z"), desktop: true, build: null },
          children: inner,
        })
      : inner;
    act(() => root.render(tree));
  };
  renderWith(client);
  cleanup = () => {
    act(() => root.unmount());
    container.remove();
  };
  return { get: () => latest, rerender: renderWith };
}

describe("hostSettingsFeed", () => {
  it("computes initialStatusForClient across null, closed, connecting, and open clients", () => {
    expect(initialStatusForClient(null)).toBe("unavailable");

    const tClosed = new ManualTransport("closed");
    const cClosed = new HostClient(tClosed, { outbox: memoryStorage(), cache: null, demo: null });
    expect(initialStatusForClient(cClosed)).toBe("unavailable");
    cClosed.close();

    const tConnecting = new ManualTransport("connecting");
    const cConnecting = new HostClient(tConnecting, { outbox: memoryStorage(), cache: null, demo: null });
    expect(initialStatusForClient(cConnecting)).toBe("loading");
    tConnecting.setState("open");
    tConnecting.setState("connecting");
    expect(initialStatusForClient(cConnecting)).toBe("unavailable");
    cConnecting.close();

    const tOpen = new ManualTransport("open");
    const cOpen = new HostClient(tOpen, { outbox: memoryStorage(), cache: null, demo: null });
    expect(initialStatusForClient(cOpen)).toBe("loading");
    cOpen.close();
  });

  it("tracks loading -> live -> disconnect -> reconnect -> refusal and invokes lifecycle callbacks", async () => {
    const onReset = vi.fn();
    const onLiveFrame = vi.fn();
    const onRefused = vi.fn();

    const transport = new ManualTransport("open");
    const client = new HostClient(transport, { outbox: memoryStorage(), cache: null, demo: null });

    const feed = mountFeed(client, { onReset, onLiveFrame, onRefused });
    expect(onReset).toHaveBeenCalledTimes(1);
    expect(feed.get().status).toBe("loading");
    expect(feed.get().liveSettings).toBeNull();

    act(() => {
      transport.emit({
        type: "settings",
        subId: transport.lastSettingsSubId()!,
        settings: { ...DEFAULT_HOST_SETTINGS, threadTitleInstructions: "Concise" },
      });
    });
    expect(feed.get().status).toBe("live");
    expect(feed.get().liveSettings?.threadTitleInstructions).toBe("Concise");
    expect(onLiveFrame).toHaveBeenCalledTimes(1);

    // Disconnect -> unavailable
    act(() => transport.setState("closed"));
    await flush();
    expect(feed.get().status).toBe("unavailable");

    // Reopen -> loading, then explicit refusal -> unavailable + onRefused
    act(() => transport.setState("open"));
    await flush();
    expect(feed.get().status).toBe("loading");

    act(() => {
      transport.emit({
        type: "error",
        subId: transport.lastSettingsSubId()!,
        code: "not_available",
        message: "disabled",
      });
    });
    expect(feed.get().status).toBe("unavailable");
    expect(feed.get().liveSettings).toBeNull();
    expect(onRefused).toHaveBeenCalledTimes(1);

    // Swapping client to null resets cleanly
    feed.rerender(null);
    expect(onReset).toHaveBeenCalledTimes(2);
    expect(feed.get().status).toBe("unavailable");
    expect(feed.get().client).toBeNull();

    client.close();
  });
});
