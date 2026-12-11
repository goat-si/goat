// @vitest-environment jsdom
// Adapted from v1 apps/web/src/components/preview/agentOpenedPreviews.test.ts @ 916b5ccc1b2 ("applyDeviceSnapshot"):
// GOAT 2 has no mini player, so only the right-panel device tab is checked; the SSE cases drive the live seam store.
import { scopedThreadKey, scopeThreadRef } from "~/runtime-overrides/client-runtime/environment/index.ts";
import {
  DeviceHostId,
  DeviceId,
  type DeviceServiceState,
  type DeviceSession,
  EnvironmentId,
  ThreadId,
} from "@goat2/contracts";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { useRightPanelStore } from "../rightPanelStore";
import { deviceOpen, resetDeviceStateStoreForTests, subscribeDeviceState } from "../state/device";
import { GOAT2_ENVIRONMENT_ID } from "../environment";
import {
  applyDeviceSnapshot,
  resetDeviceSessionBaselinesForTests,
  watchEnvironmentDevices,
} from "./agentOpenedDevices";

const HOST_ID = DeviceHostId.make("local");
const DEVICE_ID = DeviceId.make("SIM-18-PRO");
const ref = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("thread-1"));
const otherRef = scopeThreadRef(GOAT2_ENVIRONMENT_ID, ThreadId.make("thread-2"));
const panel = { sheetLayout: false };

const device = {
  hostId: HOST_ID,
  id: DEVICE_ID,
  platform: "ios",
  name: "iPhone 18 Pro",
  version: "iOS 26.0",
  booted: true,
  physical: false,
} as const;

const session: DeviceSession = {
  threadId: ref.threadId,
  hostId: HOST_ID,
  deviceId: DEVICE_ID,
  platform: "ios",
  openedAt: "2026-12-04T00:00:00.000Z",
};

function deviceState(input: {
  readonly sessions?: ReadonlyArray<DeviceSession>;
  readonly devices?: ReadonlyArray<typeof device>;
  readonly revision?: number;
}): DeviceServiceState {
  return {
    hosts: [],
    hostStatus: "ready",
    hostStatuses: {},
    devices: input.devices ?? [device],
    sessions: input.sessions ?? [],
    onboardingCompleted: true,
    agentAccessEnabled: true,
    hubBasePath: "/api/device-hub",
    revision: input.revision ?? 0,
  };
}

const deviceTabs = (threadRef: typeof ref) =>
  useRightPanelStore
    .getState()
    .byThreadKey[scopedThreadKey(threadRef)]?.surfaces.filter((surface) => surface.kind === "device");
const activeSurfaceId = (threadRef: typeof ref) =>
  useRightPanelStore.getState().byThreadKey[scopedThreadKey(threadRef)]?.activeSurfaceId ?? null;

const TAB_ID = "device:local:SIM-18-PRO";

beforeEach(() => {
  resetDeviceSessionBaselinesForTests();
  useRightPanelStore.setState({ byThreadKey: {} });
});

