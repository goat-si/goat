// Push-based chrome.runtime.connect hub for open extension popup views.
// Scoped per ChromeGlobalApi instance via WeakMap so multiple test controllers stay isolated.

import { POPUP_PORT_NAME, type BridgeUiSnapshot, type PopupPushMessage } from "./protocol.ts";

interface PopupHub {
  readonly api: ChromeGlobalApi;
  ready: Promise<void>;
  buildSnapshot: () => Promise<BridgeUiSnapshot>;
  readonly ports: Set<chrome.runtime.Port>;
  pushInFlight: boolean;
  pushQueued: boolean;
  /** Monotonic snapshot generation; prevents slower in-flight builds from overwriting a newer broadcast. */
  generation: number;
}

const hubs = new WeakMap<ChromeGlobalApi, PopupHub>();

function deliverToPort(ports: Set<chrome.runtime.Port>, port: chrome.runtime.Port, payload: PopupPushMessage): void {
  try {
    port.postMessage(payload);
  } catch {
    ports.delete(port);
    try {
      port.disconnect();
    } catch {
      // Port is already closed.
    }
  }
}

function deliverSnapshot(hub: PopupHub, snapshot: BridgeUiSnapshot): void {
  const payload: PopupPushMessage = { type: "goat.ui.snapshot", snapshot };
  for (const port of [...hub.ports]) {
    deliverToPort(hub.ports, port, payload);
  }
}

async function flushPush(hub: PopupHub): Promise<void> {
  if (hub.pushInFlight) {
    hub.pushQueued = true;
    return;
  }
  hub.pushInFlight = true;
  try {
    do {
      hub.pushQueued = false;
      if (hub.ports.size === 0) return;
      const gen = (hub.generation += 1);
      await hub.ready;
      if (hub.ports.size === 0 || gen !== hub.generation) continue;
      const snapshot = await hub.buildSnapshot();
      if (gen !== hub.generation) continue;
      deliverSnapshot(hub, snapshot);
    } while (hub.pushQueued && hub.ports.size > 0);
  } catch {
    // Snapshot build failures leave connected popups untouched until the next push or action.
  } finally {
    hub.pushInFlight = false;
  }
}

/** Registers chrome.runtime.onConnect synchronously once per runtime API instance and updates active controller state. */
export function attachPopupPortHub(
  api: ChromeGlobalApi,
  ready: Promise<void>,
  buildSnapshot: () => Promise<BridgeUiSnapshot>,
): void {
  const existing = hubs.get(api);
  if (existing) {
    existing.ready = ready;
    existing.buildSnapshot = buildSnapshot;
    return;
  }
  const hub: PopupHub = {
    api,
    ready,
    buildSnapshot,
    ports: new Set(),
    pushInFlight: false,
    pushQueued: false,
    generation: 0,
  };
  hubs.set(api, hub);

  api.runtime.onConnect?.addListener((port) => {
    if (port.name !== POPUP_PORT_NAME || port.sender?.id !== hub.api.runtime.id) {
      return;
    }
    hub.ports.add(port);
    const onDisconnect = (): void => {
      hub.ports.delete(port);
      port.onDisconnect.removeListener(onDisconnect);
    };
    port.onDisconnect.addListener(onDisconnect);
    void flushPush(hub);
  });
}

/** Schedules a coalesced snapshot push to every connected popup port. */
export function notifyPopupPorts(api: ChromeGlobalApi): void {
  const hub = hubs.get(api);
  if (!hub || hub.ports.size === 0) return;
  void flushPush(hub);
}

/** Immediately pushes a freshly built snapshot and supersedes any older in-flight snapshot build. */
export function broadcastPopupSnapshot(api: ChromeGlobalApi, snapshot: BridgeUiSnapshot): void {
  const hub = hubs.get(api);
  if (!hub || hub.ports.size === 0) return;
  hub.generation += 1;
  deliverSnapshot(hub, snapshot);
}
