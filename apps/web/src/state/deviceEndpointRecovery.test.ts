// @vitest-environment jsdom
import { DeviceHostId, DeviceId, EnvironmentId, type DeviceServiceState } from "@goat2/contracts";
import { afterEach, describe, expect, it, vi } from "vitest";

import type { DesktopHostEndpoint } from "../host/desktopHostEndpoint.ts";
import { resetDeviceStateStoreForTests, subscribeDeviceState } from "./device.ts";

const ENV_ID = EnvironmentId.make("goat2-local");
const HOST_ID = DeviceHostId.make("local");

function sampleState(): DeviceServiceState {
  return {
    hosts: [
      {
        id: HOST_ID,
        kind: "local",
        label: "This machine",
        platforms: [{ platform: "ios", available: true }],
        hubInstalled: true,
        agentDeviceInstalled: false,
      },
    ],
    hostStatus: "ready",
    hostStatuses: { [HOST_ID]: { status: "ready" } },
    devices: [
      {
        hostId: HOST_ID,
        id: DeviceId.make("SIM-18-PRO"),
        platform: "ios",
        name: "iPhone 18 Pro",
        version: "iOS 26.0",
        booted: false,
        physical: false,
      },
    ],
    sessions: [],
    onboardingCompleted: true,
    agentAccessEnabled: false,
    hubBasePath: "/api/device-hub",
    revision: 1,
  };
}

describe("device state host-endpoint recovery", () => {
  afterEach(() => {
    resetDeviceStateStoreForTests();
    vi.unstubAllGlobals();
    delete (window as { goat2Host?: unknown }).goat2Host;
  });

  it("fetches device state when the desktop endpoint becomes ready", async () => {
    let endpoint: DesktopHostEndpoint = { wsUrl: null, token: null, status: "pending" };
    const endpointListeners = new Set<(next: DesktopHostEndpoint) => void>();
    (window as { goat2Host?: unknown }).goat2Host = {
      getHostEndpoint: () => endpoint,
      onHostEndpointChanged: (listener: (next: DesktopHostEndpoint) => void) => {
        endpointListeners.add(listener);
        return () => endpointListeners.delete(listener);
      },
    };
    const fetchMock = vi.fn(async () => new Response(JSON.stringify(sampleState()), {
      status: 200,
      headers: { "Content-Type": "application/json" },
    }));
    vi.stubGlobal("fetch", fetchMock);

    const unsubscribe = subscribeDeviceState(ENV_ID, vi.fn());
    await Promise.resolve();
    expect(fetchMock).not.toHaveBeenCalled();

    endpoint = { wsUrl: "ws://127.0.0.1:43876/ws", token: null, status: "ready" };
    for (const listener of endpointListeners) listener(endpoint);

    await vi.waitFor(() => {
      expect(fetchMock).toHaveBeenCalledWith(
        "http://127.0.0.1:43876/api/device/state",
        expect.objectContaining({ method: "GET", cache: "no-store" }),
      );
    });
    unsubscribe();
  });
});
