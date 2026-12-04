// @vitest-environment jsdom
import { scopeThreadRef } from "@goat/client-runtime/environment";
import { ThreadId } from "@goat/contracts";
import type { ClientFrame, HostFrame, ThreadCard } from "@goat2/contracts-rs";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { HostClient } from "../../../../host/client";
import { demoWorld } from "../../../../host/demoWorld";
import { HostProvider } from "../../../../host/HostProvider";
import { memoryStorage } from "../../../../host/outbox";
import { threadKey } from "../../../../host/threadIdentity";
import type { ConnectionState, Transport } from "../../../../host/transport";
import { resetDeviceStateStoreForTests } from "../../state/device";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import { V1DeviceTab } from "./V1DeviceTab";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

class IdleTransport implements Transport {
  state: ConnectionState = "closed";
  private stateCbs = new Set<(state: ConnectionState) => void>();
  send(_frame: ClientFrame) {}
  onFrame(_cb: (frame: HostFrame) => void) {
    return () => {};
  }
  onState(cb: (state: ConnectionState) => void) {
    this.stateCbs.add(cb);
    return () => {
      this.stateCbs.delete(cb);
    };
  }
  open() {
    this.state = "open";
    for (const cb of this.stateCbs) cb("open");
  }
  close() {
    this.state = "closed";
    for (const cb of this.stateCbs) cb("closed");
  }
}

const machine = { nodeId: "remote-node", name: "mac-studio" };
const base = Object.values(demoWorld().threads)[0]!.card;
const remoteCard: ThreadCard = { ...base, id: "remote-thread", machine };

function makeClient(cards: Record<string, ThreadCard>) {
  const transport = new IdleTransport();
  const client = new HostClient(transport, {
    outbox: memoryStorage(),
    cache: { load: () => ({ cards, bots: {}, lines: {} }), save: () => {} },
    demo: "test",
  });
  transport.open();
  return client;
}

describe("V1DeviceTab for a thread on another machine", () => {
  const originalFetch = globalThis.fetch;
  // This machine's host has a booted simulator; a remote thread must never show it.
  const localState = {
    hosts: [{ id: "local", kind: "local", label: "This machine", platforms: [{ platform: "ios", available: true }], hubInstalled: true, agentDeviceInstalled: false }],
    hostStatus: "ready",
    hostStatuses: { local: { status: "ready" } },
    devices: [{ hostId: "local", id: "SIM-LOCAL", platform: "ios", name: "iPhone 18 Pro", version: "iOS 26.0", booted: true, physical: false }],
    sessions: [],
    onboardingCompleted: true,
    agentAccessEnabled: false,
    hubBasePath: "/api/device-hub",
    revision: 1,
  };
  const fetchMock = vi.fn(async () => new Response(JSON.stringify(localState), { status: 200, headers: { "Content-Type": "application/json" } }));

  beforeEach(() => {
    resetDeviceStateStoreForTests();
    fetchMock.mockClear();
    window.goat2Host = { wsUrl: "ws://127.0.0.1:49201/ws", token: "secret-bearer" };
    globalThis.fetch = fetchMock as unknown as typeof fetch;
  });

  afterEach(() => {
    resetDeviceStateStoreForTests();
    delete window.goat2Host;
    globalThis.fetch = originalFetch;
    document.body.innerHTML = "";
  });

  it("says where the thread runs and never shows this machine's simulators", async () => {
    const client = makeClient({ [threadKey(remoteCard.id, machine)]: remoteCard });
    const box = document.createElement("div");
    document.body.append(box);
    const root = createRoot(box);
    await act(async () => {
      root.render(
        <HostProvider value={{ client, now: () => new Date(), desktop: false, build: null }}>
          <V1DeviceTab
            mode="inline"
            threadRef={scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make(remoteCard.id))}
            surface={{ id: "device", kind: "device" }}
            visible
          />
        </HostProvider>,
      );
      await Promise.resolve();
    });

    const status = box.querySelector('[data-right-panel="device"] [role="status"]');
    expect(status?.textContent).toBe(
      "This thread runs on mac-studio. Device view for threads on other machines isn't available yet.",
    );
    expect(box.textContent).not.toContain("iOS Simulators");
    expect(box.textContent).not.toContain("iPhone 18 Pro");
    // The local host's device list is never asked for.
    expect(fetchMock).not.toHaveBeenCalled();

    await act(async () => root.unmount());
    client.close?.();
  });
});
