// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import type { FleetSnapshot, HostSample } from "@goat2/contracts-rs";

const state = vi.hoisted(() => ({ client: null as unknown, snapshot: null as FleetSnapshot | null, connected: true }));
vi.mock("../host/HostProvider.tsx", () => ({ useOptionalHostClient: () => state.client }));
vi.mock("../surfaces.ts", async (original) => ({ ...await original<typeof import("../surfaces.ts")>(), useFleetLoad: () => ({ snapshot: state.snapshot, connected: state.connected }) }));
import { PressureHoldBanner } from "./PressureHoldBanner.tsx";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
it("shows only the held thread's host reason and clears on release", () => {
  let publish: (s: unknown) => void = () => {};
  state.client = { watchHostStatus: (cb: typeof publish) => { publish = cb; cb(null); return () => {}; } };
  state.connected = true;
  const container = document.createElement("div");
  const root = createRoot(container);
  const sample = (signal: string, id = "t"): HostSample => ({
    pressure: { hardHold: true, reasons: [{ signal, level: "critical", message: `${signal} critical; healthy for 90 seconds before starting` }] },
    admission: { waitingThreadIds: [id] },
  }) as unknown as HostSample;
  const render = (machine?: { nodeId: string; name: string }) => act(() => root.render(<PressureHoldBanner threadId="t" machine={machine} />));
  render();
  for (const signal of ["memory", "disk", "thermal"]) {
    act(() => publish(sample(signal)));
    expect(container.textContent).toContain(`${signal} critical`);
    expect(container.textContent).toContain("healthy for 90 seconds");
  }
  act(() => publish(sample("memory", "other")));
  expect(container.textContent).toBe("");
  // Queued without a measured hard hold: the thread waits for the one run slot a busy host gives
  // out at a time. The banner says so and never shows a hard-hold reason as the cause.
  act(() => publish({ ...sample("load"), pressure: { reasons: [{ signal: "load", level: "critical", message: "load high" }] } }));
  expect(container.textContent).toContain("Waiting for a run slot on this machine");
  expect(container.textContent).not.toContain("load high");
  act(() => publish({ ...sample("memory"), pressure: { reasons: [{ signal: "memory", level: "critical", message: "memory high" }] } }));
  expect(container.textContent).toContain("Waiting for a run slot");
  expect(container.textContent).not.toContain("memory high");
  act(() => publish({ ...sample("memory"), pressure: { hardHold: false, reasons: [{ signal: "memory", level: "critical", message: "memory high" }] } }));
  expect(container.textContent).toContain("Waiting for a run slot");
  expect(container.textContent).not.toContain("memory high");
  // A hard hold starts nothing, so it never claims runs start one at a time; without a hold reason it stays quiet.
  act(() => publish({ ...sample("load"), pressure: { hardHold: true, reasons: [{ signal: "load", level: "critical", message: "load high" }] } }));
  expect(container.textContent).toBe("");
  act(() => publish({ ...sample("memory"), pressure: { hardHold: true, reasons: [{ signal: "memory", level: "critical", message: "메모리 부족; 정상 상태 90초 후 시작" }] } }));
  expect(container.textContent).toContain("메모리 부족; 정상 상태 90초 후 시작");
  expect(container.textContent).not.toContain("Waiting for a run slot");
  act(() => publish(null));
  expect(container.textContent).toBe("");
  act(() => publish(sample("memory")));
  render({ nodeId: "remote", name: "Remote" });
  expect(container.textContent).toBe("");
  state.snapshot = { machines: [{ status: { machine: { nodeId: "remote", name: "Remote" }, state: "online" }, sample: sample("disk") }] } as unknown as FleetSnapshot;
  render({ nodeId: "remote", name: "Remote" });
  expect(container.textContent).toContain("Remote");
  expect(container.textContent).toContain("disk critical");
  state.connected = false;
  render({ nodeId: "remote", name: "Remote" });
  expect(container.textContent).toBe("");
  state.connected = true;
  state.snapshot = { machines: [{ status: { machine: { nodeId: "remote", name: "Remote" }, state: "online" }, sample: sample("disk", "other") }] } as unknown as FleetSnapshot;
  render({ nodeId: "remote", name: "Remote" });
  expect(container.textContent).toBe("");
  act(() => root.unmount());
});

it("tells a queued thread how many runs wait, never a place in line", () => {
  let publish: (s: unknown) => void = () => {};
  state.client = { watchHostStatus: (cb: typeof publish) => { publish = cb; cb(null); return () => {}; } };
  const container = document.createElement("div");
  const root = createRoot(container);
  act(() => root.render(<PressureHoldBanner threadId="t" />));
  const queued = (ids: string[]) => ({ pressure: { hardHold: false, reasons: [] }, admission: { waiting: ids.length, waitingThreadIds: ids } });
  act(() => publish(queued(["a", "b", "t"])));
  expect(container.textContent).toContain("Waiting for a run slot on this machine");
  expect(container.textContent).toContain("Queued runs: 3");
  expect(container.textContent).not.toMatch(/ahead|next/i);
  act(() => publish(queued(["t", "a"])));
  expect(container.textContent).toContain("Queued runs: 2");
  act(() => publish(queued(["a"])));
  expect(container.textContent).toBe("");
  act(() => root.unmount());
});

it("owns local watches only while local, and clears readings on client changes and disconnect", () => {
  const watchers = new Set<(status: unknown) => void>();
  const stop = vi.fn();
  const client = { watchHostStatus: vi.fn((cb: (status: unknown) => void) => {
    watchers.add(cb);
    cb(null);
    return () => { watchers.delete(cb); stop(); };
  }) };
  const other = { watchHostStatus: vi.fn((cb: (status: unknown) => void) => { cb(null); return () => {}; }) };
  const sample = { pressure: { hardHold: true, reasons: [{ signal: "memory", level: "critical", message: "held" }] }, admission: { waitingThreadIds: ["t"] } };
  const container = document.createElement("div");
  const root = createRoot(container);
  const render = (machine?: { nodeId: string; name: string }, count = 1) => act(() => root.render(<>{Array.from({ length: count }, (_, i) => <PressureHoldBanner key={i} threadId="t" machine={machine} />)}</>));
  state.client = client;
  state.snapshot = null;
  render(undefined, 2);
  expect(watchers.size).toBe(2);
  act(() => { for (const cb of watchers) cb(sample); });
  expect(container.textContent).toContain("held");
  act(() => { for (const cb of watchers) cb(null); });
  expect(container.textContent).toBe("");
  act(() => { for (const cb of watchers) cb(sample); });
  render({ nodeId: "remote", name: "Remote" });
  expect(watchers.size).toBe(0);
  expect(stop).toHaveBeenCalledTimes(2);
  expect(container.textContent).toBe("");
  render();
  expect(watchers.size).toBe(1);
  act(() => { for (const cb of watchers) cb(sample); });
  state.client = other;
  render();
  expect(container.textContent).toBe("");
  expect(watchers.size).toBe(0);
  expect(other.watchHostStatus).toHaveBeenCalledTimes(1);
  act(() => root.unmount());
});