describe("applyDeviceSnapshot", () => {
  it("treats the first snapshot as a baseline and opens sessions that start later, once", () => {
    applyDeviceSnapshot(ref.environmentId, deviceState({ sessions: [session] }), panel);
    expect(deviceTabs(ref)).toBeUndefined();

    applyDeviceSnapshot(ref.environmentId, deviceState({}), panel);
    applyDeviceSnapshot(ref.environmentId, deviceState({ sessions: [session] }), panel);
    applyDeviceSnapshot(ref.environmentId, deviceState({ sessions: [session] }), panel);
    expect(deviceTabs(ref)?.map((surface) => surface.id)).toEqual([TAB_ID]);
    expect(deviceTabs(ref)?.[0]?.target).toEqual({
      hostId: HOST_ID,
      deviceId: DEVICE_ID,
      platform: "ios",
      name: "iPhone 18 Pro",
    });
    expect(activeSurfaceId(ref)).toBe(TAB_ID);
    expect(useRightPanelStore.getState().byThreadKey[scopedThreadKey(ref)]?.isOpen).toBe(true);
  });

  it("does not reopen a device tab the person closed", () => {
    applyDeviceSnapshot(ref.environmentId, deviceState({}), panel);
    applyDeviceSnapshot(ref.environmentId, deviceState({ sessions: [session] }), panel);
    useRightPanelStore.getState().closeSurface(ref, TAB_ID);
    applyDeviceSnapshot(ref.environmentId, deviceState({}), panel);
    applyDeviceSnapshot(
      ref.environmentId,
      deviceState({ sessions: [{ ...session, openedAt: "2026-12-04T00:05:00.000Z" }] }),
      panel,
    );
    expect(deviceTabs(ref)).toEqual([]);
  });

  it("opens a session once its device summary arrives", () => {
    applyDeviceSnapshot(ref.environmentId, deviceState({}), panel);
    applyDeviceSnapshot(ref.environmentId, deviceState({ sessions: [session], devices: [] }), panel);
    expect(deviceTabs(ref)).toBeUndefined();
    applyDeviceSnapshot(ref.environmentId, deviceState({ sessions: [session] }), panel);
    expect(deviceTabs(ref)?.[0]?.target?.name).toBe("iPhone 18 Pro");
  });

  it("opens a session that ended and reopened between two snapshots", () => {
    applyDeviceSnapshot(ref.environmentId, deviceState({ sessions: [session] }), panel);
    const reopened = { ...session, openedAt: "2026-12-04T00:05:00.000Z" };
    applyDeviceSnapshot(ref.environmentId, deviceState({ sessions: [reopened] }), panel);
    expect(deviceTabs(ref)).toHaveLength(1);
  });

  it("opens the tab in the session's own thread only", () => {
    applyDeviceSnapshot(ref.environmentId, deviceState({ sessions: [session] }), panel);
    applyDeviceSnapshot(
      ref.environmentId,
      deviceState({ sessions: [session, { ...session, threadId: otherRef.threadId }] }),
      panel,
    );
    expect(deviceTabs(otherRef)).toHaveLength(1);
    expect(deviceTabs(ref)).toBeUndefined();
  });

  it("keeps baselines isolated by environment and opens nothing in sheet layouts", () => {
    const otherEnv = EnvironmentId.make("env-2");
    applyDeviceSnapshot(otherEnv, deviceState({}), panel);
    applyDeviceSnapshot(ref.environmentId, deviceState({ sessions: [session] }), panel);
    expect(deviceTabs(ref)).toBeUndefined();

    applyDeviceSnapshot(ref.environmentId, deviceState({}), panel);
    applyDeviceSnapshot(ref.environmentId, deviceState({ sessions: [session] }), { sheetLayout: true });
    expect(deviceTabs(ref)).toBeUndefined();
  });
});

class FakeEventSource {
  readonly url: string;
  static instances: FakeEventSource[] = [];
  closed = false;
  onerror: ((event: Event) => void) | null = null;
  private listeners = new Map<string, Set<(event: MessageEvent) => void>>();
  constructor(url: string) {
    this.url = url;
    FakeEventSource.instances.push(this);
  }
  addEventListener(type: string, listener: (event: MessageEvent) => void): void {
    const set = this.listeners.get(type) ?? new Set();
    set.add(listener);
    this.listeners.set(type, set);
  }
  emit(type: string, data: unknown): void {
    for (const listener of this.listeners.get(type) ?? []) listener({ data: JSON.stringify(data) } as MessageEvent);
  }
  close(): void {
    this.closed = true;
  }
}

const json = (payload: unknown) =>
  new Response(JSON.stringify(payload), { status: 200, headers: { "Content-Type": "application/json" } });

