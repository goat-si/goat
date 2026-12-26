// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { FleetMachine, FleetSnapshot } from "@goat2/contracts-rs";
import { setWebLocaleForTest } from "../../i18n/index.ts";
import { BotOverviewComputers, type BotOverviewComputersProps } from "./BotOverviewComputers.tsx";
import { SETTINGS_MACHINES_PATH } from "../../settings/SettingsMode.tsx";

(globalThis as Record<string, unknown>).IS_REACT_ACT_ENVIRONMENT = true;

let cleanup: (() => void) | null = null;
afterEach(() => {
  cleanup?.();
  cleanup = null;
  setWebLocaleForTest(null);
  document.body.innerHTML = "";
});

function render(props: BotOverviewComputersProps): HTMLElement {
  const host = document.createElement("div");
  document.body.appendChild(host);
  const root = createRoot(host);
  act(() => {
    root.render(createElement(BotOverviewComputers, props));
  });
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  return host;
}

function machine(nodeId: string, name: string, state: string, patch: Partial<FleetMachine["status"]> = {}): FleetMachine {
  return { status: { machine: { nodeId, name }, state, ...patch } };
}

const local = machine("local-0", "Studio", "online");
const peerOnline = machine("peer-1", "Linux Runner", "online", { path: "relay", lastSeenAt: "2026-12-04T10:00:00Z" });
const peerOffline = machine("peer-2", "Old Laptop", "offline", { path: "direct", lastSeenAt: "2026-12-01T10:00:00Z" });

function rowNames(host: HTMLElement): string[] {
  return [...host.querySelectorAll("[data-computer-row] [data-computer-name]")].map((el) => el.textContent ?? "");
}

