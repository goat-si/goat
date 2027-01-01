// @vitest-environment jsdom
// discipline-allow: test-bloat-ratio covers hostLoad.ts and threads/StatusBanners.tsx under another file stem
// Review P2 (goat2_perf_load_warnings): after a reconnect the rail warning and the thread details' machine load show
// nothing until the host sends a fleet snapshot on the new connection; the snapshot from before the drop is stale.
import { act, createElement, Fragment } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FleetSnapshot } from "@goat2/contracts-rs";

type Feed = { readonly snapshot: FleetSnapshot | null; readonly unavailable: string | null };

class FakeClient {
  connection: "open" | "closed" | "connecting" = "open";
  lastFleet: Feed | null = null;
  private fleetWatchers = new Set<(feed: Feed) => void>();
  private listeners = new Set<() => void>();
  private connectionListeners = new Set<() => void>();
  private snap = { connection: this.connection as string };
  subscribe = (cb: () => void) => {
    this.listeners.add(cb);
    return () => this.listeners.delete(cb);
  };
  subscribeConnection = (cb: () => void) => {
    this.connectionListeners.add(cb);
    return () => this.connectionListeners.delete(cb);
  };
  getSnapshot = () => this.snap;
  watchFleet(cb: (feed: Feed) => void) {
    this.fleetWatchers.add(cb);
    if (this.lastFleet) cb(this.lastFleet);
    return () => this.fleetWatchers.delete(cb);
  }
  publish(feed: Feed) {
    this.lastFleet = feed;
    for (const cb of this.fleetWatchers) cb(feed);
  }
  setConnection(state: "open" | "closed" | "connecting") {
    this.connection = state;
    this.snap = { connection: state };
    for (const cb of this.listeners) cb();
    for (const cb of this.connectionListeners) cb();
  }
  /** A drop and reconnect inside one batched update: views see "open" both before and after. */
  blip() {
    for (const state of ["closed", "open"] as const) {
      this.connection = state;
      this.snap = { connection: state };
      for (const cb of this.connectionListeners) cb();
    }
    for (const cb of this.listeners) cb();
  }
}

const host = vi.hoisted(() => ({ client: null as unknown }));
vi.mock("./host/HostProvider", () => ({ useOptionalHostClient: () => host.client }));

import { deriveStatusBanners, DiskPressureBanner, StatusBanners } from "./threads/StatusBanners.tsx";
import { setGoat2Navigator } from "./npm-shims/tanstack-react-router.tsx";
import { machineSample, strainedMachines, useFleetLoad } from "./hostLoad.ts";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

function fleet(memory: "critical" | "ok"): FleetSnapshot {
  const since = "2026-12-05T00:00:00Z";
  return {
    machines: [
      {
        status: { machine: { nodeId: "here", name: "Studio" }, state: "online", path: null, protocolVersion: 1 },
        sample: {
          cpuPercent: 10,
          memoryUsedBytes: 1,
          memoryTotalBytes: 2,
          loadPerCore: 0.1,
          disk: { level: "ok", since, availableBytes: 1, totalBytes: 2 },
          maxThreads: null,
          heavySlots: 0,
          pressure: {
            level: memory,
            since,
            reasons: memory === "critical" ? [{ signal: "memory", level: "critical", message: "memory is high" }] : [],
            loadPerCore: 0.1,
            eventLoopDelayMs: null,
          },
          admission: { running: 0, waiting: 0, waitingThreadIds: [], maxRuns: null },
        },
      },
    ],
  } as unknown as FleetSnapshot;
}

let root: Root | null = null;

function mount(withDisk = false) {
  let latest: ReturnType<typeof useFleetLoad> | null = null;
  function Probe() {
    latest = useFleetLoad();
    return withDisk ? createElement(Fragment, null,
      createElement(DiskPressureBanner),
      createElement(StatusBanners, { items: deriveStatusBanners({ connection: "open", fenced: true, fencedReason: "write_failed" }) }),
    ) : null;
  }
  const container = document.createElement("div");
  document.body.appendChild(container);
  root = createRoot(container);
  act(() => root!.render(createElement(Probe)));
  return () => {
    const { snapshot, connected } = latest!;
    return { warned: strainedMachines(snapshot, connected).length, sample: machineSample(snapshot, connected, null) };
  };
}

afterEach(() => {
  act(() => root?.unmount());
  root = null;
  setGoat2Navigator(() => {});
});

