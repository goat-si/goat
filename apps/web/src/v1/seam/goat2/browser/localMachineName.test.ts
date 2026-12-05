// @vitest-environment jsdom
// The engine pill names the machine this window's host runs on, from the host's fleet snapshot on the open connection
// (PRD part3/engines.md:181 "engine + device"), and names none before that snapshot arrives or after the connection drops.
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import type { FleetSnapshot } from "@goat2/contracts-rs";

type Feed = { readonly snapshot: FleetSnapshot | null; readonly unavailable: string | null };

class FakeClient {
  private watchers = new Set<(feed: Feed) => void>();
  private listeners = new Set<() => void>();
  private connectionListeners = new Set<() => void>();
  private snap = { connection: "open" };
  subscribe = (cb: () => void) => { this.listeners.add(cb); return () => this.listeners.delete(cb); };
  subscribeConnection = (cb: () => void) => { this.connectionListeners.add(cb); return () => this.connectionListeners.delete(cb); };
  getSnapshot = () => this.snap;
  watchFleet(cb: (feed: Feed) => void) { this.watchers.add(cb); return () => this.watchers.delete(cb); }
  publish(feed: Feed) { for (const cb of this.watchers) cb(feed); }
  drop() {
    this.snap = { connection: "closed" };
    for (const cb of this.connectionListeners) cb();
    for (const cb of this.listeners) cb();
  }
}

const host = vi.hoisted(() => ({ client: null as unknown }));
vi.mock("../../../../host/HostProvider", () => ({ useOptionalHostClient: () => host.client }));

import { useLocalMachineName } from "./localMachineName.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

const machine = (nodeId: string, name: string, path: null | string) => ({
  status: { machine: { nodeId, name }, state: "online", path, protocolVersion: 1 },
}) as unknown as FleetSnapshot["machines"][number];

const container = document.createElement("div");
const root = createRoot(container);
afterEach(() => act(() => root.render(null)));

function Probe() {
  return createElement("span", null, useLocalMachineName() ?? "(none)");
}

it("names this window's machine from the fleet snapshot, never a peer, and nothing before a snapshot or after a drop", async () => {
  const client = new FakeClient();
  host.client = client;
  await act(async () => root.render(createElement(Probe)));
  expect(container.textContent).toBe("(none)");

  await act(async () => client.publish({ snapshot: { machines: [machine("peer", "lidge", "relay"), machine("here", " mac-studio ", null)] } as FleetSnapshot, unavailable: null }));
  expect(container.textContent).toBe("mac-studio");

  await act(async () => client.drop());
  expect(container.textContent).toBe("(none)");
});