describe("watchEnvironmentDevices (live device SSE)", () => {
  const originalFetch = globalThis.fetch;
  const originalEventSource = globalThis.EventSource;
  let openResponse: ((response: Response) => void) | null = null;
  let hostState = deviceState({ revision: 1 });

  async function startWatching() {
    const stop = watchEnvironmentDevices(GOAT2_ENVIRONMENT_ID);
    let initialStateLoaded = false;
    const unsubscribe = subscribeDeviceState(GOAT2_ENVIRONMENT_ID, () => {
      initialStateLoaded = true;
    });
    await vi.waitFor(() => {
      expect(initialStateLoaded).toBe(true);
      expect(FakeEventSource.instances[0]).toBeDefined();
    });
    unsubscribe();
    return { stop, source: FakeEventSource.instances[0]! };
  }

  beforeEach(() => {
    FakeEventSource.instances = [];
    resetDeviceStateStoreForTests();
    window.goat2Host = { wsUrl: "ws://127.0.0.1:49201/ws", token: "secret-bearer" };
    globalThis.EventSource = FakeEventSource as unknown as typeof EventSource;
    openResponse = null;
    hostState = deviceState({ revision: 1 });
    globalThis.fetch = vi.fn((input: RequestInfo | URL) => {
      const url = String(input);
      if (url.endsWith("/api/device/state")) return Promise.resolve(json(hostState));
      if (url.endsWith("/api/device-hub/ticket")) {
        return Promise.resolve(json({ ticket: "t", expiresAtMs: Date.now() + 60_000, expiresInSecs: 60 }));
      }
      if (url.endsWith("/api/device/open")) {
        return new Promise<Response>((resolve) => {
          openResponse = resolve;
        });
      }
      return Promise.resolve(json({}));
    }) as typeof fetch;
  });

  afterEach(() => {
    resetDeviceStateStoreForTests();
    delete window.goat2Host;
    globalThis.fetch = originalFetch;
    globalThis.EventSource = originalEventSource;
  });

  it("opens the device tab when an agent opens a device for a thread", async () => {
    const { stop, source } = await startWatching();
    expect(source).toBeDefined();
    expect(deviceTabs(ref)).toBeUndefined();

    source?.emit("state", deviceState({ sessions: [session], revision: 2 }));
    source?.emit("state", deviceState({ sessions: [session], revision: 3 }));
    expect(deviceTabs(ref)?.map((surface) => surface.id)).toEqual([TAB_ID]);
    stop();
    expect(source?.closed).toBe(true);
  });

  it("leaves a device the person opened from the panel to the panel", async () => {
    const { stop, source } = await startWatching();
    const opening = deviceOpen(
      { threadId: ref.threadId, hostId: HOST_ID, deviceId: DEVICE_ID, platform: "ios" },
      GOAT2_ENVIRONMENT_ID,
    );
    await vi.waitFor(() => expect(openResponse).not.toBeNull());
    // The host's state event can arrive before the open request answers.
    source?.emit("state", deviceState({ sessions: [session], revision: 2 }));
    openResponse?.(json(session));
    await opening;
    source?.emit("state", deviceState({ sessions: [session], revision: 3 }));
    expect(deviceTabs(ref)).toBeUndefined();

    // A later agent session on the same device still opens.
    source?.emit("state", deviceState({ sessions: [], revision: 4 }));
    source?.emit(
      "state",
      deviceState({ sessions: [{ ...session, openedAt: "2026-12-04T00:09:00.000Z" }], revision: 5 }),
    );
    expect(deviceTabs(ref)).toHaveLength(1);
    stop();
  });

  it("still opens an agent's session that started while the person's open request failed", async () => {
    const { stop, source } = await startWatching();
    const opening = deviceOpen(
      { threadId: ref.threadId, hostId: HOST_ID, deviceId: DEVICE_ID, platform: "ios" },
      GOAT2_ENVIRONMENT_ID,
    );
    await vi.waitFor(() => expect(openResponse).not.toBeNull());
    hostState = deviceState({ sessions: [session], revision: 2 });
    source?.emit("state", hostState);
    expect(deviceTabs(ref)).toBeUndefined();

    openResponse?.(new Response(JSON.stringify({ error: "boot failed" }), { status: 500 }));
    await expect(opening).rejects.toThrow("boot failed");
    await vi.waitFor(() => expect(deviceTabs(ref)?.map((surface) => surface.id)).toEqual([TAB_ID]));
    stop();
  });
});