describe("useFleetLoad across a reconnect", () => {
  it("shows the pre-drop reading again only once the new connection sends a snapshot", () => {
    const client = new FakeClient();
    host.client = client;
    const read = mount();
    act(() => client.publish({ snapshot: fleet("critical"), unavailable: null }));
    expect(read().warned).toBe(1);

    act(() => client.setConnection("closed"));
    expect(read()).toEqual({ warned: 0, sample: null });

    act(() => client.setConnection("open"));
    expect(read(), "the snapshot from before the drop is stale").toEqual({ warned: 0, sample: null });

    act(() => client.publish({ snapshot: client.lastFleet!.snapshot, unavailable: "fleet_unavailable" }));
    expect(read(), "a refusal repeats the stale snapshot").toEqual({ warned: 0, sample: null });

    act(() => client.publish({ snapshot: fleet("ok"), unavailable: null }));
    expect(read().warned).toBe(0);
    expect(read().sample).not.toBeNull();

    act(() => client.publish({ snapshot: fleet("critical"), unavailable: null }));
    expect(read().warned).toBe(1);
  });

  it("keeps one disk warning with actions scoped to live critical machines", () => {
    const client = new FakeClient();
    host.client = client;
    const destinations: unknown[] = [];
    setGoat2Navigator(({ search }) => destinations.push(search));
    mount(true);
    const row = fleet("ok").machines[0]!;
    const pressure = (local: boolean, remote: "critical" | "elevated", offline = false) => {
      const peer = { ...row, status: { ...row.status, machine: { nodeId: "peer", name: "Mini" }, path: "direct", state: offline ? "offline" : "online" },
        sample: { ...row.sample!, disk: { ...row.sample!.disk, level: remote } } };
      const here = local ? { ...row, sample: { ...row.sample!, disk: { ...row.sample!.disk, level: "critical" } } } : row;
      act(() => client.publish({ snapshot: { machines: [here, peer] } as FleetSnapshot, unavailable: null }));
    };
    const banners = () => document.querySelectorAll('[data-status-banner="disk-full"]');
    const actions = () => [...document.querySelectorAll<HTMLButtonElement>('[data-status-banner-action="open-storage"]')];
    pressure(false, "critical");
    expect(banners()).toHaveLength(1);
    expect(actions()).toHaveLength(1);
    expect(document.querySelector('[data-status-banner="fenced"]')).not.toBeNull();
    expect(actions()[0]?.textContent).toContain("Mini");
    actions()[0]!.click();
    act(() => client.publish({ snapshot: client.lastFleet!.snapshot, unavailable: "fleet_unavailable" }));
    expect(banners()).toHaveLength(0);
    pressure(true, "critical");
    expect(banners()).toHaveLength(1);
    expect(actions()).toHaveLength(2);
    actions()[0]!.click();
    expect(destinations).toEqual([{ scopeMachine: "peer" }, { scopeMachine: "" }]);
    pressure(true, "elevated");
    expect(actions()).toHaveLength(1);
    pressure(false, "elevated");
    expect(banners()).toHaveLength(0);
    pressure(false, "critical", true);
    expect(banners()).toHaveLength(0);
    pressure(false, "critical");
    act(() => client.blip());
    expect(banners()).toHaveLength(0);
  });

  it("keeps a current snapshot for a view mounted later on the same connection", () => {
    const client = new FakeClient();
    host.client = client;
    const first = mount();
    act(() => client.publish({ snapshot: fleet("critical"), unavailable: null }));
    expect(first().warned).toBe(1);
    act(() => root?.unmount());
    const second = mount();
    expect(second().warned).toBe(1);
  });

  it("hides a reading after a drop and reconnect inside one batched update", () => {
    const client = new FakeClient();
    host.client = client;
    const read = mount();
    act(() => client.publish({ snapshot: fleet("critical"), unavailable: null }));
    expect(read().warned).toBe(1);
    act(() => client.blip());
    expect(read()).toEqual({ warned: 0, sample: null });
    act(() => client.publish({ snapshot: fleet("critical"), unavailable: null }));
    expect(read().warned).toBe(1);
  });

  it("does not trust a feed another view received before a drop when it first mounts after it", () => {
    const client = new FakeClient();
    host.client = client;
    client.publish({ snapshot: fleet("critical"), unavailable: null });
    client.setConnection("closed");
    client.setConnection("open");
    const read = mount();
    expect(read(), "the replayed feed may be from before the drop").toEqual({ warned: 0, sample: null });
    act(() => client.publish({ snapshot: fleet("critical"), unavailable: null }));
    expect(read().warned).toBe(1);
  });

  it("does not re-render when new fleet frames carry structurally identical machine/sample payloads", () => {
    const client = new FakeClient();
    host.client = client;
    let renders = 0;
    function CountingProbe() {
      renders += 1;
      useFleetLoad();
      return null;
    }
    const container = document.createElement("div");
    document.body.appendChild(container);
    root = createRoot(container);
    act(() => root!.render(createElement(CountingProbe)));
    act(() => client.publish({ snapshot: fleet("ok"), unavailable: null }));
    const afterFirst = renders;

    // Emit distinct FleetSnapshot objects with identical structural content (including nested directRoute objects) -> zero extra renders.
    const withDirectRoute = (): FleetSnapshot => {
      const snap = fleet("ok");
      return {
        machines: [
          ...snap.machines,
          {
            status: {
              machine: { nodeId: "peer-1", name: "Mini" },
              state: "online",
              path: "direct",
              directRoute: { kind: "lan", address: "192.168.1.50" },
              protocolVersion: 1,
            },
            sample: null,
          } as unknown as FleetSnapshot["machines"][number],
        ],
      };
    };
    act(() => client.publish({ snapshot: withDirectRoute(), unavailable: null }));
    const afterPeer = renders;
    act(() => {
      client.publish({ snapshot: withDirectRoute(), unavailable: null });
      client.publish({ snapshot: withDirectRoute(), unavailable: null });
    });
    expect(renders).toBe(afterPeer);

    // Emit an actual sample change -> re-renders once.
    act(() => client.publish({ snapshot: fleet("critical"), unavailable: null }));
    expect(renders).toBe(afterPeer + 1);
  });
});