describe("BotOverviewComputers", () => {
  it("lists this computer first, then online and offline pool computers, capping default rows at two", () => {
    setWebLocaleForTest("en");
    const snapshot: FleetSnapshot = { machines: [peerOffline, peerOnline, local] };
    const host = render({ snapshot, unavailable: null, connection: "open", onManageMachines: vi.fn() });
    expect(rowNames(host)).toEqual(["Studio", "Linux Runner"]);
    const rows = [...host.querySelectorAll<HTMLElement>("[data-computer-row]")];
    expect(rows.map((row) => row.getAttribute("data-computer-state"))).toEqual(["online", "online"]);
    expect(rows[0]?.querySelector("[data-computer-tag]")?.textContent).toBe("This computer");
    expect(rows.map((row) => row.querySelector("[data-computer-status]")?.textContent)).toEqual(["Online", "Online"]);
    // The dot never carries the state alone: it is hidden from assistive tech and the text says it.
    for (const row of rows) expect(row.querySelector("[data-computer-dot]")?.getAttribute("aria-hidden")).toBe("true");
    expect(host.querySelector("[data-computers-count]")?.textContent).toBe("2/3 online");
    expect(host.querySelector("button[data-computers-more]")?.textContent).toBe("1 more");
    expect(host.querySelector("[data-computers-loading]")).toBeNull();
    expect(host.querySelector("[data-computers-empty]")).toBeNull();
  });

  it("tags the host-reported Home machine", () => {
    setWebLocaleForTest("en");
    const snapshot = { machines: [local, peerOnline], home: { nodeId: "peer-1", voterCount: 1 } } as FleetSnapshot;
    const host = render({ snapshot, unavailable: null, connection: "open", onManageMachines: vi.fn() });
    const homeRow = host.querySelector<HTMLElement>('[data-computer-row="peer-1"]');
    expect([...(homeRow?.querySelectorAll("[data-computer-tag]") ?? [])].map((el) => el.textContent)).toEqual(["Home"]);
  });

  it("shows a loading skeleton while the first snapshot is on its way, never the empty state", () => {
    setWebLocaleForTest("en");
    for (const connection of ["open", "connecting"] as const) {
      const host = render({ snapshot: null, unavailable: null, connection, onManageMachines: vi.fn() });
      const loading = host.querySelector('[data-computers-loading][role="status"]');
      expect(loading?.getAttribute("aria-label")).toBe("Loading computers");
      expect(loading?.getAttribute("aria-busy")).toBe("true");
      expect(host.querySelector("[data-computers-empty]")).toBeNull();
      cleanup?.();
      cleanup = null;
    }
  });

  it("says the host is out of reach when offline, and marks saved rows as reconnecting", () => {
    setWebLocaleForTest("en");
    const none = render({ snapshot: null, unavailable: null, connection: "offline", onManageMachines: vi.fn() });
    expect(none.querySelector('[data-computers-offline][role="status"]')?.textContent).toBe(
      "Can't reach your host. Computers show here when it reconnects.",
    );
    expect(none.querySelector("[data-computers-empty]")).toBeNull();
    cleanup?.();
    cleanup = null;

    const saved = render({ snapshot: { machines: [local, peerOnline] }, unavailable: null, connection: "offline", onManageMachines: vi.fn() });
    expect(saved.querySelector('[data-computers-offline][role="status"]')?.textContent).toBe("Offline · last known computers");
    expect(rowNames(saved)).toEqual(["Studio", "Linux Runner"]);
    expect([...saved.querySelectorAll("[data-computer-status]")].map((el) => el.textContent)).toEqual(["Reconnecting", "Reconnecting"]);
    expect(saved.querySelector("[data-computers-count]")?.textContent).toBe("");
  });

  it("says why the list is unavailable instead of showing an empty list", () => {
    setWebLocaleForTest("en");
    const host = render({ snapshot: null, unavailable: "fleet feed refused", connection: "open", onManageMachines: vi.fn() });
    expect(host.querySelector('[data-computers-unavailable][role="status"]')?.textContent).toBe("Computer list unavailable: fleet feed refused");
    expect(host.querySelector("[data-computers-empty]")).toBeNull();
    expect(host.querySelector("[data-computers-loading]")).toBeNull();
  });

  it("renders a single compact empty row and keeps Manage in the header as the next action", () => {
    setWebLocaleForTest("en");
    const onManageMachines = vi.fn();
    const host = render({ snapshot: { machines: [] }, unavailable: null, connection: "open", onManageMachines });
    expect(host.querySelector("[data-computers-empty]")?.textContent).toBe("No computers connected yet.");
    const manage = host.querySelector<HTMLButtonElement>("button[data-computers-manage]");
    expect(manage?.textContent).toBe("Manage");
    expect(manage?.getAttribute("aria-label")).toBe("Manage machines");
    act(() => manage?.click());
    expect(onManageMachines).toHaveBeenCalledTimes(1);
  });

  it("Manage opens Settings > Machines and folds rows past two into a clickable footer inside the card", () => {
    setWebLocaleForTest("en");
    expect(SETTINGS_MACHINES_PATH).toBe("/settings/machines");
    const onManageMachines = vi.fn();
    const peers = Array.from({ length: 6 }, (_, i) => machine(`peer-${i}`, `Peer ${i}`, "online", { path: "relay" }));
    const host = render({ snapshot: { machines: [local, ...peers] }, unavailable: null, connection: "open", onManageMachines });
    expect(host.querySelectorAll("[data-computer-row]")).toHaveLength(2);
    const more = host.querySelector<HTMLButtonElement>("button[data-computers-more]");
    expect(more?.textContent).toBe("5 more");
    act(() => more?.click());
    act(() => host.querySelector<HTMLButtonElement>("button[data-computers-manage]")?.click());
    expect(onManageMachines).toHaveBeenCalledTimes(2);
  });

  it("localizes states in Korean", () => {
    setWebLocaleForTest("ko");
    const host = render({ snapshot: { machines: [local, peerOffline] }, unavailable: null, connection: "open", onManageMachines: vi.fn() });
    expect([...host.querySelectorAll("[data-computer-status]")].map((el) => el.textContent)).toEqual(["온라인", "오프라인"]);
    const manage = host.querySelector("button[data-computers-manage]");
    expect(manage?.textContent).toBe("관리");
    expect(manage?.getAttribute("aria-label")).toBe("기기 관리");
  });
});

describe("BotOverviewComputers with an empty saved snapshot", () => {
  it("says the host is out of reach or the feed is unavailable instead of calling the fleet empty", () => {
    setWebLocaleForTest("en");
    const offline = render({ snapshot: { machines: [] }, unavailable: null, connection: "offline", onManageMachines: vi.fn() });
    expect(offline.querySelector('[data-computers-offline][role="status"]')?.textContent).toBe(
      "Can't reach your host. Computers show here when it reconnects.",
    );
    expect(offline.querySelector("[data-computers-empty]")).toBeNull();
    cleanup?.();
    cleanup = null;

    const unavailable = render({ snapshot: { machines: [] }, unavailable: "device id unusable", connection: "open", onManageMachines: vi.fn() });
    expect(unavailable.querySelector('[data-computers-unavailable][role="status"]')?.textContent).toBe("Computer list unavailable: device id unusable");
    expect(unavailable.querySelector("[data-computers-empty]")).toBeNull();
  });
});
