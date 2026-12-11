// @vitest-environment jsdom
import { scopeThreadRef } from "@goat2/client-runtime/environment";
import { ThreadId } from "@goat2/contracts";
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

  function remoteClient(remoteDevices: boolean, remoteState: unknown) {
    const sent: ClientFrame[] = [];
    const frameCbs = new Set<(frame: HostFrame) => void>();
    const emit = (frame: HostFrame) => {
      for (const cb of [...frameCbs]) cb(frame);
    };
    const transport: Transport = {
      state: "open",
      onFrame(cb) {
        frameCbs.add(cb);
        return () => frameCbs.delete(cb);
      },
      onState() {
        return () => {};
      },
      close() {},
      send(frame: ClientFrame) {
        sent.push(frame);
        if (frame.type === "subscribe_host_status") {
          queueMicrotask(() =>
            emit({
              type: "host_status",
              subId: frame.subId,
              pressure: { level: "ok", since: "2026-12-08T00:00:00.000Z", reasons: [] },
              disk: { level: "ok", availableBytes: 100_000_000_000, totalBytes: 500_000_000_000 },
              admission: { running: 0, waiting: 0, maxRuns: null },
              remoteSettings: true,
              remoteDevices,
            } as unknown as HostFrame),
          );
          return;
        }
        if (frame.type === "device_settings") {
          const reqId = (frame as { reqId: string }).reqId;
          queueMicrotask(() =>
            emit({ type: "command_result", reqId, ok: true, value: { deviceSettings: remoteState } } as unknown as HostFrame),
          );
        }
      },
    };
    const client = new HostClient(transport, {
      outbox: memoryStorage(),
      cache: { load: () => ({ cards: { [threadKey(remoteCard.id, machine)]: remoteCard }, bots: {}, lines: {} }), save: () => {} },
      demo: "test",
    });
    return { client, sent };
  }

  async function renderTab(client: HostClient) {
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
    return { box, root };
  }

  it("reads the thread's devices on that machine over Pen 2 and never shows this machine's simulators", async () => {
    const remoteState = {
      ...localState,
      hosts: [{ ...localState.hosts[0], label: "mac-studio" }],
      devices: [
        { hostId: "local", id: "UDID-STUDIO", platform: "ios", name: "Studio iPhone", version: "iOS 26.1", booted: true, physical: true, waitAuth: { reason: "Face ID", threadId: remoteCard.id } },
        { hostId: "local", id: "EMU-1", platform: "android", name: "Pixel Emulator", version: "Android 16", booted: true, physical: false },
      ],
      sessions: [
        { hostId: "local", deviceId: "UDID-STUDIO", platform: "ios", threadId: remoteCard.id },
        { hostId: "local", deviceId: "EMU-1", platform: "android", threadId: "another-thread" },
      ],
    };
    const { client, sent } = remoteClient(true, remoteState);
    const { box, root } = await renderTab(client);

    await vi.waitFor(() => expect(box.querySelector("[data-remote-device-session]")).not.toBeNull());
    const view = box.querySelector('[data-right-panel="device"] [data-remote-device-view]');
    expect(view?.textContent).toContain("Devices on mac-studio");
    const sessions = [...box.querySelectorAll("[data-remote-device-session]")].map((row) => row.textContent);
    expect(sessions).toHaveLength(1);
    expect(sessions[0]).toContain("Studio iPhone");
    expect(sessions[0]).toContain("Waiting for you: Face ID");
    // Another thread's device on that machine is listed as running, not as this thread's.
    expect(box.querySelector("[data-remote-device-running]")?.textContent).toContain("Pixel Emulator");
    expect(box.textContent).not.toContain("isn't available yet");
    expect(box.textContent).not.toContain("iPhone 18 Pro");
    const reads = sent.filter(
      (frame) =>
        frame.type === "device_settings" &&
        (frame as unknown as { machine?: { nodeId: string } }).machine?.nodeId === "remote-node" &&
        (frame as unknown as { request: { kind: string } }).request.kind === "state",
    );
    expect(reads.length).toBeGreaterThan(0);
    // The local host's device list is never asked for.
    expect(fetchMock).not.toHaveBeenCalled();

    await act(async () => root.unmount());
    client.close?.();
  });

  it("says where the thread runs when this host cannot read that machine's devices", async () => {
    const { client, sent } = remoteClient(false, localState);
    const { box, root } = await renderTab(client);
    await vi.waitFor(() =>
      expect(box.querySelector('[data-right-panel="device"] [role="status"]')?.textContent).toBe(
        "This thread runs on mac-studio. Showing its devices here needs a newer GOAT on this machine.",
      ),
    );
    expect(sent.some((frame) => frame.type === "device_settings")).toBe(false);
    expect(fetchMock).not.toHaveBeenCalled();
    await act(async () => root.unmount());
    client.close?.();
  });

  it("never shows this machine's simulators while the host has not answered yet", async () => {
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
    expect(status?.textContent).toBe("Reading devices on mac-studio…");
    expect(box.textContent).not.toContain("iOS Simulators");
    expect(box.textContent).not.toContain("iPhone 18 Pro");
    // The local host's device list is never asked for.
    expect(fetchMock).not.toHaveBeenCalled();

    await act(async () => root.unmount());
    client.close?.();
  });
});
