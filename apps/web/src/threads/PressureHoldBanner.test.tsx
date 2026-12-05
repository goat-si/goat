// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import type { FleetSnapshot, HostSample } from "@goat2/contracts-rs";

const state = vi.hoisted(() => ({ client: null as unknown, snapshot: null as FleetSnapshot | null, connected: true }));
vi.mock("../host/HostProvider.tsx", () => ({ useOptionalHostClient: () => state.client }));
vi.mock("../v1/seam/goat2/hostLoad.ts", async (original) => ({ ...await original<typeof import("../v1/seam/goat2/hostLoad.ts")>(), useFleetLoad: () => ({ snapshot: state.snapshot, connected: state.connected }) }));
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
  act(() => publish({ ...sample("load"), pressure: { reasons: [{ signal: "load", level: "critical", message: "load high" }] } }));
  expect(container.textContent).toBe("");
  act(() => publish({ ...sample("memory"), pressure: { reasons: [{ signal: "memory", level: "critical", message: "memory high" }] } }));
  expect(container.textContent).toBe("");
  act(() => publish({ ...sample("memory"), pressure: { hardHold: false, reasons: [{ signal: "memory", level: "critical", message: "memory high" }] } }));
  expect(container.textContent).toBe("");
  act(() => publish({ ...sample("memory"), pressure: { hardHold: true, reasons: [{ signal: "memory", level: "critical", message: "메모리 부족; 정상 상태 90초 후 시작" }] } }));
  expect(container.textContent).toContain("메모리 부족; 정상 상태 90초 후 시작");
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
